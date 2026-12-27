//! Content-addressed immutable objects (spec §61).
//!
//! An object is a kind byte and a body. Its id is a *keyed* BLAKE3 hash of
//! both, with a random key per project: the same file in two projects gets
//! two unrelated ids, so an id never confirms a guess about content to
//! anyone who sees ids but not the key (shared or cloud storage, Phase 9).
//!
//! On disk an object is `objects/<2 hex>/<62 hex>`: a magic tag, the kind,
//! the codec (raw or Zstandard) and the payload. Writes go to a temporary
//! file that is renamed into place, so a crash leaves either the whole
//! object or nothing. Reads re-hash the content and refuse a mismatch.

use std::time::{Duration, Instant};
use std::{
    fmt,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    str::FromStr,
};

use serde::{Deserialize, Serialize};

use crate::VcsError;

const MAGIC: &[u8; 4] = b"DVO1";
const RAW: u8 = 0;
const ZSTD: u8 = 1;
/// Bodies smaller than this are stored raw: compression would not pay.
const COMPRESS_FROM: usize = 256;
/// The largest object body. Larger files are left out of versions (and
/// listed as such), and a compressed object that would expand past it is
/// refused, so a crafted bundle cannot exhaust memory.
pub const MAX_OBJECT: u64 = 4 << 30;

/// What an object holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Blob,
    Tree,
    Version,
}

impl Kind {
    const fn tag(self) -> u8 {
        match self {
            Self::Blob => b'b',
            Self::Tree => b't',
            Self::Version => b'v',
        }
    }

    fn from_tag(t: u8) -> Option<Self> {
        match t {
            b'b' => Some(Self::Blob),
            b't' => Some(Self::Tree),
            b'v' => Some(Self::Version),
            _ => None,
        }
    }
}

/// A 32-byte object id, shown as 64 hex digits.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId([u8; 32]);

impl ObjectId {
    pub fn to_hex(&self) -> String {
        let mut s = String::with_capacity(64);
        for b in self.0 {
            s.push_str(&format!("{b:02x}"));
        }
        s
    }

    /// The first 12 hex digits, for people.
    pub fn short(&self) -> String {
        self.to_hex()[..12].to_owned()
    }
}

impl fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ObjectId({})", self.short())
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl FromStr for ObjectId {
    type Err = VcsError;

    fn from_str(s: &str) -> Result<Self, VcsError> {
        let bad = || VcsError::BadId(s.to_owned());
        if s.len() != 64 {
            return Err(bad());
        }
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(s.get(i * 2..i * 2 + 2).ok_or_else(bad)?, 16)
                .map_err(|_| bad())?;
        }
        Ok(Self(out))
    }
}

impl Serialize for ObjectId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for ObjectId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// The object store of one project.
#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
    key: [u8; 32],
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print the key.
        f.debug_struct("Store").field("dir", &self.dir).finish()
    }
}

impl Store {
    /// `dir` is the `objects` folder; `key` the project's hashing key.
    pub fn new(dir: PathBuf, key: [u8; 32]) -> Self {
        Self { dir, key }
    }

    /// The id `body` of `kind` has (or would have) in this store.
    pub fn id_of(&self, kind: Kind, body: &[u8]) -> ObjectId {
        let mut h = blake3::Hasher::new_keyed(&self.key);
        h.update(&[kind.tag()]);
        h.update(body);
        ObjectId(*h.finalize().as_bytes())
    }

    fn path(&self, id: &ObjectId) -> PathBuf {
        let hex = id.to_hex();
        self.dir.join(&hex[..2]).join(&hex[2..])
    }

    pub fn contains(&self, id: &ObjectId) -> bool {
        self.path(id).is_file()
    }

