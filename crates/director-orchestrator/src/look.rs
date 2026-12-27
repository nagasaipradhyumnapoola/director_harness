//! What the user sees of one piece of work, and sending it back.
//!
//! Work is approved by somebody who has seen it: its changes as a diff,
//! also while the worker is still at it, and what the worker did last.

use std::{collections::BTreeMap, path::Path};

use director_contracts::{Event, EventKind, ToolStatus};
use director_core::{Journal, prompt::clip, versions};
use director_tools::Workspace;
use director_vcs::Vcs;
use serde::Serialize;
use serde_json::json;

use crate::{
    Board, Item, OrchestratorError, Result, Status,
    agent::{copy_of, worker_dir},
    board::WorkerRow,
    integrate::files_of,
};

/// Diffs beyond this many bytes are cut.
pub const DIFF: usize = 400_000;
/// Of all that the worker did, what it did last.
const STEPS: usize = 60;
/// Starts what a worker is told of its own earlier work.
pub(crate) const BACK_MARK: &str = "[Your earlier work]";

#[derive(Debug, Serialize)]
pub struct Look {
    pub item: Item,
    /// The attempts, oldest first.
    pub workers: Vec<WorkerRow>,
    /// What the last worker changed, in git's form.
    pub diff: String,
    pub cut: bool,
    /// What the last worker did, oldest first. Empty for one on another
    /// machine, which keeps them there.
    pub steps: Vec<Event>,
}

/// The changes in a worker's copy since `base`, in git's form, and whether
/// they were cut.
fn diff_of(state_dir: &Path, worker: &str, base: &str, room: usize) -> Result<(String, bool)> {
    let bad = |e: String| OrchestratorError::Invalid(e);
    let copy = copy_of(state_dir, worker);
    let Ok(ws) = Workspace::new(&copy) else {
        return Ok((String::new(), false));
    };
    let vcs = Vcs::open(&versions::vcs_dir(state_dir))?;
    let now = files_of(&vcs, &ws, &copy).map_err(bad)?;
    in_git_form(&vcs, &ws, base, &now, room)
}

/// How `now`, the files in `ws`, differ from version `base`, as git writes
/// it, and whether it was cut at `room` bytes. Files that may hold secrets
/// are named only.
pub fn in_git_form(
    vcs: &Vcs,
    ws: &Workspace,
    base: &str,
    now: &director_vcs::Flat,
    room: usize,
) -> Result<(String, bool)> {
    let before = vcs.files(&vcs.resolve(base)?)?;
    let ch = director_vcs::tree::changes(&before, now);
    let mut paths: Vec<(&str, &String)> = Vec::new();
    paths.extend(ch.added.iter().map(|p| ("new file mode 100644\n", p)));
    paths.extend(ch.modified.iter().map(|p| ("", p)));
    paths.extend(ch.removed.iter().map(|p| ("deleted file mode 100644\n", p)));
    paths.sort_by_key(|(_, p)| *p);
    let mut out = String::new();
    for (mode, p) in paths {
        if out.len() >= room {
            return Ok((out, true));
        }
        out.push_str(&format!("diff --git a/{p} b/{p}\n{mode}"));
        if director_tools::is_secret_path(p) {
            out.push_str(&format!("Binary files a/{p} and b/{p} differ\n"));
            continue;
        }
        let d = vcs.file_diff(ws, Some(base), None, p)?;
        if d.starts_with("Binary file ") {
            out.push_str(&format!("Binary files a/{p} and b/{p} differ\n"));
            continue;
        }
        // Its own two header lines name versions, not files.
        let hunks = d.find("\n@@ ").map_or("", |at| &d[at + 1..]);
        out.push_str(&format!("--- a/{p}\n+++ b/{p}\n"));
        // Whole lines only: a hunk that is cut is still read as one.
        let left = room.saturating_sub(out.len());
        if hunks.len() > left {
            let end = hunks.as_bytes()[..left]
                .iter()
                .rposition(|b| *b == b'\n')
                .map_or(0, |n| n + 1);
            out.push_str(&hunks[..end]);
            return Ok((out, true));
        }
        out.push_str(hunks);
    }
    Ok((out, false))
}

/// What somebody who follows the work wants to know of an event.
fn worth(e: &Event) -> bool {
    match &e.kind {
        EventKind::ModelResponse { text, .. } => !text.trim().is_empty(),
        // Of an agent's JSON only what it says and does, not what it was
        // answered.
        EventKind::AgentOutput { line, .. } => {
            !line.starts_with('{')
                || line.contains("\"type\":\"assistant\"")
                || line.contains("\"type\":\"item.completed\"")
        }
        EventKind::ToolRequested { .. }
        | EventKind::StateChanged { .. }
        | EventKind::FailureDiagnosed { .. } => true,
        EventKind::ToolCompleted { observation, .. } => {
            !matches!(observation.status, ToolStatus::Ok)
        }
        _ => false,
    }
}

