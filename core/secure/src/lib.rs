//! Signing and encryption: OpenPGP and S/MIME keys, signing, encrypting, decrypting and verifying, and which
//! certificates are trusted (imported, kept from a signed message, or in the system's own store).
//!
//! Part of brevduva-core: no HTTP, Tauri or UI types here (`scripts/check-core.sh`).

pub mod autocrypt;
pub mod der;
pub mod keys;
#[cfg(target_os = "macos")]
pub mod mactrust;
pub mod mime;
pub mod pgp;
pub mod smime;
pub mod types;
pub mod wkd;
pub mod x509;
