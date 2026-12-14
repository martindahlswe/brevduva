//! Moving data over: from the PostgreSQL database to SQLite (the user's data required, caches best effort), and the
//! Electron app's profile and keychain key. See "Moving data from PostgreSQL to SQLite" in docs/rust-tauri-plan.md.
//!
//! The first start of 1.0 finds `postgres/` in the data folder. It starts that database one last time, read-only and
//! reachable only from here, copies the user's data (accounts, identities, settings, keys, calendars and contacts
//! connections, what waits to be sent) into a new SQLite store, and then renames `postgres/` to `postgres-before-1.0/`.
//! Mail, contacts and calendar contents are not copied: they sync again from their servers. Ids are kept, and stored
//! secrets move as they are (the key is the same), so nothing is decrypted on the way. Each account's folder list is
//! copied without its sync state, so what points at a folder (offline changes, snoozes) still does; message ids start
//! afresh, so an imported invitation keeps where its mail was on the server and finds it again after the sync.

pub mod pg;
pub mod safestorage;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use brevduva_store::rusqlite::{self, types::Value as Sql};
use brevduva_store::{FILE, Store};
use serde_json::Value;

pub use pg::{Conn, PgError, Target};

/// The SQLite setting that records the move (when it was done).
pub const MOVED: &str = "moved_from_postgres";
const OLD: &str = "postgres";
const KEPT: &str = "postgres-before-1.0";
/// When the move finished, in milliseconds: from then, `KEPT` is kept for `KEEP_FOR_DAYS`.
pub const MOVED_MS: &str = "moved_from_postgres_ms";
/// How long the old database is kept after the move, for going back to 0.12.
pub const KEEP_FOR_DAYS: i64 = 90;
const WORK: &str = "moving";

