//! Mail in the system's search (macOS Spotlight), when the person switches it on (`/api/desktop/spotlight`; off by
//! default: what Spotlight indexes, anyone at this computer can find). The desktop app hands Spotlight each message's
//! subject, sender and the start of its text, and takes them back when the message is deleted, moved to Trash or Junk,
//! its account removed, or the switch turned off. The core only says what to add and what to take back
//! ([`Core::spotlight_batch`]); the app does it and says so ([`Core::spotlight_done`]).
//!
//! What Spotlight has is kept in the `spotlight` table (migration 24): one row per message handed over. Message ids
//! are never handed out twice, so a row whose message is gone (or now in Trash, Junk or Drafts) is one to take back.
//! The switch is the `spotlight` setting ("1" on). Turned off, the table is emptied and `spotlight_wipe` is set until
//! the app has taken everything back.

use serde::{Deserialize, Serialize};

use crate::store::rusqlite::{self, params};
use crate::{Core, Error, blocking, store};

const ON: &str = "spotlight";
const WIPE: &str = "spotlight_wipe";
/// Messages handed over in one go; the app asks again until there are none.
pub const BATCH: usize = 200;

/// `GET /api/desktop/spotlight`: whether mail is shown in the system's search, and whether there is one being filled
/// (the desktop app on macOS runs the indexer; elsewhere, and for the HTTP server alone, the setting is hidden).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Spotlight {
    pub enabled: bool,
    pub available: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotlightPatch {
    pub enabled: bool,
}

/// One message as Spotlight shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotlightItem {
    pub id: String,
    pub account_id: String,
    pub subject: String,
    pub from_name: String,
    pub from_addr: String,
    /// The start of its text, from the local text index ("" without it).
    pub snippet: String,
    /// Milliseconds.
    pub date: i64,
}

/// What to do in Spotlight now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotlightBatch {
    /// Take everything back first (the switch was turned off).
    pub wipe: bool,
    pub add: Vec<SpotlightItem>,
    /// Message ids to take back.
    pub remove: Vec<String>,
}

impl SpotlightBatch {
    pub fn is_empty(&self) -> bool {
        !self.wipe && self.add.is_empty() && self.remove.is_empty()
    }
}

/// Folders whose mail is not shown: deleted, junk and unfinished mail.
const LEFT_OUT: &str = r"('\Trash', '\Junk', '\Drafts')";

impl Core {
    pub async fn spotlight(&self) -> Result<Spotlight, Error> {
        let available = self.spotlight_indexer.load(std::sync::atomic::Ordering::Relaxed);
        Ok(Spotlight { enabled: self.setting(ON).await?.as_deref() == Some("1"), available })
    }

