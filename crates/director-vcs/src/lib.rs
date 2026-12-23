//! Director-native version control (spec Part IX, Phase 7).
//!
//! A project's history is an immutable graph of [`ProjectVersion`]s kept in
//! Director's private state folder, not in the repository, and needs no Git.
//! Each version names a tree of the project's files and, optionally, a tree
//! of Director's own state for the project (journal, memory, policies), so
//! a checkpoint is the whole project at one moment.
//!
//! Nothing is ever erased by an operation: restoring, switching branches
//! and merging first take a recovery checkpoint of the working tree when it
//! has changes, and restoring makes a new version instead of moving back.

pub mod blame;
pub mod diff3;
pub mod refs;
pub mod store;
pub mod tree;
pub mod version;

use std::{
    collections::{BTreeMap, BTreeSet, HashSet, VecDeque},
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use chrono::Utc;
use director_tools::Workspace;
use serde::{Deserialize, Serialize};

pub use blame::BlameLine;
pub use refs::{Head, Refs};
pub use store::{Kind, ObjectId, Store};
pub use tree::{Changes, EntryKind, FileState, Flat};
pub use version::{CheckpointKind, ProjectVersion};

#[derive(Debug, thiserror::Error)]
pub enum VcsError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("`{0}` is not an object id")]
    BadId(String),
    #[error("object {0} is missing from the version store")]
    Missing(String),
    #[error("object {0} is corrupt (its content does not match its id)")]
    Corrupt(String),
    #[error("{0}")]
    Path(String),
    #[error("the version store is busy (lock {0}); try again")]
    Locked(String),
    #[error("no version history here yet; run `director versions init`")]
    NotInitialized,
    #[error("no version, branch or label `{0}`")]
    Unknown(String),
    #[error("`{0}` matches more than one version; give more of the id")]
    Ambiguous(String),
    #[error(
        "a merge is in progress; resolve the conflicts, then `director versions merge --continue` (or `--abort`)"
    )]
    MergeInProgress,
    #[error("no merge is in progress")]
    NoMerge,
    #[error("conflict markers remain in: {}", .0.join(", "))]
    Unresolved(Vec<String>),
    #[error("`{0}` is not a valid branch name")]
    BadBranch(String),
    #[error("branch `{0}` already exists")]
    BranchExists(String),
    #[error("{0}")]
    Invalid(String),
    #[error("the bundle belongs to another project's store (different key)")]
    KeyMismatch,
}

const SCHEMA: u32 = 1;

#[derive(Serialize, Deserialize)]
struct ProjectFile {
    schema: u32,
    project_id: String,
    /// Hex key for object ids. Private: never printed.
    key: String,
    created_at: chrono::DateTime<Utc>,
}

/// A merge waiting for conflicts to be resolved.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeState {
    pub ours: ObjectId,
    pub theirs: ObjectId,
    pub base: Option<ObjectId>,
    pub theirs_name: String,
    pub conflicts: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct LogLine {
    id: ObjectId,
    at: chrono::DateTime<Utc>,
}

/// What a checkpoint should record besides the files.
#[derive(Debug, Clone)]
pub struct Checkpoint {
    pub kind: CheckpointKind,
    pub description: String,
    pub created_by: String,
    pub state: Option<ObjectId>,
    pub event_cursor: Option<i64>,
    pub tasks: Vec<String>,
    pub incomplete: Vec<String>,
    /// Make a version even when nothing changed since HEAD.
    pub allow_empty: bool,
}

impl Checkpoint {
    pub fn new(kind: CheckpointKind, description: impl Into<String>) -> Self {
        Self {
            kind,
            description: description.into(),
            created_by: "user".to_owned(),
            state: None,
            event_cursor: None,
            tasks: Vec::new(),
            incomplete: Vec::new(),
            allow_empty: false,
        }
    }
}

/// The result of a checkpoint.
#[derive(Debug, Clone, Serialize)]
pub struct Published {
    pub id: ObjectId,
    /// `false` when nothing had changed and HEAD was returned instead.
    pub created: bool,
    pub changes: Changes,
}

struct ThreeWay {
    result: Flat,
    conflicts: Vec<String>,
    auto_merged: Vec<String>,
}

