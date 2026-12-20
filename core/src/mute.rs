//! Muted conversations (as Gmail's Mute): muting one archives it now (read, out of the Inbox), and a new message that
//! arrives in it later skips the Inbox the same way and is never announced. Also when it is addressed to you directly:
//! simple and predictable.
//!  - a conversation is remembered by its thread keys (threads.rs: every Message-ID, In-Reply-To and References
//!    value), so it stays muted when it merges with another and whatever its local number. Only mail from you, or
//!    whose sender was confirmed, can merge conversations (threads.rs): a forged References header can't carry a mute
//!    onto another conversation, nor another conversation into a muted one
//!  - only mail dated after the mute skips the Inbox, so a message you move back to the Inbox by hand (or Undo) stays
//!  - without an Archive folder, muting only marks the conversation read; new mail in it is marked read and left

use std::collections::BTreeSet;

use serde::Serialize;
use serde_json::{Value, json};

use crate::compose::In;
use crate::store::rusqlite::{self, params};
use crate::threads::READABLE;
use crate::{Core, Error, Event, Refusal, store};

/// SQL that is true when the message `m` belongs to a muted conversation (`m` with `thread_id` and `folder_id`): what
/// the new-mail notifications leave out (`and not {muted_sql("m")}`).
pub fn muted_sql(m: &str) -> String {
    format!(
        "exists (select 1 from folders mf join thread_keys mk on mk.account_id = mf.account_id and mk.thread_id = {m}.thread_id
           join muted_keys mu on mu.account_id = mk.account_id and mu.msgid = mk.msgid where mf.id = {m}.folder_id)"
    )
}

/// What muting or unmuting did.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Muted {
    pub muted: bool,
    /// Conversations changed.
    pub threads: usize,
    /// Messages moved to Archive.
    pub archived: usize,
    /// Undoes the move to Archive (`POST /api/messages/undo`), as a bulk move's.
    pub undo: Option<String>,
}

/// Of the threads `ids` of `account`, those that are muted.
pub(crate) fn muted_threads(c: &rusqlite::Connection, account: &str, ids: &[i64]) -> rusqlite::Result<BTreeSet<i64>> {
    let ids = serde_json::to_string(ids).unwrap_or_default();
    c.prepare(
        "select distinct k.thread_id from thread_keys k join muted_keys mu on mu.account_id = k.account_id and mu.msgid = k.msgid
         where k.account_id = ?1 and k.thread_id in (select value from json_each(?2))",
    )?
    .query_map(params![account, ids], |r| r.get(0))?
    .collect()
}

/// Of the messages `ids` of the folder `fid`, those that arrived in a muted conversation after it was muted: the ones to
/// archive. Only for an Inbox.
pub(crate) fn new_in_muted(c: &rusqlite::Connection, fid: i64, ids: &[i64]) -> rusqlite::Result<Vec<i64>> {
    let ids = serde_json::to_string(ids).unwrap_or_default();
    c.prepare(
        "select m.id from messages m join folders f on f.id = m.folder_id
         where m.folder_id = ?1 and f.special_use = '\\Inbox' and m.id in (select value from json_each(?2))
           and exists (select 1 from thread_keys k join muted_keys mu on mu.account_id = k.account_id and mu.msgid = k.msgid
                       where k.account_id = f.account_id and k.thread_id = m.thread_id and m.date > mu.muted_at)",
    )?
    .query_map(params![fid, ids], |r| r.get(0))?
    .collect()
}