#[derive(Debug, thiserror::Error)]
pub enum MoveError {
    #[error(transparent)]
    Pg(#[from] PgError),
    #[error(transparent)]
    Store(#[from] brevduva_store::StoreError),
    #[error("could not write the new storage: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}: {1}")]
    Io(String, std::io::Error),
    #[error("the old database did not start: {0}")]
    Start(String),
    #[error("a row of {0} could not be copied: {1}")]
    Row(&'static str, String),
}

fn io(what: impl Into<String>) -> impl FnOnce(std::io::Error) -> MoveError {
    let what = what.into();
    move |e| MoveError::Io(what, e)
}

/// What the data folder needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// No old database: nothing to move.
    Nothing,
    /// An old database and no new storage: move.
    Move,
    /// Moved, but `postgres/` wasn't renamed yet (the app stopped in between): only rename it.
    Finish,
    /// An old database and new storage that didn't come from it: left alone, for the user to decide.
    Both,
}

/// What the data folder needs, looking at it.
pub fn state(data: &Path) -> State {
    if !data.join(OLD).join("PG_VERSION").exists() {
        return State::Nothing;
    }
    if !data.join(FILE).exists() {
        return State::Move;
    }
    match Store::open(data).and_then(|s| s.setting(MOVED)) {
        Ok(Some(_)) => State::Finish,
        _ => State::Both,
    }
}

/// What was copied: rows per table, and what was left behind on purpose (said in words, for the log).
#[derive(Debug, Default)]
pub struct Report {
    pub copied: Vec<(&'static str, usize)>,
    pub notes: Vec<String>,
}

impl Report {
    pub fn rows(&self, table: &str) -> usize {
        self.copied.iter().find(|(t, _)| *t == table).map_or(0, |(_, n)| *n)
    }
}

/// One table: where it goes, and the query that reads it from the old database as that table's columns, one JSON
/// object per row (times as milliseconds, arrays and JSON as JSON, binary as base64 in the columns named in `blobs`).
struct Copy {
    table: &'static str,
    sql: String,
    blobs: &'static [&'static str],
}

/// A time as milliseconds, cut as JavaScript's Date cuts PostgreSQL's microseconds (not rounded).
fn ms(col: &str) -> String {
    format!("floor(extract(epoch from {col}) * 1000)::bigint as {}", col.rsplit('.').next().unwrap_or(col))
}

/// The tables, in an order that keeps every reference valid. The desktop app's user is the owner "".
fn copies() -> Vec<Copy> {
    let mine = "(select id from accounts where owner = '')";
    let c = |table, sql: String, blobs| Copy { table, sql, blobs };
    vec![
        c("settings", "select key, value from desktop_settings".into(), &[]),
        c("prefs", "select 1 as id, notify_new_mail, read_receipts from user_prefs where owner = ''".into(), &[]),
        c(
            "accounts",
            format!(
                "select id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, sync_months, index_bodies, supports_acl, {}
                 from accounts where owner = '' order by created_at",
                ms("created_at")
            ),
            &[],
        ),
        c(
            "identities",
            format!(
                "select id, account_id, name, email, is_default, signature_html, signature_is_html, signature_text, reply_to, {}
                 from identities where account_id in {mine} order by created_at",
                ms("created_at")
            ),
            &[],
        ),
        c(
            "folders",
            format!("select id, account_id, path, name, delimiter, special_use, selectable, namespace, shared_owner, rights from folders where account_id in {mine} order by id"),
            &[],
        ),
        c("labels", format!("select account_id, slug, name, color from labels where account_id in {mine}"), &[]),
        c("saved_searches", format!("select id, account_id, name, query, {} from saved_searches where account_id in {mine} order by id", ms("created_at")), &[]),
        c("sieve_settings", format!("select account_id, host, port, security, username, password_enc from sieve_settings where account_id in {mine}"), &[]),
        c(
            "crypto_keys",
            format!(
                "select id, account_id, kind, has_private, to_json(emails)::text as emails, name, fingerprint, to_json(key_ids)::text as key_ids,
                   {}, {}, can_sign, can_encrypt, public_data, private_enc, info::text as info, from_message, {}
                 from crypto_keys where account_id in {mine} order by created_at",
                ms("not_before"),
                ms("not_after"),
                ms("created_at")
            ),
            &[],
        ),
        c("templates", format!("select id, name, subject, html, {} from templates where owner = '' order by created_at", ms("created_at")), &[]),
        c("image_senders", "select sender from image_senders where owner = ''".into(), &[]),
        c("nextcloud_link", "select 1 as id, base_url, username, password_enc from nextcloud_links where owner = ''".into(), &[]),
        c(
            "dav_accounts",
            format!(
                "select id, name, base_url, username, password_enc, use_nextcloud, calendar_home, addressbook_home, {} from dav_accounts where owner = '' order by created_at",
                ms("created_at")
            ),
            &[],
        ),
        // settings, not contents: never synced here, so they sync again
        c(
            "dav_collections",
            "select c.id, c.dav_account_id, c.kind, c.url, c.name, c.color, c.enabled, c.read_only, c.last_error
             from dav_collections c join dav_accounts a on a.id = c.dav_account_id where a.owner = ''"
                .into(),
            &[],
        ),
        c(
            "calendar_links",
            format!(
                "select account_id, collection_id, auto_import, base_url, username, password_enc, calendar_href, calendar_name, use_connection, {}
                 from calendar_links where account_id in {mine}",
                ms("created_at")
            ),
            &[],
        ),
        // the message ids start afresh: the import keeps where its mail was (moved_imports)
        c(
            "calendar_imports",
            format!(
                "select account_id, uid, recurrence_id, sequence, href, status, null::bigint as message_id, {}, answer from calendar_imports where account_id in {mine}",
                ms("imported_at")
            ),
            &[],
        ),
        c(
            "moved_imports",
            format!(
                "select i.account_id, i.uid, i.recurrence_id, f.path as folder_path, f.uidvalidity, m.uid as msg_uid, m.message_id as header
                 from calendar_imports i join messages m on m.id = i.message_id join folders f on f.id = m.folder_id where i.account_id in {mine}"
            ),
            &[],
        ),
        c(
            "outbox",
            format!(
                "select id, account_id, from_addr, to_json(to_addrs)::text as to_addrs, subject, encode(raw, 'base64') as raw, copies::text as copies,
                   {}, status, error, draft_uid, {}, {} from outbox where account_id in {mine} order by id",
                ms("send_at"),
                ms("claimed_at"),
                ms("created_at")
            ),
            &["raw"],
        ),
        // a change to a message that was itself moved while offline (its UID below zero) needs that message's new place,
        // which only the old mirror knew: those are left (see the notes)
        c(
            "pending_changes",
            format!(
                "select id, account_id, null::bigint as message_id, folder_id, uid, action, to_json(add_flags)::text as add_flags,
                   to_json(remove_flags)::text as remove_flags, dest_folder_id, attempts, last_error, {}
                 from pending_changes where account_id in {mine} and uid >= 0 order by id",
                ms("created_at")
            ),
            &[],
        ),
        c("pending_failures", format!("select account_id, action, error, {} from pending_failures where account_id in {mine}", ms("at")), &[]),
        c(
            "pending_dav_changes",
            format!(
                "select p.id, p.collection_id, p.url, p.kind, encode(p.sealed, 'base64') as sealed, p.base_etag, {}
                 from pending_dav_changes p join dav_collections c on c.id = p.collection_id join dav_accounts a on a.id = c.dav_account_id
                 where a.owner = '' order by p.id",
                ms("p.created_at")
            ),
            &["sealed"],
        ),
        c(
            "pending_dav_failures",
            format!(
                "select f.collection_id, f.error, {} from pending_dav_failures f join dav_collections c on c.id = f.collection_id
                 join dav_accounts a on a.id = c.dav_account_id where a.owner = ''",
                ms("f.at")
            ),
            &[],
        ),
        c(
            "snoozes",
            format!("select id, account_id, dest_folder_id, dest_path, dest_uid, return_path, {} from snoozes where account_id in {mine} order by id", ms("until")),
            &[],
        ),
    ]
}

/// A JSON value as the SQLite column takes it.
fn sql_value(v: &Value, blob: bool) -> Result<Sql, String> {
    Ok(match v {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Sql::Integer(i),
            None => Sql::Real(n.as_f64().unwrap_or_default()),
        },
        Value::String(s) if blob => Sql::Blob(STANDARD.decode(s.replace(['\n', '\r'], "")).map_err(|e| e.to_string())?),
        Value::String(s) => Sql::Text(s.clone()),
        other => Sql::Text(other.to_string()),
    })
}

/// NCMail 0.11.3's tables and columns, without indexes: see the file's own header.
const LAYOUT_0_11_3: &str = include_str!("ncmail-0.11.3-schema.sql");

/// Starts a transaction that gives the old database 0.11.3's tables and columns, for reading; the caller rolls it back.
/// False (and no transaction) when that fails: the move then reads the database as it is, a missing table as empty.
fn layout_of_0_11_3(conn: &mut Conn, report: &mut Report) -> bool {
    if let Err(e) = conn.query("begin read write") {
        report.notes.push(format!("read as it is, without 0.11.3's tables: {e}"));
        return false;
    }
    match conn.query(LAYOUT_0_11_3) {
        Ok(_) => true,
        Err(e) => {
            let _ = conn.query("rollback");
            report.notes.push(format!("read as it is, without 0.11.3's tables: {e}"));
            false
        }
    }
}

/// PostgreSQL's "undefined_table" (42P01): the query names a table this database never had.
fn no_table(e: &PgError) -> bool {
    matches!(e, PgError::Server(m) if m.ends_with("(42P01)"))
}

/// Reads the user's data from the old database into a new store in `into` (a folder; the store is made there).
pub fn copy(conn: &mut Conn, into: &Path, progress: &dyn Fn(&str)) -> Result<Report, MoveError> {
    let store = Store::open(into)?;
    let mut report = Report::default();
    // read everything first: the old database is only read, and the new store is written in one go
    let mut read: Vec<(&Copy, Vec<serde_json::Map<String, Value>>)> = Vec::new();
    // an older 0.x has fewer tables and columns than the ones read here: within a transaction that's rolled back, the old
    // database gets 0.11.3's (ncmail-0.11.3-schema.sql), so what it lacks reads as empty and nothing is written to it
    let upgraded = layout_of_0_11_3(conn, &mut report);
    let copies = copies();
    for c in &copies {
        progress(&format!("reading {}", c.table));
        // the 0.12 desktop app makes desktop_settings when it starts: a folder it never opened has none (no settings)
        if c.table == "settings" && conn.query("select to_regclass('desktop_settings') is null")?.first().and_then(|r| r.first().cloned().flatten()).as_deref() == Some("t") {
            read.push((c, Vec::new()));
            continue;
        }
        // a table an older 0.x never made (or a table this one reads joins) holds nothing to copy: an empty copy, not a
        // failed move
        let rows = match conn.query(&format!("select row_to_json(t)::text from ({}) t", c.sql)) {
            Err(e) if no_table(&e) => {
                report.notes.push(format!("nothing to copy for {}: the old database has no such table ({e})", c.table));
                read.push((c, Vec::new()));
                continue;
            }
            r => r?,
        };
        let mut objs = Vec::with_capacity(rows.len());
        for r in rows {
            let text = r.into_iter().next().flatten().unwrap_or_default();
            match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(o)) => objs.push(o),
                _ => return Err(MoveError::Row(c.table, "not a row".into())),
            }
        }
        read.push((c, objs));
    }
    for (what, sql, why) in [
        ("invitations waiting to be added", "select count(*) from invite_queue where account_id in (select id from accounts where owner = '')", "the first sync queues the last two weeks' again"),
        ("offline changes to messages moved while offline", "select count(*) from pending_changes where uid < 0 and account_id in (select id from accounts where owner = '')", "their messages' new places were only in the old mirror"),
        ("server presets (Nextcloud only)", "select count(*) from mail_server_config", "the desktop app has none"),
        ("accounts of other users", "select count(*) from accounts where owner <> ''", "a desktop data folder has only its own user"),
    ] {
        // only counted for the report: a table an older 0.x never made has nothing in it
        let rows = match conn.query(sql) {
            Err(e) if no_table(&e) => continue,
            r => r?,
        };
        let n: i64 = rows.first().and_then(|r| r.first().cloned().flatten()).and_then(|v| v.parse().ok()).unwrap_or(0);
        if n > 0 {
            report.notes.push(format!("not copied: {n} {what} ({why})"));
        }
    }
    if upgraded {
        conn.query("rollback")?;
    }
    progress("writing the new storage");
    store.with(|db| -> Result<(), MoveError> {
        let tx = db.transaction()?;
        for (c, rows) in &read {
            for o in rows {
                let cols: Vec<&String> = o.keys().collect();
                let marks = vec!["?"; cols.len()].join(", ");
                let names = cols.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(", ");
                let mut values = Vec::with_capacity(cols.len());
                for k in &cols {
                    values.push(sql_value(&o[k.as_str()], c.blobs.contains(&k.as_str())).map_err(|e| MoveError::Row(c.table, e))?);
                }
                // settings and prefs may hold the new store's own first values
                let verb = if matches!(c.table, "settings" | "prefs") { "insert or replace" } else { "insert" };
                tx.execute(&format!("{verb} into {} ({names}) values ({marks})", c.table), rusqlite::params_from_iter(values))
                    .map_err(|e| MoveError::Row(c.table, e.to_string()))?;
            }
            report.copied.push((c.table, rows.len()));
        }
        let now = chrono_free_iso();
        tx.execute("insert or replace into settings (key, value) values (?1, ?2)", [MOVED, now.as_str()])?;
        tx.execute("insert or replace into settings (key, value) values (?1, ?2)", [MOVED_MS, brevduva_store::now_ms().to_string().as_str()])?;
        tx.commit()?;
        Ok(())
    })?;
    // written out in full, so the file can be moved on its own
    store.with(|db| db.execute_batch("pragma wal_checkpoint(truncate)"))?;
    Ok(report)
}

