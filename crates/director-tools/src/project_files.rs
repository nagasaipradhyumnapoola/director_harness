//! A project's files on this computer, for the API and `director files`:
//! one implementation, so both refuse the same paths. Nothing outside the
//! project is listed, read or written, also when a link in it leads there.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

use crate::{GitState, GitStatus, Workspace, WorkspaceError};

/// A path that is refused, or that is not there. Messages name the path in
/// the project, never the folder on disk.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Missing(String),
}

impl FileError {
    fn io(shown: &str, e: &std::io::Error) -> Self {
        let m = format!("{shown}: {e}");
        match e.kind() {
            std::io::ErrorKind::NotFound => Self::Missing(m),
            _ => Self::Refused(m),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub name: String,
    /// `file`, `dir`, `link` or `other`.
    pub kind: String,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git: Option<GitState>,
}

/// A folder or file in the project: `""` or `/` is the project itself.
pub fn resolve(root: &Path, path: &str) -> Result<PathBuf, FileError> {
    // On Windows a colon names a hidden stream of a file, or a drive.
    if cfg!(windows) && path.contains(':') {
        return Err(FileError::Refused(
            "a path in the project has no colon".into(),
        ));
    }
    Workspace::new(root)
        .and_then(|w| w.resolve(path.trim_matches('/')))
        .map_err(|e| match e {
            WorkspaceError::Io(e) => FileError::io(path, &e),
            e => FileError::Refused(e.to_string()),
        })
}

/// A path in the project that something is done to, not the folder itself
/// and not git's own. Each name is a real one: no `.`, `..` or empty one.
pub fn entry_path(path: &str) -> Result<&str, FileError> {
    let path = path.trim_matches('/');
    let mut names = path.split('/');
    let bad = path.is_empty()
        || path.contains('\\')
        || path.contains('\0')
        || names.clone().any(|n| matches!(n, "" | "." | ".."))
        || names.next() == Some(".git");
    if bad {
        return Err(FileError::Refused(format!(
            "{path:?} is not something in the project that can be changed"
        )));
    }
    Ok(path)
}

/// The entry itself: a link at the end is not followed, since it is what is
/// moved or removed. Its folder must be in the project.
pub fn entry(root: &Path, path: &str) -> Result<PathBuf, FileError> {
    let path = entry_path(path)?;
    if cfg!(windows) && path.contains(':') {
        return Err(FileError::Refused(
            "a path in the project has no colon".into(),
        ));
    }
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    Ok(resolve(root, dir)?.join(name))
}

/// What a folder of the project holds, folders first, then by name as
/// people read it.
pub fn list(root: &Path, path: &str) -> Result<Vec<Entry>, FileError> {
    let dir = resolve(root, path)?;
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir).map_err(|e| FileError::io(path, &e))? {
        let e = e.map_err(|e| FileError::io(path, &e))?;
        // One that is gone by now is not an error.
        let Ok(m) = e.metadata() else { continue };
        let kind = if m.is_symlink() {
            "link"
        } else if m.is_dir() {
            "dir"
        } else if m.is_file() {
            "file"
        } else {
            "other"
        };
        out.push(Entry {
            name: e.file_name().to_string_lossy().into_owned(),
            kind: kind.to_owned(),
            size: if m.is_file() { m.len() } else { 0 },
            git: None,
        });
    }
    sort(&mut out);
    Ok(out)
}

pub fn sort<T: Named>(entries: &mut [T]) {
    entries.sort_by_cached_key(|e| {
        let name = e.name();
        (!e.is_dir(), name.to_lowercase(), name.to_owned())
    });
}

/// What [`sort`] orders by.
pub trait Named {
    fn name(&self) -> &str;
    fn is_dir(&self) -> bool;
}

impl Named for Entry {
    fn name(&self) -> &str {
        &self.name
    }
    fn is_dir(&self) -> bool {
        self.kind == "dir"
    }
}

/// Marks what git says about each entry of the folder `at`.
pub fn mark(entries: &mut [Entry], at: &str, git: &GitStatus) {
    let at = at.trim_matches('/');
    for e in entries {
        let path = if at.is_empty() || at == "." {
            e.name.clone()
        } else {
            format!("{at}/{}", e.name)
        };
        e.git = git.of(&path, e.kind == "dir");
    }
}

/// The bytes of a file of the project, when it is no larger than `max`.
pub fn read(root: &Path, path: &str, max: u64) -> Result<Vec<u8>, FileError> {
    let file = resolve(root, path)?;
    let m = std::fs::metadata(&file).map_err(|e| FileError::io(path, &e))?;
    if !m.is_file() {
        return Err(FileError::Refused(format!("{path} is not a file")));
    }
    if m.len() > max {
        return Err(FileError::Refused(format!(
            "{path} is larger than {max} bytes"
        )));
    }
    std::fs::read(&file).map_err(|e| FileError::io(path, &e))
}

/// Writes a file of the project whole: it is replaced only once all of it
/// is written. A file that is there is replaced only with `replace`.
pub fn write(root: &Path, path: &str, bytes: &[u8], replace: bool) -> Result<(), FileError> {
    let file = entry(root, path)?;
    // A link is not replaced by an upload: whoever wrote to it meant what
    // it points to, which may be outside the project.
    if std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(FileError::Refused(format!("{path} is a link")));
    }
    let old = std::fs::metadata(&file).ok();
    if old.as_ref().is_some_and(std::fs::Metadata::is_dir) {
        return Err(FileError::Refused(format!("{path} is a folder")));
    }
    if old.is_some() && !replace {
        return Err(FileError::Refused(format!("{path} already exists")));
    }
    let tmp = file.with_file_name(format!(".director-upload.{}", unique()));
    // Only a file that was not there: the repository may have a link of
    // that name, and writing would follow it out of the project.
    let mut f = std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| FileError::io(path, &e))?;
    let written = f.write_all(bytes).and_then(|()| match &old {
        // A script stays one that can be run.
        Some(m) => f.set_permissions(m.permissions()),
        None => Ok(()),
    });
    drop(f);
    let done = written.and_then(|()| std::fs::rename(&tmp, &file));
    done.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        FileError::io(path, &e)
    })
}

