//! Directory trees, the working-tree scan and restoring files (spec §61–62).
//!
//! A tree object lists one directory: name, kind, object id, size and the
//! file's SHA-256 as the evidence digest computes it. Unchanged directories
//! keep their tree id, so a new version stores only what changed.
//!
//! Scanning reads only files whose size or modification time moved since
//! the last scan (the index). An entry hashed within two seconds of its own
//! modification time is not trusted next time ("racy" timestamps: a write in
//! the same tick would not move the time), so it is read again.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use octopus_tools::Workspace;
use serde::{Deserialize, Serialize};

use crate::{
    VcsError,
    store::{Kind, ObjectId, Store},
};

/// What a path is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    /// A file with an executable bit (Unix).
    Exec,
    /// The blob holds the link's target path.
    Symlink,
    Tree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeEntry {
    pub name: String,
    pub kind: EntryKind,
    pub id: ObjectId,
    #[serde(default)]
    pub size: u64,
    /// Per-file hash as `octopus_tools::digest` computes it (empty for trees).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tree {
    pub entries: Vec<TreeEntry>,
}

/// One file of a flattened tree or of the working tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileState {
    pub kind: EntryKind,
    pub id: ObjectId,
    pub size: u64,
    pub sha256: String,
}

/// Path (relative, `/`) to file state.
pub type Flat = BTreeMap<String, FileState>;

/// The scan's memory of files already hashed.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Index {
    #[serde(default)]
    entries: BTreeMap<String, IndexEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IndexEntry {
    size: u64,
    mtime_ns: u128,
    hashed_ns: u128,
    state: FileState,
}

const RACY_NS: u128 = 2_000_000_000;

impl Index {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), VcsError> {
        crate::store::write_atomic(path, &serde_json::to_vec(self)?)
    }
}

fn nanos(t: SystemTime) -> u128 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

/// The result of scanning the working tree.
#[derive(Debug, Default)]
pub struct Scan {
    pub files: Flat,
    /// Files in scope that could not be read (they stay out of the version
    /// and are reported).
    pub unreadable: Vec<String>,
    /// SHA-256 per file in the digest's scope, unreadable ones included, so
    /// the root equals the evidence digest of the same files.
    pub digest_files: BTreeMap<String, String>,
}

impl Scan {
    pub fn content_digest(&self) -> String {
        octopus_tools::digest_root(&self.digest_files)
    }
}