/// The time now as ISO 8601 (UTC), without a date library.
fn chrono_free_iso() -> String {
    brevduva_store::iso(brevduva_store::now_ms())
}

/// The old database, started for the move.
/// A new folder in `parent` that only this user can open, under a random name (after `prefix`), for files that must
/// not be swapped or read by anyone else. The temp folder may be shared by every user (Linux): an existing folder or
/// link of that name is never used, as someone else may have put it there, and the folder is made with its mode in one
/// step, so it is never open to others in between.
pub fn fresh_private_dir(parent: &Path, prefix: &str) -> std::io::Result<PathBuf> {
    let mut last = None;
    for _ in 0..8 {
        let mut b = [0u8; 6];
        getrandom::fill(&mut b).map_err(|e| std::io::Error::other(e.to_string()))?;
        let name: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let dir = parent.join(format!("{prefix}{name}"));
        match make_private_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no free name")))
}

/// Makes `dir` (0700 on unix), failing if anything is there already.
fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
}

struct OldServer {
    bin: PathBuf,
    pgdata: PathBuf,
    child: Option<Child>,
    sock_dir: Option<PathBuf>,
}

fn exe(bin: &Path, name: &str) -> PathBuf {
    bin.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_string() })
}

impl OldServer {
    /// Starts it read-only, reachable only from here: (server, where it listens, its password).
    fn start(bin: &Path, data: &Path, log: &Path) -> Result<(OldServer, Target, Option<String>), MoveError> {
        let pgdata = data.join(OLD);
        let pg_ctl = exe(bin, "pg_ctl");
        // a server left running by the old app is stopped first
        if Command::new(&pg_ctl).args(["status", "-D"]).arg(&pgdata).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) {
            let _ = Command::new(&pg_ctl).args(["stop", "-m", "fast", "-w", "-t", "30", "-D"]).arg(&pgdata).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
        let settings = ["-c", "default_transaction_read_only=on", "-c", "logging_collector=off", "-c", "max_connections=5"];
        #[cfg(unix)]
        {
            let _ = (&settings, &pg_ctl);
            let sock_dir = fresh_private_dir(&std::env::temp_dir(), "bd-move-").map_err(io("making the socket folder"))?;
            let log_file = std::fs::File::create(log).map_err(io("making the log"))?;
            let child = Command::new(exe(bin, "postgres"))
                .arg("-D")
                .arg(&pgdata)
                .args(["-p", "5432", "-c", "listen_addresses="])
                .arg("-c")
                .arg(format!("unix_socket_directories={}", sock_dir.display()))
                .args(settings)
                .stdin(Stdio::null())
                .stdout(log_file.try_clone().map_err(io("making the log"))?)
                .stderr(log_file)
                .spawn()
                .map_err(|e| MoveError::Start(format!("{} ({e})", exe(bin, "postgres").display())))?;
            let server = OldServer { bin: bin.to_path_buf(), pgdata, child: Some(child), sock_dir: Some(sock_dir.clone()) };
            Ok((server, Target::Unix(sock_dir.join(".s.PGSQL.5432")), None))
        }
        #[cfg(not(unix))]
        {
            let password = std::fs::read_to_string(data.join("postgres-password")).map_err(io("reading the old database's password"))?.trim().to_string();
            let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(io("finding a free port"))?.port();
            let opts = format!("-p {port} -c listen_addresses=127.0.0.1 {}", settings.join(" "));
            let ok = Command::new(&pg_ctl).args(["start", "-w", "-t", "60", "-D"]).arg(&pgdata).arg("-l").arg(log).args(["-o", &opts]).status().is_ok_and(|s| s.success());
            if !ok {
                return Err(MoveError::Start(std::fs::read_to_string(log).unwrap_or_default().chars().rev().take(2000).collect::<Vec<_>>().into_iter().rev().collect()));
            }
            let server = OldServer { bin: bin.to_path_buf(), pgdata, child: None, sock_dir: None };
            Ok((server, Target::Tcp { host: "127.0.0.1".into(), port }, Some(password)))
        }
    }

