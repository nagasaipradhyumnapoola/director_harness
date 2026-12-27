//! Content digest of the workspace (spec §22, evidence freshness).
//!
//! Evidence is bound to *what the files contain*, not to a counter of edits
//! Octopus saw: a dependency bumped by hand, or a file written by a process
//! Octopus did not start, changes the digest and so makes old evidence stale.
//!
//! Scope: every file the ignore rules keep (`.gitignore`, `.ignore`, applied
//! with or without git), except `.git/`, Octopus's own `.octopus/` and pure
//! interpreter caches (`__pycache__`, `.pytest_cache`, ...). Ignored build
//! output does not count; that is a stated limitation of the evidence, not a
//! silent gap.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    io::{self, Read},
    path::Path,
};

use sha2::{Digest as _, Sha256};

use crate::Workspace;

/// SHA-256 of each file, and one root hash over all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentDigest {
    /// Hex SHA-256 over the sorted `(path, file hash)` list.
    pub root: String,
    /// Path (relative, `/` separators) to hex SHA-256 of its bytes.
    /// Symlinks hash their target path; unreadable files hash an error marker,
    /// so they still count as present.
    pub files: BTreeMap<String, String>,
}

impl ContentDigest {
    /// Paths added, removed or modified between `self` and `newer`, sorted.
    pub fn changed_paths(&self, newer: &Self) -> Vec<String> {
        let mut out: Vec<String> = self
            .files
            .iter()
            .filter(|(p, h)| newer.files.get(*p) != Some(h))
            .map(|(p, _)| p.clone())
            .collect();
        out.extend(
            newer
                .files
                .keys()
                .filter(|p| !self.files.contains_key(*p))
                .cloned(),
        );
        out.sort_unstable();
        out
    }
}

/// Skipped at any depth: VCS metadata (also of nested repositories) and
/// caches that interpreters and test runners write as a side effect.
const SKIPPED_ANYWHERE: [&str; 5] = [
    ".git",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
];

/// What the digest does not cover, for evidence limitations.
pub const DIGEST_SCOPE: &str = "content digest covers files kept by the ignore rules;      it excludes ignored files, `.git`, interpreter caches (__pycache__, .pytest_cache,      .mypy_cache, .ruff_cache) and Octopus's own `.octopus/` at the root";

