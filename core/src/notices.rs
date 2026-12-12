//! The desktop app's own notices about mail (NCMail's desktop.ts): the new mail to announce as the computer's
//! notifications (`/api/desktop/notifications`), each message once, and the ones read, moved or deleted since handed
//! back so their notification goes. The buttons on a notification (Archive, Mark as read) make the same bulk change
//! the message list makes (`/api/desktop/notifications/act`), so offline they're queued like any other.
//!
//! New mail is told apart by the message ids, which only grow: each Inbox remembers the highest id it had when last
//! asked, and unread mail of the last three days above it is new. An Inbox is first counted once its first sync is
//! done, so a new account's mail is not announced. Kept in the `settings` table, as JSON (no schema change):
//! `notify_marks` (folder id → highest message id), `notify_shown` (the messages announced and not yet done), and the
//! notification settings (`/api/desktop/notify`): `notify_muted_accounts` (accounts whose new mail is not announced)
//! and `notify_events` (event reminders, on unless switched off). With the split inbox on, only Important mail is
//! announced (screener.rs).

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::{Value, json};

use crate::compose::In;
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::store::now_ms;
use crate::{Core, Error, Refusal, blocking, store};

const MARKS: &str = "notify_marks";
const SHOWN: &str = "notify_shown";
pub(crate) const MUTED: &str = "notify_muted_accounts";
pub(crate) const EVENTS: &str = "notify_events";
/// Mail older than this is never announced (a folder synced afresh, older mail loaded).
const RECENT_MS: i64 = 3 * 86_400_000;
/// At most this many messages are handed out at a time (the app shows five and sums up the rest).
const BATCH: usize = 50;
/// Announced messages remembered, to take their notifications away.
const KEEP_SHOWN: usize = 300;

/// One new message to announce.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewMail {
    pub id: String,
    pub subject: String,
    pub from: String,
    pub account: String,
    pub account_id: String,
    /// The account has an Archive folder (the notification offers Archive).
    pub can_archive: bool,
}

/// What `POST /api/desktop/notifications` answers: messages to announce, and announced ones whose notification goes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Notices {
    pub new: Vec<NewMail>,
    pub done: Vec<String>,
}

/// The notification settings beside "Show a notification for new mail" (`/api/prefs`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifySettings {
    /// Accounts whose new mail is not announced.
    pub muted_accounts: Vec<String>,
    /// Reminders for calendar events.
    pub event_reminders: bool,
}

fn get(c: &rusqlite::Connection, key: &str) -> rusqlite::Result<Option<String>> {
    c.query_row("select value from settings where key = ?1", [key], |r| r.get(0)).optional()
}

fn put(c: &rusqlite::Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    c.execute("insert into settings (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value", params![key, value])?;
    Ok(())
}