    fn stop(mut self) {
        let pg_ctl = exe(&self.bin, "pg_ctl");
        let fast = Command::new(&pg_ctl).args(["stop", "-m", "fast", "-w", "-t", "30", "-D"]).arg(&self.pgdata).stdout(Stdio::null()).stderr(Stdio::null()).status();
        if !fast.is_ok_and(|s| s.success()) {
            let _ = Command::new(&pg_ctl).args(["stop", "-m", "immediate", "-w", "-D"]).arg(&self.pgdata).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
        if let Some(mut c) = self.child.take() {
            let deadline = Instant::now() + Duration::from_secs(15);
            while c.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(d) = self.sock_dir.take() {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// Waits until it takes connections (a minute at most).
    fn connect(&mut self, t: &Target, password: Option<&str>, log: &Path) -> Result<Conn, MoveError> {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(c) = self.child.as_mut()
                && let Ok(Some(status)) = c.try_wait()
            {
                let tail = std::fs::read_to_string(log).unwrap_or_default();
                let tail: String = tail.chars().rev().take(2000).collect::<Vec<_>>().into_iter().rev().collect();
                return Err(MoveError::Start(format!("it stopped ({status}):\n{tail}")));
            }
            match Conn::connect(t, "ncmail", password, "ncmail") {
                Ok(c) => return Ok(c),
                Err(e) if Instant::now() > deadline => return Err(MoveError::Start(e.to_string())),
                Err(_) => std::thread::sleep(Duration::from_millis(150)),
            }
        }
    }
}

/// Does what the data folder needs (see [`state`]): moves the old database's data into a new store, or finishes a move
/// that was cut short. `pg_bin` is the folder with the PostgreSQL programs. On failure the old database is untouched
/// and nothing new is left behind; the app says so and starts nothing.
pub fn run(data: &Path, pg_bin: &Path, progress: &dyn Fn(&str)) -> Result<Option<Report>, MoveError> {
    match state(data) {
        State::Nothing | State::Both => return Ok(None),
        State::Finish => {
            keep_old(data)?;
            return Ok(None);
        }
        State::Move => {}
    }
    let work = data.join(WORK);
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(io("making a folder for the move"))?;
    let result = (|| {
        progress("starting the old database");
        let log = work.join("postgres.log");
        let (mut server, target, password) = OldServer::start(pg_bin, data, &log)?;
        let copied = server.connect(&target, password.as_deref(), &log).and_then(|mut conn| {
            let r = copy(&mut conn, &work, progress);
            conn.close();
            r
        });
        server.stop();
        copied
    })();
    let report = match result {
        Ok(r) => r,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&work);
            return Err(e);
        }
    };
    std::fs::rename(work.join(FILE), data.join(FILE)).map_err(io("putting the new storage in place"))?;
    let _ = std::fs::remove_dir_all(&work);
    keep_old(data)?;
    Ok(Some(report))
}

/// Removes the old database kept by the move (`postgres-before-1.0`, `-2` …) once it is `KEEP_FOR_DAYS` old; returns
/// what was removed. A folder moved before the time was recorded starts counting now. Never touches `postgres/`.
pub fn remove_kept(data: &Path, now_ms: i64) -> Result<Vec<PathBuf>, MoveError> {
    let kept: Vec<PathBuf> = match std::fs::read_dir(data) {
        Ok(entries) => entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| e.file_name().to_str().is_some_and(|n| n == KEPT || n.strip_prefix(KEPT).and_then(|r| r.strip_prefix('-')).is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))))
            .map(|e| e.path())
            .collect(),
        Err(_) => return Ok(Vec::new()),
    };
    if kept.is_empty() || !data.join(FILE).exists() {
        return Ok(Vec::new());
    }
    let store = Store::open(data)?;
    let Some(since) = store.setting(MOVED_MS)?.and_then(|v| v.parse::<i64>().ok()) else {
        store.set_setting(MOVED_MS, Some(&now_ms.to_string()))?;
        return Ok(Vec::new());
    };
    if now_ms - since < KEEP_FOR_DAYS * 24 * 60 * 60 * 1000 {
        return Ok(Vec::new());
    }
    for k in &kept {
        std::fs::remove_dir_all(k).map_err(io("removing the old database's folder"))?;
    }
    Ok(kept)
}

