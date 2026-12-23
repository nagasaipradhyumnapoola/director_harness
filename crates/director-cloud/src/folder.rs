//! Storage in a folder: an external drive, a network share, a disk on a
//! home server, or the relay's own store (spec §67, "self-hosted storage",
//! "local network storage", "external drives").
//!
//! Where conditional writes hold: between processes on one machine (the
//! relay's own store, a drive several runtimes on one host share), and
//! between machines on a network share whose server enforces file locks
//! (SMB, NFSv4). A folder that a sync service copies between machines
//! (Dropbox, OneDrive, iCloud Drive, Syncthing) is not shared storage:
//! each machine writes its own copy, so two devices can both "win" a
//! condition and the service later keeps one of them. Several devices
//! working at once need the relay or an S3-compatible store instead.
//!
//! Values live under `<root>/data/<key>`. Conditional writes hold a lock
//! file (`<root>/lock`) so several processes, or machines sharing the
//! folder, see each condition hold. Values are written to a temporary name
//! and renamed, so a reader never sees half a value.

use director_contracts::managed::{self, Ability};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use async_trait::async_trait;

use crate::store::{Etag, ObjectStore, Put, StoreError, check_key, check_prefix};

#[derive(Debug, Clone)]
pub struct FolderStore {
    root: PathBuf,
}

impl FolderStore {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, StoreError> {
        managed::check(Ability::Cloud).map_err(StoreError::Managed)?;
        let root = root.into();
        std::fs::create_dir_all(root.join("data"))?;
        Ok(Self { root })
    }

    fn path(&self, key: &str) -> Result<PathBuf, StoreError> {
        check_key(key)?;
        let mut p = self.root.join("data");
        p.extend(key.split('/'));
        Ok(p)
    }
}

fn etag_of(bytes: &[u8]) -> Etag {
    Etag(blake3::hash(bytes).to_hex()[..32].to_owned())
}

/// An exclusive OS lock on `<root>/lock`, held while a conditional write
/// checks and writes. The operating system releases it when the holder
/// exits or dies, so no process ever has to guess that a lock is stale and
/// take it over (which could let two writers in at once).
struct Lock {
    _file: std::fs::File,
}

/// How long a writer waits for the lock before giving up.
const WAIT: Duration = Duration::from_secs(60);

impl Lock {
    async fn take(path: PathBuf) -> Result<Self, StoreError> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)?;
        let started = std::time::Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
                Err(std::fs::TryLockError::WouldBlock) => {
                    if started.elapsed() > WAIT {
                        return Err(StoreError::Io(format!(
                            "{} stayed locked; another process holds it",
                            path.display()
                        )));
                    }
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut nonce = [0u8; 8];
    getrandom::fill(&mut nonce).map_err(|e| StoreError::Io(e.to_string()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // `~` never appears in a key, so a listing never shows a temporary file.
    let tmp = path.with_file_name(format!(
        "{name}~{}",
        nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        StoreError::from(e)
    })
}

#[async_trait]
impl ObjectStore for FolderStore {
    async fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Etag)>, StoreError> {
        match std::fs::read(self.path(key)?) {
            Ok(b) => {
                let tag = etag_of(&b);
                Ok(Some((b, tag)))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    async fn put(&self, key: &str, body: Vec<u8>, cond: Put) -> Result<Etag, StoreError> {
        let path = self.path(key)?;
        let tag = etag_of(&body);
        if cond == Put::Any {
            write_atomic(&path, &body)?;
            return Ok(tag);
        }
        let _lock = Lock::take(self.root.join("lock")).await?;
        let current = match std::fs::read(&path) {
            Ok(b) => Some(etag_of(&b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let holds = match (&cond, &current) {
            (Put::IfAbsent, None) => true,
            (Put::IfMatch(want), Some(have)) => want == have,
            _ => false,
        };
        if !holds {
            return Err(StoreError::Conflict);
        }
        write_atomic(&path, &body)?;
        Ok(tag)
    }

    async fn list(&self, prefix: &str) -> Result<Vec<String>, StoreError> {
        check_prefix(prefix)?;
        // Walk from the deepest folder the prefix names fully.
        let dir_part = match prefix.rfind('/') {
            Some(i) => &prefix[..i],
            None => "",
        };
        let mut start = self.root.join("data");
        if !dir_part.is_empty() {
            start.extend(dir_part.split('/'));
        }
        let mut out = Vec::new();
        let mut stack = vec![(start, dir_part.to_owned())];
        while let Some((dir, rel)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let key = if rel.is_empty() {
                    name
                } else {
                    format!("{rel}/{name}")
                };
                if check_key(&key).is_err() {
                    continue;
                }
                match e.file_type() {
                    Ok(t) if t.is_dir() => {
                        if prefix.starts_with(&format!("{key}/")) || key.starts_with(prefix) {
                            stack.push((e.path(), key));
                        }
                    }
                    Ok(t) if t.is_file() && key.starts_with(prefix) => out.push(key),
                    _ => {}
                }
            }
        }
        out.sort();
        Ok(out)
    }

    async fn delete(&self, key: &str) -> Result<(), StoreError> {
        match std::fs::remove_file(self.path(key)?) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    fn describe(&self) -> String {
        format!("folder {}", self.root.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn conditions_hold_across_writers() {
        let dir = tempfile::tempdir().expect("dir");
        let s = FolderStore::new(dir.path()).expect("store");
        let t1 = s
            .put("p/a/head", b"one".to_vec(), Put::IfAbsent)
            .await
            .expect("first");
        assert!(matches!(
            s.put("p/a/head", b"two".to_vec(), Put::IfAbsent).await,
            Err(StoreError::Conflict)
        ));
        let t2 = s
            .put("p/a/head", b"two".to_vec(), Put::IfMatch(t1.clone()))
            .await
            .expect("cas");
        assert!(matches!(
            s.put("p/a/head", b"three".to_vec(), Put::IfMatch(t1)).await,
            Err(StoreError::Conflict)
        ));
        assert_eq!(
            s.get("p/a/head").await.expect("get"),
            Some((b"two".to_vec(), t2))
        );
        s.put("p/a/o/1", vec![1], Put::Any).await.expect("o1");
        s.put("p/b/o/2", vec![2], Put::Any).await.expect("o2");
        assert_eq!(
            s.list("p/a/").await.expect("list"),
            vec!["p/a/head", "p/a/o/1"]
        );
        assert_eq!(s.list("p/a/o").await.expect("list"), vec!["p/a/o/1"]);
        assert_eq!(s.list("").await.expect("all").len(), 3);
        s.delete("p/a/o/1").await.expect("del");
        s.delete("p/a/o/1").await.expect("del again");
        assert_eq!(s.get("p/a/o/1").await.expect("gone"), None);
        assert!(s.get("../x").await.is_err());
    }

    #[tokio::test]
    async fn racing_creators_get_one_winner() {
        let dir = tempfile::tempdir().expect("dir");
        let s = FolderStore::new(dir.path()).expect("store");
        let mut tasks = Vec::new();
        for i in 0..16u8 {
            let s = s.clone();
            tasks.push(tokio::spawn(async move {
                s.put("p/j/x/job", vec![i], Put::IfAbsent).await.is_ok()
            }));
        }
        let mut wins = 0;
        for t in tasks {
            if t.await.expect("join") {
                wins += 1;
            }
        }
        assert_eq!(wins, 1);
    }
}
