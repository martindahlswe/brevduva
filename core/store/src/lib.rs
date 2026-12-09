//! The store: one `brevduva.sqlite` in the data folder (WAL mode), its numbered schema migrations, and the encryption
//! of stored secrets (AES-GCM with the key from the system keychain, in the same `v1:` format NCMail's service uses).
//! Full-text search is FTS5 (trigram for headers and contacts, unicode61 for bodies). See "Storage: from PostgreSQL to
//! SQLite" in docs/rust-tauri-plan.md.
//!
//! Part of brevduva-core: no HTTP, Tauri or UI types here (`scripts/check-core.sh`).
