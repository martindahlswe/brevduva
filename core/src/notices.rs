//! The desktop app's own notices about mail (NCMail's desktop.ts): the new mail to announce as the computer's
//! notifications (`/api/desktop/notifications`), each message once, and the ones read, moved or deleted since handed
//! back so their notification goes.
//!
//! New mail is told apart by the message ids, which only grow: each Inbox remembers the highest id it had when last
//! asked, and unread mail of the last three days above it is new. An Inbox is first counted once its first sync is
//! done, so a new account's mail is not announced. Kept in the `settings` table, as JSON (no schema change):
//! `notify_marks` (folder id → highest message id) and `notify_shown` (the messages announced and not yet done).

use std::collections::HashMap;

use serde::Serialize;
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::store::now_ms;
use crate::{Core, Error, blocking, store};

const MARKS: &str = "notify_marks";
const SHOWN: &str = "notify_shown";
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
}

/// What `POST /api/desktop/notifications` answers: messages to announce, and announced ones whose notification goes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Notices {
    pub new: Vec<NewMail>,
    pub done: Vec<String>,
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
}

/// Works out what to announce and what's done, and moves the marks on (one transaction).
fn notices(c: &mut rusqlite::Connection, now: i64) -> rusqlite::Result<Notices> {
    let tx = c.transaction()?;
    let wanted: bool = tx.query_row("select notify_new_mail from prefs where id = 1", [], |r| r.get(0)).optional()?.unwrap_or(true);
    let mut marks: HashMap<String, i64> = json_of(&tx, MARKS)?;
    let mut shown: Vec<String> = json_of(&tx, SHOWN)?;
    let inboxes: Vec<Inbox> = tx
        .prepare(
            "select f.id, f.account_id, a.name, f.last_synced_at is not null, coalesce((select max(id) from messages where folder_id = f.id), 0)
               from folders f join accounts a on a.id = f.account_id
              where f.special_use = '\\Inbox' and f.namespace = 'personal'",
        )?
        .query_map([], |r| Ok(Inbox { id: r.get(0)?, account_id: r.get(1)?, account: r.get(2)?, synced: r.get(3)?, top: r.get(4)? }))?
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
        if !wanted || f.top <= mark || new.len() >= BATCH {
            continue;
        }
        let rows: Vec<(i64, String, String, String)> = tx
            .prepare(
                "select id, subject, from_name, from_addr from messages
                  where folder_id = ?1 and id > ?2 and not seen and date > ?3 order by id limit ?4",
            )?
            .query_map(params![f.id, mark, now - RECENT_MS, (BATCH - new.len()) as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?;
        for (id, subject, name, addr) in rows {
            new.push(NewMail {
                id: id.to_string(),
                subject,
                from: if name.is_empty() { addr } else { name },
                account: f.account.clone(),
                account_id: f.account_id.clone(),
            });
        }
    }
    marks = next_marks;

    // announced before, and since read, moved out of the Inbox or deleted (or notifications switched off)
    let mut done = Vec::new();
    let mut still = Vec::new();
    for id in shown.drain(..) {
        let n = id.parse::<i64>().unwrap_or(-1);
        let unread_in_inbox = tx
            .query_row(
                "select 1 from messages m join folders f on f.id = m.folder_id
                  where m.id = ?1 and f.special_use = '\\Inbox' and not m.seen",
                [n],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some();
        if wanted && unread_in_inbox { still.push(id) } else { done.push(id) }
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
        // once only
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        // read: its notification goes
        core.store.with(|c| c.execute("update messages set seen = 1 where id = 2", []).unwrap());
        assert_eq!(core.desktop_notifications().await.unwrap().done, vec!["2"]);
        assert!(core.desktop_notifications().await.unwrap().done.is_empty());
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
}
