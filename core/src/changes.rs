//! Changing messages: one at a time or many (NCMail's bulk.ts), working when the mail server can't be reached
//! (offline.ts), undoing moves (undo.ts) and snoozing (snooze.ts).
//!  - offline (on unless `BREVDUVA_OFFLINE_CHANGES=0`): a change the server can't take now is made here at once and kept
//!    in `pending_changes`, then sent before the account's next sync, oldest first, so a sync never puts the old state
//!    back. A moved message keeps its row, with a placeholder UID (minus its id) until the server has moved it.
//!  - a server that has gone quiet is waited for 8 seconds (`BREVDUVA_OFFLINE_WAIT_MS`), then the change is queued; a
//!    change of many messages waits so long only to reach the server, not for the work once it's connected
//!  - moves remember where the messages landed (COPYUID), so Undo moves exactly those back, for 5 minutes
//!  - snoozing moves messages to a "Snoozed" folder on the server and brings them back, unread, when it's time

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::compose::In;
use crate::labels::LABEL_PREFIX;
use crate::mail::imap::{ImapError, Session};
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::threads::READABLE;
use crate::{Core, Error, Event, Refusal, store};

pub(crate) fn offline_changes() -> bool {
    std::env::var("BREVDUVA_OFFLINE_CHANGES").map(|v| v != "0").unwrap_or(true)
}
pub(crate) fn offline_wait() -> Duration {
    Duration::from_millis(std::env::var("BREVDUVA_OFFLINE_WAIT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(8000))
}
const DOWN_FOR: Duration = Duration::from_secs(60);
const MAX_ATTEMPTS: i64 = 5;
const UNDO_FOR: Duration = Duration::from_secs(5 * 60);
/// Moves, copies and deletes at once (each is kept for Undo); flag changes have no limit.
const MAX_ROWS: usize = 20_000;
const SNOOZE_PER_ACCOUNT: i64 = 100;
const SNOOZE_RETRY_MS: i64 = 10 * 60_000;
/// Messages moved by one command, as the mail library sends them.
const MOVE_CHUNK: usize = 500;

/// How long one command of a bulk change may go unanswered before the connection counts as lost
/// (`BREVDUVA_STALL_MS`): a server that goes silent part-way doesn't hold the change for ever.
fn stall_limit() -> Duration {
    #[cfg(test)]
    if let Ok(ms) = STALL_MS.try_with(|ms| *ms) {
        return Duration::from_millis(ms);
    }
    Duration::from_millis(std::env::var("BREVDUVA_STALL_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(120_000))
}

#[cfg(test)]
tokio::task_local! {
    /// A shorter stall limit for one test.
    static STALL_MS: u64;
}

/// One server command, as lost when it stalls past [`stall_limit`]. The connection, cut off mid-command, is not
/// handed to another job (`Session::reusable`).
async fn stall_guard<T>(command: impl Future<Output = Result<T, ImapError>>) -> Result<T, ImapError> {
    tokio::time::timeout(stall_limit(), command)
        .await
        .unwrap_or_else(|_| Err(ImapError::Lost("The mail server stopped answering.".into())))
}

/// Where moved messages landed, to move them back.
#[derive(Debug, Clone)]
struct UndoEntry {
    src_folder_id: i64,
    src_path: String,
    dest_folder_id: i64,
    dest_path: String,
    dest_uids: Vec<u32>,
    /// What `dest_uids` are valid under (the COPYUID's UIDVALIDITY), when the server said.
    dest_uid_validity: Option<u32>,
    unflag: Vec<String>,
    unsnooze: bool,
}

/// An Undo: (account, where the messages went, when).
type Undoable = (String, Vec<UndoEntry>, Instant);
/// An Undo of a move made while the server couldn't be reached: (account, each message's id and the folder it came
/// from, the folder it went to, when).
type QueuedUndo = (String, Vec<(i64, i64)>, i64, Instant);
/// A snooze that's due: (id, the Snoozed folder's id, its path, the UID there, the folder it goes back to, the
/// UIDVALIDITY that UID was learnt under).
type Due = (i64, i64, String, i64, String, Option<i64>);

#[derive(Default)]
pub(crate) struct Changes {
    /// accounts found unreachable, and when
    down: Mutex<HashMap<String, Instant>>,
    /// one replay of an account's queue at a time
    replaying: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// one flag change to a folder's mirror at a time (a sync that read flags before a change mustn't write them after)
    flag_locks: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>,
    undo: Mutex<HashMap<String, Undoable>>,
    queued_undo: Mutex<HashMap<String, QueuedUndo>>,
    snoozing: Mutex<bool>,
}

/// The work didn't reach the server because the network or the server isn't there (not: the server said no).
pub(crate) fn unreachable(e: &ImapError) -> bool {
    matches!(e, ImapError::Connect(_) | ImapError::Lost(_))
}

/// A message to change.
#[derive(Debug, Clone)]
pub(crate) struct Target {
    pub id: i64,
    pub uid: i64,
    pub folder_id: i64,
}

fn json_list(v: &[String]) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}

/// Adds and removes flags on a mirror row (seen and flagged kept with them).
fn apply_flags(c: &rusqlite::Connection, id: i64, add: &[String], remove: &[String]) -> rusqlite::Result<()> {
    let Some(flags) =
        c.query_row("select flags from messages where id = ?1", [id], |r| r.get::<_, String>(0)).optional()?
    else {
        return Ok(());
    };
    let mut flags: Vec<String> = serde_json::from_str(&flags).unwrap_or_default();
    for f in add {
        flags.retain(|x| x != f);
        flags.push(f.clone());
    }
    flags.retain(|x| !remove.contains(x));
    c.execute(
        "update messages set flags = ?2, seen = ?3, flagged = ?4 where id = ?1",
        params![id, json_list(&flags), flags.iter().any(|x| x == "\\Seen"), flags.iter().any(|x| x == "\\Flagged")],
    )?;
    Ok(())
}

/// Folder counts from the mirror.
fn recount(c: &rusqlite::Connection, folders: &[i64]) -> rusqlite::Result<()> {
    for f in folders.iter().collect::<HashSet<_>>() {
        c.execute(
            "update folders set total = (select count(*) from messages where folder_id = ?1),
               unseen = (select count(*) from messages where folder_id = ?1 and not seen) where id = ?1",
            [f],
        )?;
    }
    Ok(())
}

impl Core {
    pub(crate) fn folder_flags_lock(&self, folder_id: i64) -> Arc<tokio::sync::Mutex<()>> {
        self.changes.flag_locks.lock().unwrap_or_else(|p| p.into_inner()).entry(folder_id).or_default().clone()
    }

    pub(crate) fn mark_down(&self, account: &str) {
        self.changes.down.lock().unwrap_or_else(|p| p.into_inner()).insert(account.to_string(), Instant::now());
    }
    pub(crate) fn mark_up(&self, account: &str) {
        self.changes.down.lock().unwrap_or_else(|p| p.into_inner()).remove(account);
    }
    fn down_since(&self, account: &str) -> Option<Instant> {
        self.changes.down.lock().unwrap_or_else(|p| p.into_inner()).get(account).copied()
    }

    /// Found unreachable in the last minute, or its live connection is failing to connect: changes go to the queue at once.
    pub(crate) fn is_down(&self, account: &str) -> bool {
        if self.down_since(account).is_some_and(|t| t.elapsed() < DOWN_FOR) {
            return true;
        }
        self.idle_status().iter().any(|w| {
            w.account_id == account
                && w.state.starts_with("error")
                && [
                    "refused the connection",
                    "did not answer in time",
                    "could not be found",
                    "Could not connect",
                    "closed the connection",
                ]
                .iter()
                .any(|p| w.state.contains(p))
        })
    }

    /// Runs `online` against the mail server; when offline changes are on and the server can't be reached (now, or a
    /// moment ago), runs `queue` instead. None when it was queued.
    pub(crate) async fn online_or_queued<T>(
        &self,
        account: &str,
        online: impl Future<Output = Result<T, ImapError>>,
        queue: impl AsyncFnOnce() -> Result<(), Error>,
    ) -> Result<Option<T>, Error> {
        if !offline_changes() {
            return online.await.map(Some).map_err(crate::sync::refused);
        }
        if self.is_down(account) {
            queue().await?;
            return Ok(None);
        }
        match tokio::time::timeout(offline_wait(), online).await {
            Ok(Ok(v)) => {
                self.mark_up(account);
                Ok(Some(v))
            }
            Ok(Err(e)) if !unreachable(&e) => Err(crate::sync::refused(e)),
            _ => {
                self.mark_down(account);
                queue().await?;
                Ok(None)
            }
        }
    }

    /// A connection to the mail server for work that may take long; None when offline changes are on and the server
    /// can't be reached (now, or a moment ago), so the work is queued. Only reaching the server is waited for so long.
    pub(crate) async fn session_or_down(
        &self,
        account: &str,
        imap: &crate::mail::Server,
    ) -> Result<Option<Session>, Error> {
        if !offline_changes() {
            return self.imap_session(imap).await.map(Some).map_err(crate::sync::refused);
        }
        if self.is_down(account) {
            return Ok(None);
        }
        match tokio::time::timeout(offline_wait(), self.imap_session(imap)).await {
            Ok(Ok(s)) => Ok(Some(s)),
            Ok(Err(e)) if !unreachable(&e) => Err(crate::sync::refused(e)),
            _ => {
                self.mark_down(account);
                Ok(None)
            }
        }
    }

    /// Flags added or removed: here now, on the server later.
    pub(crate) async fn queue_flags(
        &self,
        account: &str,
        rows: Vec<Target>,
        add: Vec<String>,
        remove: Vec<String>,
    ) -> Result<(), Error> {
        let (a, now) = (account.to_string(), store::now_ms());
        self.read(move |c| {
            let tx = c.transaction()?;
            for r in &rows {
                apply_flags(&tx, r.id, &add, &remove)?;
                tx.execute(
                    "insert into pending_changes (account_id, message_id, folder_id, uid, action, add_flags, remove_flags, created_at, uidvalidity)
                     values (?1, ?2, ?3, ?4, 'flags', ?5, ?6, ?7, (select uidvalidity from folders where id = ?3))",
                    params![a, r.id, r.folder_id, r.uid, json_list(&add), json_list(&remove), now],
                )?;
            }
            recount(&tx, &rows.iter().map(|r| r.folder_id).collect::<Vec<_>>())?;
            tx.commit()
        })
        .await
    }

    /// Moved to another folder: the row moves now (placeholder UID), the message on the server later.
    pub(crate) async fn queue_move(&self, account: &str, rows: Vec<Target>, dest: i64) -> Result<(), Error> {
        let (a, now) = (account.to_string(), store::now_ms());
        self.read(move |c| {
            let tx = c.transaction()?;
            let mut touched = vec![dest];
            for r in &rows {
                touched.push(r.folder_id);
                let prior: Option<(i64, i64, i64)> = tx
                    .query_row("select id, folder_id, uid from pending_changes where message_id = ?1 and action = 'move' order by id desc limit 1", [r.id], |x| {
                        Ok((x.get(0)?, x.get(1)?, x.get(2)?))
                    })
                    .optional()?;
                if let (true, Some((pid, pfolder, puid))) = (r.uid < 0, prior) {
                    // moved again before the first move reached the server: one move, from where it really is
                    if pfolder == dest {
                        tx.execute("delete from pending_changes where id = ?1", [pid])?;
                        tx.execute("update messages set folder_id = ?2, uid = ?3 where id = ?1", params![r.id, pfolder, puid])?;
                    } else {
                        tx.execute("update pending_changes set dest_folder_id = ?2 where id = ?1", params![pid, dest])?;
                        tx.execute("update messages set folder_id = ?2 where id = ?1", params![r.id, dest])?;
                    }
                    continue;
                }
                tx.execute(
                    "insert into pending_changes (account_id, message_id, folder_id, uid, action, dest_folder_id, created_at, uidvalidity)
                     values (?1, ?2, ?3, ?4, 'move', ?5, ?6, (select uidvalidity from folders where id = ?3))",
                    params![a, r.id, r.folder_id, r.uid, dest, now],
                )?;
                tx.execute("update messages set folder_id = ?2, uid = -id where id = ?1", params![r.id, dest])?;
            }
            recount(&tx, &touched)?;
            tx.commit()
        })
        .await
    }

    /// Deleted for good: gone here now, on the server later.
    pub(crate) async fn queue_expunge(&self, account: &str, rows: Vec<Target>) -> Result<(), Error> {
        let (a, now) = (account.to_string(), store::now_ms());
        self.read(move |c| {
            let tx = c.transaction()?;
            for r in &rows {
                let prior: Option<i64> =
                    tx.query_row("select id from pending_changes where message_id = ?1 and action = 'move' order by id desc limit 1", [r.id], |x| x.get(0)).optional()?;
                match (r.uid < 0, prior) {
                    // never moved yet: deleted where it is
                    (true, Some(pid)) => {
                        tx.execute("update pending_changes set action = 'expunge', dest_folder_id = null where id = ?1", [pid])?;
                    }
                    _ => {
                        tx.execute(
                            "insert into pending_changes (account_id, message_id, folder_id, uid, action, created_at, uidvalidity)
                             values (?1, ?2, ?3, ?4, 'expunge', ?5, (select uidvalidity from folders where id = ?3))",
                            params![a, r.id, r.folder_id, r.uid, now],
                        )?;
                    }
                }
                tx.execute("delete from pending_changes where message_id = ?1 and action = 'flags'", [r.id])?;
                tx.execute("delete from messages where id = ?1", [r.id])?;
            }
            recount(&tx, &rows.iter().map(|r| r.folder_id).collect::<Vec<_>>())?;
            tx.commit()
        })
        .await
    }

    /// Makes the queued changes on the server, oldest first, on one connection. Stops at the first sign the server can't
    /// be reached. A change the server refuses is tried a few times, then given up (a move that can't be made puts the
    /// message back where the server has it) and reported once. A change whose folder has another UIDVALIDITY now than
    /// the one it was made under (RFC 3501 / 9051 §2.3.1.1: its UID may name another message) is given up at once,
    /// without touching the server, and the folder is synced.
    pub(crate) async fn replay_pending(&self, account: &str) -> Result<(), Error> {
        let lock = self
            .changes
            .replaying
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(account.to_string())
            .or_default()
            .clone();
        let _one = lock.lock().await;
        let a = account.to_string();
        #[allow(clippy::type_complexity)]
        let list: Vec<(i64, Option<i64>, i64, i64, String, String, String, Option<i64>, i64, Option<i64>)> = self
            .read(move |c| {
                c.prepare("select id, message_id, folder_id, uid, action, add_flags, remove_flags, dest_folder_id, attempts, uidvalidity from pending_changes where account_id = ?1 order by id")?
                    .query_map([&a], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)))?
                    .collect()
            })
            .await?;
        if list.is_empty() {
            return Ok(());
        }
        let a = account.to_string();
        let folders: HashMap<i64, String> = self
            .read(move |c| {
                c.prepare("select id, path from folders where account_id = ?1")?
                    .query_map([&a], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .await?;
        let a = account.to_string();
        // what each folder's mirror was synced under: for changes queued before they kept their own
        let uidvalidity: HashMap<i64, Option<i64>> = self
            .read(move |c| {
                c.prepare("select id, uidvalidity from folders where account_id = ?1")?
                    .query_map([&a], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .await?;
        let (imap, _) = self.account_servers(account).await?;
        let mut s = match self.imap_session(&imap).await {
            Ok(s) => s,
            Err(e) => {
                if unreachable(&e) {
                    self.mark_down(account);
                }
                return Err(crate::sync::refused(e));
            }
        };
        let mut result = Ok(());
        // folders without UIDVALIDITY checked in this run: whether their UIDs still name the mirror's messages
        let mut checked: HashMap<i64, bool> = HashMap::new();
        for (id, message_id, folder_id, uid, action, add, remove, dest, attempts, made_under) in list {
            // a change to a message that was itself moved while offline: where the server has it now
            let (mut fid, mut uid) = (folder_id, uid);
            if uid < 0
                && let Some(mid) = message_id
            {
                let now: Option<(i64, i64, bool)> = self
                    .read(move |c| {
                        c.query_row(
                            "select folder_id, uid, exists (select 1 from pending_changes where message_id = ?1 and action = 'move' and id < ?2) from messages where id = ?1",
                            params![mid, id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()
                    })
                    .await?;
                match now {
                    Some((f, u, _)) if u >= 0 => (fid, uid) = (f, u),
                    // its move is still waiting (tried again later): this change waits behind it
                    Some((_, _, true)) => continue,
                    // moved, but where it landed isn't known (a server without UIDPLUS says no new UID): reported, not
                    // dropped silently; the folder's next sync shows its flags as the server has them
                    _ => {
                        crate::note!("dropped a queued {action}: its message was moved and its UID there is not known");
                        let (now, a) = (store::now_ms(), account.to_string());
                        let msg = "A change made offline was not made: the message had been moved, and the mail server did not say where it went.";
                        self.read(move |c| {
                            let tx = c.transaction()?;
                            tx.execute("delete from pending_changes where id = ?1", [id])?;
                            tx.execute(
                                "insert into pending_failures (account_id, action, error, at) values (?1, ?2, ?3, ?4)",
                                params![a, action, msg, now],
                            )?;
                            tx.commit()
                        })
                        .await?;
                        continue;
                    }
                }
            }
            // a folder's 0 (kept by versions before 1.3.8 for a server that gives none) is no UIDVALIDITY; a change's own
            // 0 is one set aside when such a folder was found renumbered, never sent
            let kept = crate::sync::kept_uidvalidity(
                made_under.or_else(|| uidvalidity.get(&fid).copied().flatten().filter(|v| *v != 0)),
            );
            let attempt = async {
                let path = folders.get(&fid).ok_or_else(|| ImapError::Refused("The folder no longer exists".into()))?;
                let sel = s.select_kept(path, kept).await?;
                // no UIDVALIDITY to go by (the server gives none): the folder's UIDs are checked against the mirror's
                // Message-IDs first, once per run, so a renumbered folder gets none of these changes
                if kept.is_none() || sel.uid_validity == 0 {
                    let same = match checked.get(&fid) {
                        Some(same) => *same,
                        None => {
                            let moved =
                                self.uids_moved(&mut s, fid).await.map_err(|e| ImapError::Refused(e.to_string()))?;
                            checked.insert(fid, !moved);
                            !moved
                        }
                    };
                    if !same {
                        return Err(ImapError::UidsChanged(format!(
                            "The folder \"{path}\" was renumbered on the mail server, so the messages Brevduva knows there may now be others. Nothing was changed. The folder is being brought up to date; try again in a moment."
                        )));
                    }
                }
                let u = uid as u32;
                match action.as_str() {
                    "flags" => {
                        let add: Vec<String> = serde_json::from_str(&add).unwrap_or_default();
                        let remove: Vec<String> = serde_json::from_str(&remove).unwrap_or_default();
                        let add: Vec<&str> = add.iter().map(String::as_str).collect();
                        let remove: Vec<&str> = remove.iter().map(String::as_str).collect();
                        s.store_flags(u, &add, &remove).await?;
                        Ok(None)
                    }
                    "move" => {
                        let dest = dest
                            .and_then(|d| folders.get(&d))
                            .ok_or_else(|| ImapError::Refused("The target folder no longer exists".into()))?;
                        Ok(s.move_many(&[u], dest).await?.first().map(|p| p.1))
                    }
                    _ => {
                        s.delete(u).await?;
                        Ok(None)
                    }
                }
            };
            match attempt.await {
                Ok(new_uid) => {
                    let is_move = action == "move";
                    self.read(move |c| {
                        if is_move && let Some(mid) = message_id {
                            match new_uid {
                                // already mirrored there by now: the copy from the sync stays
                                Some(nu) => {
                                    if c.execute(
                                        "update messages set uid = ?2 where id = ?1 and uid < 0",
                                        params![mid, nu],
                                    )
                                    .is_err()
                                    {
                                        c.execute("delete from messages where id = ?1", [mid])?;
                                    }
                                }
                                // learnt again by the next sync of that folder
                                None => {
                                    c.execute("delete from messages where id = ?1 and uid < 0", [mid])?;
                                }
                            }
                        }
                        c.execute("delete from pending_changes where id = ?1", [id])
                    })
                    .await?;
                }
                Err(e) if unreachable(&e) => {
                    self.mark_down(account);
                    result = Err(crate::sync::refused(e));
                    break;
                }
                // the folder was renumbered since the change was made: its UID may be another message's now, so the
                // change is given up (reported once). A move's message is no longer shown where it was going: the
                // folder's sync, from scratch, shows it where the server has it.
                Err(ImapError::UidsChanged(msg)) => {
                    crate::note!(
                        "dropped a queued {action} (folder {fid}, UID {uid}): the folder's UIDVALIDITY changed on the server since it was made"
                    );
                    let (now, a) = (store::now_ms(), account.to_string());
                    self.read(move |c| {
                        let tx = c.transaction()?;
                        tx.execute("delete from pending_changes where id = ?1", [id])?;
                        tx.execute(
                            "insert into pending_failures (account_id, action, error, at) values (?1, ?2, ?3, ?4)",
                            params![a, action, msg, now],
                        )?;
                        if action == "move"
                            && let Some(mid) = message_id
                        {
                            tx.execute("delete from messages where id = ?1 and uid < 0", [mid])?;
                        }
                        tx.commit()
                    })
                    .await?;
                    self.sync_soon(fid);
                }
                Err(e) => {
                    let (attempts, msg, now, a) = (
                        attempts + 1,
                        e.to_string().chars().take(300).collect::<String>(),
                        store::now_ms(),
                        account.to_string(),
                    );
                    let refused_for_good = matches!(&e, ImapError::Refused(m) if m.contains("no longer exists"));
                    let given_up = attempts >= MAX_ATTEMPTS || refused_for_good;
                    let is_move = action == "move";
                    self.read(move |c| {
                        if given_up {
                            c.execute("delete from pending_changes where id = ?1", [id])?;
                            c.execute(
                                "insert into pending_failures (account_id, action, error, at) values (?1, ?2, ?3, ?4)",
                                params![a, action, msg, now],
                            )?;
                            if action == "move"
                                && let Some(mid) = message_id
                                && c.execute(
                                    "update messages set folder_id = ?2, uid = ?3 where id = ?1 and uid < 0",
                                    params![mid, folder_id, uid],
                                )
                                .is_err()
                            {
                                // the folder has that UID mirrored again by now: the placeholder goes, so no copy with a
                                // made-up UID stays behind (the folder's sync shows the message)
                                c.execute("delete from messages where id = ?1 and uid < 0", [mid])?;
                            }
                        } else {
                            c.execute(
                                "update pending_changes set attempts = ?2, last_error = ?3 where id = ?1",
                                params![id, attempts, msg],
                            )?;
                        }
                        Ok(())
                    })
                    .await?;
                    // a delete or flag change given up on was made here at once: the message is read again, as the
                    // server has it
                    if given_up && !is_move {
                        self.read_again(&mut s, fid, folders.get(&fid), kept, uid).await;
                    }
                }
            }
        }
        self.imap_done(&imap, s).await;
        if result.is_ok() {
            self.mark_up(account);
        }
        let ids: Vec<i64> = folders.keys().copied().collect();
        let _ = self.read(move |c| recount(c, &ids)).await;
        result
    }

    /// Reads one message of a folder again from the server (its row and true flags), after a queued delete or flag
    /// change for it was given up on: the copy here was changed at once and would otherwise stay wrong, as a sync only
    /// looks for UIDs past the newest it knows. When that can't be done now, the folder's next sync reads it again.
    async fn read_again(&self, s: &mut Session, fid: i64, path: Option<&String>, kept: Option<u32>, uid: i64) {
        let fetched = async {
            let path = path.ok_or_else(|| ImapError::Refused("The folder no longer exists".into()))?;
            s.select_kept(path, kept).await?;
            s.fetch_rows(&[uid as u32]).await
        }
        .await;
        let back = match fetched {
            Ok(rows) => self.store_rows(fid, rows).await.map(|_| ()),
            Err(e) => Err(crate::sync::refused(e)),
        };
        if let Err(e) = back {
            crate::note!("could not read UID {uid} of folder {fid} again ({e}); its next sync does");
            let _ = self
                .read(move |c| {
                    // flags are all read again (no "changed since"); a message no longer here is looked for again
                    c.execute(
                        "update folders set highestmodseq = null,
                           uidnext = case when exists (select 1 from messages where folder_id = ?1 and uid = ?2) then uidnext else min(coalesce(uidnext, ?2), ?2) end
                         where id = ?1",
                        params![fid, uid],
                    )
                })
                .await;
        }
    }

    /// `GET /api/pending`: how many changes wait, and the ones given up on since last asked (shown once).
    pub async fn pending(&self) -> Result<Value, Error> {
        let (n, failed): (i64, Vec<Value>) = self
            .read(|c| {
                let tx = c.transaction()?;
                let n = tx.query_row("select count(*) from pending_changes", [], |r| r.get(0))?;
                let failed = tx
                    .prepare("select action, error from pending_failures order by at")?
                    .query_map([], |r| {
                        Ok(json!({ "action": r.get::<_, String>(0)?, "error": r.get::<_, String>(1)? }))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                tx.execute("delete from pending_failures", [])?;
                tx.commit()?;
                Ok((n, failed))
            })
            .await?;
        Ok(json!({ "enabled": offline_changes(), "mail": n, "failed": failed }))
    }

    /// Every 15 seconds while changes wait: sent as soon as the server can be reached again.
    pub(crate) async fn replay_tick(&self) {
        if !offline_changes() {
            return;
        }
        let Ok(accounts) = self
            .read(|c| {
                c.prepare("select distinct account_id from pending_changes")?
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .await
        else {
            return;
        };
        for a in accounts {
            // just failed: give it a moment
            if self.down_since(&a).is_some_and(|t| t.elapsed() < Duration::from_secs(20)) {
                continue;
            }
            if let Err(e) = self.replay_pending(&a).await
                && !matches!(e, Error::Refused(Refusal::Unavailable | Refusal::Lost, _))
            {
                crate::note!("sending queued changes failed: {e}");
            }
        }
    }

    fn remember_undo(&self, account: &str, entries: Vec<UndoEntry>) -> Option<String> {
        let usable: Vec<UndoEntry> = entries.into_iter().filter(|e| !e.dest_uids.is_empty()).collect();
        // the server didn't say where the copies went (no UIDPLUS): can't be undone reliably
        if usable.is_empty() {
            return None;
        }
        let token = store::new_id();
        let mut undo = self.changes.undo.lock().unwrap_or_else(|p| p.into_inner());
        undo.retain(|_, (_, _, at)| at.elapsed() < UNDO_FOR);
        undo.insert(token.clone(), (account.to_string(), usable, Instant::now()));
        Some(token)
    }

    /// An Undo for messages moved while the server couldn't be reached (`moved`: each one's id and the folder it came
    /// from; `dest`: where it went), so a decision that moved them can be taken back as one moved online is. The token.
    pub(crate) fn remember_queued_undo(&self, account: &str, moved: Vec<(i64, i64)>, dest: i64) -> Option<String> {
        if moved.is_empty() {
            return None;
        }
        let token = store::new_id();
        let mut undo = self.changes.queued_undo.lock().unwrap_or_else(|p| p.into_inner());
        undo.retain(|_, (_, _, _, at)| at.elapsed() < UNDO_FOR);
        undo.insert(token.clone(), (account.to_string(), moved, dest, Instant::now()));
        Some(token)
    }

    /// Takes back a move made while the server couldn't be reached: a move still waiting is dropped from the queue (the
    /// message is back where it was, here and on the server, which never saw it); one the server has made since is
    /// moved back as any message is (online, or queued again). Messages moved on since are left where they are.
    async fn undo_queued(&self, account: &str, moved: Vec<(i64, i64)>, dest: i64) -> Result<Value, Error> {
        let (dropped, made): (usize, Vec<(i64, i64)>) = {
            // not while the queue is being sent: a move half made can't be taken back here
            let lock = self
                .changes
                .replaying
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .entry(account.to_string())
                .or_default()
                .clone();
            let _one = lock.lock().await;
            self.read(move |c| {
                let tx = c.transaction()?;
                let (mut dropped, mut made, mut touched) = (0, Vec::new(), vec![dest]);
                for (id, from) in moved {
                    let Some((folder, uid)) = tx.query_row("select folder_id, uid from messages where id = ?1", [id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).optional()? else {
                        continue;
                    };
                    if folder != dest {
                        continue;
                    }
                    let waiting: Option<(i64, i64, i64)> = tx
                        .query_row(
                            "select id, folder_id, uid from pending_changes where message_id = ?1 and action = 'move' and dest_folder_id = ?2 order by id desc limit 1",
                            params![id, dest],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    match (uid < 0, waiting) {
                        (true, Some((pid, pfolder, puid))) => {
                            tx.execute("delete from pending_changes where id = ?1", [pid])?;
                            tx.execute("update messages set folder_id = ?2, uid = ?3 where id = ?1", params![id, pfolder, puid])?;
                            touched.push(pfolder);
                            dropped += 1;
                        }
                        // made on the server since: moved back as any message is
                        (false, _) => made.push((id, from)),
                        _ => {}
                    }
                }
                recount(&tx, &touched)?;
                tx.commit()?;
                Ok((dropped, made))
            })
            .await?
        };
        let mut sources: Vec<i64> = made.iter().map(|m| m.1).collect();
        sources.sort_unstable();
        sources.dedup();
        let mut restored = dropped;
        for from in sources {
            let ids: Vec<String> = made.iter().filter(|m| m.1 == from).map(|m| m.0.to_string()).collect();
            // (its own Undo isn't offered: this is the Undo)
            restored += self
                .bulk(json!({ "action": "move", "messageIds": ids, "targetFolderId": from.to_string() }))
                .await?
                .affected;
        }
        self.publish(Event::Sync { account_id: account.to_string(), folder_id: None });
        Ok(json!({ "restored": restored }))
    }

    /// `POST /api/undo/:token`: moves exactly the moved messages back.
    pub async fn undo(&self, token: &str) -> Result<Value, Error> {
        let queued = self.changes.queued_undo.lock().unwrap_or_else(|p| p.into_inner()).remove(token);
        if let Some((account, moved, dest, at)) = queued {
            if at.elapsed() >= UNDO_FOR {
                return Err(Error::Refused(Refusal::Gone, "This can no longer be undone".into()));
            }
            return self.undo_queued(&account, moved, dest).await;
        }
        let entry = self.changes.undo.lock().unwrap_or_else(|p| p.into_inner()).remove(token);
        let Some((account, entries, _)) = entry.filter(|(_, _, at)| at.elapsed() < UNDO_FOR) else {
            return Err(Error::Refused(Refusal::Gone, "This can no longer be undone".into()));
        };
        let (imap, _) = self.account_servers(&account).await?;
        let mut s = self.imap_session(&imap).await.map_err(crate::sync::refused)?;
        let mut restored = 0;
        let r = async {
            for e in &entries {
                // (a folder renumbered since: those UIDs may be other messages now)
                s.select_kept(&e.dest_path, e.dest_uid_validity).await?;
                if !e.unflag.is_empty() {
                    let f: Vec<&str> = e.unflag.iter().map(String::as_str).collect();
                    s.store_flags_many(&e.dest_uids, &[], &f).await?;
                }
                s.move_many(&e.dest_uids, &e.src_path).await?;
                restored += e.dest_uids.len();
            }
            Ok::<(), ImapError>(())
        }
        .await;
        self.imap_done(&imap, s).await;
        r.map_err(crate::sync::refused)?;
        for e in &entries {
            if e.unsnooze {
                let (a, uids) = (account.clone(), serde_json::to_string(&e.dest_uids).unwrap_or_default());
                self.read(move |c| {
                    c.execute(
                        "delete from snoozes where account_id = ?1 and dest_uid in (select value from json_each(?2))",
                        params![a, uids],
                    )
                })
                .await?;
            }
            self.sync_soon(e.src_folder_id);
            self.sync_soon(e.dest_folder_id);
        }
        Ok(json!({ "restored": restored }))
    }
}

/// What `POST /api/messages/bulk` answers.
#[derive(Debug, Serialize)]
pub struct Bulk {
    pub affected: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undo: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued: Option<bool>,
    /// A delete that didn't go by way of the Trash: true, or left out. (`undo` can't tell: a move to the Trash has none
    /// either, offline or on a server without UIDPLUS.)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub forever: bool,
}

struct Row {
    t: Target,
    path: String,
    account_id: String,
    special_use: Option<String>,
    /// The folder's UIDVALIDITY as the mirror has it.
    uidvalidity: Option<i64>,
}

fn bad(m: &str) -> Error {
    Error::Refused(Refusal::BadInput, m.into())
}

const ACTIONS: [&str; 12] =
    ["read", "unread", "star", "unstar", "move", "copy", "delete", "spam", "notspam", "snooze", "label", "unlabel"];

impl Core {
    /// `POST /api/messages/bulk`: one connection, one command per folder per few hundred messages.
    pub async fn bulk(&self, input: Value) -> Result<Bulk, Error> {
        let mut i = In::new(&input);
        let action = i.string("action");
        match &action {
            None if i.issues.is_empty() => i.issue(&["action"], "Required"),
            Some(a) if !ACTIONS.contains(&a.as_str()) => i.issue(&["action"], "Invalid enum value"),
            _ => {}
        }
        let until = i.string("until");
        let until_ms = until.as_deref().map(brevduva_time::rfc3339_utc_ms);
        if let Some(None) = until_ms {
            i.issue(&["until"], "Invalid datetime");
        }
        let label = i.string("label");
        if label.as_deref().is_some_and(|l| {
            l.is_empty()
                || l.len() > 40
                || !l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        }) {
            i.issue(&["label"], "Invalid");
        }
        let message_ids = i.strings("messageIds");
        let thread_ids = i.strings("threadIds");
        if message_ids.len() > 5000 || thread_ids.len() > 5000 {
            i.issue(&["messageIds"], "Array must contain at most 5000 element(s)");
        }
        let folder_id = i.string("folderId");
        let scope = i.string("scope").unwrap_or_else(|| "selected".into());
        if scope != "selected" && scope != "folder" {
            i.issue(&["scope"], "Invalid enum value");
        }
        let unread_only = i.bool("unreadOnly").unwrap_or(false);
        let target = i.string("targetFolderId");
        // with "delete": for good, not to the Trash first (can't be undone)
        let forever = i.bool("forever").unwrap_or(false);
        i.done()?;
        let action = action.unwrap_or_default();
        let until_ms = until_ms.flatten();
        let flag_only = ["read", "unread", "star", "unstar", "label", "unlabel"].contains(&action.as_str());
        let flag_name = match action.as_str() {
            "read" | "unread" => "\\Seen".to_string(),
            "star" | "unstar" => "\\Flagged".to_string(),
            _ => format!("{LABEL_PREFIX}{}", label.clone().unwrap_or_default()),
        };
        let adding = ["read", "star", "label"].contains(&action.as_str());

        // ---- the messages ----
        let num = |v: &[String]| -> String {
            serde_json::to_string(&v.iter().filter_map(|s| s.parse::<i64>().ok()).collect::<Vec<_>>())
                .unwrap_or_default()
        };
        let cap = if flag_only { String::new() } else { format!("limit {}", MAX_ROWS + 1) };
        let cols = "m.id, m.uid, m.folder_id, m.flags, f.path, f.account_id, f.special_use, f.uidvalidity";
        let of = |r: &rusqlite::Row| -> rusqlite::Result<Row> {
            Ok(Row {
                t: Target { id: r.get(0)?, uid: r.get(1)?, folder_id: r.get(2)? },
                path: r.get(4)?,
                account_id: r.get(5)?,
                special_use: r.get(6)?,
                uidvalidity: r.get(7)?,
            })
        };
        let rows: Vec<Row> = if scope == "folder" {
            let Some(fid) = folder_id.clone() else { return Err(bad("folderId is required for scope=folder")) };
            let fid = fid.parse::<i64>().unwrap_or(-1);
            let needs = if !flag_only {
                ""
            } else if adding {
                "and not exists (select 1 from json_each(m.flags) where value = ?2)"
            } else {
                "and exists (select 1 from json_each(m.flags) where value = ?2)"
            };
            let unread = if unread_only { "and not m.seen" } else { "" };
            let fname = flag_name.clone();
            self.read(move |c| {
                let sql = format!("select {cols} from messages m join folders f on f.id = m.folder_id where m.folder_id = ?1 and {READABLE} {unread} {needs} and ?2 = ?2 order by m.id {cap}");
                c.prepare(&sql)?.query_map(params![fid, fname], of)?.collect()
            })
            .await?
        } else {
            if !thread_ids.is_empty() && folder_id.is_none() {
                return Err(bad("folderId is required with threadIds"));
            }
            let (ids, tids, fid) =
                (num(&message_ids), num(&thread_ids), folder_id.as_deref().and_then(|f| f.parse::<i64>().ok()));
            self.read(move |c| {
                let sql = format!(
                    "select {cols} from messages m join folders f on f.id = m.folder_id
                     where (m.id in (select value from json_each(?1)) or (m.folder_id = ?2 and m.thread_id in (select value from json_each(?3)))) and {READABLE} order by m.id {cap}"
                );
                c.prepare(&sql)?.query_map(params![ids, fid, tids], of)?.collect()
            })
            .await?
        };
        if !flag_only && rows.len() > MAX_ROWS {
            let verb = match action.as_str() {
                "copy" => "copied",
                "delete" => "deleted",
                _ => "moved",
            };
            return Err(bad(&format!(
                "That is more than 20,000 messages, more than can be {verb} at once. Select fewer, and do the rest after."
            )));
        }
        if rows.is_empty() {
            return Ok(Bulk { affected: 0, undo: None, queued: None, forever: false });
        }
        let account = rows[0].account_id.clone();
        if rows.iter().any(|r| r.account_id != account) {
            return Err(bad("All messages must belong to the same account"));
        }
        let (imap, _) = self.account_servers(&account).await?;

        // ---- where they go ----
        let folder_by = async |sql: &'static str, arg: String| -> Result<Option<(i64, String)>, Error> {
            let a = account.clone();
            self.read(move |c| c.query_row(sql, params![a, arg], |r| Ok((r.get(0)?, r.get(1)?))).optional()).await
        };
        let mut dest: Option<(i64, String)> = None;
        match action.as_str() {
            "move" | "copy" => {
                let Some(t) = target.clone() else { return Err(bad("targetFolderId is required")) };
                dest = folder_by("select id, path from folders where account_id = ?1 and id = ?2", t).await?;
                if dest.is_none() {
                    return Err(bad("Bad destination folder"));
                }
            }
            "delete" if !forever => {
                dest = folder_by(
                    "select id, path from folders where account_id = ?1 and special_use = '\\Trash' and ?2 = ?2",
                    String::new(),
                )
                .await?
            }
            "spam" => {
                dest = folder_by(
                    "select id, path from folders where account_id = ?1 and special_use = '\\Junk' and ?2 = ?2",
                    String::new(),
                )
                .await?;
                if dest.is_none() {
                    return Err(bad("This account has no Junk folder"));
                }
            }
            "notspam" => {
                dest = folder_by(
                    "select id, path from folders where account_id = ?1 and special_use = '\\Inbox' and ?2 = ?2",
                    String::new(),
                )
                .await?
            }
            "snooze" => {
                if !until_ms.is_some_and(|u| u > store::now_ms()) {
                    return Err(bad("Choose a time in the future"));
                }
                let find = "select id, path from folders where account_id = ?1 and special_use is null and lower(path) = 'snoozed' and ?2 = ?2";
                dest = folder_by(find, String::new()).await?;
                if dest.is_none() {
                    // first time: made on the server, then learnt about
                    if let Ok(mut s) = self.imap_session(&imap).await {
                        let _ = s.create_folder("Snoozed").await;
                        self.imap_done(&imap, s).await;
                    }
                    let _ = self.sync_account(&account).await;
                    dest = folder_by(find, String::new()).await?;
                    if dest.is_none() {
                        return Err(Error::Refused(
                            Refusal::Unavailable,
                            "Could not create the Snoozed folder on the mail server".into(),
                        ));
                    }
                }
            }
            _ => {}
        }
        if (action == "label" || action == "unlabel") && label.is_none() {
            return Err(bad("label is required"));
        }

        let mut by_folder: Vec<(i64, Vec<&Row>)> = Vec::new();
        for r in &rows {
            match by_folder.iter_mut().find(|(f, _)| *f == r.t.folder_id) {
                Some((_, v)) => v.push(r),
                None => by_folder.push((r.t.folder_id, vec![r])),
            }
        }
        let affected = rows.len();
        // deleted for good, every one: asked for or no Trash (no destination), or they were in the Trash already
        let forever =
            action == "delete" && (dest.is_none() || rows.iter().all(|r| r.special_use.as_deref() == Some("\\Trash")));

        // the server can't be reached: the same change here now, on the server when it's back (`part`: the messages
        // the server hasn't had)
        let queue = async |part: &[&Row]| -> Result<(), Error> {
            let targets: Vec<Target> = part.iter().map(|r| r.t.clone()).collect();
            if flag_only {
                let (add, remove) =
                    if adding { (vec![flag_name.clone()], vec![]) } else { (vec![], vec![flag_name.clone()]) };
                return self.queue_flags(&account, targets, add, remove).await;
            }
            if action == "copy" || action == "snooze" {
                return Err(Error::Refused(Refusal::Offline, "The mail server cannot be reached right now, and this needs it. Try again when the connection is back.".into()));
            }
            if action == "spam" {
                self.queue_flags(&account, targets.clone(), vec!["$Junk".into()], vec![]).await?;
            }
            if action == "notspam" {
                self.queue_flags(&account, targets.clone(), vec!["$NotJunk".into()], vec!["$Junk".into()]).await?;
            }
            let expunge: Vec<Target> = part
                .iter()
                .filter(|r| action == "delete" && (dest.is_none() || r.special_use.as_deref() == Some("\\Trash")))
                .map(|r| r.t.clone())
                .collect();
            let moving: Vec<Target> = part
                .iter()
                .filter(|r| {
                    !expunge.iter().any(|e| e.id == r.t.id) && dest.as_ref().is_some_and(|d| d.0 != r.t.folder_id)
                })
                .map(|r| r.t.clone())
                .collect();
            if !expunge.is_empty() {
                self.queue_expunge(&account, expunge).await?;
            }
            if !moving.is_empty() {
                self.queue_move(&account, moving, dest.as_ref().map(|d| d.0).unwrap_or_default()).await?;
            }
            Ok(())
        };

        // only reaching the server is waited for so long: once connected, the work takes what the server needs (a
        // large move on a slow server is not cut off part-way)
        let Some(mut s) = self.session_or_down(&account, &imap).await? else {
            queue(&rows.iter().collect::<Vec<_>>()).await?;
            if action == "star" {
                self.forgive_known_later();
            }
            return Ok(Bulk { affected, undo: Some(None), queued: Some(true), forever });
        };
        // the messages the server has had: when the connection is lost part-way, only the rest is queued
        let mut done: HashSet<i64> = HashSet::new();
        let mut touched: Vec<i64> = Vec::new();
        let mut undo: Vec<UndoEntry> = Vec::new();
        let r = async {
            for (fid, list) in &by_folder {
                let path = &list[0].path;
                let in_trash = list[0].special_use.as_deref() == Some("\\Trash");
                // the UIDs are the mirror's: only while the folder keeps its UIDVALIDITY (RFC 3501 §2.3.1.1)
                let opened = stall_guard(s.select_kept(path, crate::sync::kept_uidvalidity(list[0].uidvalidity))).await;
                self.resync_if_renumbered(&opened, *fid);
                opened?;
                let uids: Vec<u32> = list.iter().map(|r| r.t.uid as u32).collect();
                let ids: Vec<i64> = list.iter().map(|r| r.t.id).collect();
                let ids_json = serde_json::to_string(&ids).unwrap_or_default();
                if flag_only {
                    let lock = self.folder_flags_lock(*fid);
                    let _held = lock.lock().await;
                    let (add, remove): (Vec<&str>, Vec<&str>) = if adding { (vec![flag_name.as_str()], vec![]) } else { (vec![], vec![flag_name.as_str()]) };
                    stall_guard(s.store_flags_many(&uids, &add, &remove)).await?;
                    let (add, remove): (Vec<String>, Vec<String>) = (add.iter().map(|x| x.to_string()).collect(), remove.iter().map(|x| x.to_string()).collect());
                    let ids = ids.clone();
                    self.read(move |c| {
                        let tx = c.transaction()?;
                        for id in &ids {
                            apply_flags(&tx, *id, &add, &remove)?;
                        }
                        tx.commit()
                    })
                    .await
                    .map_err(|e| ImapError::Refused(e.to_string()))?;
                } else if action == "copy" {
                    let d = dest.as_ref().expect("a destination");
                    if d.0 != *fid {
                        stall_guard(s.copy_many(&uids, &d.1)).await?;
                        touched.push(d.0);
                    }
                } else if action == "snooze" && dest.as_ref().is_some_and(|d| d.0 == *fid) {
                    // already in Snoozed: only when it comes back changes
                    let (a, u, until) = (account.clone(), serde_json::to_string(&uids).unwrap_or_default(), until_ms.unwrap_or_default());
                    self.read(move |c| c.execute("update snoozes set until = ?3 where account_id = ?1 and dest_uid in (select value from json_each(?2))", params![a, u, until]))
                        .await
                        .map_err(|e| ImapError::Refused(e.to_string()))?;
                } else if ["move", "spam", "notspam", "snooze"].contains(&action.as_str()) || (action == "delete" && dest.is_some() && !in_trash) {
                    let d = dest.as_ref().expect("a destination");
                    if d.0 != *fid {
                        if action == "spam" {
                            stall_guard(s.store_flags_many(&uids, &["$Junk"], &[])).await?;
                        }
                        if action == "notspam" {
                            stall_guard(s.store_flags_many(&uids, &[], &["$Junk"])).await?;
                            stall_guard(s.store_flags_many(&uids, &["$NotJunk"], &[])).await?;
                        }
                        let (mut dest_uids, mut landed_under) = (Vec::new(), None);
                        // a few hundred at a time, each kept as moved once the server has moved it
                        for part in list.chunks(MOVE_CHUNK) {
                            let uids: Vec<u32> = part.iter().map(|r| r.t.uid as u32).collect();
                            let ids: Vec<i64> = part.iter().map(|r| r.t.id).collect();
                            let landed = stall_guard(s.move_many(&uids, &d.1)).await?;
                            landed_under = s.copied_into();
                            let du: Vec<u32> = landed.iter().map(|p| p.1).collect();
                            let snooze = (action == "snooze").then(|| (account.clone(), d.0, d.1.clone(), if in_trash { "INBOX".to_string() } else { path.clone() }, until_ms.unwrap_or_default()));
                            let (gone, du2) = (serde_json::to_string(&ids).unwrap_or_default(), du.clone());
                            // a snoozed message's way back is written with the move it belongs to
                            self.read(move |c| {
                                let tx = c.transaction()?;
                                if let Some((a, dfid, dpath, ret, until)) = snooze {
                                    for u in du2 {
                                        // the UIDVALIDITY the new UID is valid under: the COPYUID's, else the mirror's
                                        tx.execute(
                                            "insert into snoozes (account_id, dest_folder_id, dest_path, dest_uid, return_path, until, uidvalidity)
                                             values (?1, ?2, ?3, ?4, ?5, ?6, coalesce(?7, (select uidvalidity from folders where id = ?2)))",
                                            params![a, dfid, dpath, u, ret, until, landed_under],
                                        )?;
                                    }
                                }
                                tx.execute("delete from messages where id in (select value from json_each(?1))", [gone])?;
                                tx.commit()
                            })
                            .await
                            .map_err(|e| ImapError::Refused(e.to_string()))?;
                            done.extend(ids);
                            dest_uids.extend(du);
                        }
                        touched.push(d.0);
                        undo.push(UndoEntry {
                            src_folder_id: *fid,
                            src_path: path.clone(),
                            dest_folder_id: d.0,
                            dest_path: d.1.clone(),
                            dest_uids,
                            dest_uid_validity: landed_under,
                            unflag: if action == "spam" { vec!["$Junk".into()] } else { vec![] },
                            unsnooze: action == "snooze",
                        });
                    }
                } else {
                    // deleted for good: asked for, there's no Trash, or it's already there (can't be undone)
                    stall_guard(s.delete_many(&uids)).await?;
                    self.read(move |c| c.execute("delete from messages where id in (select value from json_each(?1))", [ids_json]))
                        .await
                        .map_err(|e| ImapError::Refused(e.to_string()))?;
                }
                done.extend(ids);
                touched.push(*fid);
            }
            Ok::<(), ImapError>(())
        }
        .await;
        self.imap_done(&imap, s).await;
        let queued = match r {
            Ok(()) => {
                self.mark_up(&account);
                false
            }
            // the connection was lost part-way: what the server had stays done, the rest waits for it (a message it
            // took just as the connection went is moved, deleted or flagged again harmlessly)
            Err(e) if offline_changes() && unreachable(&e) => {
                self.mark_down(&account);
                let rest: Vec<&Row> = rows.iter().filter(|r| !done.contains(&r.t.id)).collect();
                let t = touched.clone();
                self.read(move |c| recount(c, &t)).await?;
                queue(&rest).await?;
                true
            }
            Err(e) => return Err(crate::sync::refused(e)),
        };
        // starred senders are known ones: a No about them in the Screener goes
        if action == "star" {
            self.forgive_known_later();
        }
        if queued {
            return Ok(Bulk { affected, undo: Some(None), queued: Some(true), forever });
        }
        self.read(move |c| recount(c, &touched)).await?;
        if let Some(d) = &dest {
            self.sync_soon(d.0);
        }
        let token = if undo.is_empty() { None } else { self.remember_undo(&account, undo) };
        self.publish(Event::Sync { account_id: account.clone(), folder_id: None });
        Ok(Bulk { affected, undo: Some(token), queued: None, forever })
    }

    /// Every 20 seconds (`BREVDUVA_SNOOZE_TICK_MS`): snoozed messages whose time has come go back, unread.
    pub(crate) async fn wake_snoozes(&self) {
        {
            let mut busy = self.changes.snoozing.lock().unwrap_or_else(|p| p.into_inner());
            if *busy {
                return;
            }
            *busy = true;
        }
        let now = store::now_ms();
        let due: Result<Vec<(String, Due)>, Error> = self
            .read(move |c| {
                c.prepare(
                    "select id, account_id, dest_folder_id, dest_path, dest_uid, return_path,
                       coalesce(uidvalidity, (select nullif(f.uidvalidity, 0) from folders f where f.id = dest_folder_id)) from (
                       select s.*, row_number() over (partition by account_id order by until, id) as n from snoozes s where until <= ?1
                     ) where n <= ?2 order by until, id limit 500",
                )?
                .query_map(params![now, SNOOZE_PER_ACCOUNT], |r| Ok((r.get(1)?, (r.get(0)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))))?
                .collect()
            })
            .await;
        let mut by: Vec<(String, Vec<Due>)> = Vec::new();
        for (a, d) in due.unwrap_or_default() {
            match by.iter_mut().find(|(x, _)| *x == a) {
                Some((_, v)) => v.push(d),
                None => by.push((a, vec![d])),
            }
        }
        for (account, list) in by {
            // the snoozes whose messages went back (or were let go), and the folders they went to
            let (mut done, mut returned): (Vec<i64>, Vec<String>) = (Vec::new(), Vec::new());
            let woke = async {
                let (imap, _) = self.account_servers(&account).await?;
                let mut s = self.imap_session(&imap).await.map_err(crate::sync::refused)?;
                #[allow(clippy::type_complexity)]
                let mut groups: Vec<((String, String, Option<i64>), Vec<u32>, Vec<i64>)> = Vec::new();
                for (id, _, dpath, duid, ret, uv) in &list {
                    let k = (dpath.clone(), ret.clone(), *uv);
                    match groups.iter_mut().find(|(g, _, _)| *g == k) {
                        Some((_, v, i)) => {
                            v.push(*duid as u32);
                            i.push(*id);
                        }
                        None => groups.push((k, vec![*duid as u32], vec![*id])),
                    }
                }
                let r = tokio::time::timeout(Duration::from_secs(60), async {
                    for ((dpath, ret, uv), uids, ids) in &groups {
                        // Snoozed was renumbered since: those UIDs may be other messages now. The snoozes are let go
                        // (their messages stay in Snoozed, to be moved back by hand) rather than move the wrong mail.
                        if let Err(e) = s.select_kept(dpath, crate::sync::kept_uidvalidity(*uv)).await {
                            if !matches!(e, ImapError::UidsChanged(_)) {
                                return Err(e);
                            }
                            crate::note!("let go of {} snoozed message(s) in {dpath}: the folder's UIDVALIDITY changed on the server", uids.len());
                            done.extend(ids);
                            continue;
                        }
                        let _ = s.store_flags_many(uids, &[], &["\\Seen"]).await;
                        // already gone (deleted by hand): the move succeeds and brings nothing back
                        match s.move_many(uids, ret).await {
                            Ok(_) => {
                                done.extend(ids);
                                returned.push(ret.clone());
                            }
                            Err(e) if unreachable(&e) => return Err(e),
                            Err(e) => {
                                // the folder they came from is gone (renamed or deleted since): to the Inbox instead
                                let gone = !s.list().await?.iter().any(|f| f.path == *ret && f.selectable);
                                if gone && s.move_many(uids, "INBOX").await.is_ok() {
                                    crate::note!("brought {} snoozed message(s) back to the Inbox: their folder is no longer on the server", uids.len());
                                    done.extend(ids);
                                    returned.push("INBOX".into());
                                } else {
                                    // kept, so they are tried again later
                                    crate::note!("could not bring back {} snoozed message(s): {e}", uids.len());
                                }
                            }
                        }
                    }
                    Ok::<(), ImapError>(())
                })
                .await;
                self.imap_done(&imap, s).await;
                match r {
                    Ok(r) => r.map_err(crate::sync::refused),
                    Err(_) => Err(Error::Refused(Refusal::Unavailable, "Waking snoozed messages took too long".into())),
                }
            };
            let woke = woke.await;
            // what went back is no longer snoozed; the rest is tried again in a while, so other accounts' snoozes keep
            // waking meanwhile
            let rest: Vec<i64> = list.iter().map(|r| r.0).filter(|id| !done.contains(id)).collect();
            if let Err(e) = &woke {
                crate::note!("could not wake snoozed messages; trying again later: {e}");
            }
            let (gone, later, rest) = (
                serde_json::to_string(&done).unwrap_or_default(),
                store::now_ms() + SNOOZE_RETRY_MS,
                serde_json::to_string(&rest).unwrap_or_default(),
            );
            let _ = self
                .read(move |c| {
                    c.execute("delete from snoozes where id in (select value from json_each(?1))", [gone])?;
                    c.execute(
                        "update snoozes set until = ?2 where id in (select value from json_each(?1))",
                        params![rest, later],
                    )
                })
                .await;
            if done.is_empty() {
                continue;
            }
            let (a, paths, dests) = (
                account.clone(),
                serde_json::to_string(&returned).unwrap_or_default(),
                serde_json::to_string(&list.iter().map(|r| r.1).collect::<Vec<_>>()).unwrap_or_default(),
            );
            let folders: Vec<i64> = self
                .read(move |c| {
                    c.prepare("select id from folders where account_id = ?1 and (path in (select value from json_each(?2)) or id in (select value from json_each(?3)))")?
                        .query_map(params![a, paths, dests], |r| r.get(0))
                        .and_then(|r| r.collect())
                })
                .await
                .unwrap_or_default();
            for f in folders {
                self.sync_soon(f);
            }
            self.publish(Event::Sync { account_id: account.clone(), folder_id: None });
        }
        *self.changes.snoozing.lock().unwrap_or_else(|p| p.into_inner()) = false;
    }
}

pub(crate) fn snooze_tick() -> Duration {
    Duration::from_millis(std::env::var("BREVDUVA_SNOOZE_TICK_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer to one command (its tag and the command, upper case), or None for the usual one.
    type Answer = Arc<dyn Fn(&str, &str) -> Option<String> + Send + Sync>;

    /// A mail server with these capabilities whose folders all have this UIDVALIDITY; `answer` answers what it
    /// will, the rest is answered OK. Every command it gets is kept, to tell what was done.
    async fn server(caps: &'static str, uidvalidity: u32, answer: Answer) -> (u16, Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (log, answer) = (log.clone(), answer.clone());
                tokio::spawn(async move {
                    let mut io = BufReader::new(tcp);
                    io.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
                    let mut line = String::new();
                    while io.read_line(&mut line).await.unwrap_or(0) > 0 {
                        let (tag, rest) = line.trim_end().split_once(' ').unwrap_or(("*", ""));
                        let (tag, rest) = (tag.to_string(), rest.to_ascii_uppercase());
                        log.lock().unwrap().push(rest.clone());
                        // a slow answer, as a slow server's: "SLEEP <ms>\n" before it
                        let mut out = match answer(&tag, &rest) {
                            Some(a) => a,
                            None if rest.starts_with("CAPABILITY") => {
                                format!("* CAPABILITY {caps}\r\n{tag} OK done\r\n")
                            }
                            None if rest.starts_with("SELECT") || rest.starts_with("EXAMINE") => {
                                format!(
                                    "* 3 EXISTS\r\n* OK [UIDVALIDITY {uidvalidity}] ok\r\n* OK [UIDNEXT 9] ok\r\n{tag} OK done\r\n"
                                )
                            }
                            None if rest.starts_with("LOGOUT") => format!("* BYE\r\n{tag} OK bye\r\n"),
                            None => format!("{tag} OK done\r\n"),
                        };
                        if let Some(r) = out.strip_prefix("SLEEP ") {
                            let (ms, a) = r.split_once('\n').unwrap();
                            tokio::time::sleep(Duration::from_millis(ms.parse().unwrap())).await;
                            out = a.to_string();
                        }
                        if io.get_mut().write_all(out.as_bytes()).await.is_err() {
                            break;
                        }
                        line.clear();
                    }
                });
            }
        });
        (port, seen)
    }

    /// A mail server whose folders all have UIDVALIDITY 200 now; every command it gets is kept, to tell what was done.
    async fn renumbered_server() -> (u16, Arc<Mutex<Vec<String>>>) {
        server("IMAP4rev1 UIDPLUS MOVE", 200, Arc::new(|_, _| None)).await
    }

    /// An account on that server with INBOX and Trash mirrored under UIDVALIDITY 100, and Snoozed (id 3).
    async fn core_with_renumbered_folders(port: u16) -> (tempfile::TempDir, Core) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let pw = core.secrets.seal("pw").unwrap();
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@x.test', '127.0.0.1', ?1, 'none', 'u', ?2, '127.0.0.1', 1, 'none', 'u', ?2, 0)",
                params![port, pw],
            )?;
            c.execute_batch(
                "insert into folders (id, account_id, path, name, special_use, uidvalidity) values
                   (1, 'a', 'INBOX', 'INBOX', '\\Inbox', 100), (2, 'a', 'Trash', 'Trash', '\\Trash', 100), (3, 'a', 'Snoozed', 'Snoozed', null, 100);
                 insert into messages (id, folder_id, uid, date) values (10, 1, 5, 0), (11, 1, 6, 0), (12, 2, 7, 0);",
            )
        })
        .await
        .unwrap();
        (dir, core)
    }

    fn acted(seen: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        let acts = ["STORE", "EXPUNGE", "MOVE", "COPY"];
        seen.lock().unwrap().iter().filter(|c| acts.iter().any(|a| c.contains(a))).cloned().collect()
    }

    /// A change queued under UIDVALIDITY 100 (or before changes kept theirs: the mirror's, 100) is not sent once the
    /// folder has 200: its UID may be another message's now. It is given up and reported; one made under 200 is sent.
    #[tokio::test]
    async fn queued_changes_from_before_a_renumbering_are_dropped() {
        let (port, seen) = renumbered_server().await;
        let (_dir, core) = core_with_renumbered_folders(port).await;
        core.read(|c| {
            c.execute_batch(
                "insert into pending_changes (account_id, message_id, folder_id, uid, action, created_at) values ('a', 10, 1, 5, 'expunge', 0);
                 insert into pending_changes (account_id, message_id, folder_id, uid, action, created_at, uidvalidity) values ('a', 11, 1, 6, 'expunge', 0, 100);
                 insert into pending_changes (account_id, message_id, folder_id, uid, action, add_flags, created_at, uidvalidity) values ('a', 11, 1, 8, 'flags', '[\"\\\\Seen\"]', 0, 200);",
            )
        })
        .await
        .unwrap();
        core.replay_pending("a").await.unwrap();
        assert_eq!(acted(&seen), vec!["UID STORE 8 +FLAGS.SILENT (\\SEEN)".to_string()]);
        let (left, failed): (i64, i64) = core
            .read(|c| {
                c.query_row(
                    "select (select count(*) from pending_changes), (select count(*) from pending_failures)",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
            })
            .await
            .unwrap();
        assert_eq!((left, failed), (0, 2));
    }

    /// The queue keeps the UIDVALIDITY a change was made under.
    #[tokio::test]
    async fn queued_changes_keep_their_uidvalidity() {
        let (_dir, core) = core_with_renumbered_folders(1).await;
        core.queue_flags("a", vec![Target { id: 10, uid: 5, folder_id: 1 }], vec!["\\Seen".into()], vec![])
            .await
            .unwrap();
        core.queue_expunge("a", vec![Target { id: 12, uid: 7, folder_id: 2 }]).await.unwrap();
        let kept: Vec<Option<i64>> = core
            .read(|c| {
                c.prepare("select uidvalidity from pending_changes order by id")?.query_map([], |r| r.get(0))?.collect()
            })
            .await
            .unwrap();
        assert_eq!(kept, vec![Some(100), Some(100)]);
        // before the mirror is dropped, rows without one get the mirror's
        core.read(|c| {
            c.execute("insert into pending_changes (account_id, folder_id, uid, action, created_at) values ('a', 1, 9, 'expunge', 0)", [])?;
            c.execute("insert into snoozes (account_id, dest_folder_id, dest_path, dest_uid, return_path, until) values ('a', 3, 'Snoozed', 4, 'INBOX', 0)", [])?;
            crate::sync::pin_uidvalidity(c, 1)?;
            crate::sync::pin_uidvalidity(c, 3)
        })
        .await
        .unwrap();
        let pinned: (Option<i64>, Option<i64>) = core
            .read(|c| {
                c.query_row(
                    "select (select uidvalidity from pending_changes where uid = 9), (select uidvalidity from snoozes)",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
            })
            .await
            .unwrap();
        assert_eq!(pinned, (Some(100), Some(100)));
    }

    /// Deleting for good (from the Trash) and marking read by a UID from before the renumbering is refused (410), and
    /// nothing is done on the server.
    #[tokio::test]
    async fn actions_on_a_renumbered_folder_are_refused() {
        let (port, seen) = renumbered_server().await;
        let (_dir, core) = core_with_renumbered_folders(port).await;
        let e = core.delete_message("12").await.unwrap_err();
        assert!(matches!(&e, Error::Refused(Refusal::Gone, m) if m.contains("UIDVALIDITY")), "{e:?}");
        let e = core.bulk(json!({ "action": "read", "messageIds": ["10", "11"] })).await.unwrap_err();
        assert!(matches!(&e, Error::Refused(Refusal::Gone, _)), "{e:?}");
        assert!(acted(&seen).is_empty(), "{:?}", acted(&seen));
    }

    /// A snooze whose UID was learnt before Snoozed was renumbered is let go: its message is not moved.
    #[tokio::test]
    async fn snoozes_from_before_a_renumbering_are_let_go() {
        let (port, seen) = renumbered_server().await;
        let (_dir, core) = core_with_renumbered_folders(port).await;
        core.read(|c| {
            c.execute("insert into snoozes (account_id, dest_folder_id, dest_path, dest_uid, return_path, until, uidvalidity) values ('a', 3, 'Snoozed', 4, 'INBOX', 0, 100)", [])
        })
        .await
        .unwrap();
        core.wake_snoozes().await;
        assert!(acted(&seen).is_empty(), "{:?}", acted(&seen));
        let left: i64 = core.read(|c| c.query_row("select count(*) from snoozes", [], |r| r.get(0))).await.unwrap();
        assert_eq!(left, 0);
    }

    fn count(core: &Core, sql: &'static str) -> impl Future<Output = i64> {
        let core = core.clone();
        async move { core.read(move |c| c.query_row(sql, [], |r| r.get(0))).await.unwrap() }
    }

    /// A snoozed message whose folder was renamed or deleted since comes back to the Inbox; one the server won't move
    /// back for another reason keeps its snooze, tried again later, so it's never stuck in Snoozed for good.
    #[tokio::test]
    async fn snoozed_mail_whose_folder_is_gone_comes_back_to_the_inbox() {
        let answer: Answer = Arc::new(|tag, rest| {
            if rest.starts_with("UID MOVE") && rest.contains("OLD") {
                Some(format!("{tag} NO [TRYCREATE] Mailbox doesn't exist\r\n"))
            } else if rest.starts_with("UID MOVE") && rest.contains("WORK") {
                Some(format!("{tag} NO [OVERQUOTA] Quota exceeded\r\n"))
            } else if rest.starts_with("LIST") {
                Some(format!(
                    "* LIST () \"/\" INBOX\r\n* LIST () \"/\" Snoozed\r\n* LIST () \"/\" Work\r\n{tag} OK done\r\n"
                ))
            } else {
                None
            }
        });
        let (port, seen) = server("IMAP4rev1 UIDPLUS MOVE", 100, answer).await;
        let (_dir, core) = core_with_renumbered_folders(port).await;
        core.read(|c| {
            c.execute_batch(
                "insert into snoozes (id, account_id, dest_folder_id, dest_path, dest_uid, return_path, until, uidvalidity) values
                   (1, 'a', 3, 'Snoozed', 4, 'Old', 0, 100), (2, 'a', 3, 'Snoozed', 5, 'Work', 0, 100);",
            )
        })
        .await
        .unwrap();
        core.wake_snoozes().await;
        assert!(acted(&seen).iter().any(|c| c == "UID MOVE 4 INBOX"), "{:?}", acted(&seen));
        let left: Vec<(i64, i64)> = core
            .read(|c| {
                c.prepare("select id, until from snoozes")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
            })
            .await
            .unwrap();
        assert_eq!(left.len(), 1, "{left:?}");
        assert_eq!(left[0].0, 2);
        assert!(left[0].1 > store::now_ms(), "tried again later");
    }

    /// A queued delete or flag change the server keeps refusing is given up, and the message is read again: the
    /// deleted one is back, and the flags are the server's.
    #[tokio::test]
    async fn a_queued_delete_or_flag_change_given_up_reads_the_message_again() {
        let answer: Answer = Arc::new(|tag, rest| {
            let row = |uid: u32, flags: &str, id: &str| {
                let block = format!("Message-ID: <{id}@x>\r\nSubject: Hi\r\n\r\n");
                format!(
                    "* 1 FETCH (UID {uid} FLAGS ({flags}) BODY[HEADER.FIELDS (MESSAGE-ID SUBJECT)] {{{}}}\r\n{block})\r\n{tag} OK done\r\n",
                    block.len()
                )
            };
            if rest.starts_with("UID STORE") {
                Some(format!("{tag} NO [CANNOT] Not now\r\n"))
            } else if rest.starts_with("UID FETCH 5 ") {
                Some(row(5, "", "five"))
            } else if rest.starts_with("UID FETCH 6 ") {
                Some(row(6, "\\Seen", "six"))
            } else {
                None
            }
        });
        let (port, _) = server("IMAP4rev1 UIDPLUS MOVE", 100, answer).await;
        let (_dir, core) = core_with_renumbered_folders(port).await;
        core.queue_flags("a", vec![Target { id: 10, uid: 5, folder_id: 1 }], vec!["\\Flagged".into()], vec![])
            .await
            .unwrap();
        core.queue_expunge("a", vec![Target { id: 11, uid: 6, folder_id: 1 }]).await.unwrap();
        assert_eq!(count(&core, "select count(*) from messages where folder_id = 1 and uid = 6").await, 0);
        core.read(|c| c.execute("update pending_changes set attempts = 4", [])).await.unwrap();
        core.replay_pending("a").await.unwrap();
        assert_eq!(count(&core, "select count(*) from pending_changes").await, 0);
        assert_eq!(count(&core, "select count(*) from pending_failures").await, 2);
        assert_eq!(count(&core, "select count(*) from messages where folder_id = 1 and uid = 6 and seen").await, 1);
        assert_eq!(
            count(&core, "select count(*) from messages where folder_id = 1 and uid = 5 and not flagged").await,
            1
        );
    }

    /// A move that takes longer than the offline wait, on a server that answers: it is made, not queued, and a snooze
    /// keeps its way back.
    #[tokio::test]
    async fn a_slow_snooze_is_made_and_kept() {
        let wait = offline_wait().as_millis() + 1000;
        let answer: Answer = Arc::new(move |tag, rest| {
            rest.starts_with("UID MOVE")
                .then(|| format!("SLEEP {wait}\n* OK [COPYUID 100 5:6 1:2] moved\r\n{tag} OK done\r\n"))
        });
        let (port, seen) = server("IMAP4rev1 UIDPLUS MOVE", 100, answer).await;
        let (_dir, core) = core_with_renumbered_folders(port).await;
        let until = brevduva_time::iso_millis(store::now_ms() + 3_600_000);
        let done = core.bulk(json!({ "action": "snooze", "messageIds": ["10", "11"], "until": until })).await.unwrap();
        assert_eq!((done.affected, done.queued), (2, None));
        assert_eq!(acted(&seen).iter().filter(|c| c.starts_with("UID MOVE")).count(), 1);
        assert_eq!(count(&core, "select count(*) from snoozes where return_path = 'INBOX'").await, 2);
        assert_eq!(count(&core, "select count(*) from pending_changes").await, 0);
        assert_eq!(count(&core, "select count(*) from messages where id in (10, 11)").await, 0);
    }

    /// On a server without UIDPLUS a message moved offline gets no known UID: a flag change queued after the move is
    /// reported, not dropped silently. While the move still waits (refused for now), the flag change waits behind it.
    #[tokio::test]
    async fn a_flag_change_after_an_offline_move_is_not_lost() {
        let (port, _) = server("IMAP4rev1 MOVE", 100, Arc::new(|_, _| None)).await;
        let (_dir, core) = core_with_renumbered_folders(port).await;
        core.queue_move("a", vec![Target { id: 10, uid: 5, folder_id: 1 }], 2).await.unwrap();
        core.queue_flags("a", vec![Target { id: 10, uid: -10, folder_id: 2 }], vec!["\\Flagged".into()], vec![])
            .await
            .unwrap();
        core.replay_pending("a").await.unwrap();
        assert_eq!(count(&core, "select count(*) from pending_changes").await, 0);
        assert_eq!(count(&core, "select count(*) from pending_failures").await, 1);

        let refuse: Answer =
            Arc::new(|tag, rest| rest.starts_with("UID MOVE").then(|| format!("{tag} NO [CANNOT] Not now\r\n")));
        let (port, seen) = server("IMAP4rev1 UIDPLUS MOVE", 100, refuse).await;
        let (_dir, core) = core_with_renumbered_folders(port).await;
        core.queue_move("a", vec![Target { id: 10, uid: 5, folder_id: 1 }], 2).await.unwrap();
        core.queue_flags("a", vec![Target { id: 10, uid: -10, folder_id: 2 }], vec!["\\Flagged".into()], vec![])
            .await
            .unwrap();
        core.replay_pending("a").await.unwrap();
        assert_eq!(count(&core, "select count(*) from pending_changes").await, 2);
        assert!(!acted(&seen).iter().any(|c| c.contains("STORE")), "{:?}", acted(&seen));
    }

    /// A move given up on puts the message back where it was; when that folder has the UID mirrored again by now, the
    /// placeholder row goes instead of staying with its made-up UID.
    #[tokio::test]
    async fn a_move_given_up_leaves_no_placeholder() {
        let refuse: Answer =
            Arc::new(|tag, rest| rest.starts_with("UID MOVE").then(|| format!("{tag} NO [CANNOT] Not now\r\n")));
        let (port, _) = server("IMAP4rev1 UIDPLUS MOVE", 100, refuse).await;
        let (_dir, core) = core_with_renumbered_folders(port).await;
        core.queue_move("a", vec![Target { id: 10, uid: 5, folder_id: 1 }], 2).await.unwrap();
        core.read(|c| {
            c.execute_batch("insert into messages (id, folder_id, uid, date) values (20, 1, 5, 0); update pending_changes set attempts = 4;")
        })
        .await
        .unwrap();
        core.replay_pending("a").await.unwrap();
        assert_eq!(count(&core, "select count(*) from messages where uid < 0").await, 0);
        assert_eq!(count(&core, "select count(*) from messages where folder_id = 1 and uid = 5").await, 1);
        assert_eq!(count(&core, "select count(*) from pending_failures").await, 1);
    }

    /// A server that stops answering part-way through a bulk move: the stalled command is cut off, the messages it
    /// already moved stay moved, and only the rest is queued for when it answers again.
    #[tokio::test]
    async fn a_stalled_move_queues_only_the_rest() {
        let answer: Answer =
            Arc::new(|tag, rest| rest.starts_with("UID MOVE 8 ").then(|| format!("SLEEP 5000\n{tag} OK done\r\n")));
        let (port, _) = server("IMAP4rev1 UIDPLUS MOVE", 100, answer).await;
        let (_dir, core) = core_with_renumbered_folders(port).await;
        core.read(|c| c.execute("insert into messages (id, folder_id, uid, date) values (13, 3, 8, 0)", []))
            .await
            .unwrap();
        let started = Instant::now();
        let done = STALL_MS
            .scope(300, core.bulk(json!({ "action": "move", "messageIds": ["10", "11", "13"], "targetFolderId": "2" })))
            .await
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
        assert_eq!(done.queued, Some(true));
        assert!(core.is_down("a"));
        // INBOX's two were moved; the one in Snoozed waits, shown in the Trash meanwhile
        assert_eq!(count(&core, "select count(*) from messages where id in (10, 11)").await, 0);
        assert_eq!(
            count(
                &core,
                "select count(*) from pending_changes where action = 'move' and message_id = 13 and dest_folder_id = 2"
            )
            .await,
            1
        );
        assert_eq!(count(&core, "select count(*) from pending_changes").await, 1);
        assert_eq!(count(&core, "select count(*) from messages where id = 13 and folder_id = 2 and uid < 0").await, 1);
    }
}

/// Changes made while the mail server can't be reached, against a server kept in memory (testkit.rs): made here at
/// once, queued, and made on the server before the next sync, so that sync doesn't put the old state back.
#[cfg(test)]
mod offline {
    use super::*;
    use crate::testkit::{Kit, kit, mail};

    const ANN: &str = "Ann <ann@example.test>";

    /// An account with an Archive and four messages in the Inbox (UIDs 1 to 4, subjects A to D), mirrored.
    async fn four() -> Kit {
        let k = kit().await;
        k.imap.add_folder("Archive", Some("\\Archive"), 6);
        for s in ["A", "B", "C", "D"] {
            k.imap.deliver("INBOX", &mail(ANN, s), &[]);
        }
        k.core.sync_account("a").await.unwrap();
        k
    }

    async fn id_of(k: &Kit, subject: &'static str) -> String {
        k.with(move |c| c.query_row("select id from messages where subject = ?1", [subject], |r| r.get::<_, i64>(0)))
            .await
            .to_string()
    }

    async fn bulk(k: &Kit, action: &str, subject: &'static str, target: Option<&str>) -> Bulk {
        let id = id_of(k, subject).await;
        let mut input = json!({ "action": action, "messageIds": [id] });
        if let Some(t) = target {
            input["targetFolderId"] = json!(k.folder(t).await.to_string());
        }
        k.core.bulk(input).await.unwrap()
    }

    fn queued(b: &Bulk) -> bool {
        b.queued == Some(true)
    }

    /// Read, star, move and delete while the server can't be reached: each shows here at once and waits in the
    /// queue; the next sync makes them on the server first, oldest first, and the mirror ends as the server is.
    #[tokio::test]
    async fn changes_made_offline_are_made_on_the_server_before_the_next_sync() {
        let k = four().await;
        k.imap_reachable(false).await;
        assert!(queued(&bulk(&k, "read", "A", None).await));
        assert!(queued(&bulk(&k, "star", "B", None).await));
        assert!(queued(&bulk(&k, "move", "C", Some("Archive")).await));
        assert!(queued(&bulk(&k, "delete", "D", None).await));
        // here at once
        let inbox = k.mirror("INBOX").await;
        assert_eq!(inbox, [(1, "A".into(), vec!["\\Seen".into()]), (2, "B".into(), vec!["\\Flagged".into()])]);
        let archive = k.mirror("Archive").await;
        assert_eq!((archive.len(), archive[0].1.as_str(), archive[0].0 < 0), (1, "C", true));
        assert_eq!(k.mirror("Trash").await.len(), 1);
        assert_eq!(k.core.pending().await.unwrap()["mail"], 4);
        assert_eq!(k.core.folder(&k.folder("INBOX").await.to_string()).await.unwrap().unseen, 1);
        // nothing on the server yet
        assert_eq!(k.imap.uids("INBOX"), [1, 2, 3, 4]);
        // the server is back: the queue goes first, then the sync
        let c_id = id_of(&k, "C").await;
        k.imap_reachable(true).await;
        k.core.sync_account("a").await.unwrap();
        assert_eq!(k.imap.uids("INBOX"), [1, 2]);
        assert_eq!(k.imap.flags("INBOX", 1).unwrap(), ["\\Seen"]);
        assert_eq!(k.imap.flags("INBOX", 2).unwrap(), ["\\Flagged"]);
        assert_eq!(k.imap.uids("Archive"), [1]);
        assert_eq!(k.imap.uids("Trash"), [1]);
        assert_eq!(k.core.pending().await.unwrap()["mail"], 0);
        // the moved row stays the same message, now with the UID the server gave it there
        assert_eq!(id_of(&k, "C").await, c_id);
        assert_eq!(k.mirror("Archive").await, [(1, "C".into(), vec![])]);
        assert_eq!(
            k.mirror("INBOX").await,
            [(1, "A".into(), vec!["\\Seen".into()]), (2, "B".into(), vec!["\\Flagged".into()])]
        );
        // a sync of the Archive keeps that row, not a copy of it
        k.core.sync_folder(&k.folder("Archive").await.to_string()).await.unwrap();
        assert_eq!(k.mirror("Archive").await.len(), 1);
    }

    /// Once the server was found unreachable, changes for the next minute go to the queue at once, without waiting
    /// on the server again.
    #[tokio::test]
    async fn a_server_found_down_is_not_waited_on_again() {
        let k = four().await;
        k.imap_reachable(false).await;
        assert!(queued(&bulk(&k, "read", "A", None).await));
        assert!(k.core.is_down("a"));
        k.imap_reachable(true).await;
        let before = k.imap.connections();
        assert!(queued(&bulk(&k, "read", "B", None).await));
        assert_eq!(k.imap.connections(), before);
        // a replay that reaches the server says it's up again
        k.core.replay_pending("a").await.unwrap();
        assert!(!k.core.is_down("a"));
        let b = bulk(&k, "star", "C", None).await;
        assert_eq!(b.queued, None);
        assert_eq!(k.imap.flags("INBOX", 3).unwrap(), ["\\Flagged"]);
    }

    /// Copying and snoozing need the server: refused while it can't be reached, nothing queued.
    #[tokio::test]
    async fn what_needs_the_server_is_refused_offline() {
        let k = four().await;
        k.imap_reachable(false).await;
        let id = id_of(&k, "A").await;
        let archive = k.folder("Archive").await.to_string();
        let e =
            k.core.bulk(json!({ "action": "copy", "messageIds": [id], "targetFolderId": archive })).await.unwrap_err();
        assert!(matches!(e, Error::Refused(Refusal::Offline, _)), "{e:?}");
        assert_eq!(k.number("select count(*) from pending_changes").await, 0);
    }

    /// A flag change queued for a message another client deleted meanwhile is let go quietly (the server has nothing
    /// to change), and the sync drops the message.
    #[tokio::test]
    async fn a_queued_change_to_a_message_deleted_elsewhere_is_let_go() {
        let k = four().await;
        k.imap_reachable(false).await;
        bulk(&k, "read", "A", None).await;
        k.imap.expunge("INBOX", 1);
        k.imap_reachable(true).await;
        k.core.sync_account("a").await.unwrap();
        assert_eq!(k.number("select count(*) from pending_changes").await, 0);
        assert_eq!(k.core.pending().await.unwrap()["failed"], json!([]));
        assert!(k.mirror("INBOX").await.iter().all(|m| m.1 != "A"));
    }

    /// A flag queued here and another flag set elsewhere on the same message meanwhile: both stay, on the server and
    /// in the mirror (the queue adds and removes flags, it doesn't overwrite them).
    #[tokio::test]
    async fn a_queued_flag_and_a_flag_set_elsewhere_both_stay() {
        let k = four().await;
        k.imap_reachable(false).await;
        bulk(&k, "read", "A", None).await;
        k.imap.set_flags("INBOX", 1, &["\\Flagged", "$label1"]);
        k.imap_reachable(true).await;
        k.core.sync_account("a").await.unwrap();
        let mut on_server = k.imap.flags("INBOX", 1).unwrap();
        on_server.sort();
        assert_eq!(on_server, ["$label1", "\\Flagged", "\\Seen"]);
        let mut mirrored = k.mirror("INBOX").await.remove(0).2;
        mirrored.sort();
        assert_eq!(mirrored, on_server);
    }

    /// A message read here offline and marked unread elsewhere: the queued change is made on the server after, so
    /// it is read in the end (the last change here wins over one made elsewhere while offline).
    #[tokio::test]
    async fn a_queued_change_wins_over_the_opposite_one_made_elsewhere() {
        let k = four().await;
        k.imap.set_flags("INBOX", 2, &["\\Seen"]);
        k.core.sync_account("a").await.unwrap();
        k.imap_reachable(false).await;
        bulk(&k, "unread", "B", None).await;
        k.imap.set_flags("INBOX", 2, &["\\Seen", "\\Flagged"]);
        k.imap_reachable(true).await;
        k.core.sync_account("a").await.unwrap();
        assert_eq!(k.imap.flags("INBOX", 2).unwrap(), ["\\Flagged"]);
        assert_eq!(k.mirror("INBOX").await[1].2, ["\\Flagged"]);
    }

    /// Moved twice before the server is back: one move, from where the server has it to where it ended. Moved back
    /// where it was: nothing to do.
    #[tokio::test]
    async fn a_message_moved_twice_offline_is_moved_once() {
        let k = four().await;
        k.imap_reachable(false).await;
        bulk(&k, "move", "A", Some("Archive")).await;
        bulk(&k, "move", "A", Some("Junk")).await;
        bulk(&k, "move", "B", Some("Archive")).await;
        bulk(&k, "move", "B", Some("INBOX")).await;
        assert_eq!(k.number("select count(*) from pending_changes").await, 1);
        assert_eq!(
            k.mirror("INBOX").await.iter().map(|m| (m.0, m.1.as_str())).collect::<Vec<_>>(),
            [(2, "B"), (3, "C"), (4, "D")]
        );
        k.imap_reachable(true).await;
        k.imap.clear_commands();
        k.core.replay_pending("a").await.unwrap();
        let moves: Vec<String> = k.imap.commands().into_iter().filter(|c| c.contains("MOVE")).collect();
        assert_eq!(moves, ["UID MOVE 1 Junk"]);
        assert!(k.imap.uids("Archive").is_empty());
        assert_eq!(k.imap.uids("Junk"), [1]);
    }

    /// A message deleted offline from the Trash is deleted for good on the server; one moved offline and then
    /// deleted for good is deleted where the server has it, never moved first.
    #[tokio::test]
    async fn deleting_for_good_offline() {
        let k = four().await;
        k.imap.deliver("Trash", &mail(ANN, "Old"), &[]);
        k.core.sync_folder(&k.folder("Trash").await.to_string()).await.unwrap();
        k.imap_reachable(false).await;
        bulk(&k, "delete", "Old", None).await;
        bulk(&k, "move", "A", Some("Trash")).await;
        bulk(&k, "delete", "A", None).await;
        assert!(k.mirror("Trash").await.is_empty());
        k.imap_reachable(true).await;
        k.imap.clear_commands();
        k.core.replay_pending("a").await.unwrap();
        assert!(k.imap.uids("Trash").is_empty());
        assert_eq!(k.imap.uids("INBOX"), [2, 3, 4]);
        assert!(!k.imap.commands().iter().any(|c| c.contains("MOVE")), "{:?}", k.imap.commands());
    }

    /// Delete with `forever` (Shift+Delete): gone from the server without passing the Trash, with nothing to undo.
    /// Offline it waits in the queue, and is still never moved there.
    #[tokio::test]
    async fn deleting_for_good_skips_the_trash() {
        let k = four().await;
        k.imap.clear_commands();
        let forever = async |subject: &'static str| {
            let id = id_of(&k, subject).await;
            k.core.bulk(json!({ "action": "delete", "messageIds": [id], "forever": true })).await.unwrap()
        };
        let r = forever("A").await;
        assert_eq!((r.affected, r.undo, r.queued), (1, Some(None), None));
        assert_eq!(k.imap.uids("INBOX"), [2, 3, 4]);
        k.imap_reachable(false).await;
        assert!(queued(&forever("B").await));
        assert_eq!(k.mirror("INBOX").await.len(), 2);
        k.imap_reachable(true).await;
        k.core.replay_pending("a").await.unwrap();
        assert_eq!(k.imap.uids("INBOX"), [3, 4]);
        assert!(k.imap.uids("Trash").is_empty() && k.mirror("Trash").await.is_empty());
        assert!(!k.imap.commands().iter().any(|c| c.contains("MOVE") || c.contains("COPY")), "{:?}", k.imap.commands());
        // without it, Delete goes to the Trash as before
        bulk(&k, "delete", "C", None).await;
        assert_eq!((k.imap.uids("INBOX"), k.imap.uids("Trash")), (vec![4], vec![1]));
    }

    /// The answer says when a delete was for good, and only then: a delete to the Trash made offline has no Undo, just
    /// like one for good, and must not be taken for it.
    #[tokio::test]
    async fn a_delete_says_whether_it_was_for_good() {
        let k = four().await;
        let r = bulk(&k, "delete", "A", None).await;
        assert!(!r.forever && r.undo.flatten().is_some());
        k.core.sync_account("a").await.unwrap();
        k.imap_reachable(false).await;
        let r = bulk(&k, "delete", "B", None).await;
        assert!(queued(&r) && !r.forever);
        assert_eq!(
            serde_json::to_value(&r).unwrap(),
            json!({ "affected": 1, "undo": null, "queued": true }),
            "left out when the Trash has it"
        );
        // from the Trash it is for good, offline too; and so is Shift+Delete
        let r = bulk(&k, "delete", "A", None).await;
        assert!(queued(&r) && r.forever);
        assert_eq!(serde_json::to_value(&r).unwrap()["forever"], true);
        let id = id_of(&k, "C").await;
        assert!(k.core.bulk(json!({ "action": "delete", "messageIds": [id], "forever": true })).await.unwrap().forever);
        // other actions never say it
        assert!(!bulk(&k, "move", "D", Some("Archive")).await.forever);
    }

    /// A move the server keeps refusing is tried a few times, then given up: reported once, and the message is shown
    /// where the server still has it.
    #[tokio::test]
    async fn a_move_the_server_keeps_refusing_is_given_up_and_put_back() {
        let k = four().await;
        k.imap_reachable(false).await;
        bulk(&k, "move", "A", Some("Archive")).await;
        k.imap_reachable(true).await;
        for n in 1..=MAX_ATTEMPTS {
            k.imap.refuse_next("UID MOVE", "[OVERQUOTA] Archive is full");
            k.core.replay_pending("a").await.unwrap();
            let left = k.number("select count(*) from pending_changes").await;
            assert_eq!(left, i64::from(n < MAX_ATTEMPTS), "try {n}");
        }
        assert_eq!(k.imap.uids("INBOX"), [1, 2, 3, 4]);
        assert_eq!(k.mirror("INBOX").await[0], (1, "A".into(), vec![]));
        assert!(k.mirror("Archive").await.is_empty());
        let p = k.core.pending().await.unwrap();
        assert_eq!(p["failed"].as_array().unwrap().len(), 1);
        assert!(p["failed"][0]["error"].as_str().unwrap().contains("full"), "{p}");
        // reported once
        assert_eq!(k.core.pending().await.unwrap()["failed"], json!([]));
    }

    /// A move queued to a folder that was then deleted on the server is given up, and the message stays mirrored
    /// where the server has it. (It used to go with the deleted folder's mirror, and as its UID was below where the
    /// Inbox's sync goes on from, no sync brought it back.)
    #[tokio::test]
    async fn a_move_to_a_folder_deleted_elsewhere_is_given_up() {
        let k = four().await;
        k.imap_reachable(false).await;
        bulk(&k, "move", "A", Some("Archive")).await;
        k.imap.delete_folder("Archive");
        k.imap_reachable(true).await;
        for _ in 0..MAX_ATTEMPTS {
            k.core.sync_account("a").await.unwrap();
        }
        assert_eq!(k.number("select count(*) from pending_changes").await, 0);
        assert_eq!(k.imap.uids("INBOX"), [1, 2, 3, 4]);
        k.core.sync_account("a").await.unwrap();
        assert_eq!(k.mirror("INBOX").await.iter().map(|m| m.1.as_str()).collect::<Vec<_>>(), ["A", "B", "C", "D"]);
    }

    /// The queue's tick sends what waits once the server is back, and leaves an account just found down alone.
    #[tokio::test]
    async fn the_tick_sends_what_waits() {
        let k = four().await;
        k.imap_reachable(false).await;
        bulk(&k, "star", "A", None).await;
        k.imap_reachable(true).await;
        // just failed: left alone for a moment
        k.core.replay_tick().await;
        assert_eq!(k.number("select count(*) from pending_changes").await, 1);
        k.core.mark_up("a");
        k.core.replay_tick().await;
        assert_eq!(k.number("select count(*) from pending_changes").await, 0);
        assert_eq!(k.imap.flags("INBOX", 1).unwrap(), ["\\Flagged"]);
    }

    /// Undo of a move made offline (the Screener's): while the move still waits, it is dropped from the queue and
    /// the message is back where it was, never moved on the server; once the server made it, it is moved back there.
    #[tokio::test]
    async fn undoing_a_move_made_offline() {
        let k = four().await;
        let (inbox, archive) = (k.folder("INBOX").await, k.folder("Archive").await);
        let (a, b): (i64, i64) = (id_of(&k, "A").await.parse().unwrap(), id_of(&k, "B").await.parse().unwrap());
        k.core.queue_move("a", vec![Target { id: a, uid: 1, folder_id: inbox }], archive).await.unwrap();
        let token = k.core.remember_queued_undo("a", vec![(a, inbox)], archive).unwrap();
        assert_eq!(k.core.undo(&token).await.unwrap(), json!({ "restored": 1 }));
        assert_eq!(k.number("select count(*) from pending_changes").await, 0);
        assert_eq!(k.mirror("INBOX").await[0], (1, "A".into(), vec![]));
        // made on the server before the Undo: moved back online
        k.core.queue_move("a", vec![Target { id: b, uid: 2, folder_id: inbox }], archive).await.unwrap();
        let token = k.core.remember_queued_undo("a", vec![(b, inbox)], archive).unwrap();
        k.core.replay_pending("a").await.unwrap();
        assert_eq!(k.imap.uids("Archive"), [1]);
        assert_eq!(k.core.undo(&token).await.unwrap(), json!({ "restored": 1 }));
        assert!(k.imap.uids("Archive").is_empty());
        // back in the Inbox under a new UID
        assert_eq!(k.imap.uids("INBOX"), [1, 3, 4, 5]);
        assert!(k.core.remember_queued_undo("a", vec![], archive).is_none());
    }

    /// An Undo that is unknown or older than UNDO_FOR is refused as gone, and an expired one is forgotten.
    #[tokio::test]
    async fn an_old_or_unknown_undo_is_gone() {
        let k = four().await;
        let gone = |r: Result<Value, Error>| matches!(r, Err(Error::Refused(Refusal::Gone, _)));
        assert!(gone(k.core.undo("no-such-token").await));
        let long_ago = Instant::now().checked_sub(UNDO_FOR + Duration::from_secs(1)).unwrap();
        k.core.changes.undo.lock().unwrap().insert("old".into(), ("a".into(), Vec::new(), long_ago));
        assert!(gone(k.core.undo("old").await));
        assert!(k.core.changes.undo.lock().unwrap().is_empty());
    }
}