/// Work done elsewhere, merged with the project's current version but not
/// yet applied (see [`Vcs::plan_integration`]).
#[derive(Debug, Clone)]
pub struct IntegrationPlan {
    /// The version the plan was made against; applying it is refused once
    /// HEAD has moved.
    pub head: ObjectId,
    /// The merged files.
    pub result: Flat,
    /// Paths changed on both sides that could not be merged. A plan with
    /// conflicts cannot be applied.
    pub conflicts: Vec<String>,
    pub auto_merged: Vec<String>,
    /// What the work changed relative to its base.
    pub changed: Changes,
    /// The recovery version that kept changes the project had that no
    /// version held yet: something changed it outside integration.
    pub recovery: Option<ObjectId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    /// Merge text line by line; leave markers where both sides changed the
    /// same lines.
    Manual,
    /// Take our side of every conflict.
    Ours,
    /// Take their side of every conflict.
    Theirs,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum MergeOutcome {
    UpToDate,
    FastForward {
        to: ObjectId,
    },
    Merged {
        version: ObjectId,
        auto_merged: Vec<String>,
    },
    Conflicts {
        conflicts: Vec<String>,
        auto_merged: Vec<String>,
    },
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct VerifyReport {
    pub objects: usize,
    pub corrupt: Vec<String>,
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct GcReport {
    pub kept_versions: usize,
    pub dropped_versions: usize,
    pub removed_objects: usize,
}

/// One project's version history.
#[derive(Debug, Clone)]
pub struct Vcs {
    dir: PathBuf,
    store: Store,
    project_id: String,
}

fn random_bytes<const N: usize>() -> Result<[u8; N], VcsError> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(b)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_key(s: &str) -> Result<[u8; 32], VcsError> {
    let id: ObjectId = s.parse()?;
    let mut k = [0u8; 32];
    k.copy_from_slice(&hex_bytes(&id.to_hex()));
    Ok(k)
}

fn hex_bytes(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .filter_map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok())
        .collect()
}

impl Vcs {
    /// Whether `dir` holds a version store.
    pub fn exists(dir: &Path) -> bool {
        dir.join("project.json").is_file()
    }

    /// Creates an empty store (no versions yet) in `dir`.
    pub fn init(dir: &Path) -> Result<Self, VcsError> {
        if Self::exists(dir) {
            return Self::open(dir);
        }
        let key: [u8; 32] = random_bytes()?;
        let id: [u8; 8] = random_bytes()?;
        Self::create(dir, &format!("proj-{}", hex(&id)), &hex(&key))
    }

    /// Starts the store, unless somebody else did since it was looked for:
    /// then theirs is opened, as a second key would make what they stored
    /// unreadable.
    fn create(dir: &Path, project_id: &str, key: &str) -> Result<Self, VcsError> {
        std::fs::create_dir_all(dir.join("objects"))?;
        let _lock = refs::Lock::acquire(&dir.join("lock"))?;
        if Self::exists(dir) {
            return Self::open(dir);
        }
        let pf = ProjectFile {
            schema: SCHEMA,
            project_id: project_id.to_owned(),
            key: key.to_owned(),
            created_at: Utc::now(),
        };
        store::write_atomic(&dir.join("project.json"), &serde_json::to_vec_pretty(&pf)?)?;
        restrict(&dir.join("project.json"));
        Self::open(dir)
    }

    pub fn open(dir: &Path) -> Result<Self, VcsError> {
        let raw = match store::read(&dir.join("project.json")) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(VcsError::NotInitialized);
            }
            Err(e) => return Err(e.into()),
        };
        let pf: ProjectFile = serde_json::from_slice(&raw)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            store: Store::new(dir.join("objects"), parse_key(&pf.key)?),
            project_id: pf.project_id,
        })
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    /// The project's identity as another device needs it to share this
    /// history: the id and the hashing key, in hex. Whoever holds the key
    /// can read every version, as they could read the project itself.
    pub fn identity(&self) -> Result<(String, String), VcsError> {
        let pf: ProjectFile =
            serde_json::from_slice(&store::read(&self.dir.join("project.json"))?)?;
        Ok((pf.project_id, pf.key))
    }

    /// Opens the store at `dir` for the project `project_id`, creating an
    /// empty one with that identity if there is none. A store that already
    /// belongs to another project, or has another key, is refused.
    pub fn join(dir: &Path, project_id: &str, key: &str) -> Result<Self, VcsError> {
        parse_key(key)?;
        let vcs = if Self::exists(dir) {
            Self::open(dir)?
        } else {
            Self::create(dir, project_id, key)?
        };
        let (id, k) = vcs.identity()?;
        if id != project_id || k != key {
            return Err(VcsError::KeyMismatch);
        }
        Ok(vcs)
    }

    /// Whether `id` is a version this store has published or adopted.
    pub fn knows_version(&self, id: &ObjectId) -> Result<bool, VcsError> {
        Ok(self.all_versions()?.contains(id))
    }

    /// The objects a stored object refers to directly: a version's parents,
    /// files and state; a tree's entries. Blobs refer to nothing.
    pub fn children(&self, id: &ObjectId) -> Result<Vec<ObjectId>, VcsError> {
        let (kind, body) = self.store.get(id)?;
        Ok(match kind {
            Kind::Version => {
                let v: ProjectVersion = serde_json::from_slice(&body)?;
                let mut out = v.parents.clone();
                out.push(v.tree);
                out.extend(v.state);
                out
            }
            Kind::Tree => {
                let t: tree::Tree = serde_json::from_slice(&body)?;
                t.entries.into_iter().map(|e| e.id).collect()
            }
            _ => Vec::new(),
        })
    }

    /// What the versions reachable from `roots` need: their files and state
    /// (`objects`, sorted) and the versions themselves (`versions`, oldest
    /// first). Uploaded objects first, a version arrives only after what it
    /// needs.
    pub fn closure(&self, roots: &[ObjectId]) -> Result<Closure, VcsError> {
        let mut marked = HashSet::new();
        let mut dated = Vec::new();
        for id in self.reachable_versions(roots)? {
            let v = self.version(&id)?;
            self.mark_tree(v.tree, &mut marked)?;
            if let Some(s) = v.state {
                self.mark_tree(s, &mut marked)?;
            }
            dated.push((v.created_at, id));
        }
        let mut objects: Vec<ObjectId> = marked.into_iter().collect();
        objects.sort();
        dated.sort();
        Ok(Closure {
            objects,
            versions: dated.into_iter().map(|(_, id)| id).collect(),
        })
    }

    /// Starts a store that has no version yet from version `id`, writing its
    /// files into `ws`. Refused when the store already has a version, or
    /// when `ws` holds files (nothing there is overwritten).
    pub fn start_from(&self, ws: &Workspace, id: &ObjectId) -> Result<(), VcsError> {
        let _lock = self.lock()?;
        if self.head()?.is_some() {
            return Err(VcsError::Invalid(
                "this project already has versions".into(),
            ));
        }
        if !self.scan(ws, false)?.files.is_empty() {
            return Err(VcsError::Invalid(
                "the folder already holds files; it cannot start from another copy".into(),
            ));
        }
        self.materialize_files(&self.files(id)?, ws)?;
        let mut refs = self.refs()?;
        refs.advance(*id);
        refs.save(&self.refs_path())?;
        Ok(())
    }

    /// Registers `root` and the versions it descends from that this store
    /// does not know yet, once every object they need is stored and their
    /// content digests check (as a bundle import does). Refs do not move:
    /// the caller merges. Returns the versions added, oldest first.
    pub fn adopt(&self, root: &ObjectId) -> Result<Vec<ObjectId>, VcsError> {
        let _lock = self.lock()?;
        let known: HashSet<ObjectId> = self.all_versions()?.into_iter().collect();
        let mut fresh = Vec::new();
        let mut queue = VecDeque::from([*root]);
        let mut seen = HashSet::new();
        while let Some(id) = queue.pop_front() {
            if known.contains(&id) || !seen.insert(id) {
                continue;
            }
            let v = self.version(&id)?;
            let mut marked = HashSet::new();
            self.mark_tree(v.tree, &mut marked)?;
            if let Some(s) = v.state {
                self.mark_tree(s, &mut marked)?;
            }
            if let Some(o) = marked.iter().find(|o| !self.store.contains(o)) {
                return Err(VcsError::Missing(o.to_hex()));
            }
            queue.extend(v.parents.iter().copied());
            fresh.push((id, v));
        }
        let mut unconfirmed = self.unconfirmed()?;
        for (id, v) in &fresh {
            match self.confirm_digest(v)? {
                Some(true) => {}
                Some(false) => {
                    return Err(VcsError::Corrupt(format!(
                        "version {id}: its content digest does not match its files"
                    )));
                }
                None => {
                    unconfirmed.insert(*id);
                }
            }
        }
        store::write_atomic(&self.unconfirmed_path(), &serde_json::to_vec(&unconfirmed)?)?;
        fresh.sort_by_key(|(_, v)| v.created_at);
        for (id, v) in &fresh {
            self.append_log(*id, v.created_at)?;
        }
        Ok(fresh.into_iter().map(|(id, _)| id).collect())
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    fn refs_path(&self) -> PathBuf {
        self.dir.join("refs.json")
    }

    fn merge_path(&self) -> PathBuf {
        self.dir.join("merge.json")
    }

    pub fn refs(&self) -> Result<Refs, VcsError> {
        Refs::load(&self.refs_path())
    }

    pub fn head(&self) -> Result<Option<ObjectId>, VcsError> {
        Ok(self.refs()?.head_version())
    }

    pub fn merge_state(&self) -> Result<Option<MergeState>, VcsError> {
        match store::read(&self.merge_path()) {
            Ok(b) => Ok(Some(serde_json::from_slice(&b)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn lock(&self) -> Result<refs::Lock, VcsError> {
        refs::Lock::acquire(&self.dir.join("lock"))
    }

    pub fn version(&self, id: &ObjectId) -> Result<ProjectVersion, VcsError> {
        Ok(serde_json::from_slice(
            &self.store.get_kind(id, Kind::Version)?,
        )?)
    }

    /// Scans the working tree. `write` stores new file contents.
    pub fn scan(&self, ws: &Workspace, write: bool) -> Result<tree::Scan, VcsError> {
        let index_path = self.dir.join("index.json");
        let mut index = tree::Index::load(&index_path);
        let s = tree::scan(ws, &self.store, write.then_some(&self.store), &mut index)?;
        // A cache only: failing to save it costs time, not correctness.
        let _ = index.save(&index_path);
        Ok(s)
    }

    /// The files of a version.
    pub fn files(&self, id: &ObjectId) -> Result<Flat, VcsError> {
        tree::flatten(&self.store, &self.version(id)?.tree)
    }

    /// Files and other entries of a state tree (see [`Self::put_state`]).
    pub fn state_files(&self, id: &ObjectId) -> Result<BTreeMap<String, Vec<u8>>, VcsError> {
        tree::flatten(&self.store, id)?
            .into_iter()
            .map(|(p, f)| Ok((p, self.store.get_kind(&f.id, Kind::Blob)?)))
            .collect()
    }

    /// Stores a snapshot of Director's state for the project (path to
    /// bytes) and returns its tree id, for [`Checkpoint::state`].
    pub fn put_state(&self, files: &BTreeMap<String, Vec<u8>>) -> Result<ObjectId, VcsError> {
        let mut flat = Flat::new();
        for (p, bytes) in files {
            flat.insert(
                p.clone(),
                FileState {
                    kind: EntryKind::File,
                    id: self.store.put(Kind::Blob, bytes)?,
                    size: bytes.len() as u64,
                    sha256: director_tools::sha256_bytes(bytes),
                },
            );
        }
        tree::write_tree(&self.store, &flat)
    }

    /// Records the working tree as a new version on HEAD.
    pub fn checkpoint(&self, ws: &Workspace, cp: Checkpoint) -> Result<Published, VcsError> {
        let _lock = self.lock()?;
        if cp.kind != CheckpointKind::Merge && self.merge_state()?.is_some() {
            return Err(VcsError::MergeInProgress);
        }
        self.publish(ws, cp, Vec::new(), None)
    }

    /// Publishes a version; the caller holds the lock.
    fn publish(
        &self,
        ws: &Workspace,
        cp: Checkpoint,
        extra_parents: Vec<ObjectId>,
        restored_from: Option<ObjectId>,
    ) -> Result<Published, VcsError> {
        let scan = self.scan(ws, true)?;
        let tree = tree::write_tree(&self.store, &scan.files)?;
        let mut refs = self.refs()?;
        let parent = refs.head_version();
        let parent_v = parent.map(|p| self.version(&p)).transpose()?;
        let old = match &parent_v {
            Some(v) => tree::flatten(&self.store, &v.tree)?,
            None => Flat::new(),
        };
        let changes = tree::changes(&old, &scan.files);
        if let (Some(p), Some(pv)) = (parent, &parent_v)
            && !cp.allow_empty
            && extra_parents.is_empty()
            && restored_from.is_none()
            && pv.tree == tree
            && (cp.state.is_none() || cp.state == pv.state)
        {
            return Ok(Published {
                id: p,
                created: false,
                changes,
            });
        }
        let kind = if parent.is_none() && cp.kind == CheckpointKind::User {
            CheckpointKind::Baseline
        } else {
            cp.kind
        };
        let mut parents: Vec<ObjectId> = parent.into_iter().collect();
        parents.extend(extra_parents);
        let v = ProjectVersion {
            schema: SCHEMA,
            project_id: self.project_id.clone(),
            parents,
            kind,
            tree,
            state: cp.state,
            content_digest: scan.content_digest(),
            files: scan.files.len() as u64,
            bytes: scan.files.values().map(|f| f.size).sum(),
            execution_event_cursor: cp.event_cursor,
            created_at: Utc::now(),
            created_by: cp.created_by,
            device: version::device_name(),
            execution_host: version::execution_host(),
            description: cp.description,
            tasks: cp.tasks,
            restored_from,
            unreadable: scan.unreadable,
            incomplete: cp.incomplete,
        };
        let id = self.store.put(Kind::Version, &serde_json::to_vec(&v)?)?;
        // Publication: the version and everything it names are on disk
        // before the reference that makes it visible moves.
        refs.advance(id);
        refs.save(&self.refs_path())?;
        self.append_log(id, v.created_at)?;
        Ok(Published {
            id,
            created: true,
            changes,
        })
    }

    /// Recomputes a version's content digest from its stored files.
    /// `None` when it cannot be confirmed because some files were left out
    /// of the version (unreadable or too large); their hashes are not kept.
    pub fn confirm_digest(&self, v: &ProjectVersion) -> Result<Option<bool>, VcsError> {
        if !v.unreadable.is_empty() {
            return Ok(None);
        }
        let mut digest_files = std::collections::BTreeMap::new();
        for (rel, f) in tree::flatten(&self.store, &v.tree)? {
            let body = self.store.get_kind(&f.id, store::Kind::Blob)?;
            let sha = if f.kind == tree::EntryKind::Symlink {
                director_tools::symlink_hash(Path::new(&*String::from_utf8_lossy(&body)))
            } else {
                director_tools::sha256_bytes(&body)
            };
            if sha != f.sha256 {
                return Ok(Some(false));
            }
            digest_files.insert(rel, sha);
        }
        Ok(Some(
            director_tools::digest_root(&digest_files) == v.content_digest,
        ))
    }

    fn unconfirmed_path(&self) -> PathBuf {
        self.dir.join("unconfirmed.json")
    }

    /// Imported versions whose content digest could not be recomputed.
    /// They are never shown as verified.
    pub fn unconfirmed(&self) -> Result<BTreeSet<ObjectId>, VcsError> {
        match store::read(&self.unconfirmed_path()) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeSet::new()),
            Err(e) => Err(e.into()),
        }
    }

    fn append_log(&self, id: ObjectId, at: chrono::DateTime<Utc>) -> Result<(), VcsError> {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("versions.log"))?;
        writeln!(f, "{}", serde_json::to_string(&LogLine { id, at })?)?;
        Ok(())
    }

    /// Every version ever published here, oldest first.
    pub fn all_versions(&self) -> Result<Vec<ObjectId>, VcsError> {
        let text = match std::fs::read_to_string(self.dir.join("versions.log")) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut seen = HashSet::new();
        Ok(text
            .lines()
            .filter_map(|l| serde_json::from_str::<LogLine>(l).ok())
            .map(|l| l.id)
            .filter(|id| seen.insert(*id))
            .collect())
    }

    /// Resolves `HEAD`, `HEAD~n`, a branch, a label or an id (or a unique
    /// prefix of at least six hex digits).
    pub fn resolve(&self, spec: &str) -> Result<ObjectId, VcsError> {
        let refs = self.refs()?;
        let (base, back) = match spec.split_once('~') {
            Some((b, n)) => (
                b,
                n.parse::<usize>()
                    .map_err(|_| VcsError::Unknown(spec.to_owned()))?,
            ),
            None => (spec, 0),
        };
        let mut id = if base == "HEAD" || base.is_empty() {
            refs.head_version()
                .ok_or_else(|| VcsError::Unknown(spec.to_owned()))?
        } else if let Some(id) = refs.branches.get(base) {
            *id
        } else if let Some((id, _)) = refs.labels.iter().find(|(_, l)| *l == base) {
            *id
        } else if let Ok(id) = base.parse::<ObjectId>() {
            id
        } else if base.len() >= 6 && base.chars().all(|c| c.is_ascii_hexdigit()) {
            let lower = base.to_ascii_lowercase();
            let found: Vec<ObjectId> = self
                .all_versions()?
                .into_iter()
                .filter(|id| id.to_hex().starts_with(&lower))
                .collect();
            match found.as_slice() {
                [one] => *one,
                [] => return Err(VcsError::Unknown(spec.to_owned())),
                _ => return Err(VcsError::Ambiguous(spec.to_owned())),
            }
        } else {
            return Err(VcsError::Unknown(spec.to_owned()));
        };
        for _ in 0..back {
            id = *self
                .version(&id)?
                .parents
                .first()
                .ok_or_else(|| VcsError::Unknown(spec.to_owned()))?;
        }
        // Must be a version, not some other object.
        self.version(&id)?;
        Ok(id)
    }

    /// Versions reachable from `from` (all parents), newest first.
    pub fn history(
        &self,
        from: ObjectId,
        limit: usize,
    ) -> Result<Vec<(ObjectId, ProjectVersion)>, VcsError> {
        self.history_of(&[from], limit)
    }

    /// Versions reachable from any of `roots`, newest first.
    pub fn history_of(
        &self,
        roots: &[ObjectId],
        limit: usize,
    ) -> Result<Vec<(ObjectId, ProjectVersion)>, VcsError> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut queue: VecDeque<ObjectId> = roots.iter().copied().collect();
        while let Some(id) = queue.pop_front() {
            if !seen.insert(id) {
                continue;
            }
            let v = self.version(&id)?;
            queue.extend(v.parents.iter().copied());
            out.push((id, v));
        }
        out.sort_by_key(|(_, v)| std::cmp::Reverse(v.created_at));
        out.truncate(limit);
        Ok(out)
    }

    /// Versions no branch, HEAD or pin reaches (abandoned experiments,
    /// deleted branches), newest first. They stay recoverable until garbage
    /// collection's retention period passes.
    pub fn unreachable(&self) -> Result<Vec<(ObjectId, ProjectVersion)>, VcsError> {
        let reach = self.reachable_versions(&self.roots(None)?)?;
        let mut out: Vec<_> = self
            .all_versions()?
            .into_iter()
            .filter(|id| !reach.contains(id))
            .filter_map(|id| self.version(&id).ok().map(|v| (id, v)))
            .collect();
        out.sort_by_key(|(_, v)| std::cmp::Reverse(v.created_at));
        Ok(out)
    }

    /// Working tree against HEAD.
    pub fn status(&self, ws: &Workspace) -> Result<Changes, VcsError> {
        let now = self.scan(ws, false)?.files;
        let head = match self.head()? {
            Some(h) => self.files(&h)?,
            None => Flat::new(),
        };
        Ok(tree::changes(&head, &now))
    }

    /// Files of `spec`, or of the working tree for `None`.
    fn flat_of(&self, ws: &Workspace, spec: Option<&str>) -> Result<Flat, VcsError> {
        match spec {
            Some(s) => self.files(&self.resolve(s)?),
            None => Ok(self.scan(ws, false)?.files),
        }
    }

    /// Compares two versions (`None` = the working tree).
    pub fn diff(
        &self,
        ws: &Workspace,
        a: Option<&str>,
        b: Option<&str>,
    ) -> Result<Changes, VcsError> {
        Ok(tree::changes(&self.flat_of(ws, a)?, &self.flat_of(ws, b)?))
    }

    fn bytes_of(
        &self,
        ws: &Workspace,
        spec: Option<&str>,
        path: &str,
    ) -> Result<Option<Vec<u8>>, VcsError> {
        match spec {
            Some(s) => self.blob_at(s, path),
            None => {
                let p = ws
                    .resolve(path)
                    .map_err(|e| VcsError::Path(e.to_string()))?;
                match std::fs::read(p) {
                    Ok(b) => Ok(Some(b)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e.into()),
                }
            }
        }
    }

    fn blob_at(&self, spec: &str, path: &str) -> Result<Option<Vec<u8>>, VcsError> {
        let path = director_tools::normalize_protected(path);
        match self.files(&self.resolve(spec)?)?.get(&path) {
            Some(f) => Ok(Some(self.store.get_kind(&f.id, Kind::Blob)?)),
            None => Ok(None),
        }
    }

    /// A file's content in a version (preview).
    pub fn file_at(&self, spec: &str, path: &str) -> Result<Vec<u8>, VcsError> {
        self.blob_at(spec, path)?
            .ok_or_else(|| VcsError::Unknown(format!("{spec}:{path}")))
    }

    /// Unified diff of one file between two versions (`None` = working tree).
    pub fn file_diff(
        &self,
        ws: &Workspace,
        a: Option<&str>,
        b: Option<&str>,
        path: &str,
    ) -> Result<String, VcsError> {
        let old = self.bytes_of(ws, a, path)?.unwrap_or_default();
        let new = self.bytes_of(ws, b, path)?.unwrap_or_default();
        let (Ok(old), Ok(new)) = (String::from_utf8(old), String::from_utf8(new)) else {
            return Ok(format!("Binary file {path} differs\n"));
        };
        Ok(similar::TextDiff::from_lines(&old, &new)
            .unified_diff()
            .header(
                &format!("{}/{path}", a.unwrap_or("working")),
                &format!("{}/{path}", b.unwrap_or("working")),
            )
            .to_string())
    }

    /// A recovery checkpoint when the working tree differs from HEAD.
    /// Caller holds the lock.
    fn protect_working_tree(
        &self,
        ws: &Workspace,
        why: &str,
        state: Option<ObjectId>,
    ) -> Result<Option<ObjectId>, VcsError> {
        let dirty = match self.head()? {
            Some(_) => !self.status(ws)?.is_empty(),
            None => !self.scan(ws, false)?.files.is_empty(),
        };
        if !dirty {
            return Ok(None);
        }
        let mut cp = Checkpoint::new(CheckpointKind::Recovery, why);
        cp.created_by = "director".to_owned();
        cp.state = state;
        Ok(Some(self.publish(ws, cp, Vec::new(), None)?.id))
    }

    /// Restores `spec` into the working tree: everything, or only `paths`
    /// (files or folders). Unsaved changes are kept in a recovery checkpoint
    /// first. The result is a new version, so the history between stays.
    /// `state` is the current state snapshot for the recovery checkpoint.
    pub fn restore(
        &self,
        ws: &Workspace,
        spec: &str,
        paths: &[String],
        state: Option<ObjectId>,
    ) -> Result<(Option<ObjectId>, Published), VcsError> {
        let _lock = self.lock()?;
        if self.merge_state()?.is_some() {
            return Err(VcsError::MergeInProgress);
        }
        let target_id = self.resolve(spec)?;
        let recovery = self.protect_working_tree(ws, &format!("Before restoring {spec}"), state)?;
        let target = self.files(&target_id)?;
        let current = self.scan(ws, false)?.files;
        let (cur, tgt) = if paths.is_empty() {
            (current, target)
        } else {
            let norm: Vec<String> = paths
                .iter()
                .map(|p| director_tools::normalize_protected(p))
                .collect();
            let inside = |p: &str| {
                norm.iter()
                    .any(|n| n.is_empty() || n == "." || p == n || p.starts_with(&format!("{n}/")))
            };
            for n in &norm {
                let all = n.is_empty() || n == ".";
                if !all
                    && !target
                        .keys()
                        .any(|p| p == n || p.starts_with(&format!("{n}/")))
                {
                    return Err(VcsError::Unknown(format!("{spec}:{n}")));
                }
            }
            (
                current.into_iter().filter(|(p, _)| inside(p)).collect(),
                target.into_iter().filter(|(p, _)| inside(p)).collect(),
            )
        };
        tree::apply(ws, &self.store, &cur, &tgt)?;
        let what = if paths.is_empty() {
            "everything".to_owned()
        } else {
            paths.join(", ")
        };
        let mut cp = Checkpoint::new(
            CheckpointKind::Restore,
            format!("Restored {what} from {}", target_id.short()),
        );
        cp.created_by = "user".to_owned();
        cp.state = state;
        let published = self.publish(ws, cp, Vec::new(), Some(target_id))?;
        Ok((recovery, published))
    }

    /// Makes a branch at `at` (default HEAD).
    pub fn create_branch(&self, name: &str, at: Option<&str>) -> Result<ObjectId, VcsError> {
        if !refs::valid_branch(name) {
            return Err(VcsError::BadBranch(name.to_owned()));
        }
        let _lock = self.lock()?;
        let mut refs = self.refs()?;
        if refs.branches.contains_key(name) {
            return Err(VcsError::BranchExists(name.to_owned()));
        }
        let id = self.resolve(at.unwrap_or("HEAD"))?;
        refs.branches.insert(name.to_owned(), id);
        refs.save(&self.refs_path())?;
        Ok(id)
    }

    /// Replaces HEAD's line of versions with one version that has the same
    /// files and state but descends only from `onto`, so it can be shared
    /// without the versions in between. Those stay here, on a branch of
    /// their own, whose name is returned with the new version.
    pub fn squash(
        &self,
        onto: Option<ObjectId>,
        description: String,
    ) -> Result<(ObjectId, String), VcsError> {
        let _lock = self.lock()?;
        if self.merge_state()?.is_some() {
            return Err(VcsError::MergeInProgress);
        }
        let mut refs = self.refs()?;
        let old = refs
            .head_version()
            .ok_or_else(|| VcsError::Invalid("there is no version yet".into()))?;
        let mut v = self.version(&old)?;
        v.parents = onto.into_iter().collect();
        v.description = description;
        v.restored_from = None;
        v.created_at = Utc::now();
        let id = self.store.put(Kind::Version, &serde_json::to_vec(&v)?)?;
        let kept = format!("local-history/{}", old.short());
        refs.branches.insert(kept.clone(), old);
        refs.advance(id);
        refs.save(&self.refs_path())?;
        self.append_log(id, v.created_at)?;
        Ok((id, kept))
    }

    /// Deletes a branch. Its versions stay until garbage collection.
    pub fn delete_branch(&self, name: &str) -> Result<ObjectId, VcsError> {
        let _lock = self.lock()?;
        let mut refs = self.refs()?;
        if refs.branch() == Some(name) {
            return Err(VcsError::Invalid(format!(
                "`{name}` is the current branch; switch to another first"
            )));
        }
        let id = refs
            .branches
            .remove(name)
            .ok_or_else(|| VcsError::Unknown(name.to_owned()))?;
        refs.save(&self.refs_path())?;
        Ok(id)
    }

    /// Switches the working tree to a branch, or to a version (detached).
    pub fn switch(
        &self,
        ws: &Workspace,
        target: &str,
        state: Option<ObjectId>,
    ) -> Result<(Option<ObjectId>, Changes), VcsError> {
        let _lock = self.lock()?;
        if self.merge_state()?.is_some() {
            return Err(VcsError::MergeInProgress);
        }
        let recovery =
            self.protect_working_tree(ws, &format!("Before switching to {target}"), state)?;
        let mut refs = self.refs()?;
        let (head, id) = if let Some(id) = refs.branches.get(target) {
            (Head::Branch(target.to_owned()), Some(*id))
        } else {
            let id = self.resolve(target)?;
            (Head::Detached(id), Some(id))
        };
        let target_files = match id {
            Some(id) => self.files(&id)?,
            None => Flat::new(),
        };
        let current = self.scan(ws, false)?.files;
        let changes = tree::apply(ws, &self.store, &current, &target_files)?;
        refs.head = head;
        refs.save(&self.refs_path())?;
        Ok((recovery, changes))
    }

    /// The nearest common ancestor of two versions.
    pub fn merge_base(&self, a: ObjectId, b: ObjectId) -> Result<Option<ObjectId>, VcsError> {
        let ancestors: HashSet<ObjectId> = self
            .history(a, usize::MAX)?
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let mut seen = HashSet::new();
        let mut queue = VecDeque::from([b]);
        while let Some(id) = queue.pop_front() {
            if ancestors.contains(&id) {
                return Ok(Some(id));
            }
            if seen.insert(id) {
                queue.extend(self.version(&id)?.parents);
            }
        }
        Ok(None)
    }

    fn text(&self, f: Option<&FileState>) -> Result<Option<String>, VcsError> {
        let Some(f) = f else {
            return Ok(Some(String::new()));
        };
        if f.kind == EntryKind::Symlink {
            return Ok(None);
        }
        let b = self.store.get_kind(&f.id, Kind::Blob)?;
        Ok(String::from_utf8(b).ok().filter(|s| !s.contains('\0')))
    }

    /// Merges `other` (a branch or version) into HEAD.
    pub fn merge(
        &self,
        ws: &Workspace,
        other: &str,
        strategy: Strategy,
        state: Option<ObjectId>,
    ) -> Result<MergeOutcome, VcsError> {
        let _lock = self.lock()?;
        if self.merge_state()?.is_some() {
            return Err(VcsError::MergeInProgress);
        }
        let theirs = self.resolve(other)?;
        self.protect_working_tree(ws, &format!("Before merging {other}"), state)?;
        let ours = self
            .head()?
            .ok_or_else(|| VcsError::Invalid("nothing to merge into: no version yet".into()))?;
        let base = self.merge_base(ours, theirs)?;
        if base == Some(theirs) {
            return Ok(MergeOutcome::UpToDate);
        }
        let current = self.scan(ws, false)?.files;
        if base == Some(ours) {
            tree::apply(ws, &self.store, &current, &self.files(&theirs)?)?;
            let mut refs = self.refs()?;
            refs.advance(theirs);
            refs.save(&self.refs_path())?;
            return Ok(MergeOutcome::FastForward { to: theirs });
        }
        let b = match base {
            Some(id) => self.files(&id)?,
            None => Flat::new(),
        };
        let o = self.files(&ours)?;
        let t = self.files(&theirs)?;
        let ours_label = self.refs()?.branch().unwrap_or("ours").to_owned();
        let ThreeWay {
            result,
            conflicts,
            auto_merged,
        } = self.three_way(&b, &o, &t, strategy, &ours_label, other)?;
        tree::apply(ws, &self.store, &current, &result)?;
        if conflicts.is_empty() {
            let mut cp = Checkpoint::new(
                CheckpointKind::Merge,
                format!("Merged {other} into {ours_label}"),
            );
            cp.state = state;
            let p = self.publish(ws, cp, vec![theirs], None)?;
            return Ok(MergeOutcome::Merged {
                version: p.id,
                auto_merged,
            });
        }
        let ms = MergeState {
            ours,
            theirs,
            base,
            theirs_name: other.to_owned(),
            conflicts: conflicts.clone(),
        };
        store::write_atomic(&self.merge_path(), &serde_json::to_vec_pretty(&ms)?)?;
        Ok(MergeOutcome::Conflicts {
            conflicts,
            auto_merged,
        })
    }

    /// Writes the files of version `id` into `dest`, an empty folder: an
    /// isolated copy of the project for a worker (spec §52).
    pub fn materialize(&self, id: &ObjectId, dest: &Workspace) -> Result<(), VcsError> {
        self.materialize_files(&self.files(id)?, dest)
    }

    /// Writes `files` into `dest`, an empty folder.
    pub fn materialize_files(&self, files: &Flat, dest: &Workspace) -> Result<(), VcsError> {
        tree::apply(dest, &self.store, &Flat::new(), files)?;
        Ok(())
    }

    /// The files of a folder outside the project, such as a worker's copy,
    /// stored as blobs. A fresh scan: the project's file cache is not used
    /// or changed, since it describes a different folder.
    pub fn capture(&self, ws: &Workspace) -> Result<tree::Scan, VcsError> {
        let mut index = tree::Index::default();
        tree::scan(ws, &self.store, Some(&self.store), &mut index)
    }

    /// Merges `theirs`, work started from version `base`, with HEAD (spec
    /// §156). Nothing in the working tree changes: unsaved work is first
    /// kept in a recovery version, so HEAD is what the project holds. The
    /// caller checks the plan's result, then applies it with
    /// [`Self::apply_integration`].
    pub fn plan_integration(
        &self,
        ws: &Workspace,
        base: &ObjectId,
        theirs: &Flat,
        label: &str,
    ) -> Result<IntegrationPlan, VcsError> {
        let _lock = self.lock()?;
        if self.merge_state()?.is_some() {
            return Err(VcsError::MergeInProgress);
        }
        let recovery =
            self.protect_working_tree(ws, &format!("Before integrating {label}"), None)?;
        let head = self
            .head()?
            .ok_or_else(|| VcsError::Invalid("nothing to integrate into: no version yet".into()))?;
        let b = self.files(base)?;
        let o = self.files(&head)?;
        let ours_label = self.refs()?.branch().unwrap_or("HEAD").to_owned();
        let tw = self.three_way(&b, &o, theirs, Strategy::Manual, &ours_label, label)?;
        Ok(IntegrationPlan {
            head,
            result: tw.result,
            conflicts: tw.conflicts,
            auto_merged: tw.auto_merged,
            changed: tree::changes(&b, theirs),
            recovery,
        })
    }

    /// Applies a plan from [`Self::plan_integration`] to the working tree
    /// and records it as a merge version. Refused when the plan has
    /// conflicts, when HEAD moved since, or when the working tree changed
    /// since: the plan's checks no longer describe what would be written.
    pub fn apply_integration(
        &self,
        ws: &Workspace,
        plan: &IntegrationPlan,
        mut cp: Checkpoint,
    ) -> Result<ObjectId, VcsError> {
        let _lock = self.lock()?;
        if !plan.conflicts.is_empty() {
            return Err(VcsError::Invalid(format!(
                "the work conflicts with the project in {}",
                plan.conflicts.join(", ")
            )));
        }
        if self.head()? != Some(plan.head) {
            return Err(VcsError::Invalid(
                "the project has a new version since the work was checked; check it again".into(),
            ));
        }
        if !self.status(ws)?.is_empty() {
            return Err(VcsError::Invalid(
                "the project changed since the work was checked; check it again".into(),
            ));
        }
        let current = self.scan(ws, false)?.files;
        tree::apply(ws, &self.store, &current, &plan.result)?;
        cp.kind = CheckpointKind::Merge;
        Ok(self.publish(ws, cp, Vec::new(), None)?.id)
    }

    /// Merges file sets three ways: `b` the common base, `o` ours, `t`
    /// theirs. Nothing is written but the blobs of merged text.
    fn three_way(
        &self,
        b: &Flat,
        o: &Flat,
        t: &Flat,
        strategy: Strategy,
        ours_label: &str,
        theirs_label: &str,
    ) -> Result<ThreeWay, VcsError> {
        let same = |x: Option<&FileState>, y: Option<&FileState>| match (x, y) {
            (Some(x), Some(y)) => x.id == y.id && x.kind == y.kind,
            (None, None) => true,
            _ => false,
        };
        let paths: BTreeSet<&String> = b.keys().chain(o.keys()).chain(t.keys()).collect();
        let mut result = Flat::new();
        let mut conflicts = Vec::new();
        let mut auto_merged = Vec::new();
        for p in paths {
            let (fb, fo, ft) = (b.get(p), o.get(p), t.get(p));
            let pick = if same(fo, ft) || same(ft, fb) {
                fo.cloned()
            } else if same(fo, fb) {
                ft.cloned()
            } else {
                match strategy {
                    Strategy::Ours => fo.cloned(),
                    Strategy::Theirs => ft.cloned(),
                    Strategy::Manual => {
                        let texts = (self.text(fb)?, self.text(fo)?, self.text(ft)?);
                        match (texts, fo, ft) {
                            ((Some(tb), Some(to), Some(tt)), Some(so), Some(_)) => {
                                let m = diff3::merge(&tb, &to, &tt, ours_label, theirs_label);
                                let bytes = m.text.into_bytes();
                                if m.conflicts > 0 {
                                    conflicts.push(p.clone());
                                } else {
                                    auto_merged.push(p.clone());
                                }
                                Some(FileState {
                                    kind: so.kind,
                                    id: self.store.put(Kind::Blob, &bytes)?,
                                    size: bytes.len() as u64,
                                    sha256: director_tools::sha256_bytes(&bytes),
                                })
                            }
                            // Deleted on one side and changed on the other, or
                            // binary: keep whichever content exists, so nothing
                            // is lost, and ask for a decision.
                            _ => {
                                conflicts.push(p.clone());
                                fo.or(ft).cloned()
                            }
                        }
                    }
                }
            };
            if let Some(f) = pick {
                result.insert(p.clone(), f);
            }
        }
        Ok(ThreeWay {
            result,
            conflicts,
            auto_merged,
        })
    }

    /// Finishes a merge once the conflicts are resolved in the working tree.
    pub fn merge_continue(
        &self,
        ws: &Workspace,
        state: Option<ObjectId>,
    ) -> Result<ObjectId, VcsError> {
        let _lock = self.lock()?;
        let ms = self.merge_state()?.ok_or(VcsError::NoMerge)?;
        let unresolved: Vec<String> = ms
            .conflicts
            .iter()
            .filter(|p| {
                ws.resolve(p)
                    .ok()
                    .and_then(|path| std::fs::read_to_string(path).ok())
                    .is_some_and(|t| diff3::has_markers(&t))
            })
            .cloned()
            .collect();
        if !unresolved.is_empty() {
            return Err(VcsError::Unresolved(unresolved));
        }
        let branch = self.refs()?.branch().unwrap_or("HEAD").to_owned();
        let mut cp = Checkpoint::new(
            CheckpointKind::Merge,
            format!(
                "Merged {} into {branch} (resolved {})",
                ms.theirs_name,
                ms.conflicts.join(", ")
            ),
        );
        cp.state = state;
        let p = self.publish(ws, cp, vec![ms.theirs], None)?;
        std::fs::remove_file(self.merge_path())?;
        Ok(p.id)
    }

    /// Abandons a merge and puts the working tree back as it was before.
    pub fn merge_abort(&self, ws: &Workspace) -> Result<(), VcsError> {
        let _lock = self.lock()?;
        let ms = self.merge_state()?.ok_or(VcsError::NoMerge)?;
        let current = self.scan(ws, false)?.files;
        tree::apply(ws, &self.store, &current, &self.files(&ms.ours)?)?;
        std::fs::remove_file(self.merge_path())?;
        Ok(())
    }

    /// Names a version (spec §64 "rename version"); empty removes the name.
    pub fn label(&self, spec: &str, name: &str) -> Result<ObjectId, VcsError> {
        let _lock = self.lock()?;
        let id = self.resolve(spec)?;
        let mut refs = self.refs()?;
        if name.is_empty() {
            refs.labels.remove(&id);
        } else {
            if refs.branches.contains_key(name)
                || refs.labels.iter().any(|(i, l)| l == name && *i != id)
            {
                return Err(VcsError::Invalid(format!("the name `{name}` is taken")));
            }
            refs.labels.insert(id, name.to_owned());
        }
        refs.save(&self.refs_path())?;
        Ok(id)
    }

    pub fn pin(&self, spec: &str, on: bool) -> Result<ObjectId, VcsError> {
        let _lock = self.lock()?;
        let id = self.resolve(spec)?;
        let mut refs = self.refs()?;
        if on {
            refs.pins.insert(id);
        } else {
            refs.pins.remove(&id);
        }
        refs.save(&self.refs_path())?;
        Ok(id)
    }

    /// Paths that existed in HEAD's history but not in the working tree,
    /// each with the newest version that has it (recover deleted files).
    pub fn deleted_files(
        &self,
        ws: &Workspace,
        depth: usize,
    ) -> Result<Vec<(String, ObjectId)>, VcsError> {
        let Some(head) = self.head()? else {
            return Ok(Vec::new());
        };
        let now = self.scan(ws, false)?.files;
        let mut found: BTreeMap<String, ObjectId> = BTreeMap::new();
        for (id, v) in self.history(head, depth)? {
            for p in tree::flatten(&self.store, &v.tree)?.into_keys() {
                if !now.contains_key(&p) {
                    found.entry(p).or_insert(id);
                }
            }
        }
        Ok(found.into_iter().collect())
    }

    /// Versions that must be kept: what branches, HEAD, pins and a pending
    /// merge reach, plus (with a retention period) anything newer than it.
    fn roots(&self, keep: Option<Duration>) -> Result<Vec<ObjectId>, VcsError> {
        let refs = self.refs()?;
        let mut roots: Vec<ObjectId> = refs.branches.values().copied().collect();
        roots.extend(refs.head_version());
        roots.extend(refs.pins.iter().copied());
        roots.extend(refs.labels.keys().copied());
        if let Some(ms) = self.merge_state()? {
            roots.extend([ms.ours, ms.theirs]);
        }
        if let Some(keep) = keep {
            let cutoff = Utc::now() - chrono::Duration::from_std(keep).unwrap_or_default();
            for id in self.all_versions()? {
                if self.version(&id).is_ok_and(|v| v.created_at > cutoff) {
                    roots.push(id);
                }
            }
        }
        Ok(roots)
    }

    fn reachable_versions(&self, roots: &[ObjectId]) -> Result<HashSet<ObjectId>, VcsError> {
        let mut seen = HashSet::new();
        let mut queue: VecDeque<ObjectId> = roots.iter().copied().collect();
        while let Some(id) = queue.pop_front() {
            if seen.insert(id) {
                queue.extend(self.version(&id)?.parents);
            }
        }
        Ok(seen)
    }

    fn mark_tree(&self, id: ObjectId, marked: &mut HashSet<ObjectId>) -> Result<(), VcsError> {
        if !marked.insert(id) {
            return Ok(());
        }
        for e in tree::read_tree(&self.store, &id)?.entries {
            if e.kind == EntryKind::Tree {
                self.mark_tree(e.id, marked)?;
            } else {
                marked.insert(e.id);
            }
        }
        Ok(())
    }

    /// Re-hashes every object and checks every kept version is complete.
    pub fn verify(&self) -> Result<VerifyReport, VcsError> {
        let mut r = VerifyReport::default();
        for (id, _) in self.store.list()? {
            r.objects += 1;
            if self.store.get(&id).is_err() {
                r.corrupt.push(id.to_hex());
            }
        }
        for id in self.all_versions()? {
            let mut marked = HashSet::new();
            let check = self.version(&id).and_then(|v| {
                self.mark_tree(v.tree, &mut marked)?;
                if let Some(s) = v.state {
                    self.mark_tree(s, &mut marked)?;
                }
                Ok(())
            });
            if check.is_err() {
                r.missing.push(id.to_hex());
                continue;
            }
            for o in marked {
                if !self.store.contains(&o) {
                    r.missing.push(o.to_hex());
                }
            }
        }
        r.missing.sort();
        r.missing.dedup();
        Ok(r)
    }

    /// Deletes versions nothing keeps and that are older than `keep`, and
    /// the objects only they used. Objects written in the last hour are
    /// never deleted, in case a checkpoint is being written right now.
    pub fn gc(&self, keep: Duration) -> Result<GcReport, VcsError> {
        let _lock = self.lock()?;
        let kept = self.reachable_versions(&self.roots(Some(keep))?)?;
        let mut marked = HashSet::new();
        for id in &kept {
            marked.insert(*id);
            let v = self.version(id)?;
            self.mark_tree(v.tree, &mut marked)?;
            if let Some(s) = v.state {
                self.mark_tree(s, &mut marked)?;
            }
        }
        let all = self.all_versions()?;
        let grace = SystemTime::now() - Duration::from_secs(3600);
        let mut removed = 0;
        for (id, mtime) in self.store.list()? {
            if !marked.contains(&id) && mtime < grace {
                self.store.remove(&id)?;
                removed += 1;
            }
        }
        // Rewrite the log without the versions that are gone.
        let mut text = String::new();
        for id in all.iter().filter(|id| self.store.contains(id)) {
            let at = self
                .version(id)
                .map(|v| v.created_at)
                .unwrap_or_else(|_| Utc::now());
            text.push_str(&serde_json::to_string(&LogLine { id: *id, at })?);
            text.push('\n');
        }
        store::write_atomic(&self.dir.join("versions.log"), text.as_bytes())?;
        let dropped = all.iter().filter(|id| !self.store.contains(id)).count();
        Ok(GcReport {
            kept_versions: all.len() - dropped,
            dropped_versions: dropped,
            removed_objects: removed,
        })
    }

    /// Writes the whole history (objects, branches, labels) to one file.
    /// The bundle includes the project's hashing key: whoever holds it can
    /// read every version, as they could the project itself.
    pub fn export(&self, to: &Path) -> Result<usize, VcsError> {
        let _lock = self.lock()?;
        let pf: serde_json::Value =
            serde_json::from_slice(&store::read(&self.dir.join("project.json"))?)?;
        let header = serde_json::json!({
            "project_id": self.project_id,
            "key": pf["key"],
            "refs": self.refs()?,
            "versions": self.all_versions()?,
        });
        let mut f = std::io::BufWriter::new(std::fs::File::create(to)?);
        f.write_all(BUNDLE_MAGIC)?;
        let h = serde_json::to_vec(&header)?;
        f.write_all(&(h.len() as u64).to_le_bytes())?;
        f.write_all(&h)?;
        let objects = self.store.list()?;
        for (id, _) in &objects {
            let raw = self.store.raw(id)?;
            f.write_all(&hex_bytes(&id.to_hex()))?;
            f.write_all(&(raw.len() as u64).to_le_bytes())?;
            f.write_all(&raw)?;
        }
        f.flush()?;
        restrict(to);
        Ok(objects.len())
    }

    /// Reads a bundle into the store at `dir` (created if absent). Branches
    /// that already exist with other versions arrive as `imported/<name>`.
    pub fn import(dir: &Path, from: &Path) -> Result<(Self, usize), VcsError> {
        let mut f = std::io::BufReader::new(std::fs::File::open(from)?);
        let mut magic = [0u8; 8];
        f.read_exact(&mut magic)?;
        if &magic != BUNDLE_MAGIC {
            return Err(VcsError::Invalid("not a Director version bundle".into()));
        }
        let header: serde_json::Value = serde_json::from_slice(&read_chunk(&mut f, 1 << 26)?)?;
        let key = header["key"].as_str().unwrap_or_default().to_owned();
        let project_id = header["project_id"].as_str().unwrap_or_default().to_owned();
        let vcs = if Self::exists(dir) {
            Self::open(dir)?
        } else {
            parse_key(&key)?;
            Self::create(dir, &project_id, &key)?
        };
        if vcs.identity()?.1 != key {
            return Err(VcsError::KeyMismatch);
        }
        let _lock = vcs.lock()?;
        // Whatever goes wrong, the objects this import added are taken out
        // again, so a failed import leaves nothing to be trusted later.
        let mut fresh = Vec::new();
        match vcs.import_locked(&mut f, &header, &mut fresh) {
            Ok(count) => {
                drop(_lock);
                Ok((vcs, count))
            }
            Err(e) => {
                for id in &fresh {
                    let _ = vcs.store.remove(id);
                }
                Err(e)
            }
        }
    }

    fn import_locked(
        &self,
        f: &mut impl std::io::Read,
        header: &serde_json::Value,
        fresh_objects: &mut Vec<ObjectId>,
    ) -> Result<usize, VcsError> {
        let mut count = 0;
        let mut carried = Vec::new();
        loop {
            let mut id = [0u8; 32];
            match f.read_exact(&mut id) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(e.into()),
            }
            let id: ObjectId = hex(&id).parse()?;
            let raw = read_chunk(f, 1 << 34)?;
            if !self.store.contains(&id) {
                fresh_objects.push(id);
            }
            self.store.put_raw(&id, &raw)?;
            carried.push(id);
            count += 1;
        }
        // Every version object the bundle carries is checked, listed in its
        // header or not, new or already stored: a version cannot claim the
        // digest of other content and so borrow its verification. Only
        // versions new to this store can be marked unconfirmed.
        let known: HashSet<ObjectId> = self.all_versions()?.into_iter().collect();
        let mut unconfirmed = self.unconfirmed()?;
        let mut confirmed: HashSet<ObjectId> = HashSet::new();
        let mut added = Vec::new();
        for id in &carried {
            let (kind, body) = self.store.get(id)?;
            if kind != store::Kind::Version {
                continue;
            }
            let v: ProjectVersion = serde_json::from_slice(&body)?;
            match self.confirm_digest(&v)? {
                Some(true) => {}
                Some(false) => {
                    return Err(VcsError::Corrupt(format!(
                        "version {id}: its content digest does not match its files"
                    )));
                }
                None if !known.contains(id) => {
                    unconfirmed.insert(*id);
                }
                None => {}
            }
            confirmed.insert(*id);
            if !known.contains(id) {
                added.push((*id, v.created_at));
            }
        }
        // A ref may point only at a version this store already had or one
        // this import carried and checked.
        let allowed = |id: &ObjectId| known.contains(id) || confirmed.contains(id);
        let theirs: Refs = serde_json::from_value(header["refs"].clone())?;
        let refuse = |id: &ObjectId| {
            VcsError::Invalid(format!(
                "the bundle refers to version {id}, which it does not carry"
            ))
        };
        let fresh_refs = !self.refs_path().is_file();
        let mut refs = self.refs()?;
        for (name, id) in &theirs.branches {
            // Names are shown on terminals and used in commands: a bundle
            // cannot bring in one Director would refuse to create.
            if !refs::valid_branch(name) || !refs::valid_branch(&format!("imported/{name}")) {
                continue;
            }
            if !allowed(id) {
                return Err(refuse(id));
            }
            match refs.branches.get(name) {
                Some(mine) if mine == id => {}
                Some(_) => {
                    refs.branches.insert(format!("imported/{name}"), *id);
                }
                None => {
                    refs.branches.insert(name.clone(), *id);
                }
            }
        }
        for (id, l) in theirs.labels {
            if l.is_empty() || l.chars().count() > 100 || l.chars().any(char::is_control) {
                continue;
            }
            if !allowed(&id) {
                return Err(refuse(&id));
            }
            if !refs.labels.values().any(|x| *x == l) {
                refs.labels.entry(id).or_insert(l);
            }
        }
        for id in theirs.pins {
            if !allowed(&id) {
                return Err(refuse(&id));
            }
            refs.pins.insert(id);
        }
        if fresh_refs {
            match &theirs.head {
                Head::Detached(id) if !allowed(id) => return Err(refuse(id)),
                Head::Branch(b) if !refs.branches.contains_key(b) => {
                    refs.head = Head::Branch("main".into());
                }
                h => refs.head = h.clone(),
            }
        }
        store::write_atomic(&self.unconfirmed_path(), &serde_json::to_vec(&unconfirmed)?)?;
        for (id, at) in added {
            self.append_log(id, at)?;
        }
        refs.save(&self.refs_path())?;
        Ok(count)
    }
}

/// See [`Vcs::closure`].
#[derive(Debug, Clone, Default)]
pub struct Closure {
    pub objects: Vec<ObjectId>,
    pub versions: Vec<ObjectId>,
}

const BUNDLE_MAGIC: &[u8; 8] = b"DVBNDL01";

fn read_chunk(f: &mut impl std::io::Read, max: u64) -> Result<Vec<u8>, VcsError> {
    let mut len = [0u8; 8];
    f.read_exact(&mut len)?;
    let len = u64::from_le_bytes(len);
    if len > max {
        return Err(VcsError::Invalid("bundle entry too large".into()));
    }
    let mut buf = Vec::new();
    f.take(len).read_to_end(&mut buf)?;
    if buf.len() as u64 != len {
        return Err(VcsError::Invalid("bundle is truncated".into()));
    }
    Ok(buf)
}

/// Files holding the key are readable by the owner only (Unix).
fn restrict(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}
