//! The store: one `brevduva.sqlite` in the data folder (WAL mode), its numbered schema migrations, and the encryption
//! of stored secrets (AES-GCM with the key from the system keychain, in the same `v1:` format NCMail's service uses).
//! Full-text search is FTS5 (trigram for headers and contacts, unicode61 for bodies). See "Storage: from PostgreSQL to
//! SQLite" in docs/rust-tauri-plan.md.
//!
//! Part of brevduva-core: no HTTP, Tauri or UI types here (`scripts/check-core.sh`).

mod migrations;
mod secrets;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub use rusqlite;
pub use secrets::{Secrets, SecretError};

/// The database's file in the data folder.
pub const FILE: &str = "brevduva.sqlite";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(
        "the database was made by a newer Brevduva (schema {found}, this one knows up to {known}): update Brevduva"
    )]
    Newer { found: i64, known: i64 },
    #[error("the data folder {0}: {1}")]
    Folder(PathBuf, std::io::Error),
}

/// The open database. Cheap to clone; one connection, used by one caller at a time (SQLite writes one at a time anyway,
/// and a desktop app's reads are small). Blocking: the core calls it from `spawn_blocking`.
#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<rusqlite::Connection>>,
    path: PathBuf,
}

impl Store {
    /// Opens (or creates) `brevduva.sqlite` in `data_dir` and brings its schema up to date.
    pub fn open(data_dir: &Path) -> Result<Store, StoreError> {
        std::fs::create_dir_all(data_dir).map_err(|e| StoreError::Folder(data_dir.to_path_buf(), e))?;
        let path = data_dir.join(FILE);
        let mut conn = rusqlite::Connection::open(&path)?;
        // WAL: readers don't wait for the writer; NORMAL is safe with WAL (a power cut may lose the last commit, never
        // the file); foreign keys are off by default in SQLite
        conn.execute_batch(
            "pragma journal_mode = wal; pragma synchronous = normal; pragma foreign_keys = on; pragma busy_timeout = 5000;",
        )?;
        migrations::run(&mut conn)?;
        Ok(Store { conn: Arc::new(Mutex::new(conn)), path })
    }

    /// Runs `f` with the connection (blocking).
    pub fn with<R>(&self, f: impl FnOnce(&mut rusqlite::Connection) -> R) -> R {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut conn)
    }

    /// Where the database is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The schema version (the number of migrations applied).
    pub fn schema_version(&self) -> Result<i64, StoreError> {
        Ok(self.with(|c| c.pragma_query_value(None, "user_version", |r| r.get(0)))?)
    }

    /// A setting (the `settings` table: the desktop app's own, such as the Nextcloud address).
    pub fn setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self.with(|c| c.query_row("select value from settings where key = ?1", [key], |r| r.get(0)).optional())?)
    }

    /// Sets a setting, or removes it with `None`.
    pub fn set_setting(&self, key: &str, value: Option<&str>) -> Result<(), StoreError> {
        self.with(|c| match value {
            Some(v) => c.execute(
                "insert into settings (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value",
                [key, v],
            ),
            None => c.execute("delete from settings where key = ?1", [key]),
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_migrates_once_and_keeps_settings() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.schema_version().unwrap(), migrations::latest());
        let mode: String = store.with(|c| c.pragma_query_value(None, "journal_mode", |r| r.get(0))).unwrap();
        assert_eq!(mode, "wal");
        store.set_setting("nextcloud_url", Some("https://cloud.example.com")).unwrap();
        drop(store);
        // a second start finds the schema current and the setting kept
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.schema_version().unwrap(), migrations::latest());
        assert_eq!(store.setting("nextcloud_url").unwrap().as_deref(), Some("https://cloud.example.com"));
        store.set_setting("nextcloud_url", None).unwrap();
        assert_eq!(store.setting("nextcloud_url").unwrap(), None);
    }

    #[test]
    fn a_newer_schema_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        drop(Store::open(dir.path()).unwrap());
        let c = rusqlite::Connection::open(dir.path().join(FILE)).unwrap();
        c.pragma_update(None, "user_version", migrations::latest() + 1).unwrap();
        drop(c);
        assert!(matches!(Store::open(dir.path()), Err(StoreError::Newer { .. })));
    }
}
