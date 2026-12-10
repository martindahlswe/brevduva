//! brevduva-core: what Brevduva does, as plain Rust types and async functions (`Core::open(data_dir, key)`,
//! `core.accounts()`, `core.sync()`, `core.search(query)`, `core.send(draft)`, `core.events()`), with no HTTP request
//! or response anywhere in it. The adapters (adapters/http, adapters/tauri) put it in front of the UI. See "Phase 2" in
//! docs/rust-tauri-plan.md.
//!
//! No HTTP, Tauri or UI types in this crate or the ones it re-exports (`scripts/check-core.sh`).

pub use brevduva_dav as dav;
pub use brevduva_mail as mail;
pub use brevduva_nextcloud as nextcloud;
pub use brevduva_secure as secure;
pub use brevduva_sieve as sieve;
pub use brevduva_store as store;
