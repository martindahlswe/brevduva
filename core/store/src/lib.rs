//! The store: one `brevduva.sqlite` in the data folder (WAL mode), its numbered schema migrations, and the encryption
//! of stored secrets (AES-GCM with the key from the system keychain, in the same `v1:` format NCMail's service uses).
//! Full-text search is FTS5 (trigram for headers and contacts, unicode61 for bodies). See "Storage: from PostgreSQL to
//! SQLite" in docs/history/rust-tauri-plan.md.
//!
//! Part of brevduva-core: no HTTP, Tauri or UI types here (`scripts/check-core.sh`).

mod migrations;
mod secrets;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub use rusqlite;
pub use secrets::{SecretError, Secrets};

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

/// Text in the order people expect: accents and case come only after the letters, so "Åsa" sorts with "Asa", before
/// "Doc". Use it as `collate text`.
pub fn text_order(a: &str, b: &str) -> std::cmp::Ordering {
    base_fold(a).cmp(&base_fold(b)).then_with(|| a.to_lowercase().cmp(&b.to_lowercase())).then_with(|| b.cmp(a))
}

/// Text with its accents and case taken away ("Åsa" → "asa"), for comparing only the letters.
pub fn base_fold(s: &str) -> String {
    icu_normalizer::DecomposingNormalizerBorrowed::new_nfd()
        .normalize(s)
        .chars()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .flat_map(char::to_lowercase)
        .collect()
}

