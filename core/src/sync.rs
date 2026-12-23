//! The mirror: each account's folder list and counts, and per folder its message headers and flags (NCMail's
//! sync.ts). Per folder: new UIDs (newest first, in chunks), flag changes and deletions. Where the server has QRESYNC
//! (RFC 7162), opening the folder with the last sync's UIDVALIDITY, HIGHESTMODSEQ and mirrored UIDs brings the
//! deletions (VANISHED) and flag changes since in the same answer. Otherwise flags come by CHANGEDSINCE where the server
//! has CONDSTORE (a full pass where it hasn't), and deletions by a count that disagrees, then a UID diff (which also
//! stays as the check after QRESYNC). A new UIDVALIDITY drops the folder's copy. The first sync of a big folder takes only the recent months; older mail stays on the server
//! until asked for.
//!
//! IDLE and the background cycle that calls this are in background.rs; conversations in threads.rs.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::mail::Server;
use crate::mail::acl::AclSession;
use crate::mail::headers::Row;
use crate::mail::imap::{ImapError, Session};
use crate::mail::mailbox::{Listed, Namespace, Resync, Selected};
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
    pin_uidvalidity(c, id)?;
    c.execute(
        "update folders set uidvalidity = null, uidnext = null, highestmodseq = null, window_start = null, unsynced_older = 0, unseen = 0
         where id = ?1",
        [id],
    )?;
    Ok(c.execute("delete from messages where folder_id = ?1", [id])? > 0)
}

/// Before a folder's mirror is dropped or renumbered: the changes queued there and the snoozes waiting there that
/// don't say which UIDVALIDITY their UID was learnt under get the one the mirror has until now, so they are never
/// sent under another one (RFC 3501 / 9051 §2.3.1.1). A mirror without one (its server gives none) pins them to 0,
/// which no folder ever matches: their UIDs can't be shown to name the same messages any more.
pub(crate) fn pin_uidvalidity(c: &rusqlite::Connection, fid: i64) -> rusqlite::Result<()> {
    c.execute(
        "update pending_changes set uidvalidity = coalesce((select uidvalidity from folders where id = ?1), 0) where folder_id = ?1 and uidvalidity is null",
        [fid],
    )?;
    c.execute(
        "update snoozes set uidvalidity = coalesce((select uidvalidity from folders where id = ?1), 0) where dest_folder_id = ?1 and uidvalidity is null",
        [fid],
    )?;
    Ok(())
}

/// How many mirrored messages of a folder without UIDVALIDITY are checked at each sync.
const UID_CHECK_SAMPLE: usize = 50;

/// Up to `n` of these UIDs (sorted), spread evenly from the first to the last.
pub(crate) fn spread(uids: &[u32], n: usize) -> Vec<u32> {
    if uids.len() <= n {
        return uids.to_vec();
    }
    if n < 2 {
        return uids.last().into_iter().take(n).copied().collect();
    }
    let mut out: Vec<u32> = (0..n).map(|i| uids[i * (uids.len() - 1) / (n - 1)]).collect();
    out.dedup();
    out
}

/// Whether the server's Message-IDs for some mirrored UIDs show that those UIDs name other messages now: a UID the
/// server still has whose Message-ID (or lack of one) is not the mirror's. UIDs it no longer has are deletions, which
/// the sync finds on its own.
pub(crate) fn uids_name_others(mirror: &HashMap<u32, Option<String>>, server: &[(u32, Option<String>)]) -> bool {
    server.iter().any(|(uid, id)| mirror.get(uid).is_some_and(|m| m != id))
}

/// The UIDVALIDITY kept in the database (an integer column), as the server says it.
pub(crate) fn kept_uidvalidity(v: Option<i64>) -> Option<u32> {
    v.and_then(|v| u32::try_from(v).ok())
}

/// What's running: syncs of an account ("a:<id>") or a folder ("f:<id>"), and whether another run was asked for.
#[derive(Default)]
pub(crate) struct Running {
    runs: HashMap<String, bool>,
    /// Folders whose sync lost its connection and is about to be tried again (they count as syncing).
    retrying: HashSet<i64>,
    /// How many syncs of a folder in a row lost their connection.
    streak: HashMap<i64, u32>,
}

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
    /// The prefix the server keeps your own folders under ("INBOX." on Courier, Cyrus and many hosting setups): the
    /// folder list's top level, so "INBOX.Projects" is shown as "Projects" at the top, not inside Inbox. Only on your
    /// own folders that sit under it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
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
        prefix: None,
    })
}

/// The settings key of the prefix an account's own folders sit under (see [`Folder::prefix`]).
pub(crate) fn prefix_key(account_id: &str) -> String {
    format!("folder-prefix:{account_id}")
}

/// The prefix an account's own folders sit under, as its last folder-list sync found it ("" or none: no prefix).
fn own_prefix(c: &rusqlite::Connection, account_id: &str) -> rusqlite::Result<Option<String>> {
    Ok(c.query_row("select value from settings where key = ?1", [prefix_key(account_id)], |r| r.get::<_, String>(0))
        .optional()?
        .filter(|p| !p.is_empty()))
}

/// Marks the folders that sit under their account's prefix with it.
fn with_prefix(f: &mut Folder, prefix: Option<&str>) {
    if let Some(p) = prefix
        && f.namespace == "personal"
        && f.path.len() > p.len()
        && f.path.starts_with(p)
    {
        f.prefix = Some(p.to_string());
    }
}

fn sql(e: rusqlite::Error) -> Error {
    Error::Store(store::StoreError::from(e))
}

