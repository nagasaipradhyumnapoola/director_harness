//! Workspace root and path containment.

use std::path::{Component, Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("path `{0}` is outside the workspace")]
    Escapes(String),
    #[error("workspace root `{0}` is not a directory")]
    BadRoot(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    pub fn new(root: impl AsRef<Path>) -> Result<Self, WorkspaceError> {
        let root = strip_verbatim(root.as_ref().canonicalize()?);
        if !root.is_dir() {
            return Err(WorkspaceError::BadRoot(root.display().to_string()));
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolves a model-supplied path (relative to the root, or absolute inside
    /// it). Rejects `..` escapes and symlinks that point outside the root.
    pub fn resolve(&self, raw: &str) -> Result<PathBuf, WorkspaceError> {
        let candidate = Path::new(raw);
        let joined = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            self.root.join(candidate)
        };

        // Lexical normalisation first, so targets that do not exist yet work.
        let mut normal = PathBuf::new();
        for comp in joined.components() {
            match comp {
                Component::ParentDir => {
                    if !normal.pop() {
                        return Err(WorkspaceError::Escapes(raw.to_owned()));
                    }
                }
                Component::CurDir => {}
                other => normal.push(other),
            }
        }
        if !normal.starts_with(&self.root) {
            return Err(WorkspaceError::Escapes(raw.to_owned()));
        }

        // Then check the deepest existing ancestor for symlink escapes.
        // `symlink_metadata` sees a dangling link (where `exists()` is false),
        // and canonicalising a dangling link fails, so such paths are refused
        // instead of letting a later write follow the link outside the root.
        let present = |p: &Path| std::fs::symlink_metadata(p).is_ok();
        let mut probe = normal.as_path();
        while !present(probe) {
            match probe.parent() {
                Some(p) => probe = p,
                None => break,
            }
        }
        if present(probe) {
            let real = probe
                .canonicalize()
                .map_err(|_| WorkspaceError::Escapes(raw.to_owned()))?;
            if !strip_verbatim(real).starts_with(&self.root) {
                return Err(WorkspaceError::Escapes(raw.to_owned()));
            }
        }
        Ok(normal)
    }

    /// Cheap fingerprint of the workspace contents (paths, sizes, mtimes of
    /// non-ignored files). Changes whenever a file is added, removed or
    /// modified. Used to notice edits made by external agents.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut files: Vec<(String, u64, u128)> = ignore::WalkBuilder::new(&self.root)
            .hidden(false)
            .filter_entry(|e| {
                e.file_name() != ".git" && !octopus_contracts::before::is_own_folder(e.file_name())
            })
            .build()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                let mtime = m
                    .modified()
                    .ok()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_nanos();
                Some((self.display(e.path()), m.len(), mtime))
            })
            .collect();
        files.sort_unstable();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        files.hash(&mut h);
        h.finish()
    }

    /// Path shown to the model: relative to the root, with `/` separators.
    pub fn display(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }
}

/// Strips the Windows `\\?\` prefix that `canonicalize` adds, so paths compare
/// and print normally. No-op elsewhere.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\")
            && !rest.starts_with("UNC\\")
        {
            return PathBuf::from(rest);
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn dangling_symlinks_are_refused() {
        let outer = tempfile::tempdir().expect("tmp");
        let root = outer.path().join("ws");
        std::fs::create_dir(&root).expect("mkdir");
        let ws = Workspace::new(&root).expect("ws");
        // Points outside the root at a file that does not exist yet.
        std::os::unix::fs::symlink(outer.path().join("escaped.txt"), root.join("link"))
            .expect("symlink");
        assert!(ws.resolve("link").is_err());
        assert!(ws.resolve("ok.txt").is_ok());
    }

    #[test]
    fn rejects_escapes_and_allows_new_files() {
        let dir = tempfile::tempdir().expect("tmp");
        let ws = Workspace::new(dir.path()).expect("ws");
        assert!(ws.resolve("../outside.txt").is_err());
        assert!(ws.resolve("a/../../outside.txt").is_err());
        let p = ws.resolve("src/new_file.rs").expect("inside");
        assert!(p.starts_with(ws.root()));
        assert_eq!(ws.display(&p), "src/new_file.rs");
    }

    #[test]
    fn fingerprint_changes_on_edit() {
        let dir = tempfile::tempdir().expect("tmp");
        let ws = Workspace::new(dir.path()).expect("ws");
        let before = ws.fingerprint();
        std::fs::write(dir.path().join("new.txt"), "x").expect("write");
        assert_ne!(before, ws.fingerprint());
    }

    #[test]
    fn rejects_absolute_paths_outside() {
        let dir = tempfile::tempdir().expect("tmp");
        let ws = Workspace::new(dir.path()).expect("ws");
        let outside = std::env::temp_dir().join("octopus-other");
        assert!(ws.resolve(&outside.to_string_lossy()).is_err());
    }
}