impl Store {
    /// Opens (or creates) `brevduva.sqlite` in `data_dir` and brings its schema up to date.
    pub fn open(data_dir: &Path) -> Result<Store, StoreError> {
        std::fs::create_dir_all(data_dir).map_err(|e| StoreError::Folder(data_dir.to_path_buf(), e))?;
        let path = data_dir.join(FILE);
        private(data_dir, &path);
        let mut conn = rusqlite::Connection::open(&path)?;
        // WAL: readers don't wait for the writer; NORMAL is safe with WAL (a power cut may lose the last commit, never
        // the file); foreign keys are off by default in SQLite
        conn.execute_batch(
            "pragma journal_mode = wal; pragma synchronous = normal; pragma foreign_keys = on; pragma busy_timeout = 5000;",
        )?;
        conn.create_collation("text", text_order)?;
        // lower() for any script (SQLite's own lowers only A to Z): search compares with it
        conn.create_scalar_function(
            "ulower",
            1,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8 | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| Ok(ctx.get::<Option<String>>(0)?.map(|s| s.to_lowercase())),
        )?;
        migrations::run(&mut conn)?;
        clear_leftovers(&conn)?;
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
    #[cfg(test)]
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

/// Keeps the data folder and the database to this user (unix): the folder 0700, the database and its -wal and -shm
/// files 0600. The database holds mail headers, contacts and the body index in plain text, and the folder sits in a
/// home folder other local users can often walk through. A new database file is made 0600 before SQLite opens it, so
/// SQLite gives its -wal and -shm files the same mode; the folders and files of an older install are tightened here
/// on each open. Best effort: a folder whose file system has no such modes (a network share) still opens, and SQLite
/// reports anything worse. Elsewhere the system's own per-user folders do this.
/// Empties two tables nothing reads any more (a later release drops them): the one Nextcloud connection from before
/// 1.5.0, which migration 32 copied into `nextcloud_links` and left behind with its sealed app password, and the
/// invitations' places from the PostgreSQL data move. A table that isn't there (a database made by a later version
/// that dropped it) is skipped.
fn clear_leftovers(conn: &rusqlite::Connection) -> Result<(), StoreError> {
    for table in ["nextcloud_link", "moved_imports"] {
        let there: bool = conn.query_row(
            "select exists (select 1 from sqlite_master where type = 'table' and name = ?1)",
            [table],
            |r| r.get(0),
        )?;
        if there {
            conn.execute(&format!("delete from {table}"), [])?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn private(data_dir: &Path, db: &Path) {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let tighten = |p: &Path, mode: u32| {
        if let Ok(m) = std::fs::metadata(p)
            && m.permissions().mode() & 0o777 & !mode != 0
        {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode));
        }
    };
    tighten(data_dir, 0o700);
    let _ = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(db);
    for f in [
        db.to_path_buf(),
        PathBuf::from(format!("{}-wal", db.display())),
        PathBuf::from(format!("{}-shm", db.display())),
    ] {
        tighten(&f, 0o600);
    }
}

#[cfg(not(unix))]
fn private(_data_dir: &Path, _db: &Path) {}

/// A new random id (a version 4 UUID).
pub fn new_id() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the system's random numbers");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// Whether `s` looks like an id from [`new_id`] (any UUID).
pub fn is_id(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() })
}

/// Now, in milliseconds since 1970 (UTC).
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// A time in milliseconds as JavaScript's `toISOString()` writes it: `2026-12-10T09:30:00.000Z`.
pub fn iso(ms: i64) -> String {
    let (days, rest) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    // days to a civil date (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let (h, mi, s, milli) = (rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60, rest % 1000);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{milli:03}Z")
}

#[cfg(test)]
mod tests {
    #[test]
    fn ids_and_times() {
        let id = new_id();
        assert!(is_id(&id) && id.as_bytes()[14] == b'4' && !is_id("1") && !is_id(&id.replace('-', "x")));
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_796_895_000_123), "2026-12-10T09:30:00.123Z");
        assert_eq!(iso(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }

    use super::*;

    #[cfg(unix)]
    fn mode(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    #[test]
    fn a_new_database_and_its_folder_are_for_this_user_only() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("Brevduva");
        let store = Store::open(&data).unwrap();
        store.set_setting("k", Some("v")).unwrap();
        assert_eq!(mode(&data), 0o700);
        for f in [FILE, "brevduva.sqlite-wal", "brevduva.sqlite-shm"] {
            assert_eq!(mode(&data.join(f)), 0o600, "{f}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_older_install_readable_by_others_is_tightened_on_open() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("Brevduva");
        drop(Store::open(&data).unwrap());
        let open = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        open(&data, 0o755);
        open(&data.join(FILE), 0o644);
        std::fs::write(data.join("brevduva.sqlite-wal"), b"").unwrap();
        open(&data.join("brevduva.sqlite-wal"), 0o644);
        let store = Store::open(&data).unwrap();
        assert_eq!(mode(&data), 0o700);
        assert_eq!(mode(&data.join(FILE)), 0o600);
        assert_eq!(mode(&data.join("brevduva.sqlite-wal")), 0o600);
        drop(store);
    }

    /// The database runs on at least the SQLite Brevduva 1.6.3 brought in (built into the app, rusqlite's "bundled"):
    /// an older one has known security problems.
    #[test]
    fn the_sqlite_in_use_is_recent() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("Brevduva")).unwrap();
        let used: String = store.with(|c| c.query_row("select sqlite_version()", [], |r| r.get(0))).unwrap();
        assert_eq!(used, rusqlite::version());
        assert!(rusqlite::version_number() >= 3_055_000, "SQLite {used}");
    }

    #[test]
    fn text_sorts_accents_with_their_letters() {
        let mut v = vec!["Doc", "Åsa", "asa", "Zed", "Émile", "bo"];
        v.sort_by(|a, b| text_order(a, b));
        assert_eq!(v, ["asa", "Åsa", "bo", "Doc", "Émile", "Zed"]);
    }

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
    fn the_old_nextcloud_password_and_moved_imports_are_cleared_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .with(|c| {
                c.execute_batch(
                    "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                       smtp_security, smtp_username, smtp_password_enc, created_at) values ('a', 'A', 'a@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 1);
                     insert into nextcloud_link (id, base_url, username, password_enc) values (1, 'https://cloud.example.com', 'me', 'sealed');
                     insert into nextcloud_links (id, base_url, username, password_enc) values ('n1', 'https://cloud.example.com', 'me', 'sealed');
                     insert into moved_imports (account_id, uid, folder_path, uidvalidity, msg_uid, header) values ('a', 'e1', 'INBOX', 7, 40, '<one@x>');",
                )
            })
            .unwrap();
        store.set_setting("nextcloud_url", Some("https://cloud.example.com")).unwrap();
        drop(store);
        let count = |s: &Store, table: &str| -> i64 {
            s.with(|c| c.query_row(&format!("select count(*) from {table}"), [], |r| r.get(0))).unwrap()
        };
        // opening twice is fine: the second finds them empty already
        for _ in 0..2 {
            let store = Store::open(dir.path()).unwrap();
            // the tables stay (a later release drops them), empty
            assert_eq!(count(&store, "nextcloud_link"), 0);
            assert_eq!(count(&store, "moved_imports"), 0);
            let kept: (String, String, String, String) = store
                .with(|c| {
                    c.query_row("select id, base_url, username, password_enc from nextcloud_links", [], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })
                })
                .unwrap();
            assert_eq!(kept, ("n1".into(), "https://cloud.example.com".into(), "me".into(), "sealed".into()));
            assert_eq!(count(&store, "accounts"), 1);
            assert_eq!(store.setting("nextcloud_url").unwrap().as_deref(), Some("https://cloud.example.com"));
            assert_eq!(store.schema_version().unwrap(), migrations::latest());
        }
    }

    #[test]
    fn a_missing_old_table_does_not_stop_the_open() {
        let dir = tempfile::tempdir().unwrap();
        drop(Store::open(dir.path()).unwrap());
        let c = rusqlite::Connection::open(dir.path().join(FILE)).unwrap();
        c.execute_batch("drop table nextcloud_link; drop table moved_imports;").unwrap();
        drop(c);
        drop(Store::open(dir.path()).unwrap());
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
