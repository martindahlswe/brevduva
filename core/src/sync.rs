//! The mirror: each account's folder list and counts, and per folder its message headers and flags (NCMail's
//! sync.ts). Per folder: new UIDs (newest first, in chunks), flag changes (CHANGEDSINCE where the server has
//! CONDSTORE, a full pass otherwise), and deletions (a count that disagrees, then a UID diff); a new UIDVALIDITY drops
//! the folder's copy. The first sync of a big folder takes only the recent months; older mail stays on the server
//! until asked for.
//!
//! Not yet (later parts of step 3): IDLE, the background cycle, shared folders' rights (MYRIGHTS), loading older mail,
//! big imports taking turns. Threads come in step 5, new-mail notifications with IDLE.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::mail::headers::Row;
use crate::mail::imap::{ImapError, Session};
use crate::mail::Server;
use crate::mail::acl::AclSession;
use crate::mail::mailbox::{Listed, Namespace, Selected};
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::store::{self, now_ms};
use crate::{Core, Error, Event, Refusal, blocking};

/// How far back the first sync of a big folder goes when the account doesn't say (NCMail's 24).
pub const DEFAULT_MONTHS: i64 = 24;
/// A folder with more messages than this has its first sync limited to the recent months.
const CAP_MIN_MESSAGES: u32 = 500;
const CHUNK: usize = 500;
/// Someone else's folders tried for opening per folder-list sync.
const OPEN_PROBE_BUDGET: i64 = 10;

/// A folder's rights say you may not read it (unknown rights don't).
fn lacks_read(rights: Option<&str>) -> bool {
    rights.is_some_and(|r| !r.contains('r'))
}

/// Drops a folder's mirrored mail and its sync position, so it's mirrored afresh if access comes back. Returns whether
/// mail went.
fn forget_mail(c: &rusqlite::Connection, id: i64) -> rusqlite::Result<bool> {
    c.execute(
        "update folders set uidvalidity = null, uidnext = null, highestmodseq = null, window_start = null, unsynced_older = 0, unseen = 0
         where id = ?1",
        [id],
    )?;
    Ok(c.execute("delete from messages where folder_id = ?1", [id])? > 0)
}

/// What's running: syncs of an account ("a:<id>") or a folder ("f:<id>"), and whether another run was asked for.
#[derive(Default)]
pub(crate) struct Running(HashMap<String, bool>);

pub(crate) type Syncs = Arc<Mutex<Running>>;

/// Imports of more than this many messages take turns: at most [`HEAVY_LIMIT`] at once, so a big mailbox being
/// brought in doesn't starve every other folder's sync of the server's attention (and the machine's).
const HEAVY_ROWS: usize = 1000;
const HEAVY_LIMIT: usize = 2;
/// How long one big import may hold its turn. A server that trickles its answer never trips a timeout; past this the
/// import stops, what came stays, and the next sync goes on from there.
const HEAVY_DEADLINE: std::time::Duration = std::time::Duration::from_secs(600);

/// The turns for big imports.
pub(crate) struct Heavy {
    turns: tokio::sync::Semaphore,
    counts: Mutex<HeavyCounts>,
}

#[derive(Default)]
struct HeavyCounts {
    running: usize,
    waiting: usize,
    peak: usize,
    queued: HashSet<i64>,
}

impl Default for Heavy {
    fn default() -> Self {
        Heavy { turns: tokio::sync::Semaphore::new(HEAVY_LIMIT), counts: Mutex::default() }
    }
}

/// How big imports are doing (`/api/sync/status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncStatus {
    pub limit: usize,
    pub running: usize,
    pub waiting: usize,
    pub peak: usize,
}

/// A folder as the folder list shows it (NCMail's `folderOut`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub account_id: String,
    pub path: String,
    pub delimiter: Option<String>,
    pub name: String,
    pub special_use: Option<String>,
    pub selectable: bool,
    pub total: i64,
    pub unseen: i64,
    pub last_synced_at: Option<String>,
    pub sync_error: Option<String>,
    pub syncing: bool,
    pub queued: bool,
    pub older_on_server: i64,
    pub namespace: String,
    pub shared_owner: Option<String>,
    pub rights: Option<String>,
}

/// How far back the first sync goes, and what's still only on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncWindow {
    pub months: Option<i64>,
    pub default: i64,
    pub older_on_server: i64,
}

/// The order of special folders in the list; the rest by path.
const ORDER: &[&str] = &["\\Inbox", "\\Drafts", "\\Sent", "\\Archive", "\\Junk", "\\Trash"];