async fn steps_of(state_dir: &Path, worker: &str) -> Result<Vec<Event>> {
    let db = worker_dir(state_dir, worker)
        .join("state")
        .join("director.db");
    if !db.is_file() {
        return Ok(Vec::new());
    }
    let bad = |e: director_core::JournalError| OrchestratorError::Invalid(e.to_string());
    let j = Journal::open(&db).await.map_err(bad)?;
    let all = j.latest(STEPS as u32 * 4).await.map_err(bad);
    j.close().await;
    let mut all = all?;
    all.retain(worth);
    let from = all.len().saturating_sub(STEPS);
    Ok(all.split_off(from))
}

/// What the workers at work on this computer did last, by work item.
pub async fn now(workers: &[WorkerRow], state_dir: &Path) -> BTreeMap<String, Vec<Event>> {
    let mut out = BTreeMap::new();
    for w in workers
        .iter()
        .filter(|w| w.status == "running" && w.machine.is_none())
    {
        // One that cannot be read now is read the next time.
        let mut steps = steps_of(state_dir, &w.id).await.unwrap_or_default();
        let from = steps.len().saturating_sub(3);
        out.insert(w.item.clone(), steps.split_off(from));
    }
    out
}

/// One work item as it is now; `None` when there is no such item.
pub async fn look(board: &Board, state_dir: &Path, id: &str) -> Result<Option<Look>> {
    let Some(item) = board.item(id).await? else {
        return Ok(None);
    };
    let mut workers = board.workers().await?;
    workers.retain(|w| w.item == item.id);
    let (mut diff, mut cut, mut steps) = (String::new(), false, Vec::new());
    if let Some(worker) = item.worker.clone() {
        steps = steps_of(state_dir, &worker).await?;
        if let Some(base) = item.base_version.clone() {
            let dir = state_dir.to_path_buf();
            let made = tokio::task::spawn_blocking(move || diff_of(&dir, &worker, &base, DIFF));
            (diff, cut) = made
                .await
                .map_err(|e| OrchestratorError::Invalid(e.to_string()))??;
        }
    }
    Ok(Some(Look {
        item,
        workers,
        diff,
        cut,
        steps,
    }))
}

/// Gives an item to another worker with what the user says about it. The
/// new worker is shown what the last one did, so that a small correction
/// does not cost all of the work again.
pub async fn send_back(board: &Board, state_dir: &Path, id: &str, words: &str) -> Result<()> {
    let words = words.trim();
    let item = board
        .item(id)
        .await?
        .ok_or_else(|| OrchestratorError::Invalid(format!("no work item `{id}`")))?;
    let mut guidance = words.to_owned();
    if let (Some(worker), Some(base)) = (item.worker.clone(), item.base_version.clone()) {
        let dir = state_dir.to_path_buf();
        // Without it the work is only done from its start.
        let made = tokio::task::spawn_blocking(move || diff_of(&dir, &worker, &base, 60_000));
        if let Ok(Ok((d, _))) = made.await
            && !d.is_empty()
        {
            guidance.push_str(&format!(
                "\n\n{BACK_MARK} An earlier attempt made the changes below; they are not in your \
                 copy. Take over what was right.\n{}",
                clip(&d, 12_000)
            ));
        }
    }
    let kind = if item.status == Status::Running {
        board.update(id, Some(Some(&guidance)), None).await?;
        "redirect"
    } else {
        let from = [
            Status::AwaitingApproval,
            Status::Failed,
            Status::Conflict,
            Status::Rejected,
            Status::Cancelled,
            Status::Blocked,
        ];
        // The guidance first: a supervisor may start it at once.
        if !from.contains(&item.status) {
            return Err(OrchestratorError::Invalid(format!(
                "{id} is {}, so it cannot be sent back",
                item.status
            )));
        }
        board.update(id, Some(Some(&guidance)), None).await?;
        let note = format!("sent back: {}", clip(words, 400));
        let note = (!words.is_empty()).then_some(note.as_str());
        if !board.transition(id, &from, Status::Pending, note).await? {
            return Err(OrchestratorError::Invalid(format!(
                "{id} has moved on; look at it again"
            )));
        }
        board.unblock_after(id).await?;
        "user_intervention"
    };
    let detail = json!({"action": "retry", "guidance": words, "via": "app"});
    board.event(kind, Some(id), detail).await?;
    Ok(())
}