/// Renames `postgres/` to `postgres-before-1.0/` (or `-2`, `-3` … if that is taken), where 0.12 can still be started
/// from by renaming it back.
fn keep_old(data: &Path) -> Result<(), MoveError> {
    let mut to = data.join(KEPT);
    let mut n = 2;
    while to.exists() {
        to = data.join(format!("{KEPT}-{n}"));
        n += 1;
    }
    std::fs::rename(data.join(OLD), &to).map_err(io("renaming the old database's folder"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_folder_is_new_and_for_this_user_only() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (fresh_private_dir(t.path(), "bd-move-").unwrap(), fresh_private_dir(t.path(), "bd-move-").unwrap());
        assert_ne!(a, b);
        assert!(a.file_name().unwrap().to_string_lossy().starts_with("bd-move-"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
        }
    }

    #[test]
    fn a_folder_or_link_already_there_is_never_used() {
        let t = tempfile::tempdir().unwrap();
        let theirs = t.path().join("theirs");
        std::fs::create_dir(&theirs).unwrap();
        assert!(make_private_dir(&theirs).is_err());
        #[cfg(unix)]
        {
            let link = t.path().join("link");
            std::os::unix::fs::symlink(&theirs, &link).unwrap();
            assert!(make_private_dir(&link).is_err());
        }
    }

    #[test]
    fn values_as_columns_take_them() {
        assert_eq!(sql_value(&Value::Bool(true), false).unwrap(), Sql::Integer(1));
        assert_eq!(sql_value(&serde_json::json!(1700000000123i64), false).unwrap(), Sql::Integer(1_700_000_000_123));
        assert_eq!(sql_value(&serde_json::json!(["a", "b"]), false).unwrap(), Sql::Text("[\"a\",\"b\"]".into()));
        assert_eq!(sql_value(&serde_json::json!("AAEC\nAw=="), true).unwrap(), Sql::Blob(vec![0, 1, 2, 3]));
        assert_eq!(sql_value(&Value::Null, true).unwrap(), Sql::Null);
    }

    #[test]
    fn the_kept_database_goes_after_90_days() {
        let d = tempfile::tempdir().unwrap();
        let day = 24 * 60 * 60 * 1000;
        for n in [KEPT, "postgres-before-1.0-2", "postgres-before-1.0-x", OLD] {
            std::fs::create_dir_all(d.path().join(n)).unwrap();
        }
        // no store yet: nothing happens
        assert!(remove_kept(d.path(), 0).unwrap().is_empty());
        let s = Store::open(d.path()).unwrap();
        drop(s);
        // moved before the time was kept: counting starts now
        assert!(remove_kept(d.path(), 1000 * day).unwrap().is_empty());
        assert!(remove_kept(d.path(), 1089 * day).unwrap().is_empty());
        let mut gone = remove_kept(d.path(), 1090 * day).unwrap();
        gone.sort();
        assert_eq!(gone, [d.path().join(KEPT), d.path().join("postgres-before-1.0-2")]);
        assert!(d.path().join(OLD).exists() && d.path().join("postgres-before-1.0-x").exists());
        assert!(remove_kept(d.path(), 2000 * day).unwrap().is_empty());
    }

    #[test]
    fn states_of_a_data_folder() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(state(d.path()), State::Nothing);
        std::fs::create_dir_all(d.path().join(OLD)).unwrap();
        std::fs::write(d.path().join(OLD).join("PG_VERSION"), "16\n").unwrap();
        assert_eq!(state(d.path()), State::Move);
        let s = Store::open(d.path()).unwrap();
        assert_eq!(state(d.path()), State::Both);
        s.set_setting(MOVED, Some("x")).unwrap();
        drop(s);
        assert_eq!(state(d.path()), State::Finish);
        assert!(run(d.path(), Path::new("/nonexistent"), &|_| {}).unwrap().is_none());
        assert!(d.path().join(KEPT).join("PG_VERSION").exists());
        assert_eq!(state(d.path()), State::Nothing);
    }

    #[test]
    fn a_move_that_fails_leaves_the_old_data_as_it_was() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(OLD)).unwrap();
        std::fs::write(d.path().join(OLD).join("PG_VERSION"), "17\n").unwrap();
        // no PostgreSQL programs there: the old database can't start
        assert!(run(d.path(), &d.path().join("no-such-bin"), &|_| {}).is_err());
        assert_eq!(std::fs::read_to_string(d.path().join(OLD).join("PG_VERSION")).unwrap(), "17\n");
        assert!(!d.path().join(FILE).exists() && !d.path().join(WORK).exists() && !d.path().join(KEPT).exists());
        assert_eq!(state(d.path()), State::Move, "tried again at the next start");
    }
}