    /// Stores `body` and returns its id. An object that already exists is
    /// not written again (deduplication).
    pub fn put(&self, kind: Kind, body: &[u8]) -> Result<ObjectId, VcsError> {
        if body.len() as u64 > MAX_OBJECT {
            return Err(VcsError::Invalid("object is too large to store".into()));
        }
        let id = self.id_of(kind, body);
        let path = self.path(&id);
        if path.is_file() {
            return Ok(id);
        }
        let (codec, payload) = encode(body)?;
        let mut bytes = Vec::with_capacity(payload.len() + 6);
        bytes.extend_from_slice(MAGIC);
        bytes.push(kind.tag());
        bytes.push(codec);
        bytes.extend_from_slice(&payload);
        let parent = path.parent().unwrap_or(&self.dir);
        std::fs::create_dir_all(parent)?;
        if let Err(e) = write_atomic(&path, &bytes) {
            // Another thread stored the same content first.
            if path.is_file() {
                return Ok(id);
            }
            return Err(e);
        }
        Ok(id)
    }

    /// Reads an object and checks it is what its id says.
    pub fn get(&self, id: &ObjectId) -> Result<(Kind, Vec<u8>), VcsError> {
        let bytes = match read(&self.path(id)) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(VcsError::Missing(id.to_hex()));
            }
            Err(e) => return Err(e.into()),
        };
        let (kind, body) = decode(&bytes).ok_or_else(|| VcsError::Corrupt(id.to_hex()))?;
        if self.id_of(kind, &body) != *id {
            return Err(VcsError::Corrupt(id.to_hex()));
        }
        Ok((kind, body))
    }

    /// Reads an object that must be of `kind`.
    pub fn get_kind(&self, id: &ObjectId, kind: Kind) -> Result<Vec<u8>, VcsError> {
        let (k, body) = self.get(id)?;
        if k != kind {
            return Err(VcsError::Corrupt(id.to_hex()));
        }
        Ok(body)
    }

    /// The raw file of an object, for bundles.
    pub fn raw(&self, id: &ObjectId) -> Result<Vec<u8>, VcsError> {
        Ok(read(&self.path(id))?)
    }

    /// Stores a raw object file from a bundle after checking it.
    ///
    /// The body is hashed as it is decompressed and never held in memory,
    /// and decompression stops past [`MAX_OBJECT`].
    pub fn put_raw(&self, id: &ObjectId, bytes: &[u8]) -> Result<(), VcsError> {
        let corrupt = || VcsError::Corrupt(id.to_hex());
        let (kind, codec, payload) = header(bytes).ok_or_else(corrupt)?;
        let mut h = blake3::Hasher::new_keyed(&self.key);
        h.update(&[kind.tag()]);
        match codec {
            RAW if payload.len() as u64 <= MAX_OBJECT => {
                h.update(payload);
            }
            ZSTD => {
                let d = zstd::stream::read::Decoder::new(payload).map_err(|_| corrupt())?;
                let n =
                    std::io::copy(&mut d.take(MAX_OBJECT + 1), &mut h).map_err(|_| corrupt())?;
                if n > MAX_OBJECT {
                    return Err(corrupt());
                }
            }
            _ => return Err(corrupt()),
        }
        if ObjectId(*h.finalize().as_bytes()) != *id {
            return Err(corrupt());
        }
        let path = self.path(id);
        if !path.is_file() {
            std::fs::create_dir_all(path.parent().unwrap_or(&self.dir))?;
            write_atomic(&path, bytes)?;
        }
        Ok(())
    }

    /// Every object id in the store, with the file's modification time.
    pub fn list(&self) -> Result<Vec<(ObjectId, std::time::SystemTime)>, VcsError> {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir(&self.dir) else {
            return Ok(out);
        };
        for fan in rd.flatten() {
            let prefix = fan.file_name().to_string_lossy().into_owned();
            if prefix.len() != 2 || !fan.path().is_dir() {
                continue;
            }
            for f in std::fs::read_dir(fan.path())?.flatten() {
                let name = f.file_name().to_string_lossy().into_owned();
                if let Ok(id) = format!("{prefix}{name}").parse::<ObjectId>() {
                    let mtime = f
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    out.push((id, mtime));
                }
            }
        }
        out.sort_by_key(|(id, _)| *id);
        Ok(out)
    }

    /// Deletes an object (garbage collection only).
    pub fn remove(&self, id: &ObjectId) -> Result<(), VcsError> {
        match std::fs::remove_file(self.path(id)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

fn encode(body: &[u8]) -> Result<(u8, Vec<u8>), VcsError> {
    if body.len() >= COMPRESS_FROM {
        let packed = zstd::bulk::compress(body, 3)?;
        // Keep compression only where it saves at least an eighth.
        if packed.len() + body.len() / 8 < body.len() {
            return Ok((ZSTD, packed));
        }
    }
    Ok((RAW, body.to_vec()))
}

fn header(bytes: &[u8]) -> Option<(Kind, u8, &[u8])> {
    let rest = bytes.strip_prefix(MAGIC)?;
    let (&tag, rest) = rest.split_first()?;
    let (&codec, payload) = rest.split_first()?;
    Some((Kind::from_tag(tag)?, codec, payload))
}

fn decode(bytes: &[u8]) -> Option<(Kind, Vec<u8>)> {
    let (kind, codec, payload) = header(bytes)?;
    let body = match codec {
        RAW => payload.to_vec(),
        ZSTD => {
            let mut out = Vec::new();
            zstd::stream::read::Decoder::new(payload)
                .ok()?
                .take(MAX_OBJECT + 1)
                .read_to_end(&mut out)
                .ok()?;
            if out.len() as u64 > MAX_OBJECT {
                return None;
            }
            out
        }
        _ => return None,
    };
    Some((kind, body))
}

/// Writes `bytes` to `path` through a temporary file in the same folder,
/// flushed to disk before the rename that publishes it.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), VcsError> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    // Closed first, and by a rename that a reader of the old file does not
    // hold up. What is left to clean up is nothing once it is renamed.
    let tmp = tmp.into_temp_path();
    patient(|| std::fs::rename(&tmp, path))?;
    Ok(())
}

/// Reads a file that others may be replacing right now.
pub(crate) fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    patient(|| std::fs::read(path))
}

