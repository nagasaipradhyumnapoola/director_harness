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
    /// Something else wrote it since it was read.
    #[error("{0} was changed by something else since it was opened")]
    Changed(String),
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
    /// Where a folder leads that holds one folder alone, and so on: the
    /// first below it that holds something else, from this one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub through: Option<String>,
}

/// The most folders one row leads through.
const DEEPEST: usize = 12;

fn through(dir: &Path) -> Option<String> {
    let mut at = dir.to_owned();
    let mut names = Vec::new();
    while names.len() < DEEPEST {
        let mut held = std::fs::read_dir(&at).ok()?;
        let (Some(Ok(one)), None) = (held.next(), held.next()) else {
            break;
        };
        // What a link leads to is not in this folder.
        let Some(name) = one.file_name().to_str().map(str::to_owned) else {
            break;
        };
        if !one.metadata().is_ok_and(|m| m.is_dir() && !m.is_symlink()) || name == ".git" {
            break;
        }
        at = one.path();
        names.push(name);
    }
    (!names.is_empty()).then(|| names.join("/"))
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
            through: (kind == "dir").then(|| through(&e.path())).flatten(),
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

/// A file of the project to read, with its size, when it is no larger than
/// `max`.
pub fn open(root: &Path, path: &str, max: u64) -> Result<(std::fs::File, u64), FileError> {
    let file = resolve(root, path)?;
    let f = std::fs::File::open(&file).map_err(|e| FileError::io(path, &e))?;
    let m = f.metadata().map_err(|e| FileError::io(path, &e))?;
    if !m.is_file() {
        return Err(FileError::Refused(format!("{path} is not a file")));
    }
    if m.len() > max {
        return Err(FileError::Refused(format!(
            "{path} is larger than {max} bytes"
        )));
    }
    Ok((f, m.len()))
}

/// Writes a file of the project whole: it is replaced only once all of it
/// is written. A file that is there is replaced only with `replace`.
pub fn write(root: &Path, path: &str, bytes: &[u8], replace: bool) -> Result<(), FileError> {
    let mut u = Upload::begin(root, path, replace)?;
    u.file()
        .write_all(bytes)
        .map_err(|e| FileError::io(path, &e))?;
    u.finish()
}

/// A file of the project being written, as it arrives: it is put in place
/// by [`Upload::finish`], and is not there at all until then. Folders it is
/// in that are not there yet are made, inside the project.
pub struct Upload {
    file: Option<std::fs::File>,
    tmp: PathBuf,
    dest: PathBuf,
    shown: String,
    keep: Option<std::fs::Permissions>,
}

impl Upload {
    pub fn begin(root: &Path, path: &str, replace: bool) -> Result<Self, FileError> {
        let name = entry_path(path)?;
        // A link of that name that leads out of the project is refused.
        resolve(root, name)?;
        if let Some((dir, _)) = name.rsplit_once('/') {
            // Checked to the deepest folder that is there; the rest is new.
            let d = resolve(root, dir)?;
            match std::fs::metadata(&d) {
                Ok(m) if !m.is_dir() => {
                    return Err(FileError::Refused(format!("{dir} is not a folder")));
                }
                Ok(_) => {}
                Err(_) => std::fs::create_dir_all(&d).map_err(|e| FileError::io(dir, &e))?,
            }
        }
        let dest = entry(root, name)?;
        // A link is not replaced by an upload: whoever wrote to it meant
        // what it points to, which may be outside the project.
        if std::fs::symlink_metadata(&dest).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(FileError::Refused(format!("{name} is a link")));
        }
        let old = std::fs::metadata(&dest).ok();
        if old.as_ref().is_some_and(std::fs::Metadata::is_dir) {
            return Err(FileError::Refused(format!("{name} is a folder")));
        }
        if old.is_some() && !replace {
            return Err(FileError::Refused(format!("{name} already exists")));
        }
        let tmp = dest.with_file_name(format!(".director-upload.{}", unique()));
        // Only a file that was not there: the repository may have a link of
        // that name, and writing would follow it out of the project.
        let file = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| FileError::io(name, &e))?;
        Ok(Self {
            file: Some(file),
            tmp,
            dest,
            shown: name.to_owned(),
            // A script stays one that can be run.
            keep: old.map(|m| m.permissions()),
        })
    }

    /// Where the bytes go.
    pub fn file(&mut self) -> &mut std::fs::File {
        self.file
            .as_mut()
            .expect("an upload is written until it is finished")
    }

    /// The path in the project, for messages.
    pub fn shown(&self) -> &str {
        &self.shown
    }

    /// Only if the file still has the content with this hash; one that is
    /// gone does not.
    pub fn finish_over(self, sha256: &str) -> Result<(), FileError> {
        let now = std::fs::read(&self.dest).ok();
        if now.is_none_or(|b| crate::sha256_bytes(&b) != sha256) {
            return Err(FileError::Changed(self.shown.clone()));
        }
        self.finish()
    }

    pub fn finish(mut self) -> Result<(), FileError> {
        let f = self.file.take().expect("finished once");
        let done = f
            .sync_all()
            .and_then(|()| match &self.keep {
                Some(p) => f.set_permissions(p.clone()),
                None => Ok(()),
            })
            .and_then(|()| {
                drop(f);
                std::fs::rename(&self.tmp, &self.dest)
            });
        done.map_err(|e| FileError::io(&self.shown, &e))
    }
}

impl Drop for Upload {
    /// One that was not finished leaves nothing behind.
    fn drop(&mut self) {
        self.file.take();
        let _ = std::fs::remove_file(&self.tmp);
    }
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
        write(root, "new/deeper/c.txt", b"c", false).expect("folders made");
        assert_eq!(read(root, "new/deeper/c.txt", 10).expect("read"), b"c");
        assert!(
            write(root, "a.txt/x", b"x", false).is_err(),
            "a file is no folder"
        );
        let u = Upload::begin(root, "gone.txt", false).expect("begin");
        drop(u);
        assert!(!root.join("gone.txt").exists());
        remove(root, "new", true).expect("removed");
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
