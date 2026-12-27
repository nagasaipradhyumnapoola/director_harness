//! Controlled integration (spec §156): verified work reaches the project
//! only if it merges cleanly with what the project became meanwhile and
//! the merged result passes the item's checks and the project's
//! integration checks. Until then the project is not touched.

use std::{path::Path, time::Duration};

use director_tools::{SecretEnv, Workspace, run_check};
use director_vcs::{Checkpoint, CheckpointKind, ObjectId, Vcs};

/// Where the shared folders of a copy are listed, next to it.
const SHARED: &str = "shared.json";

/// Gives `copy` the packages and ignored files the project works with (see
/// [`director_core::worktrees::outfit`]).
pub async fn outfit(repo: &Path, copy: &Path) -> Result<(), String> {
    let o = equipped(repo, copy).await?;
    if let Some(dir) = copy.parent().filter(|_| !o.shared.is_empty()) {
        let list = serde_json::to_vec(&o.shared).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(SHARED), list).map_err(|e| e.to_string())?;
    }
    set_up(&o)
}

/// The same for files that are only tried: nothing is taken from there, so
/// what is shared need not be known afterwards.
pub async fn equip(repo: &Path, place: &Path) -> Result<(), String> {
    set_up(&equipped(repo, place).await?)
}

async fn equipped(repo: &Path, at: &Path) -> Result<director_core::worktrees::Outfit, String> {
    let home = director_core::home::director_home();
    director_core::worktrees::outfit(home.as_deref(), repo, at).await
}

fn set_up(o: &director_core::worktrees::Outfit) -> Result<(), String> {
    match o.setup.iter().find(|r| !r.ok) {
        Some(r) => Err(format!("the setup command `{}` failed: {}", r.command, {
            director_core::prompt::clip(r.output.trim(), 600)
        })),
        None => Ok(()),
    }
}

/// The files of a worker's copy, without the folders shared with it: a link
/// to them is not its work.
pub fn files_of(vcs: &Vcs, copy: &Workspace, dir: &Path) -> Result<director_vcs::Flat, String> {
    let mut files = vcs.capture(copy).map_err(|e| e.to_string())?.files;
    let shared: Vec<String> = dir
        .parent()
        .and_then(|d| std::fs::read(d.join(SHARED)).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    files.retain(|p, _| {
        !shared.iter().any(|s| {
            p == s
                || p.strip_prefix(s.as_str())
                    .is_some_and(|r| r.starts_with('/'))
        })
    });
    Ok(files)
}

/// What integration did.
#[derive(Debug, Clone)]
pub enum Integration {
    /// Merged and recorded as `version`.
    Integrated {
        version: ObjectId,
        changed: Vec<String>,
        auto_merged: Vec<String>,
        /// Set when the project had changes no version held: they were
        /// kept in this recovery version first.
        outside: Option<ObjectId>,
    },
    /// The work changed nothing.
    Empty,
    /// Both sides changed the same lines: nothing reached the project.
    Conflict { paths: Vec<String> },
    /// A check failed on the merged result: nothing reached the project.
    Regression { failed: Vec<(String, String)> },
}

/// Integrates the files of `worker_dir`, work started from `base`, into
/// the project at `repo`. `staging` is a scratch folder for the merged
/// result. `checks` run on the merged result first.
#[allow(clippy::too_many_arguments)]
pub async fn integrate(
    vcs: &Vcs,
    repo: &Path,
    worker_dir: &Path,
    staging: &Path,
    base: &ObjectId,
    checks: &[String],
    check_timeout: Duration,
    secrets: &SecretEnv,
    cp: Checkpoint,
    label: &str,
    outside: &mut Option<ObjectId>,
) -> Result<Integration, String> {
    let ws = Workspace::new(repo).map_err(|e| e.to_string())?;
    let worker_ws = Workspace::new(worker_dir).map_err(|e| e.to_string())?;
    let theirs = files_of(vcs, &worker_ws, worker_dir)?;
    let plan = vcs
        .plan_integration(&ws, base, &theirs, label)
        .map_err(|e| e.to_string())?;
    *outside = plan.recovery;
    if plan.changed.is_empty() {
        return Ok(Integration::Empty);
    }
    if !plan.conflicts.is_empty() {
        return Ok(Integration::Conflict {
            paths: plan.conflicts,
        });
    }
    if staging.exists() {
        std::fs::remove_dir_all(staging).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(staging).map_err(|e| e.to_string())?;
    let staged = Workspace::new(staging).map_err(|e| e.to_string())?;
    vcs.materialize_files(&plan.result, &staged)
        .map_err(|e| e.to_string())?;
    // What it lacks shows in the checks.
    let lacks = if checks.is_empty() {
        None
    } else {
        equip(repo, staging).await.err()
    };
    let mut failed = Vec::new();
    for c in checks {
        let out = run_check(c, staged.root(), check_timeout, secrets)
            .await
            .map_err(|e| format!("running `{c}`: {e}"))?;
        if out.timed_out || out.exit_code != Some(0) {
            let tail: String = {
                let t = out.output.trim_end();
                let start = t.len().saturating_sub(1_500);
                let start = (start..=t.len())
                    .find(|i| t.is_char_boundary(*i))
                    .unwrap_or(t.len());
                t[start..].to_owned()
            };
            let tail = match &lacks {
                Some(l) => format!("{tail}\n(The merged copy is not complete: {l})"),
                None => tail,
            };
            failed.push((c.clone(), tail));
        }
    }
    let _ = std::fs::remove_dir_all(staging);
    if !failed.is_empty() {
        return Ok(Integration::Regression { failed });
    }
    let changed: Vec<String> = plan
        .changed
        .added
        .iter()
        .chain(&plan.changed.modified)
        .chain(&plan.changed.removed)
        .cloned()
        .collect();
    let mut cp = cp;
    cp.kind = CheckpointKind::Merge;
    let version = vcs
        .apply_integration(&ws, &plan, cp)
        .map_err(|e| e.to_string())?;
    Ok(Integration::Integrated {
        version,
        changed,
        auto_merged: plan.auto_merged,
        outside: plan.recovery,
    })
}
