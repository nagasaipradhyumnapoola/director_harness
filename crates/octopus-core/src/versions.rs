//! Project-state checkpoints over the native version store (spec §62–65).
//!
//! A checkpoint captures the project's files and, at the same moment,
//! Octopus's state for the project: the journal (conversations, tasks,
//! requirements, decisions, evidence), project memory, the Advisor's
//! sessions and the rest of the state folder. Databases are copied with
//! SQLite's `VACUUM INTO`, a transaction-consistent snapshot, never by
//! copying a live file. The execution event cursor records how far the
//! journal had got.
//!
//! Verification is bound to versions by content (spec §65): a version is
//! verified when a run ended VERIFIED while the files had exactly this
//! version's digest. A child never inherits its parent's status; when the
//! parent was verified and the child's files differ, the child's evidence
//! is stale.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use octopus_contracts::before;
use octopus_tools::Workspace;
use octopus_vcs::{Checkpoint, CheckpointKind, ObjectId, ProjectVersion, Published, Vcs, VcsError};
use serde::Serialize;
use sqlx::{ConnectOptions as _, Connection as _, sqlite::SqliteConnectOptions};

use crate::Journal;

/// Top-level entries of the state folder that are not history: the version
/// store itself, run logs, scratch space, worktrees (copies of the project,
/// which the file tree already holds), the file naming the project's folder
/// (its identity, see `home`), and what belongs to this one device: its
/// cloud connection and what it has seen there, its runtime's spending
/// ledger, and the names of its secrets. Never captured, never restored.
const NOT_STATE: [&str; 9] = [
    "vcs",
    "runs",
    "tmp",
    "worktrees",
    "repo.txt",
    "cloud",
    "runtime",
    crate::spending::DIR,
    crate::secrets::FILE,
];