/// A name no other upload of this program uses now.
fn unique() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!(
        "{}.{nanos:x}.{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// Moves a file or folder to a path in the project that is not taken.
pub fn rename(root: &Path, from: &str, to: &str) -> Result<(), FileError> {
    let (a, z) = (entry_path(from)?, entry_path(to)?);
    let (from, to) = (entry(root, a)?, entry(root, z)?);
    std::fs::symlink_metadata(&from).map_err(|e| FileError::io(a, &e))?;
    // Where names ignore case, `a` to `A` is the same entry, and allowed.
    let same = cfg!(any(windows, target_os = "macos"))
        && from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase();
    if std::fs::symlink_metadata(&to).is_ok() && !same {
        return Err(FileError::Refused(format!("{z} already exists")));
    }
    std::fs::rename(&from, &to).map_err(|e| FileError::io(z, &e))
}

/// Deletes a file, a link, or with `folder` a folder with all it holds.
pub fn remove(root: &Path, path: &str, folder: bool) -> Result<(), FileError> {
    let name = entry_path(path)?;
    let e = entry(root, name)?;
    let m = std::fs::symlink_metadata(&e).map_err(|err| FileError::io(name, &err))?;
    let done = if m.is_symlink() {
        // On Windows a link to a folder is removed as a folder.
        std::fs::remove_file(&e).or_else(|_| std::fs::remove_dir(&e))
    } else if m.is_dir() {
        if !folder {
            return Err(FileError::Refused(format!("{name} is a folder")));
        }
        // It does not follow links inside: only what is in the folder goes.
        std::fs::remove_dir_all(&e)
    } else {
        std::fs::remove_file(&e)
    };
    done.map_err(|err| FileError::io(name, &err))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_in_the_project() {
        let d = tempfile::tempdir().expect("tmp");
        let root = d.path();
        write(root, "a.txt", b"one", false).expect("new");
        assert!(write(root, "a.txt", b"two", false).is_err(), "not replaced");
        write(root, "a.txt", b"two", true).expect("replaced");
        assert_eq!(read(root, "a.txt", 10).expect("read"), b"two");
        assert!(read(root, "a.txt", 1).is_err(), "too large");
        for bad in ["../x", ".git/config", "", "a/../../x"] {
            assert!(write(root, bad, b"x", true).is_err(), "{bad}");
        }
        std::fs::create_dir(root.join("dir")).expect("dir");
        let names: Vec<_> = list(root, "")
            .expect("list")
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["dir", "a.txt"], "folders first");
        rename(root, "a.txt", "dir/b.txt").expect("moved");
        assert!(matches!(
            read(root, "a.txt", 10),
            Err(FileError::Missing(_))
        ));
        assert!(remove(root, "dir", false).is_err(), "a folder needs folder");
        remove(root, "dir", true).expect("removed");
        assert!(list(root, "").expect("list").is_empty());
        // No leftover from the writes.
        assert_eq!(std::fs::read_dir(root).expect("dir").count(), 0);
    }
}