#[cfg(test)]
mod no_table_tests {
    use super::*;

    #[test]
    fn a_missing_table_is_recognised_and_other_errors_are_not() {
        assert!(no_table(&PgError::Server("relation \"invite_queue\" does not exist (42P01)".into())));
        assert!(!no_table(&PgError::Server("column \"x\" does not exist (42703)".into())));
        assert!(!no_table(&PgError::Protocol("(42P01)".into())));
    }

    /// A database from an older 0.x (NCMail 0.6.0's tables: no invite_queue, no calendar_links.collection_id, and so on)
    /// with one account in it, on a real server: `BREVDUVA_PG_OLD=127.0.0.1:15998 cargo test -p brevduva-migrate --
    /// --ignored` (user ncmail, no password, database ncmail). The account comes over, and the old database is left as
    /// it was.
    #[test]
    #[ignore]
    fn a_database_from_an_older_0x_moves_and_stays_as_it_was() {
        let Ok(at) = std::env::var("BREVDUVA_PG_OLD") else { return };
        let (host, port) = at.rsplit_once(':').unwrap();
        let t = pg::Target::Tcp { host: host.into(), port: port.parse().unwrap() };
        let mut conn = Conn::connect(&t, "ncmail", None, "ncmail").unwrap();
        let into = std::env::temp_dir().join(format!("brevduva-old0x-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&into);
        std::fs::create_dir_all(&into).unwrap();
        let report = copy(&mut conn, &into, &|_| {}).unwrap();
        assert_eq!(report.rows("accounts"), 1, "{report:?}");
        assert!(report.notes.iter().all(|n| !n.contains("without 0.11.3")), "{report:?}");
        let gone = conn.query("select to_regclass('invite_queue') is null").unwrap();
        assert_eq!(gone, vec![vec![Some("t".into())]], "nothing written to the old database");
        conn.close();
        let _ = std::fs::remove_dir_all(&into);
    }
}