fn json_of<T: serde::de::DeserializeOwned + Default>(c: &rusqlite::Connection, key: &str) -> rusqlite::Result<T> {
    Ok(get(c, key)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
}

fn sql(e: rusqlite::Error) -> Error {
    Error::Store(store::StoreError::from(e))
}

/// An Inbox as the notices see it.
struct Inbox {
    id: i64,
    account_id: String,
    account: String,
    synced: bool,
    top: i64,
    can_archive: bool,
}

/// Works out what to announce and what's done, and moves the marks on (one transaction).
fn notices(c: &mut rusqlite::Connection, now: i64) -> rusqlite::Result<Notices> {
    let tx = c.transaction()?;
    let wanted: bool = tx.query_row("select notify_new_mail from prefs where id = 1", [], |r| r.get(0)).optional()?.unwrap_or(true);
    let muted: HashSet<String> = json_of::<Vec<String>>(&tx, MUTED)?.into_iter().collect();
    let mut marks: HashMap<String, i64> = json_of(&tx, MARKS)?;
    let mut shown: Vec<String> = json_of(&tx, SHOWN)?;
    // with the split inbox, only Important mail is announced; a refused sender's new mail is moved to Junk, never
    let only = if crate::screener::split_on(&tx)? { format!("and {}", crate::screener::tab_sql("m", crate::screener::Tab::Important)) } else { String::new() };
    let inboxes: Vec<Inbox> = tx
        .prepare(
            "select f.id, f.account_id, a.name, f.last_synced_at is not null, coalesce((select max(id) from messages where folder_id = f.id), 0),
                    exists (select 1 from folders x where x.account_id = f.account_id and x.special_use = '\\Archive')
               from folders f join accounts a on a.id = f.account_id
              where f.special_use = '\\Inbox' and f.namespace = 'personal'",
        )?
        .query_map([], |r| Ok(Inbox { id: r.get(0)?, account_id: r.get(1)?, account: r.get(2)?, synced: r.get(3)?, top: r.get(4)?, can_archive: r.get(5)? }))?
        .collect::<Result<_, _>>()?;

    let mut new = Vec::new();
    let mut next_marks = HashMap::new();
    for f in &inboxes {
        let key = f.id.to_string();
        let Some(&mark) = marks.get(&key) else {
            // first seen: counted from here, once its first sync is done
            if f.synced {
                next_marks.insert(key, f.top);
            }
            continue;
        };
        next_marks.insert(key, f.top.max(mark));
        if !wanted || muted.contains(&f.account_id) || f.top <= mark || new.len() >= BATCH {
            continue;
        }
        let rows: Vec<(i64, String, String, String)> = tx
            // a muted conversation's new mail is archived by the sync and never announced
            .prepare(&format!(
                "select m.id, m.subject, m.from_name, m.from_addr from messages m
                  where m.folder_id = ?1 and m.id > ?2 and not m.seen and m.date > ?3 and not {} {only}
                    and not exists (select 1 from screener s where s.address = lower(m.from_addr) and s.decision = 'no' and m.date > s.decided_at)
                  order by m.id limit ?4",
                crate::mute::muted_sql("m")
            ))?
            .query_map(params![f.id, mark, now - RECENT_MS, (BATCH - new.len()) as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?;
        for (id, subject, name, addr) in rows {
            new.push(NewMail {
                id: id.to_string(),
                subject,
                from: if name.is_empty() { addr } else { name },
                account: f.account.clone(),
                account_id: f.account_id.clone(),
                can_archive: f.can_archive,
            });
        }
    }
    marks = next_marks;

    // announced before, and since read, moved out of the Inbox, deleted, or no longer wanted
    let mut done = Vec::new();
    let mut still = Vec::new();
    for id in shown.drain(..) {
        let n = id.parse::<i64>().unwrap_or(-1);
        let unread_in_inbox: Option<String> = tx
            .query_row(
                "select f.account_id from messages m join folders f on f.id = m.folder_id
                  where m.id = ?1 and f.special_use = '\\Inbox' and not m.seen",
                [n],
                |r| r.get(0),
            )
            .optional()?;
        match unread_in_inbox {
            Some(account) if wanted && !muted.contains(&account) => still.push(id),
            _ => done.push(id),
        }
    }
    still.extend(new.iter().map(|m| m.id.clone()));
    let from = still.len().saturating_sub(KEEP_SHOWN);
    put(&tx, SHOWN, &serde_json::to_string(&still[from..]).unwrap_or_default())?;
    put(&tx, MARKS, &serde_json::to_string(&marks).unwrap_or_default())?;
    tx.commit()?;
    Ok(Notices { new, done })
}

impl Core {
    /// `POST /api/desktop/notifications`: the new mail to announce (each message once), and the announced messages
    /// read, moved or deleted since (or of accounts no longer announced), whose notification goes.
    pub async fn desktop_notifications(&self) -> Result<Notices, Error> {
        let store = self.store.clone();
        blocking(move || store.with(|c| notices(c, now_ms()))).await?.map_err(sql)
    }

    /// `POST /api/desktop/notifications/act` `{ id, action: "archive" | "read" }`: a notification's button, as the
    /// message list does it (queued when offline).
    pub async fn notification_action(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let id = i.string("id").unwrap_or_default();
        let action = i.string("action").unwrap_or_default();
        if action != "archive" && action != "read" {
            i.issue(&["action"], "Invalid enum value. Expected 'archive' | 'read'");
        }
        i.done()?;
        let n = id.parse::<i64>().unwrap_or(-1);
        let store = self.store.clone();
        let found: Option<(i64, Option<i64>)> = blocking(move || {
            store.with(|c| {
                c.query_row(
                    "select m.folder_id, (select x.id from folders x where x.account_id = f.account_id and x.special_use = '\\Archive' order by x.id limit 1)
                       from messages m join folders f on f.id = m.folder_id where m.id = ?1",
                    [n],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
            })
        })
        .await?
        .map_err(sql)?;
        let Some((folder, archive)) = found else {
            return Err(Error::Refused(Refusal::NotFound, "That message could not be found.".into()));
        };
        let body = if action == "read" {
            json!({ "action": "read", "messageIds": [id], "folderId": folder.to_string() })
        } else {
            let Some(archive) = archive else {
                return Err(Error::Refused(Refusal::BadInput, "This account has no Archive folder.".into()));
            };
            if archive == folder {
                return Ok(json!({ "affected": 0 }));
            }
            json!({ "action": "move", "messageIds": [id], "folderId": folder.to_string(), "targetFolderId": archive.to_string() })
        };
        Ok(serde_json::to_value(self.bulk(body).await?).unwrap_or_default())
    }

    /// `GET /api/desktop/notify`: which accounts' new mail is not announced, and whether events are.
    pub async fn notify_settings(&self) -> Result<NotifySettings, Error> {
        let store = self.store.clone();
        blocking(move || store.with(|c| read_settings(c))).await?.map_err(sql)
    }

    /// `PATCH /api/desktop/notify` `{ mutedAccounts?, eventReminders? }`: changes only what is sent.
    pub async fn set_notify_settings(&self, input: Value) -> Result<NotifySettings, Error> {
        let mut i = In::new(&input);
        let muted = i.get("mutedAccounts").is_some().then(|| i.strings("mutedAccounts"));
        let events = i.bool("eventReminders");
        i.done()?;
        let store = self.store.clone();
        blocking(move || {
            store.with(|c| {
                if let Some(m) = muted {
                    let m: Vec<String> = m.into_iter().filter(|s| !s.is_empty()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
                    put(c, MUTED, &serde_json::to_string(&m).unwrap_or_default())?;
                }
                if let Some(e) = events {
                    put(c, EVENTS, if e { "true" } else { "false" })?;
                }
                read_settings(c)
            })
        })
        .await?
        .map_err(sql)
    }
}

fn read_settings(c: &rusqlite::Connection) -> rusqlite::Result<NotifySettings> {
    Ok(NotifySettings { muted_accounts: json_of(c, MUTED)?, event_reminders: get(c, EVENTS)?.as_deref() != Some("false") })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An account with an Inbox (synced or not) and an Archive.
    fn setup(c: &rusqlite::Connection) {
        c.execute_batch(
            "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
             values ('a1', 'Work', 'me@example.com', 'h', 993, 'tls', 'u', 'x', 'h', 465, 'tls', 'u', 'x', 0);
             insert into folders (id, account_id, path, name, special_use) values (10, 'a1', 'INBOX', 'Inbox', '\\Inbox');
             insert into folders (id, account_id, path, name, special_use) values (11, 'a1', 'Archive', 'Archive', '\\Archive');",
        )
        .unwrap();
    }

    fn mail(c: &rusqlite::Connection, id: i64, folder: i64, date: i64, seen: bool) {
        c.execute(
            "insert into messages (id, folder_id, uid, subject, from_name, from_addr, date, seen) values (?1, ?2, ?1, 'Hi', '', 'ann@example.com', ?3, ?4)",
            params![id, folder, date, seen],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn new_mail_once_then_done_when_read() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        let ids = |n: &Notices| n.new.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        core.store.with(|c| {
            setup(c);
            mail(c, 1, 10, now, false);
        });
        // the first sync isn't done: nothing, and not counted yet
        let n = core.desktop_notifications().await.unwrap();
        assert!(n.new.is_empty() && n.done.is_empty());
        core.store.with(|c| c.execute("update folders set last_synced_at = 1 where id = 10", []).unwrap());
        // first counted: what's there isn't new
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        core.store.with(|c| {
            mail(c, 2, 10, now, false);
            mail(c, 3, 10, now, true); // read elsewhere already
            mail(c, 4, 10, now - 10 * 86_400_000, false); // old mail loaded
            mail(c, 5, 11, now, false); // not the Inbox
        });
        let n = core.desktop_notifications().await.unwrap();
        assert_eq!(ids(&n), vec!["2"]);
        assert_eq!(n.new[0].from, "ann@example.com");
        assert_eq!(n.new[0].account, "Work");
        assert!(n.new[0].can_archive);
        // once only
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        // read: its notification goes
        core.store.with(|c| c.execute("update messages set seen = 1 where id = 2", []).unwrap());
        assert_eq!(core.desktop_notifications().await.unwrap().done, vec!["2"]);
        assert!(core.desktop_notifications().await.unwrap().done.is_empty());
    }

    #[tokio::test]
    async fn a_muted_conversation_is_not_announced() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        core.store.with(|c| {
            setup(c);
            c.execute("update folders set last_synced_at = 1 where id = 10", []).unwrap();
        });
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        core.store.with(|c| {
            mail(c, 1, 10, now, false);
            mail(c, 2, 10, now, false);
            c.execute_batch(
                "update messages set thread_id = 7 where id = 1;
                 update messages set thread_id = 8 where id = 2;
                 insert into thread_keys (account_id, msgid, thread_id) values ('a1', '<start@x>', 7), ('a1', '<other@x>', 8);
                 insert into muted_keys (account_id, msgid, muted_at) values ('a1', '<start@x>', 0);",
            )
            .unwrap();
        });
        let n = core.desktop_notifications().await.unwrap();
        assert_eq!(n.new.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["2"]);
    }

    #[tokio::test]
    async fn a_muted_account_is_not_announced_and_its_notices_go() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        core.store.with(|c| {
            setup(c);
            c.execute("update folders set last_synced_at = 1 where id = 10", []).unwrap();
        });
        core.desktop_notifications().await.unwrap();
        core.store.with(|c| mail(c, 1, 10, now, false));
        assert_eq!(core.desktop_notifications().await.unwrap().new.len(), 1);
        let s = core.set_notify_settings(json!({ "mutedAccounts": ["a1"] })).await.unwrap();
        assert_eq!(s, NotifySettings { muted_accounts: vec!["a1".into()], event_reminders: true });
        assert_eq!(core.desktop_notifications().await.unwrap().done, vec!["1"]);
        core.store.with(|c| mail(c, 2, 10, now, false));
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        // back on: only mail from then on
        let s = core.set_notify_settings(json!({ "mutedAccounts": [], "eventReminders": false })).await.unwrap();
        assert_eq!(s, NotifySettings { muted_accounts: vec![], event_reminders: false });
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        core.store.with(|c| mail(c, 3, 10, now, false));
        assert_eq!(core.desktop_notifications().await.unwrap().new[0].id, "3");
        assert!(core.notification_action(json!({ "id": "3", "action": "delete" })).await.is_err());
        assert!(matches!(core.notification_action(json!({ "id": "99", "action": "read" })).await, Err(Error::Refused(Refusal::NotFound, _))));
    }

    #[tokio::test]
    async fn switched_off_announces_nothing_and_takes_them_away() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        core.store.with(|c| {
            setup(c);
            c.execute("update folders set last_synced_at = 1 where id = 10", []).unwrap();
        });
        core.desktop_notifications().await.unwrap();
        core.store.with(|c| mail(c, 1, 10, now, false));
        assert_eq!(core.desktop_notifications().await.unwrap().new.len(), 1);
        core.set_prefs(crate::settings::PrefsPatch { notify_new_mail: Some(false), ..Default::default() }).await.unwrap();
        assert_eq!(core.desktop_notifications().await.unwrap().done, vec!["1"]);
        core.store.with(|c| mail(c, 2, 10, now, false));
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        // back on: only mail from then on
        core.set_prefs(crate::settings::PrefsPatch { notify_new_mail: Some(true), ..Default::default() }).await.unwrap();
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        core.store.with(|c| mail(c, 3, 10, now, false));
        assert_eq!(core.desktop_notifications().await.unwrap().new[0].id, "3");
        // moved out of the Inbox: its notification goes
        core.store.with(|c| c.execute("update messages set folder_id = 11 where id = 3", []).unwrap());
        assert_eq!(core.desktop_notifications().await.unwrap().done, vec!["3"]);
    }

    #[tokio::test]
    async fn with_the_split_inbox_only_important_mail_is_announced() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        core.store.with(|c| {
            setup(c);
            c.execute("update folders set last_synced_at = 1 where id = 10", []).unwrap();
        });
        core.desktop_notifications().await.unwrap();
        let from = |c: &rusqlite::Connection, id: i64, addr: &str, kind: &str| {
            mail(c, id, 10, now, false);
            c.execute("update messages set from_addr = ?2, category = ?3 where id = ?1", params![id, addr, kind]).unwrap();
        };
        core.store.with(|c| {
            c.execute("insert into contacts (account_id, email, to_count) values ('a1', 'bo@example.com', 2)", []).unwrap();
            from(c, 1, "bo@example.com", "people"); // known
            from(c, 2, "new@example.com", "people"); // in the Screener
            from(c, 3, "news@shop.test", "newsletter");
            from(c, 4, "noreply@shop.test", "notification");
            from(c, 5, "old@example.com", "people");
            c.execute("insert into screener (address, decision, decided_at) values ('old@example.com', 'no', 0)", []).unwrap();
        });
        // off: everything but a refused sender's mail (on its way to Junk)
        let ids = |n: Notices| n.new.into_iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(ids(core.desktop_notifications().await.unwrap()), ["1", "2", "3", "4"]);
        core.set_split_inbox(json!({ "splitInbox": true })).await.unwrap();
        core.store.with(|c| {
            from(c, 6, "bo@example.com", "people");
            from(c, 7, "new@example.com", "people");
            from(c, 8, "news@shop.test", "newsletter");
        });
        assert_eq!(ids(core.desktop_notifications().await.unwrap()), ["6"]);
    }

    #[test]
    fn an_inboxs_newest_message_is_found_by_an_index() {
        let c = crate::followups::tests::db();
        let plan: Vec<String> = c
            .prepare("explain query plan select max(id) from messages where folder_id = 1")
            .unwrap()
            .query_map([], |r| r.get(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(plan, ["SEARCH messages USING COVERING INDEX messages_folder_id (folder_id=?)"]);
    }
}