/// State files another copy of the project may write here unasked when this
/// side left them alone. Only records qualify: settings (the Orchestrator's
/// model endpoint and allowed checks, policies, skills) decide what runs and
/// where keys are sent, so a peer's version of them is always kept apart for
/// the user to look at. The journal and memory are merged record by record
/// and are not listed here.
fn peer_may_replace(rel: &str) -> bool {
    rel.starts_with("advisor/threads/") && rel.ends_with(".json")
}
/// State files larger than this are left out and reported.
const MAX_STATE_FILE: u64 = 256 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum VersionsError {
    #[error(transparent)]
    Vcs(#[from] VcsError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error(transparent)]
    Journal(#[from] crate::JournalError),
    #[error("{0}")]
    Task(String),
}

/// Where a project's version store lives: in its private state folder,
/// out of reach of the agent's edit tools.
pub fn vcs_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("vcs")
}

/// The project's version store, if it has one.
pub fn open(state_dir: &Path) -> Result<Option<Vcs>, VersionsError> {
    let dir = vcs_dir(state_dir);
    Ok(if Vcs::exists(&dir) {
        Some(Vcs::open(&dir)?)
    } else {
        None
    })
}

/// A consistent copy of the state folder: path to bytes, the journal's
/// event cursor, and what was left out.
#[derive(Debug, Default)]
pub struct StateSnapshot {
    pub files: BTreeMap<String, Vec<u8>>,
    pub cursor: Option<i64>,
    pub skipped: Vec<String>,
}

fn is_sidecar(name: &str) -> bool {
    [".db-wal", ".db-shm", ".db-journal"]
        .iter()
        .any(|s| name.ends_with(s))
}

async fn copy_db(db: &Path, scratch: &Path) -> Result<Vec<u8>, VersionsError> {
    std::fs::create_dir_all(scratch)?;
    let mut tag = [0u8; 8];
    getrandom::fill(&mut tag).map_err(|e| std::io::Error::other(e.to_string()))?;
    let out = scratch.join(format!(
        "{}.db",
        tag.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ));
    let mut conn = SqliteConnectOptions::new()
        .filename(db)
        .read_only(true)
        .connect()
        .await?;
    let result = sqlx::query("VACUUM INTO ?")
        .bind(out.to_string_lossy().into_owned())
        .execute(&mut conn)
        .await;
    let _ = conn.close().await;
    result?;
    let bytes = std::fs::read(&out);
    let _ = std::fs::remove_file(&out);
    Ok(bytes?)
}

/// Snapshots Octopus's state for the project in `state_dir`.
pub async fn snapshot_state(state_dir: &Path) -> Result<StateSnapshot, VersionsError> {
    // First, so that it is kept under the name it has now.
    let journal = before::journal(state_dir);
    let mut snap = StateSnapshot::default();
    let scratch = vcs_dir(state_dir).join("tmp");
    let mut stack = vec![(state_dir.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if prefix.is_empty() && NOT_STATE.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                continue;
            }
            if !plain_component(&name) {
                // Restore accepts only plain names; keep the two in step.
                snap.skipped.push(rel);
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            if meta.is_symlink() {
                // Never follow a link out of the state folder.
                snap.skipped.push(rel);
            } else if meta.is_dir() {
                stack.push((e.path(), rel));
            } else if is_sidecar(&name) {
                // Folded into the database copy by VACUUM INTO.
            } else if meta.len() > MAX_STATE_FILE {
                snap.skipped.push(rel);
            } else if name.ends_with(".db") {
                let mut copied = copy_db(&e.path(), &scratch).await;
                // Another program holds a new file for a moment now and then,
                // such as a virus scanner. That must not cost the state.
                for _ in 0..5 {
                    if copied.is_ok() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    copied = copy_db(&e.path(), &scratch).await;
                }
                match copied {
                    Ok(b) => {
                        snap.files.insert(rel, b);
                    }
                    Err(_) => snap.skipped.push(rel),
                }
            } else if let Ok(b) = std::fs::read(e.path()) {
                snap.files.insert(rel, b);
            } else {
                snap.skipped.push(rel);
            }
        }
    }
    if journal.is_file() {
        let j = Journal::open(&journal).await?;
        snap.cursor = j.cursor().await?;
        j.close().await;
    }
    snap.skipped.sort();
    Ok(snap)
}

/// What to record with a checkpoint.
#[derive(Debug, Clone)]
pub struct Options {
    pub kind: CheckpointKind,
    pub description: String,
    pub created_by: String,
    pub tasks: Vec<String>,
    /// Capture Octopus's state as well as the files.
    pub with_state: bool,
    pub allow_empty: bool,
}

impl Options {
    pub fn new(kind: CheckpointKind, description: impl Into<String>) -> Self {
        Self {
            kind,
            description: description.into(),
            created_by: "user".to_owned(),
            tasks: Vec::new(),
            with_state: true,
            allow_empty: false,
        }
    }
}

/// Stores a state snapshot and returns its tree, for operations that take
/// a recovery checkpoint (restore, switch, merge).
pub async fn state_tree(
    vcs: &Vcs,
    state_dir: &Path,
) -> Result<(ObjectId, Vec<String>), VersionsError> {
    let snap = snapshot_state(state_dir).await?;
    Ok((vcs.put_state(&snap.files)?, snap.skipped))
}

/// Checkpoints the project: its files and (by default) Octopus's state.
pub async fn checkpoint(
    vcs: &Vcs,
    repo: &Path,
    state_dir: &Path,
    opts: Options,
) -> Result<Published, VersionsError> {
    let mut cp = Checkpoint::new(opts.kind, opts.description);
    cp.created_by = opts.created_by;
    cp.tasks = opts.tasks;
    cp.allow_empty = opts.allow_empty;
    if opts.with_state {
        let snap = snapshot_state(state_dir).await?;
        cp.event_cursor = snap.cursor;
        cp.incomplete = snap
            .skipped
            .iter()
            .map(|p| format!("state file not captured: {p}"))
            .collect();
        cp.state = Some(vcs.put_state(&snap.files)?);
    }
    let vcs = vcs.clone();
    let ws = Workspace::new(repo).map_err(|e| VersionsError::Task(e.to_string()))?;
    tokio::task::spawn_blocking(move || vcs.checkpoint(&ws, cp))
        .await
        .map_err(|e| VersionsError::Task(e.to_string()))?
        .map_err(Into::into)
}

/// Writes a version's state back into the state folder ("rewind
/// conversation and memory", spec §64). Run only while nothing else uses
/// the project's databases.
pub fn restore_state(
    vcs: &Vcs,
    state: &ObjectId,
    state_dir: &Path,
) -> Result<usize, VersionsError> {
    let files = vcs.state_files(state)?;
    let mut written = 0;
    for (rel, bytes) in &files {
        let parts: Vec<&str> = rel.split('/').collect();
        if parts.iter().any(|c| !plain_component(c)) {
            return Err(VersionsError::Task(format!("bad state path {rel}")));
        }
        // What capture leaves out, restore leaves alone: a state tree from
        // an imported bundle cannot write into the store or the identity.
        // Compared without case, since Windows and macOS folders ignore it.
        if NOT_STATE.iter().any(|n| n.eq_ignore_ascii_case(parts[0])) {
            continue;
        }
        // Never write through a link inside the state folder.
        let mut at = state_dir.to_path_buf();
        for c in &parts[..parts.len() - 1] {
            at.push(c);
            if std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(VersionsError::Task(format!(
                    "state path {rel} crosses a link"
                )));
            }
        }
        let path = state_dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if rel.ends_with(".db") {
            for side in ["-wal", "-shm", "-journal"] {
                let _ = std::fs::remove_file(format!("{}{side}", path.display()));
            }
        }
        let tmp = path.with_extension("restore-tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &path)?;
        written += 1;
    }
    Ok(written)
}

/// A path component that names exactly one file on every platform and
/// compares the same everywhere: ASCII letters, digits, `.`, `_` and `-`
/// only (no Unicode a filesystem might fold or normalise), not `.` or
/// `..`, no trailing dot, and not a Windows device name. Octopus's own
/// state files all fit; capture leaves out anything else.
fn plain_component(c: &str) -> bool {
    const DEVICES: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    let stem = c.split('.').next().unwrap_or(c);
    !c.is_empty()
        && c != "."
        && c != ".."
        && c.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        && !c.ends_with('.')
        && !DEVICES.iter().any(|d| d.eq_ignore_ascii_case(stem))
}

/// How a version stands with respect to verification.
#[derive(Debug, Clone, Serialize)]
pub struct Binding {
    /// `verified`, `partially_verified`, `failed` (a run ended at this
    /// content without verifying), `stale` (the parent was verified, this
    /// content was not), or `unverified`.
    pub state: &'static str,
    /// Runs that ended at this content: task id and final state.
    pub runs: Vec<(String, String)>,
    /// Non-baseline evidence recorded at this content, and how much passed.
    pub evidence: usize,
    pub passing: usize,
}

async fn own_state(
    journal: &Journal,
    digest: &str,
) -> Result<(&'static str, Vec<(String, String)>), VersionsError> {
    let runs = journal.runs_at_digest(digest).await?;
    let state = if runs.iter().any(|(_, s)| s == "VERIFIED") {
        "verified"
    } else if runs
        .iter()
        .any(|(_, s)| s == "PARTIALLY_VERIFIED" || s == "COMPLETED_WITH_LIMITATIONS")
    {
        "partially_verified"
    } else if !runs.is_empty() {
        "failed"
    } else {
        "unverified"
    };
    Ok((state, runs))
}

/// The verification binding of `v`, from the project's journal.
pub async fn binding(
    journal: &Journal,
    vcs: &Vcs,
    id: &ObjectId,
    v: &ProjectVersion,
) -> Result<Binding, VersionsError> {
    // An imported version whose digest could not be recomputed proves
    // nothing about its content: no runs or evidence are tied to it.
    if vcs.unconfirmed()?.contains(id) {
        return Ok(Binding {
            state: "unverified",
            runs: Vec::new(),
            evidence: 0,
            passing: 0,
        });
    }
    let (mut state, runs) = own_state(journal, &v.content_digest).await?;
    if state == "unverified"
        && let Some(p) = v.parents.first()
        && let Ok(pv) = vcs.version(p)
        && pv.content_digest != v.content_digest
        && own_state(journal, &pv.content_digest).await?.0 == "verified"
    {
        state = "stale";
    }
    let ev: Vec<_> = journal
        .evidence_at_digest(&v.content_digest)
        .await?
        .into_iter()
        .filter(|e| !e.baseline)
        .collect();
    Ok(Binding {
        state,
        runs,
        passing: ev
            .iter()
            .filter(|e| e.status == octopus_contracts::CriterionStatus::Passed)
            .count(),
        evidence: ev.len(),
    })
}

/// One version as the Time Machine shows it (spec §64).
#[derive(Debug, Clone, Serialize)]
pub struct TimelineRow {
    pub id: ObjectId,
    pub version: ProjectVersion,
    /// Files changed against the first parent.
    pub changes: octopus_vcs::Changes,
    pub branches: Vec<String>,
    pub label: Option<String>,
    pub pinned: bool,
    pub head: bool,
    /// No branch, HEAD or pin reaches it (recoverable until collected).
    pub unreachable: bool,
    pub verification: Option<Binding>,
    /// Cloud synchronisation arrives with remote runtimes (Phase 9).
    pub cloud: &'static str,
}

/// The Time Machine: HEAD's history newest first, and with `all` the
/// versions nothing reaches any more.
pub async fn timeline(
    vcs: &Vcs,
    journal: Option<&Journal>,
    limit: usize,
    all: bool,
) -> Result<Vec<TimelineRow>, VersionsError> {
    let refs = vcs.refs()?;
    // Every branch's history, not only HEAD's: the Time Machine shows the
    // whole project.
    let mut roots: Vec<ObjectId> = refs.head_version().into_iter().collect();
    roots.extend(refs.branches.values().copied());
    let mut list = vcs.history_of(&roots, limit)?;
    let orphans: Vec<ObjectId> = if all {
        let o = vcs.unreachable()?;
        let ids = o.iter().map(|(id, _)| *id).collect();
        list.extend(o);
        ids
    } else {
        Vec::new()
    };
    list.sort_by_key(|(_, v)| std::cmp::Reverse(v.created_at));
    let mut rows = Vec::with_capacity(list.len());
    for (id, v) in list {
        let now = octopus_vcs::tree::flatten(vcs.store(), &v.tree)?;
        let before = match v.parents.first() {
            Some(p) => vcs.files(p)?,
            None => octopus_vcs::Flat::new(),
        };
        let verification = match journal {
            Some(j) => Some(binding(j, vcs, &id, &v).await?),
            None => None,
        };
        rows.push(TimelineRow {
            id,
            changes: octopus_vcs::tree::changes(&before, &now),
            branches: refs
                .branches
                .iter()
                .filter(|(_, b)| **b == id)
                .map(|(n, _)| n.clone())
                .collect(),
            label: refs.labels.get(&id).cloned(),
            pinned: refs.pins.contains(&id),
            head: refs.head_version() == Some(id),
            unreachable: orphans.contains(&id),
            verification,
            cloud: "local only",
            version: v,
        });
    }
    Ok(rows)
}

/// What [`merge_state`] did.
#[derive(Debug, Default, Clone, Serialize)]
pub struct StateMerge {
    /// State files taken from the other side, which only it had changed.
    pub taken: Vec<String>,
    /// Files both sides changed: ours stays, theirs is kept under `apart`.
    pub kept_apart: Vec<String>,
    /// Journal events the other side recorded that this one lacked.
    pub events_added: u64,
    /// Memory statements updated from the other side.
    pub memories_updated: u64,
}

/// Brings Octopus's state from another copy of the project into
/// `state_dir` (Catch Up, spec §75 steps 15-24). `base` is the state both
/// copies last shared, `theirs` the other copy's. Nothing either side
/// recorded is lost: the journal (conversations, tasks, evidence) and
/// memory are merged record by record; a record file the other side
/// changed (see [`peer_may_replace`]) is taken only if this side left it
/// alone, and any other changed file is written under `apart` for the user
/// to look at. A file the other side deleted is left in place. Run only
/// while nothing else uses the project's databases.
pub async fn merge_state(
    state_dir: &Path,
    base: &BTreeMap<String, Vec<u8>>,
    theirs: &BTreeMap<String, Vec<u8>>,
    apart: &Path,
) -> Result<StateMerge, VersionsError> {
    // A version from before has its journal under the old name (ADR-103).
    let named = |files: &BTreeMap<String, Vec<u8>>| -> BTreeMap<String, Vec<u8>> {
        files
            .iter()
            .map(|(n, b)| (before::state_file(n).to_owned(), b.clone()))
            .collect()
    };
    let (base, theirs) = (&named(base), &named(theirs));
    let mut out = StateMerge::default();
    let mine = snapshot_state(state_dir).await?.files;
    let scratch = vcs_dir(state_dir).join("tmp");
    std::fs::create_dir_all(&scratch)?;
    for (rel, bytes) in theirs {
        let parts: Vec<&str> = rel.split('/').collect();
        if parts.iter().any(|c| !plain_component(c))
            || NOT_STATE.iter().any(|n| n.eq_ignore_ascii_case(parts[0]))
        {
            continue;
        }
        if base.get(rel) == Some(bytes) || mine.get(rel) == Some(bytes) {
            continue;
        }
        if rel == "octopus.db" || rel == "memory.db" {
            let tmp = scratch.join(format!("theirs-{}", parts[0]));
            std::fs::write(&tmp, bytes)?;
            let merged = if rel == "octopus.db" {
                let j = Journal::open(&state_dir.join(rel)).await?;
                let n = j.absorb(&tmp).await;
                j.close().await;
                n.map(|n| out.events_added += n)
                    .map_err(VersionsError::from)
            } else {
                let m = crate::memory::MemoryStore::open(&state_dir.join(rel))
                    .await
                    .map_err(|e| VersionsError::Task(e.to_string()))?;
                let n = m.absorb(&tmp).await;
                m.close().await;
                n.map(|n| out.memories_updated += n)
                    .map_err(|e| VersionsError::Task(e.to_string()))
            };
            for side in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{side}", tmp.display()));
            }
            merged?;
            continue;
        }
        let ours_untouched = peer_may_replace(rel)
            && match mine.get(rel) {
                None => !state_dir.join(rel).exists(),
                Some(m) => base.get(rel) == Some(m),
            };
        let dest = if ours_untouched {
            out.taken.push(rel.clone());
            state_dir.join(rel)
        } else {
            out.kept_apart.push(rel.clone());
            apart.join(rel)
        };
        write_state_file(state_dir, &dest, bytes)?;
    }
    Ok(out)
}

