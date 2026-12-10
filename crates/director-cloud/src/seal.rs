//! End-to-end encryption of everything Director stores (spec §71 step 8).
//!
//! Storage and the relay see only ciphertext and the keys values are stored
//! under. The encryption key is derived from the project's hashing key, so
//! the one secret a paired device needs is the project identity it already
//! needs to share the history. Object ids are keyed hashes and reveal
//! nothing about content without that key.
//!
//! Each value is AES-256-GCM with a random 96-bit nonce and its storage key
//! as associated data: a value copied to another key (another project's
//! head, another job) fails to open. The key comes from HKDF-SHA256. Both
//! are in every browser's WebCrypto, so the mobile web client seals and
//! opens values on the phone itself.
//!
//! Format: `DCE1 || nonce (12) || ciphertext || tag (16)`.

use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    hkdf,
};

use crate::store::StoreError;

const MAGIC: &[u8; 4] = b"DCE1";
const SALT: &[u8] = b"director cloud v1";
const INFO: &[u8] = b"value encryption";

pub struct Sealer {
    key: LessSafeKey,
}

impl std::fmt::Debug for Sealer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sealer")
    }
}

impl Sealer {
    /// From the project's hashing key (64 hex digits).
    pub fn new(project_key_hex: &str) -> Result<Self, StoreError> {
        let raw = decode_hex(project_key_hex)
            .filter(|b| b.len() == 32)
            .ok_or_else(|| StoreError::Protocol("the project key is not 32 bytes of hex".into()))?;
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, SALT).extract(&raw);
        let okm = prk
            .expand(&[INFO], &AES_256_GCM)
            .map_err(|_| StoreError::Protocol("cannot derive the encryption key".into()))?;
        let key = UnboundKey::from(okm);
        Ok(Self {
            key: LessSafeKey::new(key),
        })
    }

    pub fn seal(&self, storage_key: &str, plain: &[u8]) -> Result<Vec<u8>, StoreError> {
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(|e| StoreError::Io(e.to_string()))?;
        let mut buf = plain.to_vec();
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(storage_key.as_bytes()),
                &mut buf,
            )
            .map_err(|_| StoreError::Protocol("encryption failed".into()))?;
        let mut out = Vec::with_capacity(MAGIC.len() + nonce.len() + buf.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&buf);
        Ok(out)
    }

    /// Fails when the value was changed, sealed for another key, or sealed
    /// with another project's key.
    pub fn open(&self, storage_key: &str, sealed: &[u8]) -> Result<Vec<u8>, StoreError> {
        let bad = || {
            StoreError::Protocol(format!(
                "{storage_key}: does not decrypt; it was changed or belongs elsewhere"
            ))
        };
        if sealed.len() < MAGIC.len() + 12 + 16 || &sealed[..4] != MAGIC {
            return Err(bad());
        }
        let mut nonce = [0u8; 12];
        nonce.copy_from_slice(&sealed[4..16]);
        let mut buf = sealed[16..].to_vec();
        let plain = self
            .key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(storage_key.as_bytes()),
                &mut buf,
            )
            .map_err(|_| bad())?;
        Ok(plain.to_vec())
    }
}

pub(crate) fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    #[test]
    fn sealed_values_open_only_where_they_were_sealed() {
        let s = Sealer::new(K).expect("key");
        let c = s.seal("p/a/head", b"secret").expect("seal");
        assert!(!c.windows(6).any(|w| w == b"secret"));
        assert_eq!(s.open("p/a/head", &c).expect("open"), b"secret");
        assert!(s.open("p/b/head", &c).is_err());
        let mut tampered = c.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(s.open("p/a/head", &tampered).is_err());
        let other = Sealer::new(&K.replace('0', "1")).expect("other");
        assert!(other.open("p/a/head", &c).is_err());
        assert_ne!(c, s.seal("p/a/head", b"secret").expect("again"));
        assert!(Sealer::new("abc").is_err());
    }
}