#[cfg(unix)]
fn is_exec(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_exec(_: &std::fs::Metadata) -> bool {
    false
}

/// A file the stat cache could not vouch for: it is read and hashed.
struct Pending {
    rel: String,
    path: PathBuf,
    is_symlink: bool,
    kind: EntryKind,
    size: u64,
    mtime_ns: u128,
}

/// What reading one pending file gave.
enum Read {
    /// Kept out of the version; the digest records why.
    Unreadable {
        rel: String,
        digest: String,
    },
    Stored {
        rel: String,
        entry: IndexEntry,
    },
}

fn read_one(p: &Pending, hasher: &Store, store: Option<&Store>) -> Result<Read, VcsError> {
    let unreadable = |digest: String| Read::Unreadable {
        rel: p.rel.clone(),
        digest,
    };
    let hashed_ns = nanos(SystemTime::now());
    let (bytes, sha) = if p.is_symlink {
        match std::fs::read_link(&p.path) {
            Ok(t) => (
                t.to_string_lossy().into_owned().into_bytes(),
                octopus_tools::symlink_hash(&t),
            ),
            Err(e) => return Ok(unreadable(octopus_tools::unreadable_hash(e.kind()))),
        }
    } else if p.size > crate::store::MAX_OBJECT {
        // Too large to keep: the digest still sees its real content.
        return Ok(unreadable(octopus_tools::hash_file(&p.path, false)));
    } else {
        match std::fs::read(&p.path) {
            Ok(b) => {
                let sha = octopus_tools::sha256_bytes(&b);
                (b, sha)
            }
            Err(e) => return Ok(unreadable(octopus_tools::unreadable_hash(e.kind()))),
        }
    };
    let id = match store {
        Some(s) => s.put(Kind::Blob, &bytes)?,
        None => hasher.id_of(Kind::Blob, &bytes),
    };
    Ok(Read::Stored {
        rel: p.rel.clone(),
        entry: IndexEntry {
            size: p.size,
            mtime_ns: p.mtime_ns,
            hashed_ns,
            state: FileState {
                kind: p.kind,
                id,
                size: bytes.len() as u64,
                sha256: sha,
            },
        },
    })
}

/// Below this many files to read, threads cost more than they save.
const PARALLEL_FROM: usize = 64;

/// Reads the pending files, in parallel when there are many: each new
/// object is still flushed before it is published, and storing one is the
/// slow part of a first checkpoint. Results keep the files' order.
fn read_all(
    pending: &[Pending],
    hasher: &Store,
    store: Option<&Store>,
) -> Vec<Result<Read, VcsError>> {
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(8);
    if threads <= 1 || pending.len() < PARALLEL_FROM {
        return pending.iter().map(|p| read_one(p, hasher, store)).collect();
    }
    let chunk = pending.len().div_ceil(threads);
    std::thread::scope(|sc| {
        let handles: Vec<_> = pending
            .chunks(chunk)
            .map(|c| {
                sc.spawn(move || {
                    c.iter()
                        .map(|p| read_one(p, hasher, store))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| {
                h.join().unwrap_or_else(|_| {
                    vec![Err(VcsError::Invalid("reading the project failed".into()))]
                })
            })
            .collect()
    })
}

/// Reads the working tree. With `store`, new blobs are written (a
/// checkpoint); without, ids are only computed (status, diff).
pub fn scan(
    ws: &Workspace,
    hasher: &Store,
    store: Option<&Store>,
    index: &mut Index,
) -> Result<Scan, VcsError> {
    let mut out = Scan::default();
    let mut fresh = BTreeMap::new();
    let mut pending = Vec::new();
    for f in octopus_tools::scoped_files(ws) {
        let meta = match std::fs::symlink_metadata(&f.path) {
            Ok(m) => m,
            Err(e) => {
                out.digest_files
                    .insert(f.rel.clone(), octopus_tools::unreadable_hash(e.kind()));
                out.unreadable.push(f.rel);
                continue;
            }
        };
        let mtime_ns = meta.modified().map(nanos).unwrap_or(0);
        let size = meta.len();
        let kind = if f.is_symlink {
            EntryKind::Symlink
        } else if is_exec(&meta) {
            EntryKind::Exec
        } else {
            EntryKind::File
        };
        if let Some(e) = index.entries.get(&f.rel)
            && e.size == size
            && e.mtime_ns == mtime_ns
            && e.state.kind == kind
            && e.hashed_ns.saturating_sub(e.mtime_ns) > RACY_NS
            && store.is_none_or(|s| s.contains(&e.state.id))
        {
            out.digest_files
                .insert(f.rel.clone(), e.state.sha256.clone());
            out.files.insert(f.rel.clone(), e.state.clone());
            fresh.insert(f.rel, e.clone());
            continue;
        }
        pending.push(Pending {
            rel: f.rel,
            path: f.path,
            is_symlink: f.is_symlink,
            kind,
            size,
            mtime_ns,
        });
    }
    for r in read_all(&pending, hasher, store) {
        match r? {
            Read::Unreadable { rel, digest } => {
                out.digest_files.insert(rel.clone(), digest);
                out.unreadable.push(rel);
            }
            Read::Stored { rel, entry } => {
                out.digest_files
                    .insert(rel.clone(), entry.state.sha256.clone());
                out.files.insert(rel.clone(), entry.state.clone());
                fresh.insert(rel, entry);
            }
        }
    }
    out.unreadable.sort();
    index.entries = fresh;
    Ok(out)
}

/// Writes the trees for `files` and returns the root tree id.
pub fn write_tree(store: &Store, files: &Flat) -> Result<ObjectId, VcsError> {
    #[derive(Default)]
    struct Dir {
        files: BTreeMap<String, FileState>,
        dirs: BTreeMap<String, Dir>,
    }
    fn put(store: &Store, dir: &Dir) -> Result<(ObjectId, u64), VcsError> {
        let mut entries = Vec::new();
        let mut total = 0;
        for (name, sub) in &dir.dirs {
            let (id, size) = put(store, sub)?;
            total += size;
            entries.push(TreeEntry {
                name: name.clone(),
                kind: EntryKind::Tree,
                id,
                size,
                sha256: String::new(),
            });
        }
        for (name, f) in &dir.files {
            total += f.size;
            entries.push(TreeEntry {
                name: name.clone(),
                kind: f.kind,
                id: f.id,
                size: f.size,
                sha256: f.sha256.clone(),
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let id = store.put(Kind::Tree, &serde_json::to_vec(&Tree { entries })?)?;
        Ok((id, total))
    }
    let mut root = Dir::default();
    for (path, f) in files {
        let mut parts: Vec<&str> = path.split('/').collect();
        let name = parts.pop().unwrap_or_default();
        let mut d = &mut root;
        for p in parts {
            d = d.dirs.entry(p.to_owned()).or_default();
        }
        d.files.insert(name.to_owned(), f.clone());
    }
    Ok(put(store, &root)?.0)
}

pub fn read_tree(store: &Store, id: &ObjectId) -> Result<Tree, VcsError> {
    Ok(serde_json::from_slice(&store.get_kind(id, Kind::Tree)?)?)
}

/// Every file under a tree, by path.
pub fn flatten(store: &Store, id: &ObjectId) -> Result<Flat, VcsError> {
    fn walk(store: &Store, id: &ObjectId, prefix: &str, out: &mut Flat) -> Result<(), VcsError> {
        for e in read_tree(store, id)?.entries {
            if !safe_name(&e.name) {
                return Err(VcsError::Corrupt(format!(
                    "tree {id}: bad name {:?}",
                    e.name
                )));
            }
            let path = if prefix.is_empty() {
                e.name.clone()
            } else {
                format!("{prefix}/{}", e.name)
            };
            if e.kind == EntryKind::Tree {
                walk(store, &e.id, &path, out)?;
            } else {
                out.insert(
                    path,
                    FileState {
                        kind: e.kind,
                        id: e.id,
                        size: e.size,
                        sha256: e.sha256,
                    },
                );
            }
        }
        Ok(())
    }
    let mut out = Flat::new();
    walk(store, id, "", &mut out)?;
    Ok(out)
}

/// A name a tree may hold: one path component, never `.` or `..`. Trees
/// from a bundle or another device are untrusted input and must not write
/// outside the root.
///
/// Nor may a tree name `.git`, `.octopus` or its old `.director` at any depth: snapshots never
/// contain them, and a version that did could plant git hooks or Octopus
/// settings that run on the next command. Filesystems reach the same folder
/// through other spellings, so the check ignores case, trailing dots and
/// spaces, the code points macOS drops from names, and the plain 8.3 short
/// names (`git~1`); on Windows a `:` would name an alternate data stream of
/// some other file, so it is refused there too. Hashed short names cannot be
/// listed here: [`write_file`] catches those by asking the filesystem where a
/// path really lands.
fn safe_name(n: &str) -> bool {
    if n.is_empty() || n == "." || n == ".." || n.contains(['/', '\\', '\0']) {
        return false;
    }
    if cfg!(windows) && n.contains(':') {
        return false;
    }
    let plain: String = n
        .chars()
        .filter(|c| !ignorable(*c))
        .collect::<String>()
        .trim_end_matches(['.', ' '])
        .to_ascii_lowercase();
    if [".git", ".octopus", ".director"].contains(&plain.as_str()) {
        return false;
    }
    let short = |stem: &str| {
        plain
            .strip_prefix(stem)
            .and_then(|r| r.strip_prefix('~'))
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
    };
    !["git", "octopu", "direct"].into_iter().any(short)
}

/// Code points HFS+ leaves out when it compares names, as git lists them.
fn ignorable(c: char) -> bool {
    matches!(c,
        '\u{200C}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{206A}'..='\u{206F}' | '\u{FEFF}')
}

/// Whether a link at `rel` pointing to `target` stays inside the workspace.
/// Judged by the path's words, since the target may not exist yet: an
/// absolute target, one whose `..` climb above the root, and one naming a
/// folder no tree may name (see [`safe_name`]) do not. `..` may only lead:
/// after a name it would climb out of wherever that name resolves, which
/// may itself be a link, and the words alone could not say where that is.
/// Leading `..` climbs real folders, since [`write_file`] never places a
/// link under another link.
fn link_stays_inside(rel: &str, target: &Path) -> bool {
    use std::path::Component;
    let mut depth = rel.split('/').count().saturating_sub(1);
    let mut descended = false;
    for c in target.components() {
        match c {
            Component::Normal(n) => {
                if !safe_name(&n.to_string_lossy()) {
                    return false;
                }
                descended = true;
                depth += 1;
            }
            Component::CurDir => {}
            Component::ParentDir if descended => return false,
            Component::ParentDir => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return false,
            },
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

/// Refuses a write at `rel` that the filesystem would carry somewhere the
/// words do not say: through a link in one of its folders, or into `.git`
/// or `.octopus` under a spelling [`safe_name`] cannot list (a hashed 8.3
/// short name, say). Asks the filesystem itself, so it holds whatever the
/// name tricks. Call after the parent folders exist.
fn guard(ws: &Workspace, rel: &str, path: &Path) -> Result<(), VcsError> {
    let refuse = |why: &str| Err(VcsError::Path(format!("{rel}: {why}")));
    let parts: Vec<&str> = rel.split('/').collect();
    let mut at = ws.root().to_path_buf();
    for c in &parts[..parts.len().saturating_sub(1)] {
        at.push(c);
        if std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
            return refuse("its folder is a link");
        }
    }
    // The leaf itself counts when it exists and is not a link (a link there
    // is replaced, not followed).
    let leaf_is_link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    let probe = match path.parent() {
        Some(parent) if leaf_is_link || !path.exists() => parent,
        _ => path,
    };
    let real = std::fs::canonicalize(probe)?;
    let root = std::fs::canonicalize(ws.root())?;
    let Ok(inside) = real.strip_prefix(&root) else {
        return refuse("lands outside the workspace");
    };
    for c in inside.components() {
        if !safe_name(&c.as_os_str().to_string_lossy()) {
            return refuse("lands in a folder no version may write");
        }
    }
    Ok(())
}

/// How the working tree differs from a version (or one version from
/// another), by path.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Changes {
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub removed: Vec<String>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.modified.is_empty() && self.removed.is_empty()
    }

    pub fn len(&self) -> usize {
        self.added.len() + self.modified.len() + self.removed.len()
    }
}

pub fn changes(old: &Flat, new: &Flat) -> Changes {
    let mut c = Changes::default();
    for (p, f) in new {
        match old.get(p) {
            None => c.added.push(p.clone()),
            Some(o) if o.id != f.id || o.kind != f.kind => c.modified.push(p.clone()),
            Some(_) => {}
        }
    }
    c.removed = old
        .keys()
        .filter(|p| !new.contains_key(*p))
        .cloned()
        .collect();
    c
}

/// Writes one file of a version into the workspace. Never writes through a
/// symlink: an existing link at the path is replaced, and a path whose
/// folders are links, or that really lands outside the workspace or in
/// `.git` or `.octopus`, is refused.
pub fn write_file(ws: &Workspace, store: &Store, rel: &str, f: &FileState) -> Result<(), VcsError> {
    let path = ws.resolve(rel).map_err(|e| VcsError::Path(e.to_string()))?;
    let body = store.get_kind(&f.id, Kind::Blob)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    guard(ws, rel, &path)?;
    if let Ok(m) = std::fs::symlink_metadata(&path) {
        if m.is_dir() {
            std::fs::remove_dir_all(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    match f.kind {
        EntryKind::Symlink => {
            let target = PathBuf::from(String::from_utf8_lossy(&body).into_owned());
            if link_stays_inside(rel, &target) {
                make_symlink(&target, &path)?;
            } else {
                // A link out of the workspace would let later writes, or the
                // agent's tools, reach files elsewhere on this machine. Keep
                // the target as text instead, as Windows does without the
                // link privilege.
                std::fs::write(&path, &body)?;
            }
        }
        EntryKind::File | EntryKind::Exec => {
            std::fs::write(&path, &body)?;
            set_exec(&path, f.kind == EntryKind::Exec)?;
        }
        EntryKind::Tree => return Err(VcsError::Corrupt(format!("{rel} is a tree"))),
    }
    Ok(())
}

#[cfg(unix)]
fn make_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn make_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    // Creating links needs a privilege Windows rarely grants; keep the
    // target as a plain file then, rather than failing the restore.
    std::os::windows::fs::symlink_file(target, link)
        .or_else(|_| std::fs::write(link, target.to_string_lossy().as_bytes()))
}

#[cfg(unix)]
fn set_exec(path: &Path, exec: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut p = std::fs::metadata(path)?.permissions();
    let mode = p.mode();
    p.set_mode(if exec { mode | 0o755 } else { mode & !0o111 });
    std::fs::set_permissions(path, p)
}

#[cfg(not(unix))]
fn set_exec(_: &Path, _: bool) -> std::io::Result<()> {
    Ok(())
}

/// Removes a file of the working tree, and the directories it leaves empty.
pub fn remove_file(ws: &Workspace, rel: &str) -> Result<(), VcsError> {
    let path = ws.resolve(rel).map_err(|e| VcsError::Path(e.to_string()))?;
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d == ws.root() || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
    Ok(())
}

/// Makes the working tree's files equal `target` (within the version's
/// scope: ignored files are never touched). `current` is a fresh scan.
pub fn apply(
    ws: &Workspace,
    store: &Store,
    current: &Flat,
    target: &Flat,
) -> Result<Changes, VcsError> {
    let c = changes(current, target);
    for p in &c.removed {
        remove_file(ws, p)?;
    }
    for p in c.added.iter().chain(&c.modified) {
        write_file(ws, store, p, &target[p])?;
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_reach_git_or_octopus_are_refused() {
        for bad in [
            ".git",
            ".GIT",
            ".git.",
            ".git ",
            "git~1",
            "GIT~1",
            ".octopus",
            ".Octopus..",
            "OCTOPU~1",
            ".director",
            "direct~2",
            "..",
            ".",
            "",
            "a/b",
            "a\\b",
        ] {
            assert!(!safe_name(bad), "{bad:?} should be refused");
        }
        for ok in ["src", ".github", ".gitignore", "git", "octopus", "x.git"] {
            assert!(safe_name(ok), "{ok:?} should be allowed");
        }
        assert_eq!(safe_name("a:b"), !cfg!(windows));
    }

    #[test]
    fn links_must_stay_inside_the_workspace() {
        assert!(link_stays_inside("a/link", Path::new("../b")));
        assert!(link_stays_inside("a/b/link", Path::new("../../c/./d")));
        assert!(link_stays_inside("link", Path::new("src/lib.rs")));
        assert!(!link_stays_inside("link", Path::new("../outside")));
        assert!(!link_stays_inside("a/link", Path::new("../../outside")));
        assert!(!link_stays_inside("a/link", Path::new("b/../../../x")));
        let abs = if cfg!(windows) {
            "C:\\Windows"
        } else {
            "/etc/passwd"
        };
        assert!(!link_stays_inside("link", Path::new(abs)));
        assert!(!link_stays_inside("link", Path::new("/rooted")));
        // `..` after a name could climb out of wherever that name links to.
        assert!(!link_stays_inside("t", Path::new("sub/up/..")));
        assert!(link_stays_inside("a/b/t", Path::new("../../sub/x")));
        // A link may not lead into a folder no tree may name.
        assert!(!link_stays_inside("x", Path::new(".git/hooks")));
        assert!(!link_stays_inside("a/x", Path::new("../GIT~1")));
    }

    #[test]
    fn ignorable_code_points_and_short_names_do_not_hide_git() {
        assert!(!safe_name(".g\u{200C}it"));
        assert!(!safe_name("\u{FEFF}.git"));
        assert!(!safe_name("git~12"));
        assert!(!safe_name("DIRECT~3"));
        assert!(safe_name("git~"));
        assert!(safe_name("git~x"));
    }

    #[test]
    fn writes_never_land_in_git_through_a_link() {
        let dir = tempfile::tempdir().expect("tmp");
        let ws = Workspace::new(dir.path()).expect("ws");
        std::fs::create_dir_all(dir.path().join(".git/hooks")).expect("mkdir");
        std::fs::create_dir_all(dir.path().join("plain")).expect("mkdir");
        let path = ws.resolve("plain/f").expect("resolve");
        assert!(guard(&ws, "plain/f", &path).is_ok());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(".git/hooks", dir.path().join("x")).expect("link");
            let path = ws.resolve("x/pre-commit").expect("resolve");
            assert!(guard(&ws, "x/pre-commit", &path).is_err());
        }
    }
}
