//! Branches, HEAD, labels and pins: the only mutable metadata (spec §60:
//! versions themselves never change). One small document, replaced
//! atomically under a lock, so a reader never sees half an update and two
//! writers never interleave.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write as _,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

use crate::{VcsError, store::ObjectId};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Head {
    /// On a branch (which may not have a version yet).
    Branch(String),
    /// On a version that no branch names.
    Detached(ObjectId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refs {
    pub head: Head,
    #[serde(default)]
    pub branches: BTreeMap<String, ObjectId>,
    /// A person's name for a version ("rename version", spec §64).
    #[serde(default)]
    pub labels: BTreeMap<ObjectId, String>,
    /// Kept by garbage collection whatever the retention policy.
    #[serde(default)]
    pub pins: BTreeSet<ObjectId>,
}

impl Default for Refs {
    fn default() -> Self {
        Self {
            head: Head::Branch("main".to_owned()),
            branches: BTreeMap::new(),
            labels: BTreeMap::new(),
            pins: BTreeSet::new(),
        }
    }
}

impl Refs {
    pub fn load(path: &Path) -> Result<Self, VcsError> {
        match crate::store::read(path) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), VcsError> {
        crate::store::write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }

    /// The version HEAD points at, if any.
    pub fn head_version(&self) -> Option<ObjectId> {
        match &self.head {
            Head::Branch(b) => self.branches.get(b).copied(),
            Head::Detached(id) => Some(*id),
        }
    }

    pub fn branch(&self) -> Option<&str> {
        match &self.head {
            Head::Branch(b) => Some(b),
            Head::Detached(_) => None,
        }
    }

    /// Moves HEAD (its branch, or the detached pointer) to `id`.
    pub fn advance(&mut self, id: ObjectId) {
        match &self.head {
            Head::Branch(b) => {
                self.branches.insert(b.clone(), id);
            }
            Head::Detached(_) => self.head = Head::Detached(id),
        }
    }
}

/// A branch name people can type and the store can hold.
pub fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with('/')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
        && name != "HEAD"
}

/// An exclusive lock on the version store, held while publishing.
#[derive(Debug)]
pub struct Lock {
    path: PathBuf,
}

/// A lock older than this belongs to a process that died.
const STALE: Duration = Duration::from_secs(600);

impl Lock {
    pub fn acquire(path: &Path) -> Result<Self, VcsError> {
        let deadline = SystemTime::now() + Duration::from_secs(10);
        loop {
            // One that is just being let go is refused for a moment.
            match crate::store::patient(|| {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
            }) {
                Ok(mut f) => {
                    let _ = writeln!(f, "{}", std::process::id());
                    return Ok(Self {
                        path: path.to_path_buf(),
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let age = std::fs::metadata(path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| SystemTime::now().duration_since(t).ok());
                    if age.is_some_and(|a| a > STALE) {
                        let _ = std::fs::remove_file(path);
                        continue;
                    }
                    if SystemTime::now() > deadline {
                        return Err(VcsError::Locked(path.display().to_string()));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_names() {
        for ok in ["main", "feature/x", "fix-1.2", "a_b"] {
            assert!(valid_branch(ok), "{ok}");
        }
        for bad in ["", "-x", "a..b", "x/", "a b", "HEAD", "/a", "ä"] {
            assert!(!valid_branch(bad), "{bad}");
        }
    }

    #[test]
    fn a_second_lock_waits_for_the_first() {
        let tmp = tempfile::tempdir().expect("tmp");
        let p = tmp.path().join("lock");
        let first = Lock::acquire(&p).expect("first");
        let p2 = p.clone();
        let t = std::thread::spawn(move || Lock::acquire(&p2).map(drop));
        std::thread::sleep(Duration::from_millis(200));
        drop(first);
        t.join().expect("join").expect("second");
    }
}