    /// The desktop app says it keeps the system's search filled (its indexer runs), so the switch is offered.
    pub fn spotlight_indexer_runs(&self) {
        self.spotlight_indexer.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// One round: the next batch, done by `apply` (the app's calls to the system's search, which may block for a
    /// while), and recorded. Ok(false) when there was nothing to do.
    ///
    /// The messages to add are recorded as handed over before `apply` runs: a call that gave up waiting may still have
    /// reached the system's search, and one recorded is taken back when its message goes. When `apply` fails, the
    /// added ones are taken back at once (and, once that worked, unrecorded so the next round hands them over again);
    /// if even that fails they stay recorded (missing from the search, maybe, but never left behind there).
    pub async fn spotlight_step<F>(&self, limit: usize, apply: F) -> Result<bool, String>
    where
        F: Fn(&SpotlightBatch) -> Result<(), String> + Send + Sync + 'static,
    {
        let batch = self.spotlight_batch(limit).await.map_err(|e| e.to_string())?;
        if batch.is_empty() {
            return Ok(false);
        }
        let (wipe, added, removed) =
            (batch.wipe, batch.add.iter().map(|i| i.id.clone()).collect::<Vec<_>>(), batch.remove.clone());
        if !added.is_empty() {
            self.spotlight_done(false, added.clone(), vec![]).await.map_err(|e| e.to_string())?;
        }
        let apply = std::sync::Arc::new(apply);
        let first = apply.clone();
        let done = tokio::task::spawn_blocking(move || first(&batch)).await.map_err(|e| e.to_string())?;
        match done {
            Ok(()) => {
                self.spotlight_done(wipe, vec![], removed).await.map_err(|e| e.to_string())?;
                Ok(true)
            }
            Err(why) => {
                if !added.is_empty() {
                    let back = SpotlightBatch { wipe: false, add: vec![], remove: added.clone() };
                    let taken = tokio::task::spawn_blocking(move || apply(&back)).await.map_err(|e| e.to_string())?;
                    if taken.is_ok() {
                        self.spotlight_done(false, vec![], added).await.map_err(|e| e.to_string())?;
                    }
                }
                Err(why)
            }
        }
    }

    /// Switches it on or off. Off empties what was handed over and asks the app to take it all back.
    pub async fn set_spotlight(&self, p: SpotlightPatch) -> Result<Spotlight, Error> {
        let store = self.store.clone();
        blocking(move || {
            store.with(|c| -> rusqlite::Result<()> {
                if p.enabled {
                    c.execute("insert into settings (key, value) values (?1, '1') on conflict (key) do update set value = '1'", [ON])?;
                } else {
                    let was = c.execute("delete from settings where key = ?1", [ON])?;
                    let had: i64 = c.query_row("select count(*) from spotlight", [], |r| r.get(0))?;
                    c.execute("delete from spotlight", [])?;
                    if was > 0 || had > 0 {
                        c.execute("insert into settings (key, value) values (?1, '1') on conflict (key) do update set value = '1'", [WIPE])?;
                    }
                }
                Ok(())
            })
        })
        .await?
        .map_err(store::StoreError::from)?;
        self.spotlight_wake().notify_one();
        self.spotlight().await
    }

    /// Woken when the switch changes or an account goes (a sync's event wakes the app too).
    pub fn spotlight_wake(&self) -> &tokio::sync::Notify {
        &self.spotlight_wake
    }

    /// What the app should do in Spotlight next: everything taken back after the switch was turned off, then messages
    /// that went (or moved to Trash, Junk or Drafts), then up to `limit` messages not handed over yet, newest first.
    /// Nothing while the switch is off.
    pub async fn spotlight_batch(&self, limit: usize) -> Result<SpotlightBatch, Error> {
        let store = self.store.clone();
        Ok(blocking(move || {
            store.with(|c| -> rusqlite::Result<SpotlightBatch> {
                let setting = |k: &str| -> rusqlite::Result<bool> {
                    c.query_row("select value from settings where key = ?1", [k], |r| r.get::<_, String>(0))
                        .map(|v| v == "1")
                        .or_else(|e| match e {
                            rusqlite::Error::QueryReturnedNoRows => Ok(false),
                            e => Err(e),
                        })
                };
                let wipe = setting(WIPE)?;
                if !setting(ON)? {
                    return Ok(SpotlightBatch { wipe, ..Default::default() });
                }
                let mut q = c.prepare(&format!(
                    "select s.message_id from spotlight s left join messages m on m.id = s.message_id
                     left join folders f on f.id = m.folder_id
                     where m.id is null or f.special_use in {LEFT_OUT} limit ?1"
                ))?;
                let remove = q
                    .query_map([limit as i64 * 4], |r| Ok(r.get::<_, i64>(0)?.to_string()))?
                    .collect::<Result<Vec<_>, _>>()?;
                let mut q = c.prepare(&format!(
                    "select m.id, f.account_id, m.subject, m.from_name, m.from_addr, m.date,
                       (select substr(t.text, 1, 2000) from message_text t where t.rowid = m.id)
                     from messages m join folders f on f.id = m.folder_id
                     where (f.special_use is null or f.special_use not in {LEFT_OUT})
                       and not exists (select 1 from spotlight s where s.message_id = m.id)
                     order by m.date desc, m.id desc limit ?1"
                ))?;
                let add = q
                    .query_map([limit as i64], |r| {
                        Ok(SpotlightItem {
                            id: r.get::<_, i64>(0)?.to_string(),
                            account_id: r.get(1)?,
                            subject: crate::messages::shown_subject(r.get(2)?),
                            from_name: crate::messages::shown(r.get(3)?),
                            from_addr: crate::messages::shown(r.get(4)?),
                            date: r.get(5)?,
                            snippet: r
                                .get::<_, Option<String>>(6)?
                                .map(|t| crate::messages::preview_of(&t))
                                .unwrap_or_default(),
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(SpotlightBatch { wipe, add, remove })
            })
        })
        .await?
        .map_err(store::StoreError::from)?)
    }

    /// The app did a batch: these were handed to Spotlight, these taken back (and with `wiped`, everything).
    pub async fn spotlight_done(&self, wiped: bool, added: Vec<String>, removed: Vec<String>) -> Result<(), Error> {
        let store = self.store.clone();
        blocking(move || {
            store.with(|c| -> rusqlite::Result<()> {
                let tx = c.unchecked_transaction()?;
                if wiped {
                    tx.execute("delete from settings where key = ?1", [WIPE])?;
                }
                // still on? (turned off meanwhile: the wipe takes them back)
                let on = tx.query_row("select count(*) from settings where key = ?1 and value = '1'", [ON], |r| {
                    r.get::<_, i64>(0)
                })? > 0;
                for id in removed.iter().filter_map(|i| i.parse::<i64>().ok()) {
                    tx.execute("delete from spotlight where message_id = ?1", params![id])?;
                }
                if on {
                    for id in added.iter().filter_map(|i| i.parse::<i64>().ok()) {
                        tx.execute("insert or ignore into spotlight (message_id) values (?1)", params![id])?;
                    }
                }
                tx.commit()
            })
        })
        .await?
        .map_err(store::StoreError::from)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn recorded(core: &Core) -> Vec<i64> {
        core.store.with(|c| {
            let mut q = c.prepare("select message_id from spotlight order by message_id").unwrap();
            q.query_map([], |r| r.get(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
        })
    }

    #[tokio::test]
    async fn the_switch_is_offered_only_once_the_app_runs_the_indexer() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert!(!core.spotlight().await.unwrap().available, "the HTTP server alone fills no search");
        core.spotlight_indexer_runs();
        assert!(core.spotlight().await.unwrap().available);
    }

    /// An add that gave up waiting may still have reached Spotlight: what was in it is taken back (and handed over
    /// again next round); if taking back fails too, it stays recorded, so its message's deletion is still passed on.
    #[tokio::test]
    async fn a_failed_round_never_leaves_mail_behind_in_spotlight() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.store.with(|c| setup(c));
        core.set_spotlight(SpotlightPatch { enabled: true }).await.unwrap();
        let calls: Arc<Mutex<Vec<(usize, usize)>>> = Arc::default();

        // the add times out, the take-back works: nothing recorded, handed over again next time
        let seen = calls.clone();
        let r = core
            .spotlight_step(2, move |b| {
                seen.lock().unwrap().push((b.add.len(), b.remove.len()));
                if b.add.is_empty() { Ok(()) } else { Err("Spotlight did not answer".into()) }
            })
            .await;
        assert_eq!(r, Err("Spotlight did not answer".into()));
        assert_eq!(*calls.lock().unwrap(), [(2, 0), (0, 2)], "the add, then the same ids taken back");
        assert!(recorded(&core).is_empty());
        assert_eq!(ids(&core.spotlight_batch(2).await.unwrap().add), ["5", "2"]);

        // both fail: kept as handed over, so a deletion later is taken back
        let r = core.spotlight_step(2, |_| Err("Spotlight did not answer".into())).await;
        assert!(r.is_err());
        assert_eq!(recorded(&core), [2, 5]);
        core.store.with(|c| c.execute("delete from messages where id = 2", []).unwrap());
        assert_eq!(core.spotlight_batch(BATCH).await.unwrap().remove, ["2"]);

        // a round that works records what it did
        assert_eq!(core.spotlight_step(BATCH, |_| Ok(())).await, Ok(true));
        assert_eq!(recorded(&core), [1, 5]);
        assert_eq!(core.spotlight_step(BATCH, |_| Ok(())).await, Ok(false));
    }

    fn setup(c: &rusqlite::Connection) {
        c.execute_batch(
            "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
             values ('a1', 'Work', 'me@example.com', 'h', 993, 'tls', 'u', 'x', 'h', 465, 'tls', 'u', 'x', 0),
                    ('a2', 'Home', 'me@home.test', 'h', 993, 'tls', 'u', 'x', 'h', 465, 'tls', 'u', 'x', 0);
             insert into folders (id, account_id, path, name, special_use) values (10, 'a1', 'INBOX', 'Inbox', '\\Inbox');
             insert into folders (id, account_id, path, name, special_use) values (11, 'a1', 'Work', 'Work', null);
             insert into folders (id, account_id, path, name, special_use) values (12, 'a1', 'Trash', 'Trash', '\\Trash');
             insert into folders (id, account_id, path, name, special_use) values (13, 'a1', 'Drafts', 'Drafts', '\\Drafts');
             insert into folders (id, account_id, path, name, special_use) values (20, 'a2', 'INBOX', 'Inbox', '\\Inbox');
             insert into messages (id, folder_id, uid, subject, from_name, from_addr, date) values
               (1, 10, 1, 'Lunch', 'Ann', 'ann@example.com', 1000),
               (2, 11, 2, 'Budget', 'Bo', 'bo@example.com', 2000),
               (3, 12, 3, 'Old', 'Cy', 'cy@example.com', 3000),
               (4, 13, 4, 'Unfinished', '', 'me@example.com', 4000),
               (5, 20, 5, 'Photos', 'Di', 'di@home.test', 5000);
             insert into message_text (rowid, text) values (2, 'The numbers for 2027 are attached.\n\nOn Monday Bo wrote:\n> old');",
        )
        .unwrap();
    }

    fn ids(items: &[SpotlightItem]) -> Vec<&str> {
        items.iter().map(|i| i.id.as_str()).collect()
    }

    #[tokio::test]
    async fn off_by_default_then_each_message_once_and_what_went_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.store.with(|c| setup(c));
        assert!(!core.spotlight().await.unwrap().enabled);
        assert!(core.spotlight_batch(BATCH).await.unwrap().is_empty(), "nothing while it is off");

        core.set_spotlight(SpotlightPatch { enabled: true }).await.unwrap();
        // newest first, never Trash or Drafts; in batches
        let b = core.spotlight_batch(2).await.unwrap();
        assert!(!b.wipe && b.remove.is_empty());
        assert_eq!(ids(&b.add), ["5", "2"]);
        assert_eq!(
            b.add[1],
            SpotlightItem {
                id: "2".into(),
                account_id: "a1".into(),
                subject: "Budget".into(),
                from_name: "Bo".into(),
                from_addr: "bo@example.com".into(),
                snippet: "The numbers for 2027 are attached.".into(),
                date: 2000,
            }
        );
        core.spotlight_done(false, vec!["5".into(), "2".into()], vec![]).await.unwrap();
        let b = core.spotlight_batch(2).await.unwrap();
        assert_eq!(ids(&b.add), ["1"]);
        core.spotlight_done(false, vec!["1".into()], vec![]).await.unwrap();
        assert!(core.spotlight_batch(BATCH).await.unwrap().is_empty(), "each message once");

        // moved to Trash, deleted, its account removed: taken back
        core.store.with(|c| {
            c.execute_batch("update messages set folder_id = 12 where id = 1; delete from messages where id = 2;")
                .unwrap()
        });
        core.remove_account("a2").await.unwrap();
        let mut b = core.spotlight_batch(BATCH).await.unwrap();
        b.remove.sort();
        assert_eq!(b.remove, ["1", "2", "5"]);
        assert!(b.add.is_empty());
        core.spotlight_done(false, vec![], b.remove).await.unwrap();
        assert!(core.spotlight_batch(BATCH).await.unwrap().is_empty());

        // off: everything taken back once, then nothing
        core.store.with(|c| c.execute("insert into messages (id, folder_id, uid, subject, from_addr, date) values (6, 11, 6, 'New', 'x@example.com', 6000)", []).unwrap());
        core.spotlight_done(false, vec!["6".into()], vec![]).await.unwrap();
        core.set_spotlight(SpotlightPatch { enabled: false }).await.unwrap();
        let b = core.spotlight_batch(BATCH).await.unwrap();
        assert!(b.wipe && b.add.is_empty() && b.remove.is_empty());
        // a batch done while it was being turned off adds nothing
        core.spotlight_done(true, vec!["6".into()], vec![]).await.unwrap();
        assert!(core.spotlight_batch(BATCH).await.unwrap().is_empty());
        assert_eq!(
            core.store.with(|c| c.query_row("select count(*) from spotlight", [], |r| r.get::<_, i64>(0)).unwrap()),
            0
        );
        // and on again: everything handed over again
        core.set_spotlight(SpotlightPatch { enabled: true }).await.unwrap();
        assert_eq!(ids(&core.spotlight_batch(BATCH).await.unwrap().add), ["6"]);
    }
}
