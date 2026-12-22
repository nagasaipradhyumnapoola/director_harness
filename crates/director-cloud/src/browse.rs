//! What a phone needs to look at a pushed version without reading the
//! version store's own format (compressed objects): an index of the
//! version's files, and plain copies of its small text files. Both are
//! sealed with the project key like every other object (ADR-042).
//!
//! The index names each file's SHA-256, so the phone checks every copy it
//! reads against it.

use std::collections::BTreeSet;

use director_vcs::{EntryKind, Kind, ObjectId, Vcs};
use serde::{Deserialize, Serialize};

use crate::sync::CloudError;

/// The largest file a phone gets a copy of.
pub const TEXT_MAX: u64 = 512 * 1024;
/// At most this much new text is copied by one push.
pub const PUSH_TEXT_MAX: u64 = 64 * 1024 * 1024;
/// At most this many files are listed in one index.
pub const INDEX_MAX: usize = 50_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Index {
    pub version: String,
    pub parents: Vec<String>,
    pub description: String,
    pub created_at: String,
    pub files: Vec<IndexFile>,
    /// More files than [`INDEX_MAX`] were in the version.
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexFile {
    pub path: String,
    pub size: u64,
    /// The key of its copy (`t/<blob>`), when it has one.
    pub blob: String,
    pub sha256: String,
    /// A copy is there to read.
    pub text: bool,
}

/// One pushed version, ready to write: the index and the copies the cloud
/// does not have yet.
pub struct Browse {
    pub index: Index,
    pub copies: Vec<(String, Vec<u8>)>,
}

/// What to write for `version`, given the copies the cloud already has.
/// `budget` is how much new text may still be copied by this push; it is
/// lowered by what this version copies.
pub fn prepare(
    vcs: &Vcs,
    version: &ObjectId,
    have: &BTreeSet<String>,
    budget: &mut u64,
) -> Result<Browse, CloudError> {
    let v = vcs.version(version)?;
    let flat = vcs.files(version)?;
    let truncated = flat.len() > INDEX_MAX;
    let mut files = Vec::new();
    let mut copies = Vec::new();
    let mut queued = BTreeSet::new();
    for (path, f) in flat.iter().take(INDEX_MAX) {
        let blob = f.id.to_hex();
        let small = matches!(f.kind, EntryKind::File | EntryKind::Exec) && f.size <= TEXT_MAX;
        let mut text = small && (have.contains(&blob) || queued.contains(&blob));
        if small && !text && f.size <= *budget {
            let bytes = vcs.store().get_kind(&f.id, Kind::Blob)?;
            if is_text(&bytes) {
                *budget -= f.size;
                queued.insert(blob.clone());
                copies.push((blob.clone(), bytes));
                text = true;
            }
        }
        files.push(IndexFile {
            path: path.clone(),
            size: f.size,
            blob,
            sha256: f.sha256.clone(),
            text,
        });
    }
    Ok(Browse {
        index: Index {
            version: version.to_hex(),
            parents: v.parents.iter().map(ObjectId::to_hex).collect(),
            description: v.description.chars().take(500).collect(),
            created_at: v.created_at.to_rfc3339(),
            files,
            truncated,
        },
        copies,
    })
}

/// Text a phone can show: UTF-8 without NUL.
fn is_text(b: &[u8]) -> bool {
    !b.contains(&0) && std::str::from_utf8(b).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_text_is_text() {
        assert!(is_text(b"fn main() {}\n"));
        assert!(is_text("é ü 日本".as_bytes()));
        assert!(!is_text(b"\x89PNG\r\n\x1a\n\0\0"));
        assert!(!is_text(&[0xff, 0xfe, 0x41]));
    }
}