/// What's known of someone else's folder before a folder-list sync.
struct Known {
    /// The server refused its counts or opening it.
    refused: bool,
    rights: Option<String>,
    quarantined: bool,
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
        self.syncs.lock().unwrap_or_else(|p| p.into_inner()).runs.contains_key(key)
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
            if let Some(again) = r.runs.get_mut(&key) {
                *again = true;
                return Ok(());
            }
            r.runs.insert(key.clone(), false);
        }
        let mut result;
        loop {
            result = f().await;
            let mut r = self.syncs.lock().unwrap_or_else(|p| p.into_inner());
            if r.runs.get(&key) == Some(&true) {
                r.runs.insert(key.clone(), false);
                continue;
            }
            r.runs.remove(&key);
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
                let prefix = own_prefix(c, &id)?;
                let mut all: Vec<Folder> = q.query_map([&id], folder)?.collect::<rusqlite::Result<_>>()?;
                all.iter_mut().for_each(|f| with_prefix(f, prefix.as_deref()));
                Ok(all)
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
            let mut q = c.prepare(
                "select id from folders where account_id = ?1 and special_use in (select value from json_each(?2))",
            )?;
            q.query_map(params![id, roles], |r| Ok(r.get::<_, i64>(0)?.to_string()))?.collect()
        })
        .await
    }

    /// One folder.
    pub async fn folder(&self, id: &str) -> Result<Folder, Error> {
        let (store, fid) = (self.store.clone(), id.parse::<i64>().unwrap_or(-1));
        let f = blocking(move || {
            store.with(|c| -> rusqlite::Result<Option<Folder>> {
                let Some(mut f) = c.query_row("select * from folders where id = ?1", [fid], folder).optional()? else {
                    return Ok(None);
                };
                let prefix = own_prefix(c, &f.account_id)?;
                with_prefix(&mut f, prefix.as_deref());
                Ok(Some(f))
            })
        })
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
                let months = c
                    .query_row("select sync_months from accounts where id = ?1", [&id], |r| r.get(0))
                    .optional()?
                    .flatten();
                let older = c.query_row(
                    "select coalesce(sum(unsynced_older), 0) from folders where account_id = ?1",
                    [&id],
                    |r| r.get(0),
                )?;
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
            return Err(Error::Invalid(vec![crate::Issue {
                path: vec!["months".into()],
                message: "Number must be between 0 and 600".into(),
            }]));
        }
        let (store, id) = (self.store.clone(), account_id.to_string());
        blocking(move || {
            store.with(|c| c.execute("update accounts set sync_months = ?2 where id = ?1", params![id, months]))
        })
        .await?
        .map_err(sql)?;
        Ok(())
    }

    /// The account's folder list and its Inbox, from the server.
    pub async fn sync_account(&self, account_id: &str) -> Result<(), Error> {
        let id = account_id.to_string();
        // a connection lost on the way is tried once more at once, on a new one
        self.once(format!("a:{id}"), || async {
            match self.sync_account_now(&id).await {
                Err(e) if is_lost(&e) => self.sync_account_now(&id).await,
                r => r,
            }
        })
        .await
    }

    async fn sync_account_now(&self, account_id: &str) -> Result<(), Error> {
        self.send_queued(account_id).await;
        let (imap, _) = self.account_servers(account_id).await?;
        let mut s = self.imap_session(&imap).await.map_err(refused)?;
        let list_changed = self.sync_folder_list(&mut s, &imap, account_id).await?;
        let inbox = self.position_where(account_id, "special_use = '\\Inbox'").await?;
        let inbox_changed = match &inbox {
            Some(p) => self.sync_folder_safe(&mut s, p.clone()).await.unwrap_or(false),
            None => false,
        };
        self.note_alerts(account_id, &mut s);
        self.imap_done(&imap, s).await;
        if list_changed || inbox_changed {
            self.publish(Event::Sync { account_id: account_id.into(), folder_id: inbox.map(|p| p.id.to_string()) });
        }
        self.prefetch_bodies(account_id);
        // a sender you said No to may be one you know now (you wrote to them, starred their mail)
        self.forgive_known_later();
        Ok(())
    }

    /// Every folder of the account brought up to date, one after another on one connection: for when the server
    /// says it dropped change notices it couldn't keep up with (NOTIFY's NOTIFICATIONOVERFLOW), so any folder may have
    /// changed unannounced. The folder list first; folders that can't be opened or read are left out, and a lost
    /// connection leaves the rest to the next sync.
    pub(crate) async fn sync_every_folder(&self, account_id: &str) -> Result<(), Error> {
        let id = account_id.to_string();
        self.once(format!("all:{id}"), || async {
            self.send_queued(&id).await;
            let (imap, _) = self.account_servers(&id).await?;
            let mut s = self.imap_session(&imap).await.map_err(refused)?;
            let list_changed = self.sync_folder_list(&mut s, &imap, &id).await?;
            let (store, account) = (self.store.clone(), id.clone());
            let folders: Vec<Position> = blocking(move || {
                store.with(|c| {
                    let mut q = c.prepare(
                        "select * from folders where account_id = ?1 and selectable and open_refused_at is null
                           and unavailable_at is null and (rights is null or instr(rights, 'r') > 0)
                         order by special_use = '\\Inbox' desc, path",
                    )?;
                    q.query_map([&account], position)?.collect::<rusqlite::Result<Vec<_>>>()
                })
            })
            .await?
            .map_err(sql)?;
            for p in folders {
                let fid = p.id.to_string();
                match self.sync_folder_safe(&mut s, p).await {
                    Ok(true) => self.publish(Event::Sync { account_id: id.clone(), folder_id: Some(fid) }),
                    Ok(false) => {}
                    Err(e) if is_lost(&e) => break,
                    Err(_) => {}
                }
            }
            self.note_alerts(&id, &mut s);
            self.imap_done(&imap, s).await;
            if list_changed {
                self.publish(Event::Sync { account_id: id.clone(), folder_id: None });
            }
            self.prefetch_bodies(&id);
            Ok(())
        })
        .await
    }

    /// One folder, from the server.
    pub async fn sync_folder(&self, folder_id: &str) -> Result<(), Error> {
        let fid = folder_id.parse::<i64>().unwrap_or(-1);
        self.once(format!("f:{fid}"), || async move {
            let Some(p) = self.position_where_id(fid).await? else { return Ok(()) };
            self.send_queued(&p.account_id).await;
            let (imap, _) = self.account_servers(&p.account_id).await?;
            let mut s = self.imap_session(&imap).await.map_err(refused)?;
            let changed = self.sync_folder_safe(&mut s, p.clone()).await;
            self.note_alerts(&p.account_id, &mut s);
            self.imap_done(&imap, s).await;
            if changed? {
                self.publish(Event::Sync { account_id: p.account_id.clone(), folder_id: Some(p.id.to_string()) });
            }
            self.prefetch_bodies(&p.account_id);
            self.forgive_known_later();
            Ok(())
        })
        .await
    }

    /// [`Core::sync_folder`] as a boxed future: a sync that retries itself refers to its own future, which the
    /// compiler can only see is thread-safe through a box.
    fn sync_folder_later(
        &self,
        id: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Error>> + Send>> {
        let core = self.clone();
        Box::pin(async move { core.sync_folder(&id.to_string()).await })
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
            store.with(|c| {
                c.query_row(&format!("select * from folders where account_id = ?1 and {cond}"), [&id], position)
                    .optional()
            })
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
    pub(crate) async fn sync_folder_list(
        &self,
        s: &mut Session,
        imap: &Server,
        account_id: &str,
    ) -> Result<bool, Error> {
        let (listed, own_prefix) = s.list_with_prefix().await.map_err(refused)?;
        let acl = s.has("ACL");
        let now = now_ms();
        // what's known of someone else's folders: one that won't open isn't asked about, nor one in quarantine
        let known: HashMap<String, Known> = {
            let id = account_id.to_string();
            self.write(move |c| {
                let mut q = c.prepare(
                    "select path, open_refused_at, unavailable_at, rights, drops, dropped_at from folders
                     where account_id = ?1 and namespace <> 'personal'",
                )?;
                q.query_map([&id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        Known {
                            refused: r.get::<_, Option<i64>>(1)?.is_some() || r.get::<_, Option<i64>>(2)?.is_some(),
                            rights: r.get(3)?,
                            quarantined: quarantined(r.get(4)?, r.get(5)?, now),
                        },
                    ))
                })?
                .collect()
            })
            .await?
        };
        let is_quarantined = |path: &str| known.get(path).is_some_and(|k| k.quarantined);
        // the connection went away while asking about this folder: what was read is saved, then the sync stops (and
        // is tried again on a new connection)
        let mut dropped_at: Option<String> = None;
        // counts: your own folders all at once; someone else's one by one, so a server that hangs up on one is caught
        let own: Vec<String> = listed
            .iter()
            .filter(|f| f.selectable && f.namespace == Namespace::Personal)
            .map(|f| f.path.clone())
            .collect();
        let mut counts = s.counts(&own).await.map_err(refused)?;
        for f in listed.iter().filter(|f| f.selectable && f.namespace != Namespace::Personal) {
            if is_quarantined(&f.path) {
                continue;
            }
            match s.counts(std::slice::from_ref(&f.path)).await {
                Ok(c) => counts.extend(c),
                Err(_) => {
                    dropped_at = Some(f.path.clone());
                    break;
                }
            }
        }
        let mut rights: HashMap<String, Option<String>> = HashMap::new();
        let shared: Vec<&Listed> =
            listed.iter().filter(|f| f.namespace != Namespace::Personal && f.selectable).collect();
        if acl && !shared.is_empty() && dropped_at.is_none() {
            match AclSession::open(imap).await {
                Ok(mut a) => {
                    for f in shared {
                        match known.get(&f.path) {
                            Some(k) if k.quarantined => {
                                rights.insert(
                                    f.path.clone(),
                                    Some(k.rights.clone().unwrap_or_else(|| QUARANTINE_RIGHTS.into())),
                                );
                                continue;
                            }
                            Some(k) if k.refused => continue,
                            _ => {}
                        }
                        match a.my_rights(&f.path).await {
                            Ok(r) => {
                                rights.insert(f.path.clone(), r);
                            }
                            // the connection went: the rest keep their last known rights
                            Err(_) => {
                                dropped_at = Some(f.path.clone());
                                break;
                            }
                        }
                    }
                    a.logout().await;
                }
                Err(e) => crate::note!("shared folders' rights not read: {e}"),
            }
        }
        let quarantine: HashSet<String> = known.iter().filter(|(_, k)| k.quarantined).map(|(p, _)| p.clone()).collect();
        let (store, account_id) = (self.store.clone(), account_id.to_string());
        let account = account_id.clone();
        let (changed, probe) = blocking(move || {
            store.with(|c| -> rusqlite::Result<(bool, Vec<(i64, String)>)> {
                let tx = c.transaction()?;
                let mut changed = tx.execute(
                    "update accounts set supports_acl = ?2 where id = ?1 and supports_acl is not ?2",
                    params![account_id, acl],
                )? > 0;
                // where the top of your own folders is (the folder list draws its tree from it)
                changed |= if own_prefix.is_empty() {
                    tx.execute("delete from settings where key = ?1", [prefix_key(&account_id)])?
                } else {
                    tx.execute(
                        "insert into settings (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value
                           where value is not excluded.value",
                        params![prefix_key(&account_id), own_prefix],
                    )?
                } > 0;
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
                    // in quarantine: nothing more is asked or decided about it
                    if personal || quarantine.contains(&f.path) {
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
                    // messages moved here while offline whose move hasn't reached the server: the server still has
                    // them where they were, so they are mirrored there again instead of going with this folder (the
                    // queued move is given up when the queue is sent: its folder is gone)
                    tx.execute(
                        "update or ignore messages set folder_id = p.folder_id, uid = p.uid from pending_changes p
                         where p.message_id = messages.id and p.action = 'move' and p.dest_folder_id = ?1
                           and messages.folder_id = ?1 and messages.uid < 0 and p.uid > 0
                           and p.folder_id in (select id from folders where id <> ?1)",
                        [id],
                    )?;
                    changed |= tx.execute("delete from folders where id = ?1", [id])? > 0;
                }
                // someone else's folders that answer STATUS but may not open: try opening those never synced (once a
                // day) and those that wouldn't open before, so they come back once they work
                let probe = {
                    let mut q = tx.prepare(
                        "select id, path from folders where account_id = ?1 and namespace <> 'personal' and selectable
                           and not (drops >= 2 and dropped_at > ?4 - 7 * 86400000)
                           and (open_refused_at is not null or (last_synced_at is null and (open_checked_at is null or open_checked_at < ?2)))
                         order by open_checked_at asc nulls first limit ?3",
                    )?;
                    q.query_map(params![account_id, now - DAY_MS, OPEN_PROBE_BUDGET, now], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<rusqlite::Result<Vec<(i64, String)>>>()?
                };
                tx.commit()?;
                Ok((changed, probe))
            })
        })
        .await?
        .map_err(sql)?;
        let mut changed = changed;
        if let Some(path) = dropped_at {
            let account = account.clone();
            self.write(move |c| note_drop(c, &account, &path, now_ms())).await?;
            return Err(Error::Refused(Refusal::Lost, "The mail server closed the connection.".into()));
        }
        for (id, path) in probe {
            let opened = match s.examine(&path).await {
                Ok(()) => {
                    s.unselect().await;
                    Some(true)
                }
                Err(ImapError::Refused(_)) => Some(false),
                Err(e @ ImapError::Lost(_)) => {
                    let account = account.clone();
                    self.write(move |c| note_drop(c, &account, &path, now_ms())).await?;
                    return Err(refused(e));
                }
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
                        Some(false) => c.execute(
                            "update folders set open_refused_at = ?2 where id = ?1 and open_refused_at is null",
                            params![id, now],
                        )?,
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
        let result = self.sync_folder_with(s, &p).await;
        {
            let mut r = self.syncs.lock().unwrap_or_else(|p| p.into_inner());
            match &result {
                Err(e) if is_lost(e) => {
                    let n = r.streak.entry(p.id).or_insert(0);
                    *n += 1;
                    if *n <= LOST_RETRIES {
                        // not recorded: tried again shortly, on a new connection
                        let (core, id, wait) = (self.clone(), p.id, LOST_RETRY_AFTER * *n);
                        r.retrying.insert(id);
                        drop(r);
                        tokio::spawn(async move {
                            tokio::time::sleep(wait).await;
                            let run = core.sync_folder_later(id);
                            core.syncs.lock().unwrap_or_else(|p| p.into_inner()).retrying.remove(&id);
                            let _ = run.await;
                        });
                        return result;
                    }
                }
                _ => {
                    r.streak.remove(&p.id);
                }
            }
        }
        match result {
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
                    let (id, now, no_perm) =
                        (p.id, now_ms(), m.contains("NOPERM") || m.to_lowercase().contains("permission"));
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
                let _ = blocking(move || {
                    store.with(|c| c.execute("update folders set sync_error = ?2 where id = ?1", params![p.id, words]))
                })
                .await;
                Err(e)
            }
        }
    }

    async fn sync_folder_with(&self, s: &mut Session, f: &Position) -> Result<bool, Error> {
        // QRESYNC: deletions and flag changes since the last sync come with opening the folder
        let (sel, resync): (Selected, Option<Resync>) = match (f.uidvalidity, f.highestmodseq) {
            (Some(uv), Some(ms)) if s.has("QRESYNC") && qresync_allowed() && uv > 0 && ms > 0 => {
                let fid = f.id;
                let known: Vec<u32> = self
                    .read(move |c| {
                        let mut q = c.prepare("select uid from messages where folder_id = ?1 and uid > 0")?;
                        q.query_map([fid], |r| r.get::<_, i64>(0))?.map(|r| r.map(|u| u as u32)).collect()
                    })
                    .await?;
                s.select_qresync(&f.path, uv as u32, ms as u64, &known).await.map_err(refused)?
            }
            _ => (s.select(&f.path).await.map_err(refused)?, None),
        };
        let mut f = f.clone();
        let mut changed = false;
        // 0 kept (by versions before 1.3.8) is no UIDVALIDITY at all
        let kept = f.uidvalidity.filter(|v| *v != 0);
        let mut renumbered = kept.is_some_and(|v| v != i64::from(sel.uid_validity));
        // nothing to go by (the server gives no UIDVALIDITY, or sends 0, or the mirror has none): the mirror's UIDs
        // are checked against the messages' Message-IDs, and a folder whose UIDs name other messages now is mirrored
        // afresh as a renumbered one is
        if !renumbered && (sel.uid_validity == 0 || kept.is_none()) {
            renumbered = self.uids_moved(s, f.id).await?;
            if renumbered {
                crate::note!(
                    "folder {} has no UIDVALIDITY on the server and its UIDs name other messages now; syncing it afresh",
                    f.id
                );
            }
        }
        if renumbered {
            // every UID known here means nothing now: the mirror goes, and what still waits to be done with one is
            // pinned to the old UIDVALIDITY, so it's never done to whatever message has that UID now
            let fid = f.id;
            self.write(move |c| {
                let tx = c.transaction()?;
                pin_uidvalidity(&tx, fid)?;
                tx.execute("delete from messages where folder_id = ?1", [fid])?;
                tx.commit()
            })
            .await?;
            f.highestmodseq = None;
            f.window_start = None;
            f.unsynced_older = 0;
            f.uidnext = None;
            changed = true;
        }
        let fid = f.id;
        let count = |store: store::Store| async move {
            blocking(move || {
                store.with(|c| {
                    c.query_row("select count(*) from messages where folder_id = ?1", [fid], |r| r.get::<_, i64>(0))
                })
            })
            .await?
            .map_err(sql)
        };
        let had = count(self.store.clone()).await?;
        // new mail is everything from where the last sync ended (older mail left on the server may have higher UIDs)
        let max_uid: i64 = match f.uidnext {
            Some(n) => n - 1,
            None => {
                let store = self.store.clone();
                blocking(move || {
                    store.with(|c| {
                        c.query_row("select coalesce(max(uid), 0) from messages where folder_id = ?1", [fid], |r| {
                            r.get(0)
                        })
                    })
                })
                .await?
                .map_err(sql)?
            }
        };
        let (mut window_start, mut older) = (f.window_start, f.unsynced_older);
        let mut inserted = 0usize;
        // a server that leaves UIDNEXT out of its answer (it must send it, but some old ones don't): unknown, so new mail
        // is looked for every time, from just past the newest UID known
        let uid_next_known = sel.uid_next > 0;
        let mut next_uid = if uid_next_known { i64::from(sel.uid_next) } else { max_uid + 1 };
        // 1) new messages, newest first so the top of the list fills in first
        if sel.exists > 0 && (!uid_next_known || i64::from(sel.uid_next) > max_uid + 1) {
            let mut fresh: Vec<u32>;
            if had == 0 {
                let months = self.sync_window(&f.account_id).await?.months.unwrap_or(DEFAULT_MONTHS);
                if months > 0 && sel.exists > CAP_MIN_MESSAGES {
                    let since = brevduva_time::local_now()
                        .date()
                        .saturating_sub(brevduva_time::Span::new().months(months.min(1200)));
                    fresh = s.uid_search(crate::mail::imap::since(since)).await.map_err(refused)?;
                    older = i64::from(sel.exists).saturating_sub(fresh.len() as i64).max(0);
                    window_start = (older > 0).then(|| brevduva_time::utc_wall_ms(since.at(0, 0, 0, 0)));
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
        let mut vanished = 0;
        if let Some(r) = resync {
            // only what changed since the last sync, from the server's answer to opening the folder
            changed |= self.update_flags(fid, r.flags).await? > 0;
            if !r.vanished.is_empty() {
                let uids = r.vanished;
                vanished = self
                    .write(move |c| {
                        let tx = c.transaction()?;
                        let mut n = 0;
                        {
                            let mut q = tx.prepare("delete from messages where folder_id = ?1 and uid = ?2")?;
                            for u in uids {
                                n += q.execute(params![fid, u])?;
                            }
                        }
                        tx.commit()?;
                        Ok(n)
                    })
                    .await?;
                changed |= vanished > 0;
            }
        } else if had > 0 {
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
        // 2b) the kind of Inbox mail mirrored before kinds were kept, a batch per sync (the split inbox)
        changed |= self.backfill_categories(s, fid).await? > 0;
        // 3) deletions: a cheap count check, a UID diff only when it disagrees (mail older than the window isn't counted)
        let after = if inserted > 0 || vanished > 0 { count(self.store.clone()).await? } else { had };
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
                    "update folders set uidvalidity = nullif(?2, 0), uidnext = ?3, highestmodseq = ?4, last_synced_at = ?5, sync_error = null,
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

    /// Whether some of the mirrored UIDs of the open folder name other messages on the server now (by their
    /// Message-IDs, for a sample spread over the folder): for a folder whose server gives no UIDVALIDITY.
    pub(crate) async fn uids_moved(&self, s: &mut Session, fid: i64) -> Result<bool, Error> {
        let mirror: HashMap<u32, Option<String>> = self
            .read(move |c| {
                let mut q = c.prepare("select uid, message_id from messages where folder_id = ?1 and uid > 0")?;
                q.query_map([fid], |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, Option<String>>(1)?)))?.collect()
            })
            .await?;
        if mirror.is_empty() {
            return Ok(false);
        }
        let mut uids: Vec<u32> = mirror.keys().copied().collect();
        uids.sort_unstable();
        let server = s.fetch_message_ids(&spread(&uids, UID_CHECK_SAMPLE)).await.map_err(refused)?;
        Ok(uids_name_others(&mirror, &server))
    }

    /// Fetches these messages (in the selected folder) into the mirror, newest first in chunks; a big import waits
    /// its turn. Returns how many came.
    pub(crate) async fn import(&self, s: &mut Session, fid: i64, uids: &[u32]) -> Result<usize, Error> {
        let run = async {
            let mut n = 0;
            let mut invites = Vec::new();
            let mut stored = Vec::new();
            let mut came = Vec::new();
            for chunk in uids.chunks(CHUNK) {
                let rows = s.fetch_rows(chunk).await.map_err(refused)?;
                // flags the server sent unasked, of messages not asked for: only for those already mirrored
                let updates = s.take_flag_updates();
                if !updates.is_empty() {
                    self.update_flags(fid, updates).await?;
                }
                invites.extend(rows.iter().filter(|r| r.invite).map(|r| r.uid));
                stored.extend(rows.iter().map(|r| r.uid));
                came.extend(rows.iter().map(|r| (r.uid, r.received)));
                n += self.store_rows(fid, rows).await?;
            }
            if n > 0 {
                // the text index has more to do
                let account = self
                    .read(move |c| {
                        c.query_row("select account_id from folders where id = ?1", [fid], |r| r.get::<_, String>(0))
                    })
                    .await;
                if let Ok(a) = account {
                    self.forget_index_counts(&a);
                    self.queue_invites(&a, fid, invites);
                    // an answer ends its follow-up reminder; a muted conversation's new mail skips the Inbox, and a refused
                    // sender's goes to Junk
                    self.follow_ups_after_new_mail(&a).await;
                    self.mute_new_mail(&a, fid, &stored).await;
                    self.screen_new_mail(&a, fid, &came).await;
                }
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
        out.map_err(|_| {
            Error::Refused(
                Refusal::Unavailable,
                "Importing this folder took too long; it continues with the next sync".into(),
            )
        })?
    }

    /// How big imports are doing.
    pub fn sync_status(&self) -> SyncStatus {
        let c = self.heavy.counts.lock().unwrap_or_else(|p| p.into_inner());
        SyncStatus { limit: HEAVY_LIMIT, running: c.running, waiting: c.waiting, peak: c.peak }
    }

    fn is_queued(&self, fid: &str) -> bool {
        fid.parse::<i64>()
            .is_ok_and(|id| self.heavy.counts.lock().unwrap_or_else(|p| p.into_inner()).queued.contains(&id))
    }

    /// Whether a folder (or its account) is being synced, its older mail loaded, or it waits for a turn.
    fn folder_state(&self, f: &mut Folder) {
        f.syncing = self.is_syncing(&format!("f:{}", f.id))
            || self.is_syncing(&format!("a:{}", f.account_id))
            || self.is_syncing(&format!("o:{}", f.id))
            || f.id
                .parse::<i64>()
                .is_ok_and(|id| self.syncs.lock().unwrap_or_else(|p| p.into_inner()).retrying.contains(&id));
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
                let mut s = self.imap_session(&imap).await.map_err(refused)?;
                let result = async {
                    // the UIDs below are compared with the mirror's: only while they mean the same messages
                    if let Err(e) = s.select_kept(&p.path, kept_uidvalidity(p.uidvalidity)).await {
                        if matches!(e, ImapError::UidsChanged(_)) {
                            self.sync_soon(fid);
                        }
                        return Err(refused(e));
                    }
                    let have: HashSet<u32> = self.write(move |c| mirrored_uids(c, fid, i64::MAX)).await?;
                    let day = brevduva_time::utc_date(start).unwrap_or_else(|| brevduva_time::utc_now().date());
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
                self.imap_done(&imap, s).await;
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

    pub(crate) async fn write<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut rusqlite::Connection) -> rusqlite::Result<R> + Send + 'static,
    ) -> Result<R, Error> {
        let store = self.store.clone();
        blocking(move || store.with(f)).await?.map_err(sql)
    }

    /// Adds new messages (and, for ones already there, their flags). Returns how many rows came.
    pub(crate) async fn store_rows(&self, fid: i64, rows: Vec<Row>) -> Result<usize, Error> {
        let n = rows.len();
        let account: String = self
            .read(move |c| c.query_row("select account_id from folders where id = ?1", [fid], |r| r.get(0)))
            .await?;
        // (starts what is known of the server's results from the mail already here, when that isn't kept yet)
        self.authserv_seen(&account).await?;
        let uids: Vec<u32> = rows.iter().map(|r| r.uid).collect();
        self.write(move |c| {
            let mut tx = c.transaction()?;
            // people you write with come from your own folders only: a shared folder's senders would stay behind after
            // the share ends
            let (account_id, personal, in_sent, in_drafts, in_inbox): (String, bool, bool, bool, bool) = tx.query_row(
                "select account_id, namespace = 'personal', coalesce(special_use, '') = '\\Sent', coalesce(special_use, '') = '\\Drafts',
                        coalesce(special_use, '') = '\\Inbox'
                   from folders where id = ?1",
                [fid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
            // whose sender the account's own server could not confirm (senders.rs)
            let unverified = crate::senders::judge(&tx, &account_id, personal && (in_sent || in_drafts), personal && in_inbox, &rows)?;
            let mut people: HashMap<String, (String, i64, i64, i64)> = HashMap::new();
            {
                let mut known = tx.prepare("select 1 from messages where folder_id = ?1 and uid = ?2")?;
                for r in &rows {
                    if !personal || known.exists(params![fid, r.uid])? {
                        continue;
                    }
                    let mut bump = |email: &str, name: &str, sent: bool| {
                        let email = email.trim().to_lowercase();
                        if !email.contains('@') {
                            return;
                        }
                        let p = people.entry(email).or_insert_with(|| (String::new(), 0, 0, r.date));
                        if p.0.is_empty() && !name.is_empty() {
                            p.0 = name.to_string();
                        }
                        if sent { p.2 += 1 } else { p.1 += 1 }
                        p.3 = p.3.max(r.date);
                    };
                    if in_sent {
                        for a in r.to.iter().chain(&r.cc) {
                            bump(&a.address, &a.name, true);
                        }
                    } else {
                        bump(&r.from_addr, &r.from_name, false);
                    }
                }
            }
            {
                let mut q = tx.prepare(
                    "insert into messages (folder_id, uid, message_id, in_reply_to, refs, subject, from_name, from_addr,
                       to_addrs, cc_addrs, date, flags, seen, flagged, size, has_attachments, search_text, category, encrypted, unverified)
                     values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)
                     on conflict (folder_id, uid) do update set flags = excluded.flags, seen = excluded.seen, flagged = excluded.flagged",
                )?;
                for (r, unverified) in rows.into_iter().zip(unverified) {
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
                        r.category.as_str(),
                        r.encrypted,
                        unverified,
                    ])?;
                }
            }
            {
                // conversations for what has none yet; a threading problem must not stop the sync (the rows are
                // threaded again at the next start)
                let ids: Vec<i64> = {
                    let mut q = tx.prepare(&format!(
                        "select id from messages where folder_id = ?1 and thread_id is null and uid in ({})",
                        uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
                    ))?;
                    q.query_map([fid], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
                };
                let sp = tx.savepoint()?;
                if crate::threads::assign(&sp, &account_id, &ids).is_ok() {
                    sp.commit()?;
                }
            }
            {
                // your own mail, and replies in your conversations, are from a person whatever their headers say
                let ids: Vec<i64> = tx
                    .prepare(&format!(
                        "select id from messages where folder_id = ?1 and uid in ({})",
                        uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
                    ))?
                    .query_map([fid], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                crate::screener::settle(&tx, &account_id, &ids)?;
            }
            if !people.is_empty() {
                let mut q = tx.prepare(
                    "insert into contacts (account_id, email, name, from_count, to_count, last_date) values (?1, ?2, ?3, ?4, ?5, ?6)
                     on conflict (account_id, email) do update set from_count = from_count + excluded.from_count,
                       to_count = to_count + excluded.to_count, last_date = max(last_date, excluded.last_date),
                       name = case when name = '' then excluded.name else name end",
                )?;
                for (email, (name, from, to, date)) in people {
                    q.execute(params![account_id, email, name, from, to, date])?;
                }
            }
            tx.commit()?;
            Ok(n)
        })
        .await
    }

    /// Changes made while offline go to the server first, so the sync that follows doesn't undo them.
    async fn send_queued(&self, account_id: &str) {
        if crate::changes::offline_changes()
            && let Err(e) = self.replay_pending(account_id).await
            && !matches!(e, Error::Refused(Refusal::Unavailable | Refusal::Lost, _))
        {
            crate::note!("queued changes: {e}");
        }
    }

    /// Writes the flags the server reported; returns how many messages really changed. Under the folder's flag lock:
    /// a change from the app that lands between this sync's read and its write isn't put back.
    async fn update_flags(&self, fid: i64, flags: Vec<(u32, Vec<String>)>) -> Result<usize, Error> {
        if flags.is_empty() {
            return Ok(0);
        }
        let lock = self.folder_flags_lock(fid);
        let _held = lock.lock().await;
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

/// QRESYNC is used where the server has it, unless BREVDUVA_QRESYNC=off (to compare, or to rule it out when a server
/// misbehaves).
fn qresync_allowed() -> bool {
    std::env::var("BREVDUVA_QRESYNC").map_or(true, |v| v != "off")
}

fn imap_all() -> crate::mail::imap::SearchKey<'static> {
    crate::mail::imap::SearchKey::All
}

pub(crate) fn refused(e: ImapError) -> Error {
    match e {
        ImapError::Lost(m) => Error::Refused(Refusal::Lost, m),
        ImapError::UidsChanged(m) => Error::Refused(Refusal::Gone, m),
        e => Error::Refused(Refusal::Unavailable, e.to_string()),
    }
}

fn is_lost(e: &Error) -> bool {
    matches!(e, Error::Refused(Refusal::Lost, _))
}

/// A lost sync is tried again this many times, 15 seconds apart and then 30, before it shows as the folder's error.
const LOST_RETRIES: u32 = 2;
const LOST_RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(15);

/// Someone else's folder whose server closed the connection twice within a day while asked about it (MYRIGHTS,
/// STATUS, opening it) isn't asked about again for a week: some servers crash on certain shared folders. Its rights
/// stay the last known ones, or read-only.
const QUARANTINE_RIGHTS: &str = "lr";
const DAY_MS: i64 = 86_400_000;

pub(crate) fn quarantined(drops: i64, dropped_at: Option<i64>, now: i64) -> bool {
    drops >= 2 && dropped_at.is_some_and(|t| now - t < 7 * DAY_MS)
}

/// Records a dropped connection for a folder; returns whether it's now quarantined.
pub(crate) fn note_drop(c: &rusqlite::Connection, account_id: &str, path: &str, now: i64) -> rusqlite::Result<bool> {
    let drops: Option<i64> = c
        .query_row(
            "update folders set drops = case when dropped_at > ?3 - 86400000 then drops + 1 else 1 end, dropped_at = ?3
             where account_id = ?1 and path = ?2 returning drops",
            params![account_id, path, now],
            |r| r.get(0),
        )
        .optional()?;
    if drops == Some(2) {
        crate::note!(
            "the mail server closed the connection twice when asked about a shared folder; not asking again for a week"
        );
    }
    Ok(drops.is_some_and(|d| d >= 2))
}

/// The UIDs a folder's mirror has for messages dated before `before`. A message moved while the server couldn't be
/// reached has a placeholder (negative) UID until the server has moved it: it names nothing there, so it's left out.
pub(crate) fn mirrored_uids(c: &rusqlite::Connection, fid: i64, before: i64) -> rusqlite::Result<HashSet<u32>> {
    let mut q = c.prepare("select uid from messages where folder_id = ?1 and uid > 0 and date < ?2")?;
    q.query_map(params![fid, before], |r| r.get::<_, u32>(0))?.collect()
}

/// Orders paths as JavaScript's `localeCompare` roughly does: case-insensitively first, then lower case first.
fn locale_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| b.cmp(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that leaves UIDNEXT out when a folder is opened: new mail is still looked for (from just past the
    /// newest UID known), and the next UID kept is the real one, not 0.
    #[tokio::test]
    async fn new_mail_is_found_without_uidnext() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let log = log.clone();
                tokio::spawn(async move {
                    let mut io = BufReader::new(tcp);
                    io.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
                    let mut line = String::new();
                    while io.read_line(&mut line).await.unwrap_or(0) > 0 {
                        let (tag, rest) = line.trim_end().split_once(' ').unwrap_or(("*", ""));
                        let (tag, rest) = (tag.to_string(), rest.to_ascii_uppercase());
                        log.lock().unwrap().push(rest.clone());
                        let answer = if rest.starts_with("CAPABILITY") {
                            format!("* CAPABILITY IMAP4rev1\r\n{tag} OK done\r\n")
                        } else if rest.starts_with("SELECT") {
                            // EXISTS and UIDVALIDITY, no UIDNEXT
                            format!("* 1 EXISTS\r\n* OK [UIDVALIDITY 100] ok\r\n{tag} OK done\r\n")
                        } else if rest.starts_with("UID SEARCH") {
                            format!("* SEARCH 5\r\n{tag} OK done\r\n")
                        } else if rest.starts_with("LOGOUT") {
                            format!("* BYE\r\n{tag} OK bye\r\n")
                        } else {
                            format!("{tag} OK done\r\n")
                        };
                        if io.get_mut().write_all(answer.as_bytes()).await.is_err() {
                            break;
                        }
                        line.clear();
                    }
                });
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let pw = core.secrets.seal("pw").unwrap();
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@x.test', '127.0.0.1', ?1, 'none', 'u', ?2, '127.0.0.1', 1, 'none', 'u', ?2, 0)",
                rusqlite::params![port, pw],
            )?;
            c.execute_batch(
                "insert into folders (id, account_id, path, name, special_use, uidvalidity, selectable) values (1, 'a', 'INBOX', 'INBOX', '\\Inbox', 100, 1);
                 insert into messages (id, folder_id, uid, date) values (10, 1, 5, 0);",
            )
        })
        .await
        .unwrap();
        core.sync_folder("1").await.unwrap();
        assert!(seen.lock().unwrap().iter().any(|c| c == "UID SEARCH UID 6:*"), "{:?}", seen.lock().unwrap());
        let next: Option<i64> =
            core.read(|c| c.query_row("select uidnext from folders where id = 1", [], |r| r.get(0))).await.unwrap();
        assert_eq!(next, Some(6));
    }

    /// A server that keeps every folder under "INBOX." (Courier, Cyrus, Dovecot with `prefix = INBOX.`): the folder
    /// list sync keeps the prefix, the folders under it carry it (the folder list draws them at the top, not inside
    /// Inbox), and it goes when the server no longer has one or the account is removed.
    #[tokio::test]
    async fn the_prefix_of_your_own_folders_is_kept_and_given_out() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let personal = Arc::new(Mutex::new(r#"(("INBOX." "."))"#.to_string()));
        let ns = personal.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let ns = ns.clone();
                tokio::spawn(async move {
                    let mut io = BufReader::new(tcp);
                    io.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
                    let mut line = String::new();
                    while io.read_line(&mut line).await.unwrap_or(0) > 0 {
                        let (tag, rest) = line.trim_end().split_once(' ').unwrap_or(("*", ""));
                        let (tag, rest) = (tag.to_string(), rest.to_ascii_uppercase());
                        let answer = if rest.starts_with("CAPABILITY") {
                            format!("* CAPABILITY IMAP4rev1 NAMESPACE SPECIAL-USE\r\n{tag} OK done\r\n")
                        } else if rest.starts_with("NAMESPACE") {
                            format!("* NAMESPACE {} NIL NIL\r\n{tag} OK done\r\n", ns.lock().unwrap())
                        } else if rest.starts_with("LIST") {
                            format!(
                                "* LIST (\\HasChildren) \".\" INBOX\r\n* LIST (\\HasNoChildren \\Sent) \".\" INBOX.Sent\r\n\
                                 * LIST (\\HasChildren) \".\" INBOX.Projects\r\n* LIST (\\HasNoChildren) \".\" INBOX.Projects.Acme\r\n{tag} OK done\r\n"
                            )
                        } else if rest.starts_with("LOGOUT") {
                            format!("* BYE\r\n{tag} OK bye\r\n")
                        } else {
                            format!("{tag} OK done\r\n")
                        };
                        if io.get_mut().write_all(answer.as_bytes()).await.is_err() {
                            break;
                        }
                        line.clear();
                    }
                });
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let pw = core.secrets.seal("pw").unwrap();
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@x.test', '127.0.0.1', ?1, 'none', 'u', ?2, '127.0.0.1', 1, 'none', 'u', ?2, 0)",
                rusqlite::params![port, pw],
            )
        })
        .await
        .unwrap();
        let list = async || {
            let (imap, _) = core.account_servers("a").await.unwrap();
            let mut s = Session::open(&imap).await.unwrap();
            core.sync_folder_list(&mut s, &imap, "a").await.unwrap();
            s.logout().await;
            core.folders("a").await.unwrap()
        };
        let folders = list().await;
        let prefix =
            |path: &str| folders.iter().find(|f| f.path == path).unwrap_or_else(|| panic!("{path}")).prefix.clone();
        assert_eq!(prefix("INBOX"), None);
        assert_eq!(prefix("INBOX.Sent"), Some("INBOX.".into()));
        assert_eq!(prefix("INBOX.Projects"), Some("INBOX.".into()));
        assert_eq!(prefix("INBOX.Projects.Acme"), Some("INBOX.".into()));
        let acme = folders.iter().find(|f| f.path == "INBOX.Projects.Acme").unwrap();
        assert_eq!(core.folder(&acme.id).await.unwrap().prefix.as_deref(), Some("INBOX."));
        assert_eq!(serde_json::to_value(acme).unwrap()["prefix"], "INBOX.");
        // a server with no prefix (any more): none is given, and the folder list's JSON is as before
        *personal.lock().unwrap() = r#"(("" "."))"#.to_string();
        let folders = list().await;
        assert!(folders.iter().all(|f| f.prefix.is_none()));
        assert!(serde_json::to_value(&folders[0]).unwrap().get("prefix").is_none());
        *personal.lock().unwrap() = r#"(("INBOX." "."))"#.to_string();
        list().await;
        core.remove_account("a").await.unwrap();
        let left: i64 = core
            .read(|c| c.query_row("select count(*) from settings where key like 'folder-prefix:%'", [], |r| r.get(0)))
            .await
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn mirrored_uids_are_checked_by_message_id() {
        let all: Vec<u32> = (1..=1000).collect();
        let some = spread(&all, 5);
        assert_eq!(some, [1, 250, 500, 750, 1000]);
        assert_eq!(spread(&[3, 9], 50), [3, 9]);
        assert_eq!(spread(&all, 1), [1000]);
        assert!(spread(&all, 0).is_empty());
        assert_eq!(spread(&all, UID_CHECK_SAMPLE).len(), UID_CHECK_SAMPLE);
        let id = |s: &str| Some(s.to_string());
        let mirror: HashMap<u32, Option<String>> =
            [(1, id("<a@x>")), (2, None), (3, id("<c@x>"))].into_iter().collect();
        // the same messages (and one gone, which is a deletion): nothing moved
        assert!(!uids_name_others(&mirror, &[(1, id("<a@x>")), (2, None)]));
        // another message under a mirrored UID, with or without a Message-ID
        assert!(uids_name_others(&mirror, &[(1, id("<a@x>")), (3, id("<z@x>"))]));
        assert!(uids_name_others(&mirror, &[(2, id("<new@x>"))]));
        assert!(uids_name_others(&mirror, &[(3, None)]));
        // UIDs the mirror doesn't have prove nothing
        assert!(!uids_name_others(&mirror, &[(9, id("<q@x>"))]));
    }

    /// A server that answers SELECT with `select` (its UIDVALIDITY line, if any) and FETCH of Message-IDs with
    /// `ids`; what it was asked is logged.
    async fn no_uidvalidity_server(
        select: &'static str,
        ids: &'static str,
    ) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let log = log.clone();
                tokio::spawn(async move {
                    let mut io = BufReader::new(tcp);
                    io.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
                    let mut line = String::new();
                    while io.read_line(&mut line).await.unwrap_or(0) > 0 {
                        let (tag, rest) = line.trim_end().split_once(' ').unwrap_or(("*", ""));
                        let (tag, rest) = (tag.to_string(), rest.to_ascii_uppercase());
                        log.lock().unwrap().push(rest.clone());
                        let answer = if rest.starts_with("CAPABILITY") {
                            format!("* CAPABILITY IMAP4rev1\r\n{tag} OK done\r\n")
                        } else if rest.starts_with("SELECT") {
                            format!("* 2 EXISTS\r\n{select}* OK [UIDNEXT 7] ok\r\n{tag} OK done\r\n")
                        } else if rest.starts_with("UID FETCH") && rest.contains("MESSAGE-ID") {
                            format!("{ids}{tag} OK done\r\n")
                        } else if rest.starts_with("UID SEARCH") {
                            format!("* SEARCH 5 6\r\n{tag} OK done\r\n")
                        } else if rest.starts_with("UID FETCH") && rest.contains("FLAGS") && !rest.contains("BODY") {
                            format!(
                                "* 1 FETCH (UID 5 FLAGS (\\Seen))\r\n* 2 FETCH (UID 6 FLAGS ())\r\n{tag} OK done\r\n"
                            )
                        } else if rest.starts_with("LOGOUT") {
                            format!("* BYE\r\n{tag} OK bye\r\n")
                        } else {
                            format!("{tag} OK done\r\n")
                        };
                        if io.get_mut().write_all(answer.as_bytes()).await.is_err() {
                            break;
                        }
                        line.clear();
                    }
                });
            }
        });
        (port, seen)
    }

    async fn core_with_inbox(port: u16, uidvalidity: &'static str) -> (tempfile::TempDir, Core) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let pw = core.secrets.seal("pw").unwrap();
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@x.test', '127.0.0.1', ?1, 'none', 'u', ?2, '127.0.0.1', 1, 'none', 'u', ?2, 0)",
                rusqlite::params![port, pw],
            )?;
            c.execute_batch(&format!(
                "insert into folders (id, account_id, path, name, special_use, uidvalidity, uidnext, selectable) values (1, 'a', 'INBOX', 'INBOX', '\\Inbox', {uidvalidity}, 7, 1);
                 insert into messages (id, folder_id, uid, message_id, date) values (10, 1, 5, '<five@x>', 0), (11, 1, 6, '<six@x>', 0);
                 insert into pending_changes (account_id, folder_id, uid, action, created_at) values ('a', 1, 6, 'expunge', 0);"
            ))
        })
        .await
        .unwrap();
        (dir, core)
    }

    /// A server that gives no UIDVALIDITY (or 0): sync goes on. While the mirrored UIDs still carry the same
    /// Message-IDs the mirror stays; the folder keeps no UIDVALIDITY (not 0).
    #[tokio::test]
    async fn a_folder_without_uidvalidity_syncs_and_keeps_its_mirror() {
        let ids = "* 1 FETCH (UID 5 BODY[HEADER.FIELDS (MESSAGE-ID)] {24}\r\nMessage-ID: <five@x>\r\n\r\n)\r\n* 2 FETCH (UID 6 BODY[HEADER.FIELDS (MESSAGE-ID)] {23}\r\nMessage-ID: <six@x>\r\n\r\n)\r\n";
        for (select, kept) in [("", "null"), ("* OK [UIDVALIDITY 0] ok\r\n", "0")] {
            let (port, seen) = no_uidvalidity_server(select, ids).await;
            let (_dir, core) = core_with_inbox(port, kept).await;
            core.sync_folder("1").await.unwrap();
            // checked before the queued deletion was sent, and again by the sync
            let asked = seen.lock().unwrap().clone();
            let check = asked
                .iter()
                .position(|c| c.starts_with("UID FETCH 5:6 ") && c.contains("MESSAGE-ID"))
                .expect("checked");
            let store = asked.iter().position(|c| c.starts_with("UID STORE 6 ")).expect("sent");
            assert!(check < store, "{asked:?}");
            let (msgs, uv, pending): (i64, Option<i64>, Option<i64>) = core
                .read(|c| c.query_row("select (select count(*) from messages where folder_id = 1), (select uidvalidity from folders where id = 1), (select uidvalidity from pending_changes)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))))
                .await
                .unwrap();
            assert_eq!((msgs, uv, pending), (2, None, None), "{select}");
            let left: i64 =
                core.read(|c| c.query_row("select count(*) from pending_changes", [], |r| r.get(0))).await.unwrap();
            assert_eq!(left, 0);
        }
    }

    /// Without UIDVALIDITY, a mirrored UID that names another message now makes the folder be mirrored afresh, and
    /// the changes queued under the old numbering are set aside (pinned to 0), never sent.
    #[tokio::test]
    async fn a_folder_without_uidvalidity_that_was_renumbered_is_mirrored_afresh() {
        let ids = "* 1 FETCH (UID 5 BODY[HEADER.FIELDS (MESSAGE-ID)] {24}\r\nMessage-ID: <five@x>\r\n\r\n)\r\n* 2 FETCH (UID 6 BODY[HEADER.FIELDS (MESSAGE-ID)] {25}\r\nMessage-ID: <other@x>\r\n\r\n)\r\n";
        let (port, seen) = no_uidvalidity_server("", ids).await;
        let (_dir, core) = core_with_inbox(port, "null").await;
        core.sync_folder("1").await.unwrap();
        let (old, pending): (i64, Option<i64>) = core
            .read(|c| c.query_row("select (select count(*) from messages where id in (10, 11)), (select uidvalidity from pending_changes)", [], |r| Ok((r.get(0)?, r.get(1)?))))
            .await
            .unwrap();
        // the queued deletion was not sent (its UID names another message now): given up and reported
        assert_eq!((old, pending), (0, None));
        assert!(
            !seen.lock().unwrap().iter().any(|c| c.contains("STORE") || c.contains("EXPUNGE")),
            "{:?}",
            seen.lock().unwrap()
        );
        let failed: i64 =
            core.read(|c| c.query_row("select count(*) from pending_failures", [], |r| r.get(0))).await.unwrap();
        assert_eq!(failed, 1);
        // a change made before, pinned when such a folder is mirrored afresh, is set aside for good: no folder's
        // UIDVALIDITY is 0
        assert!(
            !crate::mail::mailbox::Selected { exists: 0, uid_validity: 0, uid_next: 0, highest_modseq: None }
                .same_uids(kept_uidvalidity(Some(0)))
        );
        let (_d, c2) = core_with_inbox(port, "null").await;
        c2.read(|c| crate::sync::pin_uidvalidity(c, 1)).await.unwrap();
        let pinned: Option<i64> =
            c2.read(|c| c.query_row("select uidvalidity from pending_changes", [], |r| r.get(0))).await.unwrap();
        assert_eq!(pinned, Some(0));
        // a folder that had a real UIDVALIDITY and now gives none is renumbered as far as the mirror knows
        let (port, _) = no_uidvalidity_server("", ids).await;
        let (_dir, core) = core_with_inbox(port, "100").await;
        core.sync_folder("1").await.unwrap();
        let (msgs, failed): (i64, i64) = core.read(|c| c.query_row("select (select count(*) from messages where id in (10, 11)), (select count(*) from pending_failures)", [], |r| Ok((r.get(0)?, r.get(1)?)))).await.unwrap();
        assert_eq!((msgs, failed), (0, 1));
    }

    #[test]
    fn two_drops_in_a_day_quarantine_a_folder_for_a_week() {
        let dir = tempfile::tempdir().unwrap();
        let store = store::Store::open(dir.path()).unwrap();
        store.with(|c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'A', 'a@x', 'h', 993, 'tls', 'u', '', 'h', 465, 'tls', 'u', '', 0)",
                [],
            )
            .unwrap();
            c.execute("insert into folders (account_id, path, name, namespace) values ('a', 'Shared/b/X', 'X', 'other')", []).unwrap();
            let t = 1_000 * DAY_MS;
            // one drop: not yet; a second within a day: quarantined
            assert!(!note_drop(c, "a", "Shared/b/X", t).unwrap());
            assert!(note_drop(c, "a", "Shared/b/X", t + DAY_MS / 2).unwrap());
            let (drops, at): (i64, Option<i64>) = c.query_row("select drops, dropped_at from folders", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            assert!(quarantined(drops, at, t + 6 * DAY_MS));
            assert!(!quarantined(drops, at, t + 8 * DAY_MS));
            // a drop more than a day after the last starts counting again
            c.execute("update folders set drops = 1, dropped_at = ?1", [t]).unwrap();
            assert!(!note_drop(c, "a", "Shared/b/X", t + 2 * DAY_MS).unwrap());
            // an unknown folder is no one's
            assert!(!note_drop(c, "a", "Nope", t).unwrap());
        });
    }

    /// A message moved while the server couldn't be reached has a placeholder (negative) UID: loading older mail and
    /// searching on the server leave it out instead of failing on it.
    #[tokio::test]
    async fn placeholder_uids_are_not_mirrored_uids() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let uids = core
            .read(|c| {
                c.execute_batch(
                    "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                       smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                     values ('a', 'A', 'a@x', 'h', 993, 'tls', 'u', '', 'h', 465, 'tls', 'u', '', 0);
                     insert into folders (id, account_id, path, name) values (1, 'a', 'INBOX', 'INBOX');
                     insert into messages (id, folder_id, uid, date) values (10, 1, 5, 0), (11, 1, -11, 0), (12, 1, 7, 100);",
                )?;
                Ok((mirrored_uids(c, 1, i64::MAX)?, mirrored_uids(c, 1, 50)?))
            })
            .await
            .unwrap();
        assert_eq!(uids, (HashSet::from([5, 7]), HashSet::from([5])));
    }
}