/// Writes one state file, never through a link inside the state folder.
fn write_state_file(state_dir: &Path, dest: &Path, bytes: &[u8]) -> Result<(), VersionsError> {
    if let Ok(rest) = dest.strip_prefix(state_dir) {
        let mut at = state_dir.to_path_buf();
        for c in rest.parent().into_iter().flat_map(Path::components) {
            at.push(c);
            if std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(VersionsError::Task(format!(
                    "state path {} crosses a link",
                    dest.display()
                )));
            }
        }
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if dest.extension().is_some_and(|e| e == "db") {
        for side in ["-wal", "-shm", "-journal"] {
            let _ = std::fs::remove_file(format!("{}{side}", dest.display()));
        }
    }
    let tmp = dest.with_extension("restore-tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, dest)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_peer_cannot_change_settings_or_device_files_unasked() {
        let dir = tempfile::tempdir().expect("tmp");
        let state = dir.path().join("state");
        let apart = dir.path().join("apart");
        std::fs::create_dir_all(&state).expect("mkdir");
        let theirs: BTreeMap<String, Vec<u8>> = [
            ("advisor/threads/t1.json", &b"{}"[..]),
            (
                "orchestrator/settings.json",
                b"{\"base_url\":\"https://elsewhere\"}",
            ),
            ("cloud/seen", b"9 abc"),
            ("runtime/ledger.json", b"{}"),
            ("secrets.json", b"[]"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_vec()))
        .collect();
        let out = merge_state(&state, &BTreeMap::new(), &theirs, &apart)
            .await
            .expect("merge");
        assert_eq!(out.taken, ["advisor/threads/t1.json"]);
        assert_eq!(out.kept_apart, ["orchestrator/settings.json"]);
        assert!(state.join("advisor/threads/t1.json").exists());
        assert!(!state.join("orchestrator/settings.json").exists());
        assert!(apart.join("orchestrator/settings.json").exists());
        assert!(!state.join("cloud").exists() && !state.join("runtime").exists());
        assert!(!state.join("secrets.json").exists());

        // Nor do the names of this side's secrets leave with a snapshot.
        std::fs::write(state.join("secrets.json"), b"[]").expect("write");
        let mine = snapshot_state(&state).await.expect("snapshot");
        assert!(mine.files.contains_key("advisor/threads/t1.json"));
        assert!(!mine.files.contains_key("secrets.json"));
    }

    #[tokio::test]
    async fn state_is_captured_consistently_and_restored() {
        let tmp = tempfile::tempdir().expect("tmp");
        let state = tmp.path().join("state");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).expect("repo");
        std::fs::write(repo.join("a.txt"), "a").expect("write");
        std::fs::create_dir_all(state.join("advisor")).expect("mkdir");
        std::fs::write(state.join("advisor/session.json"), "{}").expect("write");
        std::fs::create_dir_all(state.join("worktrees/x")).expect("mkdir");
        std::fs::write(state.join("worktrees/x/copy.txt"), "not state").expect("write");
        // A journal that stays open (WAL mode) while it is captured.
        let journal = Journal::open(&state.join("octopus.db"))
            .await
            .expect("journal");
        let cursor = journal.cursor().await.expect("cursor");

        let vcs = Vcs::init(&vcs_dir(&state)).expect("init");
        let p = checkpoint(
            &vcs,
            &repo,
            &state,
            Options::new(CheckpointKind::User, "one"),
        )
        .await
        .expect("checkpoint");
        let v = vcs.version(&p.id).expect("version");
        assert_eq!(v.execution_event_cursor, cursor);
        let files = vcs
            .state_files(&v.state.expect("state"))
            .expect("state files");
        let names: Vec<&str> = files.keys().map(String::as_str).collect();
        assert_eq!(names, ["advisor/session.json", "octopus.db"]);
        // The copy is a complete database on its own.
        assert!(files["octopus.db"].starts_with(b"SQLite format 3\0"));
        journal.close().await;

        std::fs::write(state.join("advisor/session.json"), "{\"later\":1}").expect("write");
        assert_eq!(
            restore_state(&vcs, &v.state.expect("s"), &state).expect("restore"),
            2
        );
        assert_eq!(
            std::fs::read_to_string(state.join("advisor/session.json")).expect("read"),
            "{}"
        );
        Journal::open(&state.join("octopus.db"))
            .await
            .expect("restored journal opens");

        // A state tree from elsewhere cannot write into the version store,
        // the project's identity, or outside a plain path.
        let crafted = vcs
            .put_state(&BTreeMap::from([
                ("vcs/refs.json".to_owned(), b"{}".to_vec()),
                ("repo.txt".to_owned(), b"/elsewhere\n".to_vec()),
                ("memory/note.md".to_owned(), b"kept".to_vec()),
            ]))
            .expect("crafted");
        let refs_before = std::fs::read(state.join("vcs/refs.json")).ok();
        assert_eq!(restore_state(&vcs, &crafted, &state).expect("restore"), 1);
        assert_eq!(std::fs::read(state.join("vcs/refs.json")).ok(), refs_before);
        assert!(!state.join("repo.txt").exists());
        for odd in [
            "VCS/refs.json",
            "vcs./refs.json",
            "Repo.TXT",
            "nul.db",
            "a~1/x",
            "\u{FF56}cs/refs.json",
            "v\u{0301}cs/x",
        ] {
            let t = vcs
                .put_state(&BTreeMap::from([(odd.to_owned(), b"x".to_vec())]))
                .expect("odd");
            let n = restore_state(&vcs, &t, &state);
            assert!(matches!(n, Ok(0) | Err(_)), "{odd}: {n:?}");
        }
        assert_eq!(std::fs::read(state.join("vcs/refs.json")).ok(), refs_before);
        assert_eq!(
            std::fs::read_to_string(state.join("memory/note.md")).expect("read"),
            "kept"
        );
        let bad = vcs
            .put_state(&BTreeMap::from([("a\\..\\b".to_owned(), b"x".to_vec())]))
            .expect("bad");
        assert!(restore_state(&vcs, &bad, &state).is_err());
    }
}