/// How long a refusal may be only another process passing by.
const PASSING: Duration = Duration::from_secs(3);

/// Windows refuses access to a file for the moment in which another process
/// replaces or deletes it, with the error that also means "not allowed". So
/// there it is asked again for a while; elsewhere no is no.
pub(crate) fn patient<T>(mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let until = Instant::now() + PASSING;
    loop {
        match f() {
            Err(e) if cfg!(windows) && passing(&e) && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(10));
            }
            r => return r,
        }
    }
}

fn passing(e: &std::io::Error) -> bool {
    /// `ERROR_SHARING_VIOLATION`: somebody has it open.
    const IN_USE: i32 = 32;
    e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(IN_USE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn objects_round_trip_dedupe_and_detect_corruption() {
        let tmp = tempfile::tempdir().expect("tmp");
        let s = Store::new(tmp.path().join("objects"), [7; 32]);
        let big = "line of text\n".repeat(500);
        let a = s.put(Kind::Blob, big.as_bytes()).expect("put");
        assert_eq!(s.put(Kind::Blob, big.as_bytes()).expect("again"), a);
        assert_eq!(s.list().expect("list").len(), 1);
        let (k, body) = s.get(&a).expect("get");
        assert_eq!((k, body.as_slice()), (Kind::Blob, big.as_bytes()));
        // Compressed on disk.
        assert!(s.raw(&a).expect("raw").len() < big.len() / 4);
        // The kind is part of the identity.
        assert_ne!(s.id_of(Kind::Tree, big.as_bytes()), a);
        // Another key, another id: ids say nothing about content.
        let other = Store::new(tmp.path().join("o2"), [8; 32]);
        assert_ne!(other.id_of(Kind::Blob, big.as_bytes()), a);

        let small = s.put(Kind::Blob, b"hi").expect("small");
        let p = s.path(&small);
        let mut bytes = std::fs::read(&p).expect("read");
        *bytes.last_mut().expect("byte") ^= 1;
        std::fs::write(&p, bytes).expect("tamper");
        assert!(matches!(s.get(&small), Err(VcsError::Corrupt(_))));
        assert_eq!(a.to_hex().parse::<ObjectId>().expect("parse"), a);
    }
}