fn folder(r: &rusqlite::Row) -> rusqlite::Result<Folder> {
    Ok(Folder {
        id: r.get::<_, i64>("id")?.to_string(),
        account_id: r.get("account_id")?,
        path: r.get("path")?,
        delimiter: r.get("delimiter")?,
        name: r.get("name")?,
        special_use: r.get("special_use")?,
        selectable: r.get("selectable")?,
        total: r.get("total")?,
        unseen: r.get("unseen")?,
        last_synced_at: r.get::<_, Option<i64>>("last_synced_at")?.map(store::iso),
        sync_error: r.get("sync_error")?,
        syncing: false,
        queued: false,
        older_on_server: r.get("unsynced_older")?,
        namespace: r.get("namespace")?,
        shared_owner: r.get("shared_owner")?,
        rights: r.get("rights")?,
    })
}

fn sql(e: rusqlite::Error) -> Error {
    Error::Store(store::StoreError::from(e))
}

/// Where a folder's sync stands.
#[derive(Debug, Clone)]
struct Position {
    id: i64,
    account_id: String,
    path: String,
    uidvalidity: Option<i64>,
    uidnext: Option<i64>,
    highestmodseq: Option<i64>,
    window_start: Option<i64>,
    unsynced_older: i64,
}

impl Core {
    fn is_syncing(&self, key: &str) -> bool {
        self.syncs.lock().unwrap_or_else(|p| p.into_inner()).0.contains_key(key)
    }

    /// Runs `f` unless a run for `key` is already going; then that one runs once more when it's done (it can't have
    /// seen what changed after it started).
    async fn once<F, Fut>(&self, key: String, f: F) -> Result<(), Error>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<(), Error>>,
    {
        {
            let mut r = self.syncs.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(again) = r.0.get_mut(&key) {
                *again = true;
                return Ok(());
            }
            r.0.insert(key.clone(), false);
        }
        let mut result;
        loop {
            result = f().await;
            let mut r = self.syncs.lock().unwrap_or_else(|p| p.into_inner());
            if r.0.get(&key) == Some(&true) {
                r.0.insert(key.clone(), false);
                continue;
            }
            r.0.remove(&key);
            break;
        }
        result
    }