fn skipped(e: &ignore::DirEntry) -> bool {
    let name = e.file_name();
    // Octopus's state lives only at the root; a nested `.octopus` is project content.
    (e.depth() == 1 && octopus_contracts::before::is_own_folder(name))
        || SKIPPED_ANYWHERE.iter().any(|s| name == *s)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Hex SHA-256 of a string, for small identities (evaluators, environments).
pub fn sha256_hex(text: &str) -> String {
    sha256_bytes(text.as_bytes())
}

/// Hex HMAC-SHA256 of `msg` under `key` (RFC 2104).
pub fn hmac_sha256_hex(key: &[u8], msg: &[u8]) -> String {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let pad = |b: u8| k.map(|x| x ^ b);
    let mut inner = Sha256::new();
    inner.update(pad(0x36));
    inner.update(msg);
    let mut outer = Sha256::new();
    outer.update(pad(0x5c));
    outer.update(inner.finalize());
    hex(&outer.finalize())
}

/// Whether two strings are equal, in a time that does not depend on where
/// they differ.
pub fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Hex SHA-256 of bytes.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// SHA-256 of one file as the digest sees it, read in pieces.
pub fn hash_file(path: &Path, is_symlink: bool) -> String {
    if is_symlink {
        return match std::fs::read_link(path) {
            Ok(t) => symlink_hash(&t),
            Err(e) => unreadable_hash(e.kind()),
        };
    }
    let result = (|| -> io::Result<_> {
        let mut f = std::fs::File::open(path)?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(h.finalize())
    })();
    match result {
        Ok(d) => hex(&d),
        Err(e) => unreadable_hash(e.kind()),
    }
}

/// One file in the digest's scope.
#[derive(Debug, Clone)]
pub struct ScopedFile {
    /// Workspace-relative path with `/` separators.
    pub rel: String,
    pub path: std::path::PathBuf,
    pub is_symlink: bool,
}

/// Every file the content digest covers (see [`DIGEST_SCOPE`]), sorted by
/// relative path. Native version control snapshots exactly this set, so a
/// version's digest and the evidence digest agree.
pub fn scoped_files(ws: &Workspace) -> Vec<ScopedFile> {
    let mut out: Vec<ScopedFile> = ignore::WalkBuilder::new(ws.root())
        .hidden(false)
        .follow_links(false)
        .require_git(false)
        .filter_entry(|e| !skipped(e))
        .build()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let t = entry.file_type()?;
            (!t.is_dir()).then(|| ScopedFile {
                rel: ws.display(entry.path()),
                path: entry.path().to_path_buf(),
                is_symlink: t.is_symlink(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    out
}

/// The digest's per-file hash of a symlink: its target path.
pub fn symlink_hash(target: &Path) -> String {
    let mut h = Sha256::new();
    h.update(b"symlink\0");
    h.update(target.to_string_lossy().as_bytes());
    hex(&h.finalize())
}

/// The digest's per-file hash of an unreadable file.
pub fn unreadable_hash(kind: io::ErrorKind) -> String {
    format!("unreadable:{kind:?}")
}

/// Root hash over `(path, file hash)` pairs, as [`ContentDigest::root`].
pub fn digest_root(files: &BTreeMap<String, String>) -> String {
    let mut root = Sha256::new();
    for (p, h) in files {
        root.update(p.as_bytes());
        root.update(b"\0");
        root.update(h.as_bytes());
        root.update(b"\n");
    }
    hex(&root.finalize())
}

/// Hashes the workspace. Blocking file IO: call from `spawn_blocking` in
/// async code (see [`digest_async`]).
pub fn digest(ws: &Workspace) -> ContentDigest {
    let files: BTreeMap<String, String> = scoped_files(ws)
        .into_iter()
        .map(|f| {
            let h = hash_file(&f.path, f.is_symlink);
            (f.rel, h)
        })
        .collect();
    ContentDigest {
        root: digest_root(&files),
        files,
    }
}

/// Normalises a protected path as given by the user: `/` separators, no
/// leading `./`, no trailing `/`.
pub fn normalize_protected(raw: &str) -> String {
    let mut p = raw.trim().replace('\\', "/");
    while let Some(rest) = p.strip_prefix("./") {
        p = rest.to_owned();
    }
    p.trim_end_matches('/').to_owned()
}

/// The workspace-relative form of a protected path as the edit tools see
/// paths (`..` and `.` resolved, `/` separators), so any spelling of the same
/// path matches. `None` for a path outside the workspace or the root itself,
/// which cannot be protected (nothing could be edited).
pub fn canonical_protected(ws: &Workspace, raw: &str) -> Option<String> {
    let abs = ws.resolve(&normalize_protected(raw)).ok()?;
    let rel = normalize_protected(&ws.display(&abs));
    (!rel.is_empty() && rel != ".").then_some(rel)
}

/// Whether workspace-relative `rel` is, or is inside, a protected path.
/// Case-insensitive on Windows, where the file system is.
pub fn is_protected(rel: &str, protected: &[String]) -> bool {
    let fold = |s: &str| {
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s.to_owned()
        }
    };
    let rel = fold(rel);
    protected
        .iter()
        .map(|p| fold(p))
        .any(|p| !p.is_empty() && (rel == p || rel.starts_with(&format!("{p}/"))))
}

/// Hashes the protected files (spec §20: trusted evaluator definitions).
/// Ignore rules do not apply here: a protected file is hashed even if git
/// ignores it. Paths outside the workspace are skipped.
pub fn protected_digest(ws: &Workspace, protected: &[String]) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    for raw in protected {
        let Ok(path) = ws.resolve(&normalize_protected(raw)) else {
            continue;
        };
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue; // absent now; appearing later counts as a change
        };
        if !meta.is_dir() {
            files.insert(ws.display(&path), hash_file(&path, meta.is_symlink()));
            continue;
        }
        for entry in ignore::WalkBuilder::new(&path)
            .standard_filters(false)
            .follow_links(false)
            .filter_entry(|e| e.file_name() != ".git")
            .build()
            .filter_map(Result::ok)
        {
            let Some(t) = entry.file_type() else { continue };
            if !t.is_dir() {
                files.insert(
                    ws.display(entry.path()),
                    hash_file(entry.path(), t.is_symlink()),
                );
            }
        }
    }
    files
}

/// [`protected_digest`] on a blocking thread.
pub async fn protected_digest_async(
    ws: &Workspace,
    protected: Vec<String>,
) -> BTreeMap<String, String> {
    let ws = ws.clone();
    tokio::task::spawn_blocking(move || protected_digest(&ws, &protected))
        .await
        .unwrap_or_default()
}

/// [`digest`] on a blocking thread.
pub async fn digest_async(ws: &Workspace) -> ContentDigest {
    let ws = ws.clone();
    tokio::task::spawn_blocking(move || digest(&ws))
        .await
        .unwrap_or_else(|e| ContentDigest {
            // A panicked hasher must not look like "unchanged".
            root: format!("digest-failed:{e}"),
            files: BTreeMap::new(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_not_metadata_decides() {
        let dir = tempfile::tempdir().expect("tmp");
        std::fs::write(dir.path().join("a.txt"), "one").expect("write");
        let ws = Workspace::new(dir.path()).expect("ws");
        let first = digest(&ws);

        // Rewriting the same bytes leaves the digest alone.
        std::fs::write(dir.path().join("a.txt"), "one").expect("write");
        assert_eq!(digest(&ws), first);

        // Same size, different bytes: a change.
        std::fs::write(dir.path().join("a.txt"), "two").expect("write");
        let second = digest(&ws);
        assert_ne!(second.root, first.root);
        assert_eq!(first.changed_paths(&second), ["a.txt"]);

        std::fs::write(dir.path().join("b.txt"), "new").expect("write");
        std::fs::remove_file(dir.path().join("a.txt")).expect("rm");
        assert_eq!(second.changed_paths(&digest(&ws)), ["a.txt", "b.txt"]);
    }

    #[test]
    fn protected_paths_are_hashed_even_when_ignored() {
        let dir = tempfile::tempdir().expect("tmp");
        std::fs::create_dir(dir.path().join("tests")).expect("mkdir");
        std::fs::write(dir.path().join("tests/t.py"), "assert x").expect("write");
        std::fs::write(dir.path().join(".gitignore"), "tests/\n").expect("write");
        let ws = Workspace::new(dir.path()).expect("ws");
        let prot = vec!["./tests/".to_owned()];
        let before = protected_digest(&ws, &prot);
        assert_eq!(before.keys().collect::<Vec<_>>(), ["tests/t.py"]);
        std::fs::write(dir.path().join("tests/t.py"), "pass").expect("write");
        assert_ne!(protected_digest(&ws, &prot), before);
        assert!(is_protected("tests/t.py", &[normalize_protected("tests")]));
        // Any spelling of the same path is the same path; the root and
        // paths outside cannot be protected.
        for spelling in ["tests", "./tests/", "tests/../tests", "src/../tests"] {
            assert_eq!(canonical_protected(&ws, spelling).as_deref(), Some("tests"));
        }
        assert_eq!(canonical_protected(&ws, "."), None);
        assert_eq!(canonical_protected(&ws, "../x"), None);
        assert!(!is_protected(
            "tests2/t.py",
            &[normalize_protected("tests")]
        ));
    }

    #[test]
    fn octopus_state_is_not_part_of_the_project() {
        let dir = tempfile::tempdir().expect("tmp");
        let ws = Workspace::new(dir.path()).expect("ws");
        let before = digest(&ws);
        std::fs::create_dir(dir.path().join(".octopus")).expect("mkdir");
        std::fs::write(dir.path().join(".octopus/octopus.db"), "x").expect("write");
        assert_eq!(digest(&ws), before);

        // Deeper down, a directory of that name is just project content.
        std::fs::create_dir_all(dir.path().join("src/.octopus")).expect("mkdir");
        std::fs::write(dir.path().join("src/.octopus/code.py"), "x").expect("write");
        assert_ne!(digest(&ws), before);
    }

    #[test]
    fn hmac_matches_rfc_4231() {
        // Test case 2.
        assert_eq!(
            hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert!(same_secret("abc", "abc"));
        assert!(!same_secret("abc", "abd"));
        assert!(!same_secret("abc", "abcd"));
    }
}
