//! The one small interface every storage adapter implements (spec §67).
//!
//! Storage holds bytes and nothing else: it cannot run agents (§66). Every
//! write can carry a condition, which is what makes synchronisation safe
//! without a server of Director's own: a cloud head moves only from the
//! version the writer last saw, a job is created once, a lease is taken
//! over only from the holder whose expiry the taker read.

use std::fmt;

use async_trait::async_trait;

/// An opaque version tag of one stored value, as the backend reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Etag(pub String);

impl fmt::Display for Etag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// When a write may happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Put {
    /// Always.
    Any,
    /// Only if nothing is stored under the key.
    IfAbsent,
    /// Only if the stored value still has this tag.
    IfMatch(Etag),
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The write's condition did not hold: someone else wrote first.
    #[error("the stored value changed since it was read")]
    Conflict,
    #[error("storage refused the credentials: {0}")]
    Unauthorized(String),
    #[error("invalid storage key {0:?}")]
    BadKey(String),
    #[error("storage I/O: {0}")]
    Io(String),
    #[error("{0}")]
    Managed(String),
    #[error("storage protocol: {0}")]
    Protocol(String),
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

#[async_trait]
pub trait ObjectStore: Send + Sync {
    /// Proves, when connecting, that the storage takes the credentials and
    /// refuses a write whose condition fails, which Push to Cloud relies
    /// on. Only storage Director does not implement itself needs this.
    async fn check(&self) -> Result<(), StoreError> {
        Ok(())
    }
    /// The value and its tag, or `None` when nothing is stored.
    async fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Etag)>, StoreError>;
    /// Writes `body` under `key` when `cond` holds, else [`StoreError::Conflict`].
    async fn put(&self, key: &str, body: Vec<u8>, cond: Put) -> Result<Etag, StoreError>;
    /// Every key that starts with `prefix`, sorted.
    async fn list(&self, prefix: &str) -> Result<Vec<String>, StoreError>;
    /// Removes `key`; removing what is not there is not an error.
    async fn delete(&self, key: &str) -> Result<(), StoreError>;
    /// For messages: "folder D:\\backup", "s3 https://...".
    fn describe(&self) -> String;
}

/// Keys are `/`-separated paths of lowercase ASCII letters, digits, `.`,
/// `_` and `-`, so every backend (a folder on any OS, S3, the relay) stores
/// them the same way and none can name a path outside its root.
pub fn check_key(key: &str) -> Result<(), StoreError> {
    let bad = || StoreError::BadKey(key.to_owned());
    if key.is_empty() || key.len() > 512 {
        return Err(bad());
    }
    for seg in key.split('/') {
        if seg.is_empty()
            || seg.ends_with('.')
            || windows_device(seg)
            || !seg
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        {
            return Err(bad());
        }
    }
    Ok(())
}

/// Names Windows reserves for devices, with or without an extension
/// (`nul`, `con.txt`, `com1`): opening one in a folder store would reach
/// the device instead of a file.
fn windows_device(seg: &str) -> bool {
    let stem = seg.split('.').next().unwrap_or(seg);
    matches!(stem, "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit())
}

/// Like [`check_key`] for a listing prefix, which may be empty or end in `/`.
pub fn check_prefix(prefix: &str) -> Result<(), StoreError> {
    let trimmed = prefix.trim_end_matches('/');
    if trimmed.is_empty() {
        return if prefix.is_empty() {
            Ok(())
        } else {
            Err(StoreError::BadKey(prefix.to_owned()))
        };
    }
    check_key(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_cannot_leave_the_root() {
        for k in ["p/x/o/ab12", "a", "a.b-c_d/e"] {
            assert!(check_key(k).is_ok(), "{k}");
        }
        for k in [
            "",
            "/a",
            "a/",
            "a//b",
            "../a",
            "a/../b",
            "A",
            "a b",
            "a\\b",
            "c:",
            "ü",
            "p/x/con",
            "p/nul.txt/y",
            "com1",
            "p/lpt9.json",
            "p/a.",
            "p/x./y",
        ] {
            assert!(check_key(k).is_err(), "{k}");
        }
        assert!(check_prefix("").is_ok());
        assert!(check_prefix("p/x/").is_ok());
        assert!(check_prefix("/").is_err());
    }
}