/// Syncs against a mail server kept in memory (testkit.rs), changed "elsewhere" between syncs as another client or the
/// server itself would.
#[cfg(test)]
mod scenarios {
    use super::*;
    use crate::testkit::{Kit, kit, kit_with, mail};

    const ANN: &str = "Ann <ann@example.test>";

    /// The server's capabilities in the three ways a folder's changes are learnt: QRESYNC (they come with opening it),
    /// CONDSTORE (flags changed since a mod-sequence, deletions by count and UID list), and neither (every flag, every
    /// time).
    const WAYS: [&[&str]; 3] = [
        crate::mail::fake_imap::CAPABILITIES,
        &["UIDPLUS", "MOVE", "UNSELECT", "IDLE", "NAMESPACE", "SPECIAL-USE", "CONDSTORE"],
        &["UIDPLUS", "MOVE", "UNSELECT", "IDLE", "NAMESPACE", "SPECIAL-USE"],
    ];

    async fn synced(k: &Kit) -> String {
        k.core.sync_account("a").await.unwrap();
        k.folder("INBOX").await.to_string()
    }

    /// The first sync lists the folders with their roles, and mirrors the Inbox: each message with its headers and
    /// flags, a conversation, the sender among the people you write with, and the folder's counts and sync position.
    #[tokio::test]
    async fn the_first_sync_mirrors_the_folders_and_the_inbox() {
        let k = kit().await;
        k.imap.deliver("INBOX", &mail(ANN, "Lunch"), &["\\Seen"]);
        k.imap.deliver("INBOX", &mail(ANN, "Report"), &["\\Flagged"]);
        k.imap.deliver("INBOX", &mail("bo@example.test", "Hello"), &[]);
        let mut events = k.core.events();
        let inbox = synced(&k).await;
        let folders = k.core.folders("a").await.unwrap();
        let shown: Vec<(&str, Option<&str>)> =
            folders.iter().map(|f| (f.path.as_str(), f.special_use.as_deref())).collect();
        assert_eq!(
            shown,
            [
                ("INBOX", Some("\\Inbox")),
                ("Drafts", Some("\\Drafts")),
                ("Sent", Some("\\Sent")),
                ("Junk", Some("\\Junk")),
                ("Trash", Some("\\Trash"))
            ]
        );
        assert_eq!(
            k.mirror("INBOX").await,
            [
                (1, "Lunch".into(), vec!["\\Seen".into()]),
                (2, "Report".into(), vec!["\\Flagged".into()]),
                (3, "Hello".into(), vec![])
            ]
        );
        let f = k.core.folder(&inbox).await.unwrap();
        assert_eq!((f.total, f.unseen, f.sync_error, f.last_synced_at.is_some()), (3, 2, None, true));
        let pos: (i64, i64, i64) = k
            .with(|c| {
                c.query_row("select uidvalidity, uidnext, highestmodseq from folders where path = 'INBOX'", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
            })
            .await;
        assert_eq!(pos, (1, 4, 4));
        assert_eq!(k.number("select count(*) from messages where thread_id is null").await, 0);
        assert_eq!(k.number("select from_count from contacts where email = 'ann@example.test'").await, 2);
        assert!(k.core.folder_is_fresh(&inbox, 60).await.unwrap());
        let told = events.try_recv().unwrap();
        assert!(
            matches!(told, Event::Sync { ref account_id, folder_id: Some(ref f) } if account_id == "a" && *f == inbox),
            "{told:?}"
        );
    }

    /// Mail you sent counts the people it went to; the Sent folder's own mail is not anyone's "from".
    #[tokio::test]
    async fn sent_mail_counts_whom_you_write_to() {
        let k = kit().await;
        let raw =
            b"From: me@example.test\r\nTo: Cy <cy@example.test>\r\nCc: dy@example.test\r\nSubject: Plans\r\n\r\nx\r\n";
        k.imap.deliver("Sent", raw, &["\\Seen"]);
        synced(&k).await;
        k.core.sync_folder(&k.folder("Sent").await.to_string()).await.unwrap();
        let people: Vec<(String, String, i64, i64)> = k
            .with(|c| {
                c.prepare("select email, name, from_count, to_count from contacts order by email")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                    .collect()
            })
            .await;
        assert_eq!(
            people,
            [("cy@example.test".into(), "Cy".into(), 0, 1), ("dy@example.test".into(), String::new(), 0, 1)]
        );
    }

    /// New mail is fetched from where the last sync ended, newest first, without fetching what is mirrored again; a
    /// sync with nothing new changes nothing and says so.
    #[tokio::test]
    async fn new_mail_is_fetched_from_where_the_last_sync_ended() {
        let k = kit().await;
        k.imap.deliver("INBOX", &mail(ANN, "One"), &[]);
        let inbox = synced(&k).await;
        k.imap.deliver("INBOX", &mail(ANN, "Two"), &[]);
        k.imap.deliver("INBOX", &mail(ANN, "Three"), &[]);
        k.imap.clear_commands();
        let mut events = k.core.events();
        k.core.sync_folder(&inbox).await.unwrap();
        let asked = k.imap.commands();
        assert!(asked.iter().any(|c| c == "UID SEARCH UID 2:*"), "{asked:?}");
        let fetch = asked.iter().find(|c| c.starts_with("UID FETCH") && c.contains("BODYSTRUCTURE")).expect("fetched");
        assert!(fetch.starts_with("UID FETCH 3,2 ") || fetch.starts_with("UID FETCH 2:3 "), "{fetch}");
        assert_eq!(k.mirror("INBOX").await.iter().map(|m| m.1.as_str()).collect::<Vec<_>>(), ["One", "Two", "Three"]);
        assert!(matches!(events.try_recv(), Ok(Event::Sync { .. })));
        // nothing new: no fetch, no event
        k.imap.clear_commands();
        k.core.sync_folder(&inbox).await.unwrap();
        assert!(
            !k.imap.commands().iter().any(|c| c.starts_with("UID FETCH") || c.starts_with("UID SEARCH")),
            "{:?}",
            k.imap.commands()
        );
        assert!(events.try_recv().is_err());
    }

    /// Flags another client changed come into the mirror, whichever way the server can tell them.
    #[tokio::test]
    async fn flags_changed_elsewhere_come_in() {
        for caps in WAYS {
            let k = kit_with(caps).await;
            k.imap.deliver("INBOX", &mail(ANN, "One"), &[]);
            k.imap.deliver("INBOX", &mail(ANN, "Two"), &["\\Seen"]);
            let inbox = synced(&k).await;
            k.imap.set_flags("INBOX", 1, &["\\Seen", "\\Flagged"]);
            k.imap.set_flags("INBOX", 2, &[]);
            k.core.sync_folder(&inbox).await.unwrap();
            let mirror = k.mirror("INBOX").await;
            assert_eq!(mirror[0].2, ["\\Seen", "\\Flagged"], "{caps:?}");
            assert!(mirror[1].2.is_empty(), "{caps:?}");
            let f = k.core.folder(&inbox).await.unwrap();
            assert_eq!(f.unseen, 1, "{caps:?}");
            let flagged = k.number("select count(*) from messages where flagged").await;
            assert_eq!(flagged, 1, "{caps:?}");
        }
    }

    /// With CONDSTORE only what changed since the last sync is asked for; without it, every message's flags.
    #[tokio::test]
    async fn flags_are_asked_for_since_the_last_sync_where_the_server_can() {
        let k = kit_with(WAYS[1]).await;
        k.imap.deliver("INBOX", &mail(ANN, "One"), &[]);
        let inbox = synced(&k).await;
        k.imap.clear_commands();
        // nothing changed: the mod-sequence says so, nothing is asked
        k.core.sync_folder(&inbox).await.unwrap();
        assert!(!k.imap.commands().iter().any(|c| c.contains("FLAGS")), "{:?}", k.imap.commands());
        k.imap.set_flags("INBOX", 1, &["\\Seen"]);
        k.core.sync_folder(&inbox).await.unwrap();
        assert!(
            k.imap.commands().iter().any(|c| c.starts_with("UID FETCH 1:* (UID FLAGS) (CHANGEDSINCE 2)")),
            "{:?}",
            k.imap.commands()
        );
        let k = kit_with(WAYS[2]).await;
        k.imap.deliver("INBOX", &mail(ANN, "One"), &[]);
        let inbox = synced(&k).await;
        k.imap.clear_commands();
        k.core.sync_folder(&inbox).await.unwrap();
        assert!(k.imap.commands().iter().any(|c| c == "UID FETCH 1:* (UID FLAGS)"), "{:?}", k.imap.commands());
    }

    /// Messages deleted elsewhere leave the mirror (VANISHED with QRESYNC, else a count that disagrees and a UID
    /// list), and the counts follow.
    #[tokio::test]
    async fn messages_deleted_elsewhere_leave_the_mirror() {
        for caps in WAYS {
            let k = kit_with(caps).await;
            for s in ["One", "Two", "Three"] {
                k.imap.deliver("INBOX", &mail(ANN, s), &[]);
            }
            let inbox = synced(&k).await;
            k.imap.expunge("INBOX", 2);
            k.imap.expunge("INBOX", 3);
            k.imap.deliver("INBOX", &mail(ANN, "Four"), &[]);
            let mut events = k.core.events();
            k.core.sync_folder(&inbox).await.unwrap();
            assert_eq!(k.mirror("INBOX").await.iter().map(|m| m.0).collect::<Vec<_>>(), [1, 4], "{caps:?}");
            let f = k.core.folder(&inbox).await.unwrap();
            assert_eq!((f.total, f.unseen), (2, 2), "{caps:?}");
            assert!(matches!(events.try_recv(), Ok(Event::Sync { .. })), "{caps:?}");
            if caps.contains(&"QRESYNC") {
                assert!(
                    k.imap.commands().iter().any(|c| c.starts_with("SELECT INBOX (QRESYNC (1 ")),
                    "{:?}",
                    k.imap.commands()
                );
            }
        }
    }

    /// A folder that has a new UIDVALIDITY on the server (rebuilt, restored) is mirrored afresh: its old UIDs mean
    /// nothing now. A change queued under the old one is never sent: it is given up and reported.
    #[tokio::test]
    async fn a_new_uidvalidity_mirrors_the_folder_afresh() {
        let k = kit().await;
        k.imap.deliver("INBOX", &mail(ANN, "Old one"), &[]);
        k.imap.deliver("INBOX", &mail(ANN, "Old two"), &[]);
        let inbox = synced(&k).await;
        let old_ids: Vec<i64> =
            k.with(|c| c.prepare("select id from messages order by uid")?.query_map([], |r| r.get(0))?.collect()).await;
        // the first message is deleted on the server and the folder rebuilt: "Old two" is UID 1 now
        k.imap.expunge("INBOX", 1);
        k.imap.renumber("INBOX", 77);
        let (first, fid) = (old_ids[0], inbox.parse::<i64>().unwrap());
        k.with(move |c| {
            c.execute(
                "insert into pending_changes (account_id, message_id, folder_id, uid, action, add_flags, remove_flags, created_at, uidvalidity)
                 values ('a', ?1, ?2, 1, 'flags', '[\"\\\\Flagged\"]', '[]', 0, 1)",
                [first, fid],
            )
        })
        .await;
        k.core.sync_folder(&inbox).await.unwrap();
        assert_eq!(k.mirror("INBOX").await, [(1, "Old two".to_string(), vec![])]);
        let uv = k.number("select uidvalidity from folders where path = 'INBOX'").await;
        assert_eq!(uv, 77);
        // the queued flag was for the old UID 1 ("Old one"): never set on what is UID 1 now
        assert_eq!(k.imap.flags("INBOX", 1).unwrap(), Vec::<String>::new());
        assert_eq!(k.number("select count(*) from pending_changes").await, 0);
        assert_eq!(k.number("select count(*) from pending_failures").await, 1);
        // the old rows went with the old numbering
        let ids = serde_json::to_string(&old_ids).unwrap();
        let left: i64 = k
            .with(move |c| {
                c.query_row("select count(*) from messages where id in (select value from json_each(?1))", [ids], |r| {
                    r.get(0)
                })
            })
            .await;
        assert_eq!(left, 0);
    }

    /// A connection lost in the middle of a sync leaves the mirror as it was, isn't shown as the folder's error (it is
    /// tried again shortly), and the next sync brings everything. Lost again and again, it is shown.
    #[tokio::test]
    async fn a_connection_lost_mid_sync_is_tried_again() {
        let k = kit().await;
        k.imap.deliver("INBOX", &mail(ANN, "One"), &[]);
        let inbox = synced(&k).await;
        k.imap.deliver("INBOX", &mail(ANN, "Two"), &[]);
        k.imap.hang_up_at("UID FETCH");
        let e = k.core.sync_folder(&inbox).await.unwrap_err();
        assert!(matches!(e, Error::Refused(Refusal::Lost, _)), "{e:?}");
        let f = k.core.folder(&inbox).await.unwrap();
        assert_eq!((f.sync_error, f.syncing, f.total), (None, true, 1));
        assert_eq!(k.mirror("INBOX").await.len(), 1);
        k.core.sync_folder(&inbox).await.unwrap();
        assert_eq!(k.mirror("INBOX").await.len(), 2);
        // three in a row: the third is the folder's error
        for _ in 0..3 {
            k.imap.deliver("INBOX", &mail(ANN, "More"), &[]);
            k.imap.hang_up_at("UID SEARCH");
            assert!(k.core.sync_folder(&inbox).await.is_err());
        }
        assert!(k.core.folder(&inbox).await.unwrap().sync_error.is_some());
        // a sync that works clears it
        k.core.sync_folder(&inbox).await.unwrap();
        assert_eq!(k.core.folder(&inbox).await.unwrap().sync_error, None);
    }

    /// An account sync that loses its connection tries once more at once, on a new one.
    #[tokio::test]
    async fn an_account_sync_that_loses_its_connection_tries_again_at_once() {
        let k = kit().await;
        k.imap.deliver("INBOX", &mail(ANN, "One"), &[]);
        k.imap.hang_up_at("LIST");
        k.core.sync_account("a").await.unwrap();
        assert_eq!(k.mirror("INBOX").await.len(), 1);
        assert!(k.imap.connections() >= 2);
    }

    /// A folder the server won't open (deleted elsewhere) shows the server's refusal as its error.
    #[tokio::test]
    async fn a_folder_the_server_refuses_to_open_shows_why() {
        let k = kit().await;
        synced(&k).await;
        let junk = k.folder("Junk").await.to_string();
        k.imap.refuse_next("SELECT", "[NONEXISTENT] Mailbox doesn't exist: Junk");
        assert!(k.core.sync_folder(&junk).await.is_err());
        let error = k.core.folder(&junk).await.unwrap().sync_error.unwrap_or_default();
        assert!(error.contains("doesn't exist"), "{error}");
    }

    /// A big folder's first sync takes only the recent months; the rest stays on the server, counted, until loaded,
    /// some at a time or all.
    #[tokio::test]
    async fn the_first_sync_of_a_big_folder_takes_the_recent_months() {
        let k = kit().await;
        k.core.set_sync_window("a", Some(1)).await.unwrap();
        let old = brevduva_time::Timestamp::now() - brevduva_time::SignedDuration::from_hours(400 * 24);
        for n in 0..CAP_MIN_MESSAGES {
            k.imap.deliver_dated("INBOX", &mail(ANN, &format!("Old {n}")), &["\\Seen"], old);
        }
        k.imap.deliver("INBOX", &mail(ANN, "New one"), &[]);
        k.imap.deliver("INBOX", &mail(ANN, "New two"), &[]);
        let inbox = synced(&k).await;
        assert_eq!(k.mirror("INBOX").await.len(), 2);
        let f = k.core.folder(&inbox).await.unwrap();
        assert_eq!((f.total, f.older_on_server), (i64::from(CAP_MIN_MESSAGES) + 2, i64::from(CAP_MIN_MESSAGES)));
        assert_eq!(k.core.sync_window("a").await.unwrap().older_on_server, i64::from(CAP_MIN_MESSAGES));
        // a sync after that leaves the older mail where it is
        k.core.sync_folder(&inbox).await.unwrap();
        assert_eq!(k.mirror("INBOX").await.len(), 2);
        assert_eq!(k.core.load_older(&inbox, Some(100)).await.unwrap(), 100);
        let mirror = k.mirror("INBOX").await;
        assert_eq!(mirror.len(), 102);
        // the newest of the older mail came first
        assert!(
            mirror.iter().any(|m| m.1 == format!("Old {}", CAP_MIN_MESSAGES - 1))
                && !mirror.iter().any(|m| m.1 == "Old 0")
        );
        assert_eq!(k.core.folder(&inbox).await.unwrap().older_on_server, i64::from(CAP_MIN_MESSAGES) - 100);
        assert_eq!(k.core.load_older(&inbox, None).await.unwrap(), CAP_MIN_MESSAGES as usize - 100);
        let f = k.core.folder(&inbox).await.unwrap();
        assert_eq!((f.total, f.older_on_server), (i64::from(CAP_MIN_MESSAGES) + 2, 0));
        assert_eq!(k.number("select count(*) from folders where window_start is not null").await, 0);
        // nothing more to load
        assert_eq!(k.core.load_older(&inbox, None).await.unwrap(), 0);
    }

    /// The sync window is checked, and kept per account.
    #[tokio::test]
    async fn the_sync_window_is_checked() {
        let k = kit().await;
        assert!(k.core.set_sync_window("a", Some(601)).await.is_err());
        assert!(k.core.set_sync_window("a", Some(-1)).await.is_err());
        k.core.set_sync_window("a", Some(0)).await.unwrap();
        let w = k.core.sync_window("a").await.unwrap();
        assert_eq!((w.months, w.default), (Some(0), DEFAULT_MONTHS));
    }

    /// A sync asked for while one of the same folder runs doesn't run alongside it: the running one goes once more
    /// when it's done, so what changed meanwhile is seen.
    #[tokio::test]
    async fn a_sync_asked_for_during_another_runs_after_it() {
        let k = kit().await;
        let inbox = synced(&k).await;
        k.imap.deliver("INBOX", &mail(ANN, "One"), &[]);
        k.imap.clear_commands();
        let (a, b) = tokio::join!(k.core.sync_folder(&inbox), k.core.sync_folder(&inbox));
        a.unwrap();
        b.unwrap();
        let selects = k.imap.commands().iter().filter(|c| c.starts_with("SELECT INBOX")).count();
        assert_eq!(selects, 2, "{:?}", k.imap.commands());
        assert_eq!(k.mirror("INBOX").await.len(), 1);
    }

    /// When the server dropped change notices, every folder is brought up to date on one connection.
    #[tokio::test]
    async fn every_folder_is_synced_when_notices_were_dropped() {
        let k = kit().await;
        synced(&k).await;
        k.imap.deliver("Trash", &mail(ANN, "Binned"), &[]);
        k.imap.deliver("Junk", &mail("spam@example.test", "Win"), &[]);
        let before = k.imap.connections();
        k.core.sync_every_folder("a").await.unwrap();
        assert_eq!(k.mirror("Trash").await.len(), 1);
        assert_eq!(k.mirror("Junk").await.len(), 1);
        assert!(k.imap.connections() - before <= 2, "{} connections", k.imap.connections() - before);
    }

    /// A folder deleted on the server leaves the folder list, and its mirror with it.
    #[tokio::test]
    async fn a_folder_deleted_elsewhere_leaves_the_list() {
        let k = kit().await;
        k.imap.add_folder("Projects", None, 9);
        k.imap.deliver("Projects", &mail(ANN, "Plan"), &[]);
        synced(&k).await;
        let projects = k.folder("Projects").await;
        k.core.sync_folder(&projects.to_string()).await.unwrap();
        assert_eq!(k.mirror("Projects").await.len(), 1);
        k.imap.delete_folder("Projects");
        k.core.sync_account("a").await.unwrap();
        assert!(k.core.folders("a").await.unwrap().iter().all(|f| f.path != "Projects"));
        assert_eq!(k.number("select count(*) from messages where folder_id not in (select id from folders)").await, 0);
    }

    /// A folder where the server describes many messages in a way that can't be read is brought in all the same: those
    /// messages are listed too, and the next sync goes on from there.
    #[tokio::test]
    async fn messages_with_an_unreadable_structure_are_listed() {
        let k = crate::testkit::kit().await;
        for i in 0..130 {
            let mut raw = b"X-Structure-Depth: 9\r\n".to_vec();
            raw.extend(crate::testkit::mail("eve@example.test", &format!("Deep {i}")));
            k.imap.deliver("INBOX", &raw, &[]);
        }
        k.imap.deliver("INBOX", &crate::testkit::mail("bo@example.test", "Ordinary"), &[]);
        k.core.sync_account("a").await.unwrap();
        let listed = k.mirror("INBOX").await;
        assert_eq!(listed.len(), 131);
        assert!(listed.iter().any(|m| m.1 == "Deep 0") && listed.iter().any(|m| m.1 == "Ordinary"));
        k.imap.deliver("INBOX", &crate::testkit::mail("bo@example.test", "Later"), &[]);
        k.core.sync_account("a").await.unwrap();
        assert_eq!(k.mirror("INBOX").await.len(), 132);
    }
}
