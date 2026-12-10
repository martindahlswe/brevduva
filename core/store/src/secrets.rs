//! Stored secrets (mail passwords, app passwords, private keys), sealed with the data folder's key: AES-256-GCM, stored
//! as "v1:" + base64(iv (12) | tag (16) | ciphertext), the form NCMail's service writes (its `crypto.ts`). The same form
//! means a value moved over from PostgreSQL is stored as it is.

use aes_gcm::aead::{AeadInOut, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const PREFIX: &str = "v1:";

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum SecretError {
    /// One message for every failure: it doesn't say why (wrong key, damaged value).
    #[error("a stored secret could not be read (a different key, or a damaged value)")]
    Unreadable,
    #[error("no randomness from the system")]
    Random,
}

/// The data folder's key: 32 bytes, from `secret-key.enc` by way of the system keychain.
#[derive(Clone)]
pub struct Secrets {
    cipher: Aes256Gcm,
}

impl Secrets {
    pub fn new(key: &[u8; 32]) -> Secrets {
        Secrets { cipher: Aes256Gcm::new_from_slice(key).expect("a 32-byte key") }
    }

    /// Seals `plain` for storing.
    pub fn seal(&self, plain: &str) -> Result<String, SecretError> {
        self.seal_bound(plain, b"")
    }

    /// Opens a value sealed with [`Secrets::seal_bound`] and the same `bound_to`.
    pub fn open_bound(&self, stored: &str, bound_to: &[u8]) -> Result<String, SecretError> {
        self.open_with(stored, bound_to)
    }

    /// Seals `plain`, bound to `bound_to` (a message body to its message, say): it opens only with the same binding, so a
    /// sealed value can't be moved to another row.
    pub fn seal_bound(&self, plain: &str, bound_to: &[u8]) -> Result<String, SecretError> {
        let mut iv = [0u8; 12];
        getrandom::fill(&mut iv).map_err(|_| SecretError::Random)?;
        let mut data = plain.as_bytes().to_vec();
        let tag = self
            .cipher
            .encrypt_inout_detached(&Nonce::from(iv), bound_to, data.as_mut_slice().into())
            .map_err(|_| SecretError::Unreadable)?;
        let mut raw = Vec::with_capacity(28 + data.len());
        raw.extend_from_slice(&iv);
        raw.extend_from_slice(&tag);
        raw.extend_from_slice(&data);
        Ok(format!("{PREFIX}{}", STANDARD.encode(raw)))
    }

    /// Opens a stored value (with or without the "v1:" prefix, as NCMail reads older ones).
    pub fn open(&self, stored: &str) -> Result<String, SecretError> {
        self.open_with(stored, b"")
    }

    fn open_with(&self, stored: &str, bound_to: &[u8]) -> Result<String, SecretError> {
        let raw = STANDARD
            .decode(stored.trim().strip_prefix(PREFIX).unwrap_or(stored.trim()))
            .map_err(|_| SecretError::Unreadable)?;
        // iv and a full-length tag at least: a truncated tag would be easier to forge
        if raw.len() < 28 {
            return Err(SecretError::Unreadable);
        }
        let iv: [u8; 12] = raw[..12].try_into().unwrap();
        let tag: [u8; 16] = raw[12..28].try_into().unwrap();
        let mut data = raw[28..].to_vec();
        self.cipher
            .decrypt_inout_detached(&Nonce::from(iv), bound_to, data.as_mut_slice().into(), &Tag::from(tag))
            .map_err(|_| SecretError::Unreadable)?;
        String::from_utf8(data).map_err(|_| SecretError::Unreadable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The key NCMail's tests use (32 bytes of 7).
    const KEY: [u8; 32] = [7; 32];

    #[test]
    fn round_trip() {
        let s = Secrets::new(&KEY);
        let sealed = s.seal("hunter2 – lösenord").unwrap();
        assert!(sealed.starts_with("v1:"));
        assert_ne!(sealed, s.seal("hunter2 – lösenord").unwrap(), "a fresh iv each time");
        assert_eq!(s.open(&sealed).unwrap(), "hunter2 – lösenord");
        let bound = s.seal_bound("body", b"body:1").unwrap();
        assert_eq!(s.open_bound(&bound, b"body:1").unwrap(), "body");
        assert_eq!(s.open_bound(&bound, b"body:2"), Err(SecretError::Unreadable));
    }

    #[test]
    fn reads_what_ncmail_wrote() {
        // made by NCMail's crypto.ts encrypt() with the same key
        let from_node = "v1:/NKb3fusgi89jw4WEHJkQb4q01SQ+3YWWTzrvJ+U5tijVfwM2Vz5dM8qfopDnFe0LA==";
        assert_eq!(Secrets::new(&KEY).open(from_node).unwrap(), "hunter2 – lösenord");
        // and the same without the prefix (older values)
        assert_eq!(Secrets::new(&KEY).open(&from_node[3..]).unwrap(), "hunter2 – lösenord");
    }

    #[test]
    fn another_key_or_damage_is_one_error() {
        let sealed = Secrets::new(&KEY).seal("secret").unwrap();
        assert_eq!(Secrets::new(&[8; 32]).open(&sealed), Err(SecretError::Unreadable));
        let mut damaged = sealed.clone().into_bytes();
        let last = damaged.len() - 3;
        damaged[last] = if damaged[last] == b'A' { b'B' } else { b'A' };
        assert_eq!(Secrets::new(&KEY).open(std::str::from_utf8(&damaged).unwrap()), Err(SecretError::Unreadable));
        assert_eq!(Secrets::new(&KEY).open("v1:AAAA"), Err(SecretError::Unreadable));
        assert_eq!(Secrets::new(&KEY).open("not base64!"), Err(SecretError::Unreadable));
    }
}