    /// The account's folders: special ones first (Inbox, Drafts, Sent, Archive, Junk, Trash), then by path.
    pub async fn folders(&self, account_id: &str) -> Result<Vec<Folder>, Error> {
        let (store, id) = (self.store.clone(), account_id.to_string());
        let mut all = blocking(move || {
            store.with(|c| -> rusqlite::Result<Vec<Folder>> {
                // someone else's folder the server lists but won't open, and that holds nothing mirrored, is left out
                let mut q = c.prepare(
                    "select * from folders f where account_id = ?1
                       and not ((f.unavailable_at is not null or f.open_refused_at is not null) and f.namespace <> 'personal'
                                and not exists (select 1 from messages m where m.folder_id = f.id))",
                )?;
                q.query_map([&id], folder)?.collect()
            })
        })
        .await?
        .map_err(sql)?;
        let rank = |f: &Folder| f.special_use.as_deref().and_then(|s| ORDER.iter().position(|o| *o == s)).unwrap_or(99);
        all.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| locale_cmp(&a.path, &b.path)));
        for f in &mut all {
            self.folder_state(f);
        }
        Ok(all)
    }

    /// The account's Inbox: its id and path.
    pub(crate) async fn inbox(&self, account_id: &str) -> Result<Option<(i64, String)>, Error> {
        Ok(self.position_where(account_id, "special_use = '\\Inbox'").await?.map(|p| (p.id, p.path)))
    }

    /// The ids of the account's folders with these roles.
    pub(crate) async fn special_folders(&self, account_id: &str, roles: &[&str]) -> Result<Vec<String>, Error> {
        let (id, roles) = (account_id.to_string(), serde_json::to_string(roles).expect("roles serialise"));
        self.write(move |c| {
            let mut q = c.prepare("select id from folders where account_id = ?1 and special_use in (select value from json_each(?2))")?;
            q.query_map(params![id, roles], |r| Ok(r.get::<_, i64>(0)?.to_string()))?.collect()
        })
        .await
    }

    /// One folder.
    pub async fn folder(&self, id: &str) -> Result<Folder, Error> {
        let (store, fid) = (self.store.clone(), id.parse::<i64>().unwrap_or(-1));
        let f = blocking(move || store.with(|c| c.query_row("select * from folders where id = ?1", [fid], folder).optional()))
            .await?
            .map_err(sql)?;
        let mut f = f.ok_or_else(|| Error::Refused(Refusal::NotFound, "Folder not found".into()))?;
        self.folder_state(&mut f);
        Ok(f)
    }

    pub async fn sync_window(&self, account_id: &str) -> Result<SyncWindow, Error> {
        let (store, id) = (self.store.clone(), account_id.to_string());
        let (months, older) = blocking(move || {
            store.with(|c| -> rusqlite::Result<(Option<i64>, i64)> {
                let months = c.query_row("select sync_months from accounts where id = ?1", [&id], |r| r.get(0)).optional()?.flatten();
                let older = c.query_row("select coalesce(sum(unsynced_older), 0) from folders where account_id = ?1", [&id], |r| r.get(0))?;
                Ok((months, older))
            })
        })
        .await?
        .map_err(sql)?;
        Ok(SyncWindow { months, default: DEFAULT_MONTHS, older_on_server: older })
    }

    /// Sets how far back the first sync goes (`None`: the default; 0: everything).
    pub async fn set_sync_window(&self, account_id: &str, months: Option<i64>) -> Result<(), Error> {
        if months.is_some_and(|m| !(0..=600).contains(&m)) {
            return Err(Error::Invalid(vec![crate::Issue { path: vec!["months".into()], message: "Number must be between 0 and 600".into() }]));
        }
        let (store, id) = (self.store.clone(), account_id.to_string());
        blocking(move || store.with(|c| c.execute("update accounts set sync_months = ?2 where id = ?1", params![id, months])))
            .await?
            .map_err(sql)?;
        Ok(())
    }

    /// The account's folder list and its Inbox, from the server.
    pub async fn sync_account(&self, account_id: &str) -> Result<(), Error> {
        let id = account_id.to_string();
        self.once(format!("a:{id}"), || self.sync_account_now(&id)).await
    }

    async fn sync_account_now(&self, account_id: &str) -> Result<(), Error> {
        let (imap, _) = self.account_servers(account_id).await?;
        let mut s = Session::open(&imap).await.map_err(refused)?;
        let list_changed = self.sync_folder_list(&mut s, &imap, account_id).await?;
        let inbox = self.position_where(account_id, "special_use = '\\Inbox'").await?;
        let inbox_changed = match &inbox {
            Some(p) => self.sync_folder_safe(&mut s, p.clone()).await.unwrap_or(false),
            None => false,
        };
        s.logout().await;
        if list_changed || inbox_changed {
            self.publish(Event::Sync { account_id: account_id.into(), folder_id: inbox.map(|p| p.id.to_string()) });
        }
        Ok(())
    }

    /// One folder, from the server.
    pub async fn sync_folder(&self, folder_id: &str) -> Result<(), Error> {
        let fid = folder_id.parse::<i64>().unwrap_or(-1);
        self.once(format!("f:{fid}"), || async move {
            let Some(p) = self.position_where_id(fid).await? else { return Ok(()) };
            let (imap, _) = self.account_servers(&p.account_id).await?;
            let mut s = Session::open(&imap).await.map_err(refused)?;
            let changed = self.sync_folder_safe(&mut s, p.clone()).await;
            s.logout().await;
            if changed? {
                self.publish(Event::Sync { account_id: p.account_id.clone(), folder_id: Some(p.id.to_string()) });
            }
            Ok(())
        })
        .await
    }

    /// Whether the folder was synced moments ago (opening it again needs no sync).
    pub async fn folder_is_fresh(&self, folder_id: &str, seconds: i64) -> Result<bool, Error> {
        let (store, fid) = (self.store.clone(), folder_id.parse::<i64>().unwrap_or(-1));
        let since = now_ms() - seconds * 1000;
        Ok(blocking(move || {
            store.with(|c| {
                c.query_row(
                    "select sync_error is null and last_synced_at is not null and last_synced_at > ?2 from folders where id = ?1",
                    params![fid, since],
                    |r| r.get::<_, bool>(0),
                )
                .optional()
            })
        })
        .await?
        .map_err(sql)?
        .unwrap_or(false))
    }

    async fn position_where(&self, account_id: &str, cond: &'static str) -> Result<Option<Position>, Error> {
        let (store, id) = (self.store.clone(), account_id.to_string());
        blocking(move || {
            store.with(|c| c.query_row(&format!("select * from folders where account_id = ?1 and {cond}"), [&id], position).optional())
        })
        .await?
        .map_err(sql)
    }

    async fn position_where_id(&self, fid: i64) -> Result<Option<Position>, Error> {
        let store = self.store.clone();
        blocking(move || store.with(|c| c.query_row("select * from folders where id = ?1", [fid], position).optional()))
            .await?
            .map_err(sql)
    }

    /// Mirrors the server's folder list (names, roles, namespaces, rights, counts) and drops folders that are gone.
    /// Someone else's folders get your rights in them (MYRIGHTS, asked every time: a right taken back must count at
    /// once); those the server refuses counts for, or refuses to open, are marked so the list can leave them out.
    /// Returns whether anything the list shows changed.
    async fn sync_folder_list(&self, s: &mut Session, imap: &Server, account_id: &str) -> Result<bool, Error> {
        let listed = s.list().await.map_err(refused)?;
        let paths: Vec<String> = listed.iter().filter(|f| f.selectable).map(|f| f.path.clone()).collect();
        let counts = s.counts(&paths).await.map_err(refused)?;
        let acl = s.has("ACL");
        // what's known of someone else's folders: a folder that won't open isn't asked about
        let known: HashMap<String, (Option<i64>, Option<i64>)> = {
            let id = account_id.to_string();
            self.write(move |c| {
                let mut q = c.prepare("select path, open_refused_at, unavailable_at from folders where account_id = ?1 and namespace <> 'personal'")?;
                q.query_map([&id], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?))))?.collect()
            })
            .await?
        };
        let mut rights: HashMap<String, Option<String>> = HashMap::new();
        let shared: Vec<&Listed> = listed.iter().filter(|f| f.namespace != Namespace::Personal && f.selectable).collect();
        if acl && !shared.is_empty() {
            match AclSession::open(imap).await {
                Ok(mut a) => {
                    for f in shared {
                        if known.get(&f.path).is_some_and(|(refused, unavailable)| refused.is_some() || unavailable.is_some()) {
                            continue;
                        }
                        match a.my_rights(&f.path).await {
                            Ok(r) => {
                                rights.insert(f.path.clone(), r);
                            }
                            // the connection went: the rest keep their last known rights
                            Err(_) => break,
                        }
                    }
                    a.logout().await;
                }
                Err(e) => eprintln!("brevduva: shared folders' rights not read: {e}"),
            }
        }
        let (store, account_id) = (self.store.clone(), account_id.to_string());
        let now = now_ms();
        let (changed, probe) = blocking(move || {
            store.with(|c| -> rusqlite::Result<(bool, Vec<(i64, String)>)> {
                let tx = c.transaction()?;
                let mut changed = tx.execute(
                    "update accounts set supports_acl = ?2 where id = ?1 and supports_acl is not ?2",
                    params![account_id, acl],
                )? > 0;
                let mut seen = HashSet::new();
                for f in &listed {
                    seen.insert(f.path.clone());
                    let n = counts.get(&f.path);
                    let (total, unseen) = (n.map(|n| i64::from(n.messages)), n.map(|n| i64::from(n.unseen)));
                    let owner = match &f.namespace {
                        Namespace::Other(o) => o.clone(),
                        _ => None,
                    };
                    let personal = f.namespace == Namespace::Personal;
                    // a shared folder whose rights weren't read this time keeps the last known ones
                    let (asked, r) = match rights.get(&f.path) {
                        Some(r) => (true, r.clone()),
                        None => (personal || !f.selectable || !acl, None),
                    };
                    let existing: Option<i64> = tx
                        .query_row("select id from folders where account_id = ?1 and path = ?2", params![account_id, f.path], |r| r.get(0))
                        .optional()?;
                    let id = match existing {
                        Some(id) => {
                            changed |= tx.execute(
                                "update folders set name = ?2, delimiter = ?3, special_use = ?4, selectable = ?5,
                                   total = coalesce(?6, total), unseen = coalesce(?7, unseen),
                                   status_checked_at = case when ?6 is null then status_checked_at else ?8 end,
                                   namespace = ?9, shared_owner = ?10, rights = case when ?12 then ?11 else rights end
                                 where id = ?1 and (name, delimiter, special_use, selectable, total, unseen, namespace, shared_owner, rights)
                                   is not (?2, ?3, ?4, ?5, coalesce(?6, total), coalesce(?7, unseen), ?9, ?10,
                                           case when ?12 then ?11 else rights end)",
                                params![id, f.name, f.delimiter, f.special_use, f.selectable, total, unseen, now, f.namespace.kind(), owner, r, asked],
                            )? > 0;
                            id
                        }
                        None => {
                            tx.execute(
                                "insert into folders (account_id, path, name, delimiter, special_use, selectable, total, unseen,
                                   status_checked_at, namespace, shared_owner, rights)
                                 values (?1, ?2, ?3, ?4, ?5, ?6, coalesce(?7, 0), coalesce(?8, 0), case when ?7 is null then null else ?9 end, ?10, ?11, ?12)",
                                params![account_id, f.path, f.name, f.delimiter, f.special_use, f.selectable, total, unseen, now, f.namespace.kind(), owner, r],
                            )?;
                            changed = true;
                            tx.last_insert_rowid()
                        }
                    };
                    if personal {
                        continue;
                    }
                    let rights_now: Option<String> = tx.query_row("select rights from folders where id = ?1", [id], |r| r.get(0))?;
                    // listed, but no longer readable (or now only a parent of other shared folders): the mirror must not
                    // keep what the owner took back
                    if lacks_read(rights_now.as_deref()) || !f.selectable {
                        changed |= forget_mail(&tx, id)?;
                        continue;
                    }
                    // the server answered STATUS for it, or refused
                    changed |= if n.is_some() {
                        tx.execute("update folders set unavailable_at = null where id = ?1 and unavailable_at is not null", [id])?
                    } else {
                        tx.execute("update folders set unavailable_at = ?2 where id = ?1 and unavailable_at is null", params![id, now])?
                    } > 0;
                }
                let gone: Vec<i64> = {
                    let mut q = tx.prepare("select id, path from folders where account_id = ?1")?;
                    q.query_map([&account_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                        .filter_map(Result::ok)
                        .filter(|(_, p)| !seen.contains(p))
                        .map(|(id, _)| id)
                        .collect()
                };
                for id in gone {
                    changed |= tx.execute("delete from folders where id = ?1", [id])? > 0;
                }
                // someone else's folders that answer STATUS but may not open: try opening those never synced (once a
                // day) and those that wouldn't open before, so they come back once they work
                let probe = {
                    let mut q = tx.prepare(
                        "select id, path from folders where account_id = ?1 and namespace <> 'personal' and selectable
                           and (open_refused_at is not null or (last_synced_at is null and (open_checked_at is null or open_checked_at < ?2)))
                         order by open_checked_at asc nulls first limit ?3",
                    )?;
                    q.query_map(params![account_id, now - 86_400_000, OPEN_PROBE_BUDGET], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<rusqlite::Result<Vec<(i64, String)>>>()?
                };
                tx.commit()?;
                Ok((changed, probe))
            })
        })
        .await?
        .map_err(sql)?;
        let mut changed = changed;
        for (id, path) in probe {
            let opened = match s.examine(&path).await {
                Ok(()) => {
                    s.unselect().await;
                    Some(true)
                }
                Err(ImapError::Refused(_)) => Some(false),
                Err(_) => None,
            };
            let now = now_ms();
            changed |= self
                .write(move |c| {
                    c.execute("update folders set open_checked_at = ?2 where id = ?1", params![id, now])?;
                    Ok(match opened {
                        Some(true) => c.execute(
                            "update folders set unavailable_at = null, open_refused_at = null
                             where id = ?1 and (unavailable_at is not null or open_refused_at is not null)",
                            [id],
                        )?,
                        Some(false) => c.execute("update folders set open_refused_at = ?2 where id = ?1 and open_refused_at is null", params![id, now])?,
                        None => 0,
                    } > 0)
                })
                .await?;
        }
        Ok(changed)
    }

    /// Syncs a folder and records how it went; a failure becomes the folder's error. Returns whether anything a window
    /// shows changed.
    async fn sync_folder_safe(&self, s: &mut Session, p: Position) -> Result<bool, Error> {
        match self.sync_folder_with(s, &p).await {
            Ok(changed) => {
                // opened: whatever marked it unavailable is over
                let id = p.id;
                let cleared = self
                    .write(move |c| {
                        c.execute(
                            "update folders set unavailable_at = null, open_refused_at = null
                             where id = ?1 and (unavailable_at is not null or open_refused_at is not null)",
                            [id],
                        )
                    })
                    .await?;
                Ok(changed || cleared > 0)
            }
            Err(e) => {
                if let Error::Refused(Refusal::Unavailable, m) = &e {
                    let (id, now, no_perm) = (p.id, now_ms(), m.contains("NOPERM") || m.to_lowercase().contains("permission"));
                    let _ = self
                        .write(move |c| {
                            c.execute(
                                "update folders set unavailable_at = coalesce(unavailable_at, ?2), open_refused_at = coalesce(open_refused_at, ?2),
                                   open_checked_at = ?2 where id = ?1 and namespace <> 'personal'",
                                params![id, now],
                            )?;
                            // someone else's folder you may no longer open: its mirrored mail goes
                            let shared: bool = c.query_row("select namespace <> 'personal' from folders where id = ?1", [id], |r| r.get(0)).unwrap_or(false);
                            if no_perm && shared {
                                forget_mail(c, id)?;
                            }
                            Ok(())
                        })
                        .await;
                }
                let words = match &e {
                    Error::Refused(_, m) => m.replace("refused to do this", "refused to open this folder"),
                    e => e.to_string(),
                };
                let store = self.store.clone();
                let _ = blocking(move || store.with(|c| c.execute("update folders set sync_error = ?2 where id = ?1", params![p.id, words]))).await;
                Err(e)
            }
        }
    }

    async fn sync_folder_with(&self, s: &mut Session, f: &Position) -> Result<bool, Error> {
        let sel: Selected = s.select(&f.path).await.map_err(refused)?;
        let mut f = f.clone();
        let mut changed = false;
        if f.uidvalidity.is_some_and(|v| v != i64::from(sel.uid_validity)) {
            self.write(move |c| c.execute("delete from messages where folder_id = ?1", [f.id]).map(|_| ())).await?;
            f.highestmodseq = None;
            f.window_start = None;
            f.unsynced_older = 0;
            f.uidnext = None;
            changed = true;
        }
        let fid = f.id;
        let count = |store: store::Store| async move {
            blocking(move || store.with(|c| c.query_row("select count(*) from messages where folder_id = ?1", [fid], |r| r.get::<_, i64>(0))))
                .await?
                .map_err(sql)
        };
        let had = count(self.store.clone()).await?;
        // new mail is everything from where the last sync ended (older mail left on the server may have higher UIDs)
        let max_uid: i64 = match f.uidnext {
            Some(n) => n - 1,
            None => {
                let store = self.store.clone();
                blocking(move || store.with(|c| c.query_row("select coalesce(max(uid), 0) from messages where folder_id = ?1", [fid], |r| r.get(0))))
                    .await?
                    .map_err(sql)?
            }
        };
        let (mut window_start, mut older) = (f.window_start, f.unsynced_older);
        let mut inserted = 0usize;
        let mut next_uid = i64::from(sel.uid_next);
        // 1) new messages, newest first so the top of the list fills in first
        if sel.exists > 0 && i64::from(sel.uid_next) > max_uid + 1 {
            let mut fresh: Vec<u32>;
            if had == 0 {
                let months = self.sync_window(&f.account_id).await?.months.unwrap_or(DEFAULT_MONTHS);
                if months > 0 && sel.exists > CAP_MIN_MESSAGES {
                    let since = chrono::Local::now().date_naive() - chrono::Months::new(months as u32);
                    fresh = s.uid_search(crate::mail::imap::since(since)).await.map_err(refused)?;
                    older = i64::from(sel.exists).saturating_sub(fresh.len() as i64).max(0);
                    window_start = (older > 0).then(|| since.and_hms_opt(0, 0, 0).expect("midnight").and_utc().timestamp_millis());
                } else {
                    fresh = s.uids_from((max_uid + 1) as u32).await.map_err(refused)?;
                    window_start = None;
                    older = 0;
                }
            } else {
                fresh = s.uids_from((max_uid + 1) as u32).await.map_err(refused)?;
            }
            fresh.sort_unstable_by(|a, b| b.cmp(a));
            inserted += self.import(s, fid, &fresh).await?;
            if let Some(top) = fresh.first() {
                next_uid = next_uid.max(i64::from(*top) + 1);
            }
        }
        // 2) flag changes on messages already mirrored
        let modseq_now = sel.highest_modseq.map(|m| m as i64);
        if had > 0 {
            let use_modseq = modseq_now.is_some() && f.highestmodseq.is_some();
            if !use_modseq || modseq_now != f.highestmodseq {
                let since = if use_modseq { f.highestmodseq.map(|m| m as u64) } else { None };
                let flags = s.fetch_flags(since).await.map_err(refused)?;
                if use_modseq && !flags.is_empty() {
                    changed = true;
                }
                changed |= self.update_flags(fid, flags).await? > 0;
            }
        }
        // 3) deletions: a cheap count check, a UID diff only when it disagrees (mail older than the window isn't counted)
        let after = if inserted > 0 { count(self.store.clone()).await? } else { had };
        if after != i64::from(sel.exists) - older {
            let all = s.uid_search(imap_all()).await.map_err(refused)?;
            let keep: HashSet<u32> = all.iter().copied().collect();
            let gone = self
                .write(move |c| {
                    let mut q = c.prepare("select id, uid from messages where folder_id = ?1 and uid > 0")?;
                    let drop: Vec<i64> = q
                        .query_map([fid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
                        .filter_map(Result::ok)
                        .filter(|(_, uid)| !keep.contains(&(*uid as u32)))
                        .map(|(id, _)| id)
                        .collect();
                    for id in &drop {
                        c.execute("delete from messages where id = ?1", [id])?;
                    }
                    Ok(drop.len())
                })
                .await?;
            if gone > 0 {
                changed = true;
            }
            if window_start.is_some() {
                older = (all.len() as i64 - (after - gone as i64)).max(0);
                if older == 0 {
                    window_start = None;
                }
            }
        }
        s.unselect().await;
        let recount = changed || inserted > 0 || window_start.is_some();
        let (uv, total) = (i64::from(sel.uid_validity), i64::from(sel.exists));
        let now = now_ms();
        let moved = self
            .write(move |c| {
                // what the list shows of the folder, to tell whether this sync changed it
                let shown = |c: &rusqlite::Connection| -> rusqlite::Result<Vec<rusqlite::types::Value>> {
                    c.query_row(
                        "select uidvalidity, uidnext, total, unseen, window_start, unsynced_older, sync_error from folders where id = ?1",
                        [fid],
                        |r| (0..7).map(|i| r.get(i)).collect(),
                    )
                };
                let before = shown(c)?;
                c.execute(
                    "update folders set uidvalidity = ?2, uidnext = ?3, highestmodseq = ?4, last_synced_at = ?5, sync_error = null,
                       total = ?6, window_start = ?7, unsynced_older = ?8,
                       unseen = case when ?9 then (select count(*) from messages where folder_id = ?1 and not seen) else unseen end
                     where id = ?1",
                    params![fid, uv, next_uid, modseq_now, now, total, window_start, older, recount],
                )?;
                Ok(before != shown(c)?)
            })
            .await?;
        Ok(changed || inserted > 0 || moved)
    }

    /// Fetches these messages (in the selected folder) into the mirror, newest first in chunks; a big import waits
    /// its turn. Returns how many came.
    async fn import(&self, s: &mut Session, fid: i64, uids: &[u32]) -> Result<usize, Error> {
        let run = async {
            let mut n = 0;
            for chunk in uids.chunks(CHUNK) {
                let rows = s.fetch_rows(chunk).await.map_err(refused)?;
                n += self.store_rows(fid, rows).await?;
            }
            Ok::<usize, Error>(n)
        };
        if uids.len() <= HEAVY_ROWS {
            return run.await;
        }
        let counts = |f: &dyn Fn(&mut HeavyCounts)| f(&mut self.heavy.counts.lock().unwrap_or_else(|p| p.into_inner()));
        counts(&|c| {
            c.waiting += 1;
            c.queued.insert(fid);
        });
        let turn = self.heavy.turns.acquire().await;
        counts(&|c| {
            c.waiting -= 1;
            c.queued.remove(&fid);
            c.running += 1;
            c.peak = c.peak.max(c.running);
        });
        let out = tokio::time::timeout(HEAVY_DEADLINE, run).await;
        counts(&|c| c.running -= 1);
        drop(turn);
        out.map_err(|_| Error::Refused(Refusal::Unavailable, "Importing this folder took too long; it continues with the next sync".into()))?
    }

    /// How big imports are doing.
    pub fn sync_status(&self) -> SyncStatus {
        let c = self.heavy.counts.lock().unwrap_or_else(|p| p.into_inner());
        SyncStatus { limit: HEAVY_LIMIT, running: c.running, waiting: c.waiting, peak: c.peak }
    }

    fn is_queued(&self, fid: &str) -> bool {
        fid.parse::<i64>().is_ok_and(|id| self.heavy.counts.lock().unwrap_or_else(|p| p.into_inner()).queued.contains(&id))
    }

    /// Whether a folder (or its account) is being synced, its older mail loaded, or it waits for a turn.
    fn folder_state(&self, f: &mut Folder) {
        f.syncing = self.is_syncing(&format!("f:{}", f.id))
            || self.is_syncing(&format!("a:{}", f.account_id))
            || self.is_syncing(&format!("o:{}", f.id));
        f.queued = self.is_queued(&f.id);
    }

    /// Brings in older mail of a folder that the first sync left on the server: the next `count` messages below
    /// what's there (`None`: all). Returns how many came.
    pub async fn load_older(&self, folder_id: &str, count: Option<usize>) -> Result<usize, Error> {
        let fid = folder_id.parse::<i64>().unwrap_or(-1);
        let added = Arc::new(Mutex::new(0usize));
        let total = added.clone();
        self.once(format!("o:{fid}"), || {
            let added = added.clone();
            async move {
                let Some(p) = self.position_where_id(fid).await? else { return Ok(()) };
                let Some(start) = p.window_start else { return Ok(()) };
                let (imap, _) = self.account_servers(&p.account_id).await?;
                let mut s = Session::open(&imap).await.map_err(refused)?;
                let result = async {
                    s.select(&p.path).await.map_err(refused)?;
                    let have: HashSet<u32> = self
                        .write(move |c| {
                            let mut q = c.prepare("select uid from messages where folder_id = ?1")?;
                            q.query_map([fid], |r| r.get::<_, u32>(0))?.collect()
                        })
                        .await?;
                    let day = chrono::DateTime::from_timestamp_millis(start).map_or_else(|| chrono::Utc::now().date_naive(), |d| d.date_naive());
                    let mut below: Vec<u32> = s
                        .uid_search(crate::mail::imap::before(day))
                        .await
                        .map_err(refused)?
                        .into_iter()
                        .filter(|u| !have.contains(u))
                        .collect();
                    below.sort_unstable_by(|a, b| b.cmp(a));
                    let take = count.map_or(below.len(), |n| n.min(below.len()));
                    let n = self.import(&mut s, fid, &below[..take]).await?;
                    *added.lock().unwrap_or_else(|e| e.into_inner()) += n;
                    let remaining = (below.len() - take) as i64;
                    self.write(move |c| {
                        c.execute(
                            "update folders set window_start = case when ?2 > 0 then window_start else null end, unsynced_older = ?2,
                               unseen = (select count(*) from messages where folder_id = ?1 and not seen)
                             where id = ?1",
                            params![fid, remaining],
                        )
                    })
                    .await?;
                    s.unselect().await;
                    Ok::<(), Error>(())
                }
                .await;
                s.logout().await;
                result?;
                self.publish(Event::Sync { account_id: p.account_id.clone(), folder_id: Some(fid.to_string()) });
                Ok(())
            }
        })
        .await?;
        Ok(*total.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Brings in everything still on the server, one folder after another (the sync window's "load now"). Returns
    /// how many folders have older mail to load; the loading goes on in the background.
    pub async fn load_all_older(&self, account_id: &str) -> Result<usize, Error> {
        let id = account_id.to_string();
        let folders: Vec<i64> = self
            .write(move |c| {
                let mut q = c.prepare("select id from folders where account_id = ?1 and window_start is not null")?;
                q.query_map([&id], |r| r.get(0))?.collect()
            })
            .await?;
        let (core, n) = (self.clone(), folders.len());
        tokio::spawn(async move {
            for f in folders {
                let _ = core.load_older(&f.to_string(), None).await;
            }
        });
        Ok(n)
    }

    async fn write<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut rusqlite::Connection) -> rusqlite::Result<R> + Send + 'static,
    ) -> Result<R, Error> {
        let store = self.store.clone();
        blocking(move || store.with(f)).await?.map_err(sql)
    }

    /// Adds new messages (and, for ones already there, their flags). Returns how many rows came.
    async fn store_rows(&self, fid: i64, rows: Vec<Row>) -> Result<usize, Error> {
        let n = rows.len();
        self.write(move |c| {
            let tx = c.transaction()?;
            {
                let mut q = tx.prepare(
                    "insert into messages (folder_id, uid, message_id, in_reply_to, refs, subject, from_name, from_addr,
                       to_addrs, cc_addrs, date, flags, seen, flagged, size, has_attachments, search_text)
                     values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
                     on conflict (folder_id, uid) do update set flags = excluded.flags, seen = excluded.seen, flagged = excluded.flagged",
                )?;
                for r in rows {
                    let json = |v: &dyn erased::Json| v.json();
                    q.execute(params![
                        fid,
                        r.uid,
                        r.message_id,
                        r.in_reply_to,
                        json(&r.refs),
                        r.subject,
                        r.from_name,
                        r.from_addr,
                        json(&r.to),
                        json(&r.cc),
                        r.date,
                        json(&r.flags),
                        r.flags.iter().any(|f| f == "\\Seen"),
                        r.flags.iter().any(|f| f == "\\Flagged"),
                        r.size,
                        r.has_attachments,
                        r.search_text,
                    ])?;
                }
            }
            tx.commit()?;
            Ok(n)
        })
        .await
    }

    /// Writes the flags the server reported; returns how many messages really changed.
    async fn update_flags(&self, fid: i64, flags: Vec<(u32, Vec<String>)>) -> Result<usize, Error> {
        if flags.is_empty() {
            return Ok(0);
        }
        self.write(move |c| {
            let tx = c.transaction()?;
            let mut n = 0;
            {
                let mut q = tx.prepare(
                    "update messages set flags = ?3, seen = ?4, flagged = ?5 where folder_id = ?1 and uid = ?2 and flags is not ?3",
                )?;
                for (uid, f) in flags {
                    let json = serde_json::to_string(&f).expect("flags serialise");
                    n += q.execute(params![fid, uid, json, f.iter().any(|x| x == "\\Seen"), f.iter().any(|x| x == "\\Flagged")])?;
                }
            }
            tx.commit()?;
            Ok(n)
        })
        .await
    }
}

mod erased {
    pub trait Json {
        fn json(&self) -> String;
    }
    impl<T: serde::Serialize> Json for T {
        fn json(&self) -> String {
            serde_json::to_string(self).expect("serialises")
        }
    }
}

fn position(r: &rusqlite::Row) -> rusqlite::Result<Position> {
    Ok(Position {
        id: r.get("id")?,
        account_id: r.get("account_id")?,
        path: r.get("path")?,
        uidvalidity: r.get("uidvalidity")?,
        uidnext: r.get("uidnext")?,
        highestmodseq: r.get("highestmodseq")?,
        window_start: r.get("window_start")?,
        unsynced_older: r.get("unsynced_older")?,
    })
}

fn imap_all() -> crate::mail::imap::SearchKey<'static> {
    crate::mail::imap::SearchKey::All
}

fn refused(e: ImapError) -> Error {
    Error::Refused(Refusal::Unavailable, e.to_string())
}

/// Orders paths as JavaScript's `localeCompare` roughly does: case-insensitively first, then lower case first.
fn locale_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| b.cmp(a))
}