impl Core {
    /// `POST /api/threads/mute` `{ messageIds?, threadIds?, folderId?, muted }`: mutes (or unmutes) the conversations of
    /// these messages. Muting archives them: read, and their messages in the Inbox moved to Archive.
    pub async fn mute(&self, input: Value) -> Result<Muted, Error> {
        let mut i = In::new(&input);
        let message_ids = i.strings("messageIds");
        let thread_ids = i.strings("threadIds");
        if message_ids.len() > 5000 || thread_ids.len() > 5000 {
            i.issue(&["messageIds"], "Array must contain at most 5000 element(s)");
        }
        let folder_id = i.string("folderId");
        let muted = i.bool("muted").unwrap_or(true);
        i.done()?;
        if !thread_ids.is_empty() && folder_id.is_none() {
            return Err(Error::Refused(Refusal::BadInput, "folderId is required with threadIds".into()));
        }
        let num = |v: &[String]| {
            serde_json::to_string(&v.iter().filter_map(|s| s.parse::<i64>().ok()).collect::<Vec<_>>())
                .unwrap_or_default()
        };
        let (ids, tids, fid) =
            (num(&message_ids), num(&thread_ids), folder_id.as_deref().and_then(|f| f.parse::<i64>().ok()));
        let picked: Vec<i64> = serde_json::from_str(&ids).unwrap_or_default();
        // (account, thread, the message's own key for one that has no conversation yet)
        let rows: Vec<(String, Option<i64>, Option<String>)> = self
            .read(move |c| {
                c.prepare(&format!(
                    "select f.account_id, m.thread_id, lower(trim(m.message_id)) from messages m join folders f on f.id = m.folder_id
                     where (m.id in (select value from json_each(?1)) or (m.folder_id = ?2 and m.thread_id in (select value from json_each(?3)))) and {READABLE}"
                ))?
                .query_map(params![ids, fid, tids], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
            })
            .await?;
        let Some(account) = rows.first().map(|r| r.0.clone()) else {
            return Ok(Muted { muted, threads: 0, archived: 0, undo: None });
        };
        if rows.iter().any(|r| r.0 != account) {
            return Err(Error::Refused(Refusal::BadInput, "All messages must belong to the same account".into()));
        }
        let threads: BTreeSet<i64> = rows.iter().filter_map(|r| r.1).collect();
        let loose: Vec<String> =
            rows.iter().filter(|r| r.1.is_none()).filter_map(|r| r.2.clone()).filter(|k| !k.is_empty()).collect();
        let n = threads.len() + loose.len();
        let (a, t, l, now) = (
            account.clone(),
            serde_json::to_string(&threads).unwrap_or_default(),
            serde_json::to_string(&loose).unwrap_or_default(),
            store::now_ms(),
        );
        self.read(move |c| {
            let tx = c.transaction()?;
            if muted {
                tx.execute(
                    "insert or ignore into muted_keys (account_id, msgid, muted_at)
                       select ?1, msgid, ?4 from thread_keys where account_id = ?1 and thread_id in (select value from json_each(?2))
                       union select ?1, value, ?4 from json_each(?3)",
                    params![a, t, l, now],
                )?;
            } else {
                tx.execute(
                    "delete from muted_keys where account_id = ?1 and (msgid in (select msgid from thread_keys where account_id = ?1
                       and thread_id in (select value from json_each(?2))) or msgid in (select value from json_each(?3)))",
                    params![a, t, l],
                )?;
            }
            tx.commit()
        })
        .await?;
        if !muted {
            self.publish(Event::Sync { account_id: account, folder_id: None });
            return Ok(Muted { muted, threads: n, archived: 0, undo: None });
        }
        let (archived, undo) = self.archive_muted(&account, Some(&threads), &picked).await?;
        self.publish(Event::Sync { account_id: account, folder_id: None });
        Ok(Muted { muted, threads: n, archived, undo })
    }

    /// Marks the conversations `threads` (and the messages `ids`) read and moves their messages in the Inbox to
    /// Archive: (how many moved, the Undo token).
    async fn archive_muted(
        &self,
        account: &str,
        threads: Option<&BTreeSet<i64>>,
        ids: &[i64],
    ) -> Result<(usize, Option<String>), Error> {
        let (a, t, i) = (
            account.to_string(),
            serde_json::to_string(&threads.cloned().unwrap_or_default()).unwrap_or_default(),
            serde_json::to_string(ids).unwrap_or_default(),
        );
        // (id, unread, in the Inbox) of every message of those conversations you can change, outside Trash and Junk
        let all: Vec<(i64, bool, bool)> = self
            .read(move |c| {
                c.prepare(&format!(
                    "select m.id, not m.seen, coalesce(f.special_use, '') = '\\Inbox' from messages m join folders f on f.id = m.folder_id
                     where f.account_id = ?1 and (m.thread_id in (select value from json_each(?2)) or m.id in (select value from json_each(?3)))
                       and coalesce(f.special_use, '') not in ('\\Trash', '\\Junk', '\\Drafts') and {READABLE} limit 5000"
                ))?
                .query_map(params![a, t, i], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
            })
            .await?;
        let unread: Vec<String> = all.iter().filter(|r| r.1).map(|r| r.0.to_string()).collect();
        if !unread.is_empty() {
            self.bulk(json!({ "action": "read", "messageIds": unread })).await?;
        }
        let a = account.to_string();
        let archive: Option<i64> = self
            .read(move |c| {
                c.query_row("select id from folders where account_id = ?1 and special_use = '\\Archive'", [a], |r| {
                    r.get(0)
                })
                .map(Some)
                .or_else(none)
            })
            .await?;
        let inbox: Vec<String> = all.iter().filter(|r| r.2).map(|r| r.0.to_string()).collect();
        let Some(archive) = archive.filter(|_| !inbox.is_empty()) else { return Ok((0, None)) };
        let moved =
            self.bulk(json!({ "action": "move", "messageIds": inbox, "targetFolderId": archive.to_string() })).await?;
        Ok((moved.affected, moved.undo.flatten()))
    }

    /// After new mail came into a folder: what arrived in a muted conversation goes to Archive, read (Inbox only).
    pub(crate) async fn mute_new_mail(&self, account_id: &str, fid: i64, uids: &[u32]) {
        let uids = serde_json::to_string(uids).unwrap_or_default();
        let found = self
            .read(move |c| {
                let ids: Vec<i64> = c
                    .prepare(
                        "select id from messages where folder_id = ?1 and uid in (select value from json_each(?2))",
                    )?
                    .query_map(params![fid, uids], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                new_in_muted(c, fid, &ids)
            })
            .await;
        let ids = match found {
            Ok(ids) if !ids.is_empty() => ids,
            Ok(_) => return,
            Err(e) => {
                crate::note!("could not check for muted conversations: {e}");
                return;
            }
        };
        // its own connection, after the sync that found it has let go of the folder
        tokio::spawn(self.archive_later(account_id.to_string(), ids));
    }

    /// (Boxed: archiving syncs, and a sync may archive.)
    fn archive_later(
        &self,
        account: String,
        ids: Vec<i64>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        let core = self.clone();
        Box::pin(async move {
            if let Err(e) = core.archive_muted(&account, None, &ids).await {
                crate::note!("could not archive mail of a muted conversation: {e}");
            }
            core.publish(Event::Sync { account_id: account, folder_id: None });
        })
    }
}

fn none<T>(e: rusqlite::Error) -> rusqlite::Result<Option<T>> {
    match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        e => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::followups::tests::{add, db};

    fn mute(c: &rusqlite::Connection, thread: i64, at: i64) {
        c.execute("insert into muted_keys (account_id, msgid, muted_at) select 'a', msgid, ?2 from thread_keys where thread_id = ?1", params![thread, at])
            .unwrap();
    }
    fn thread_of(c: &rusqlite::Connection, id: i64) -> i64 {
        c.query_row("select thread_id from messages where id = ?1", [id], |r| r.get(0)).unwrap()
    }

    #[test]
    fn new_mail_in_a_muted_conversation_skips_the_inbox() {
        let c = db();
        let first = add(&c, 1, 1, "<bo1@y.test>", "", &[], "bo@y.test", 1_000);
        let other = add(&c, 1, 2, "<eva1@z.test>", "", &[], "eva@z.test", 1_500);
        let t = thread_of(&c, first);
        mute(&c, t, 2_000);
        assert_eq!(muted_threads(&c, "a", &[t, thread_of(&c, other)]).unwrap(), BTreeSet::from([t]));
        // a reply to the muted conversation (to me directly or not), and one to another conversation
        let reply = add(&c, 1, 3, "<bo2@y.test>", "<bo1@y.test>", &["<bo1@y.test>"], "bo@y.test", 3_000);
        let unrelated = add(&c, 1, 4, "<eva2@z.test>", "<eva1@z.test>", &[], "eva@z.test", 3_000);
        assert_eq!(new_in_muted(&c, 1, &[reply, unrelated]).unwrap(), vec![reply]);
        // a message further down the chain (naming only the reply) is in the conversation too
        let deeper = add(&c, 1, 5, "<cy@w.test>", "<bo2@y.test>", &[], "cy@w.test", 4_000);
        assert_eq!(new_in_muted(&c, 1, &[deeper]).unwrap(), vec![deeper]);
        // the first message, moved back to the Inbox by hand, is older than the mute: it stays
        assert_eq!(new_in_muted(&c, 1, &[first]).unwrap(), Vec::<i64>::new());
        // only the Inbox: the same kind of message in Sent is left alone
        let sent = add(&c, 2, 1, "<me@x.test>", "<bo1@y.test>", &[], "me@x.test", 5_000);
        assert_eq!(new_in_muted(&c, 2, &[sent]).unwrap(), Vec::<i64>::new());
    }

    #[test]
    fn the_list_and_notifications_can_tell_muted_mail() {
        let c = db();
        let a = add(&c, 1, 1, "<bo1@y.test>", "", &[], "bo@y.test", 1_000);
        let b = add(&c, 1, 2, "<eva1@z.test>", "", &[], "eva@z.test", 1_000);
        mute(&c, thread_of(&c, a), 2_000);
        let q = format!("select m.id from messages m where m.folder_id = 1 and not {} order by m.id", muted_sql("m"));
        let shown: Vec<i64> = c.prepare(&q).unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(shown, vec![b]);
        // unmuted: every key of the conversation goes
        c.execute(
            "delete from muted_keys where msgid in (select msgid from thread_keys where thread_id = ?1)",
            [thread_of(&c, a)],
        )
        .unwrap();
        let shown: Vec<i64> = c.prepare(&q).unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(shown, vec![a, b]);
    }
}
