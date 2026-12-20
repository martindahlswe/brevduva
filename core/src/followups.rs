//! Follow-up reminders ("Remind me if no reply"): a message you sent is remembered with a time. A reply in its
//! conversation from someone else cancels the reminder by itself; when the time comes without one, a copy of the sent
//! message is put at the top of the Inbox, unread, so you see it again (on every device: the copy is on the mail server). The
//! original stays in Sent, so archiving or deleting the copy is all it takes to put it away again.
//!  - a reply is a message of the conversation (by its thread keys, threads.rs), not from one of your own addresses and
//!    not in Junk, that names the sent message in In-Reply-To or References, or is dated after it; never a copy of the
//!    sent message itself (its Message-ID), as a mailing list sends it back with its From rewritten (DMARC)
//!  - the copy is added with today's Date, so it is at the top of the Inbox and announced as new mail
//!  - due reminders are looked at with the snoozes (every 20 seconds); one whose sent message can't be found or copied
//!    yet is tried again in 10 minutes, and given up after a day of such tries; while the mail server can't be
//!    reached (offline) it is tried again without counting

use serde::Serialize;
use serde_json::{Value, json};

use crate::compose::In;
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::{Core, Error, Event, Refusal, store};

const RETRY_MS: i64 = 10 * 60_000;
const MAX_ATTEMPTS: i64 = 144;
const PER_TICK: i64 = 50;
/// At most this far ahead, as send later.
const MAX_AHEAD_MS: i64 = 366 * 86_400_000;

/// SQL that is true when the sent message of the follow-up row `f` has an answer from someone else.
pub(crate) const REPLIED: &str = "exists (
    select 1 from thread_keys k join messages m on m.thread_id = k.thread_id join folders mf on mf.id = m.folder_id
    where k.account_id = f.account_id and k.msgid = f.msgid and mf.account_id = f.account_id
      and coalesce(mf.special_use, '') <> '\\Junk'
      and lower(trim(coalesce(m.message_id, ''))) <> f.msgid
      and lower(m.from_addr) not in (select lower(email) from identities where account_id = f.account_id
                                     union select lower(email) from accounts where id = f.account_id)
      and (m.date > f.sent_at or lower(trim(coalesce(m.in_reply_to, ''))) = f.msgid
           or exists (select 1 from json_each(m.refs) where lower(trim(value)) = f.msgid)))";

/// An outbox row's account, Message-ID, subject, recipients (JSON) and follow-up time.
type Queued = (String, Option<String>, String, String, Option<i64>);

/// A Message-ID as thread keys keep it.
pub(crate) fn key_of(message_id: &str) -> String {
    message_id.trim().to_lowercase()
}

/// One reminder, for the page ("Waiting for reply").
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowUp {
    pub id: String,
    pub account_id: String,
    /// The sent message here (its copy in Sent), once it has been synced.
    pub message_id: Option<String>,
    pub subject: String,
    pub to: Vec<String>,
    pub sent_at: String,
    pub due: String,
}

/// Removes the reminders of `account` (all accounts: None) that have been answered; returns how many.
pub(crate) fn cancel_replied(c: &rusqlite::Connection, account: Option<&str>) -> rusqlite::Result<usize> {
    c.execute(
        &format!("delete from follow_ups as f where (?1 is null or f.account_id = ?1) and {REPLIED}"),
        params![account],
    )
}

/// Where a copy of the sent message is: (folder id, path, UID, in the Inbox), Sent's first, then the Inbox's (a message
/// sent to yourself when Sent has no copy). It must be your own: the one in Sent, or one from one of your addresses.
/// Anyone who got the message knows its Message-ID and can send a message of their own with it, which must never be
/// brought back as yours.
fn copy_of(c: &rusqlite::Connection, account: &str, key: &str) -> rusqlite::Result<Option<(i64, String, i64, bool)>> {
    c.query_row(
        "select f.id, f.path, m.uid, coalesce(f.special_use, '') = '\\Inbox' from thread_keys k
           join messages m on m.thread_id = k.thread_id join folders f on f.id = m.folder_id
         where k.account_id = ?1 and k.msgid = ?2 and f.account_id = ?1 and lower(m.message_id) = ?2 and m.uid > 0
           and coalesce(f.special_use, '') not in ('\\Trash', '\\Junk', '\\Drafts')
           and (coalesce(f.special_use, '') = '\\Sent'
                or lower(m.from_addr) in (select lower(email) from identities where account_id = ?1 union select lower(email) from accounts where id = ?1))
         order by coalesce(f.special_use, '') = '\\Sent' desc, coalesce(f.special_use, '') = '\\Inbox' desc, m.id limit 1",
        params![account, key],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .optional()
}

fn bad(m: &str) -> Error {
    Error::Refused(Refusal::BadInput, m.into())
}

fn when(i: &mut In, k: &str) -> Option<i64> {
    let s = i.string(k);
    match s.as_deref().map(|s| {
        chrono::DateTime::parse_from_rfc3339(s).ok().filter(|_| s.ends_with('Z')).map(|d| d.timestamp_millis())
    }) {
        Some(None) => {
            i.issue(&[k], "Invalid datetime");
            None
        }
        Some(Some(t)) => Some(t),
        None => {
            i.issue(&[k], "Required");
            None
        }
    }
}

impl Core {
    /// Remembers a message just sent (`message_id` with <>), to bring back at `due` if nobody answers. A failure is
    /// only noted: the message itself has gone.
    pub(crate) async fn remember_follow_up(
        &self,
        account_id: &str,
        message_id: &str,
        subject: &str,
        to: &[String],
        sent_at: i64,
        due: i64,
    ) {
        if message_id.is_empty() {
            return;
        }
        let (a, key, subject, to) = (
            account_id.to_string(),
            key_of(message_id),
            subject.to_string(),
            serde_json::to_string(to).unwrap_or_default(),
        );
        // a time before it went (sent later than planned): a day after
        let due = if due > sent_at { due } else { sent_at + 86_400_000 };
        let r = self
            .read(move |c| {
                c.execute(
                    "insert into follow_ups (account_id, msgid, subject, to_addrs, sent_at, due, created_at) values (?1, ?2, ?3, ?4, ?5, ?6, ?5)
                     on conflict (account_id, msgid) do update set due = excluded.due, attempts = 0",
                    params![a, key, subject, to, sent_at, due],
                )
            })
            .await;
        match r {
            Ok(_) => self.publish(Event::Outbox { account_id: account_id.to_string() }),
            Err(e) => crate::note!("could not remember the follow-up reminder: {e}"),
        }
    }

    /// A message from the outbox has gone: its follow-up reminder, if it asked for one, starts now.
    pub(crate) async fn follow_up_sent(&self, outbox_id: i64) {
        let row: Result<Option<Queued>, Error> = self
            .read(move |c| {
                c.query_row(
                    "select account_id, message_id, subject, to_addrs, follow_up_at from outbox where id = ?1",
                    [outbox_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
            })
            .await;
        if let Ok(Some((account, Some(mid), subject, to, Some(due)))) = row {
            let to: Vec<String> = serde_json::from_str(&to).unwrap_or_default();
            self.remember_follow_up(&account, &mid, &subject, &to, store::now_ms(), due).await;
        }
    }

    /// `GET /api/follow-ups`: the reminders still waiting for a reply, soonest first.
    pub async fn follow_ups(&self) -> Result<Vec<FollowUp>, Error> {
        self.read(|c| {
            cancel_replied(c, None)?;
            c.prepare(
                "select f.id, f.account_id, f.subject, f.to_addrs, f.sent_at, f.due,
                   (select m.id from thread_keys k join messages m on m.thread_id = k.thread_id join folders mf on mf.id = m.folder_id
                    where k.account_id = f.account_id and k.msgid = f.msgid and mf.account_id = f.account_id and lower(m.message_id) = f.msgid
                    order by coalesce(mf.special_use, '') = '\\Sent' desc, m.id limit 1)
                 from follow_ups f order by f.due, f.id",
            )?
            .query_map([], |r| {
                Ok(FollowUp {
                    id: r.get::<_, i64>(0)?.to_string(),
                    account_id: r.get(1)?,
                    subject: r.get(2)?,
                    to: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                    sent_at: store::iso(r.get(4)?),
                    due: store::iso(r.get(5)?),
                    message_id: r.get::<_, Option<i64>>(6)?.map(|i| i.to_string()),
                })
            })?
            .collect()
        })
        .await
    }

    /// `POST /api/follow-ups` `{ messageId, due }`: "Remind me if no reply" for a message already sent (or a new time for
    /// one that has a reminder).
    pub async fn add_follow_up(&self, input: Value) -> Result<FollowUp, Error> {
        let mut i = In::new(&input);
        let id = i.string("messageId");
        if id.is_none() {
            i.issue(&["messageId"], "Required");
        }
        let due = when(&mut i, "due");
        i.done()?;
        let (id, due) = (id.unwrap_or_default().parse::<i64>().unwrap_or(-1), due.unwrap_or_default());
        let now = store::now_ms();
        if due <= now {
            return Err(bad("Choose a time in the future"));
        }
        if due > now + MAX_AHEAD_MS {
            return Err(bad("A reminder can be at most a year ahead"));
        }
        let found: Option<(String, Option<String>, String, String, String, i64)> = self
            .read(move |c| {
                c.query_row(
                    "select f.account_id, m.message_id, m.subject, m.to_addrs, m.cc_addrs, m.date from messages m join folders f on f.id = m.folder_id where m.id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .optional()
            })
            .await?;
        let Some((account, Some(mid), subject, to, cc, date)) = found else {
            return Err(match found {
                None => Error::Refused(Refusal::NotFound, "Message not found".into()),
                Some(_) => bad("This message has no Message-ID, so a reply to it can't be recognised"),
            });
        };
        let addrs = |j: &str| -> Vec<String> {
            serde_json::from_str::<Vec<Value>>(j)
                .unwrap_or_default()
                .iter()
                .filter_map(|a| a.get("address").and_then(Value::as_str).map(str::to_string))
                .collect()
        };
        let to = serde_json::to_string(&[addrs(&to), addrs(&cc)].concat()).unwrap_or_default();
        let (a, key) = (account.clone(), key_of(&mid));
        let new_id = self
            .read(move |c| {
                let tx = c.transaction()?;
                tx.execute(
                    "insert into follow_ups (account_id, msgid, subject, to_addrs, sent_at, due, created_at) values (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     on conflict (account_id, msgid) do update set due = excluded.due, attempts = 0",
                    params![a, key, subject, to, date, due, now],
                )?;
                let id: i64 = tx.query_row("select id from follow_ups where account_id = ?1 and msgid = ?2", params![a, key], |r| r.get(0))?;
                let replied = cancel_replied(&tx, Some(&a))? > 0
                    && !tx.query_row("select exists (select 1 from follow_ups where id = ?1)", [id], |r| r.get::<_, bool>(0))?;
                if replied {
                    // nothing to wait for: not kept
                    return Ok(None);
                }
                tx.commit()?;
                Ok(Some(id))
            })
            .await?;
        let Some(new_id) = new_id else {
            return Err(Error::Refused(Refusal::Conflict, "Someone has already replied to this message".into()));
        };
        self.publish(Event::Outbox { account_id: account.clone() });
        let all = self.follow_ups().await?;
        all.into_iter()
            .find(|f| f.id == new_id.to_string())
            .ok_or_else(|| Error::Refused(Refusal::NotFound, "Reminder not found".into()))
    }

    /// `DELETE /api/follow-ups/:id`: cancels a reminder.
    pub async fn cancel_follow_up(&self, id: &str) -> Result<Value, Error> {
        let id = id.parse::<i64>().unwrap_or(-1);
        let account: Option<String> = self
            .read(move |c| {
                c.query_row("delete from follow_ups where id = ?1 returning account_id", [id], |r| r.get(0)).optional()
            })
            .await?;
        let Some(account) = account else { return Err(Error::Refused(Refusal::NotFound, "Reminder not found".into())) };
        self.publish(Event::Outbox { account_id: account });
        Ok(json!({ "cancelled": true }))
    }

    /// After new mail came into an account: reminders that have been answered go.
    pub(crate) async fn follow_ups_after_new_mail(&self, account_id: &str) {
        let a = account_id.to_string();
        match self.read(move |c| cancel_replied(c, Some(&a))).await {
            Ok(n) if n > 0 => self.publish(Event::Outbox { account_id: account_id.to_string() }),
            Ok(_) => {}
            Err(e) => crate::note!("could not check follow-up reminders: {e}"),
        }
    }

    /// With the snoozes: reminders whose time has come without an answer put their message back in the Inbox, unread.
    pub(crate) async fn wake_follow_ups(&self) {
        let now = store::now_ms();
        let due: Result<Vec<(i64, String, String, i64)>, Error> = self
            .read(move |c| {
                cancel_replied(c, None)?;
                c.prepare(
                    "select id, account_id, msgid, attempts from follow_ups where due <= ?1 order by due, id limit ?2",
                )?
                .query_map(params![now, PER_TICK], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect()
            })
            .await;
        for (id, account, key, attempts) in due.unwrap_or_default() {
            match self.bring_back(&account, &key).await {
                Ok(()) => {
                    let _ = self.read(move |c| c.execute("delete from follow_ups where id = ?1", [id])).await;
                    self.publish(Event::Outbox { account_id: account.clone() });
                }
                Err(Missed::Later(e)) => {
                    // offline or the like: no try used up, however long it takes
                    crate::note!("follow-up reminder not brought back yet (not counted); trying again later: {e}");
                    let later = store::now_ms() + RETRY_MS;
                    let _ = self
                        .read(move |c| c.execute("update follow_ups set due = ?2 where id = ?1", params![id, later]))
                        .await;
                }
                Err(e) if attempts + 1 >= MAX_ATTEMPTS => {
                    crate::note!("gave up a follow-up reminder: {e}");
                    let _ = self.read(move |c| c.execute("delete from follow_ups where id = ?1", [id])).await;
                    self.publish(Event::Outbox { account_id: account.clone() });
                }
                Err(e) => {
                    crate::note!("follow-up reminder not brought back yet; trying again later: {e}");
                    let later = store::now_ms() + RETRY_MS;
                    let _ = self
                        .read(move |c| {
                            c.execute(
                                "update follow_ups set due = ?2, attempts = attempts + 1 where id = ?1",
                                params![id, later],
                            )
                        })
                        .await;
                }
            }
        }
    }

    /// Puts the sent message `key` back at the top of the account's Inbox, unread: a copy of it is added to the Inbox
    /// with today's Date (and so today's arrival time), so it sorts as new mail and is announced as such. A copy that
    /// was in the Inbox already (sent to yourself, with no copy in Sent) is replaced by the new one.
    async fn bring_back(&self, account_id: &str, key: &str) -> Result<(), Missed> {
        let (a, k) = (account_id.to_string(), key.to_string());
        let found = self.read(move |c| copy_of(c, &a, &k)).await.map_err(Missed::Later)?;
        let Some((fid, path, uid, in_inbox)) = found else {
            return Err(Missed::Counted(Error::Refused(
                Refusal::NotFound,
                "The sent message is not here (yet)".into(),
            )));
        };
        let inbox = self
            .inbox(account_id)
            .await
            .map_err(Missed::Later)?
            .ok_or_else(|| Missed::Counted(Error::Refused(Refusal::NotFound, "INBOX not found".into())))?;
        // the UID is the mirror's: only good while the folder keeps its UIDVALIDITY (RFC 9051 §2.3.1.1)
        let kept: Option<i64> = self
            .read(move |c| c.query_row("select uidvalidity from folders where id = ?1", [fid], |r| r.get(0)))
            .await
            .map_err(Missed::Later)?;
        let (imap, _) = self.account_servers(account_id).await.map_err(Missed::Counted)?;
        // not reachable (offline, the server down): tried again without counting
        let mut s = self.imap_session(&imap).await.map_err(|e| Missed::Later(crate::sync::refused(e)))?;
        let r = tokio::time::timeout(std::time::Duration::from_secs(60), async {
            s.select_kept(&path, crate::sync::kept_uidvalidity(kept)).await?;
            let Some(raw) = s.fetch_raw(uid as u32).await? else { return Ok(false) };
            s.append(&inbox.1, &[], &dated(&raw, &chrono::Local::now().to_rfc2822())).await?;
            if in_inbox {
                s.delete_many(&[uid as u32]).await?;
            }
            Ok(true)
        })
        .await;
        self.imap_done(&imap, s).await;
        match r {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => {
                return Err(Missed::Counted(Error::Refused(
                    Refusal::NotFound,
                    "The sent message is no longer on the mail server".into(),
                )));
            }
            Ok(Err(e @ crate::mail::imap::ImapError::Lost(_))) => return Err(Missed::Later(crate::sync::refused(e))),
            // renumbered on the server: tried again once the folder is synced anew
            Ok(Err(e @ crate::mail::imap::ImapError::UidsChanged(_))) => {
                self.sync_soon(fid);
                return Err(Missed::Later(crate::sync::refused(e)));
            }
            Ok(Err(e)) => return Err(Missed::Counted(crate::sync::refused(e))),
            Err(_) => {
                return Err(Missed::Later(Error::Refused(
                    Refusal::Unavailable,
                    "Bringing back the message took too long".into(),
                )));
            }
        }
        self.sync_soon(inbox.0);
        if !in_inbox {
            self.sync_soon(fid);
        }
        self.publish(Event::Sync { account_id: account_id.to_string(), folder_id: None });
        Ok(())
    }
}

/// Why a reminder's message wasn't brought back: a try that counts toward giving up (the message isn't there, the
/// server refused the copy), or one that is just tried again later (offline, the connection lost, the database busy).
#[derive(Debug)]
enum Missed {
    Counted(Error),
    Later(Error),
}

impl std::fmt::Display for Missed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Missed::Counted(e) | Missed::Later(e) => e.fmt(f),
        }
    }
}

/// The message `raw` with its Date header(s) replaced by `date` (put first), the rest as it was.
fn dated(raw: &[u8], date: &str) -> Vec<u8> {
    let end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 2)
        .or_else(|| raw.windows(2).position(|w| w == b"\n\n").map(|i| i + 1))
        .unwrap_or(raw.len());
    let (head, body) = raw.split_at(end);
    let mut out = format!("Date: {date}\r\n").into_bytes();
    let mut skipping = false;
    for line in head.split_inclusive(|b| *b == b'\n') {
        let folded = matches!(line.first(), Some(b' ' | b'\t'));
        if !folded {
            skipping = line.len() >= 5 && line[..5].eq_ignore_ascii_case(b"date:");
        }
        if !skipping {
            out.extend_from_slice(line);
        }
    }
    out.extend_from_slice(body);
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The tables threads.rs and the follow-ups use, with an account "a" (me@x.test) and its Inbox (1) and Sent (2).
    pub(crate) fn db() -> rusqlite::Connection {
        let dir = tempfile::tempdir().unwrap();
        let store = store::Store::open(dir.path()).unwrap();
        drop(store);
        let c = rusqlite::Connection::open(dir.path().join(store::FILE)).unwrap();
        c.create_collation("text", store::text_order).unwrap();
        c.execute_batch(
            "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
               smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
             values ('a', 'Me', 'me@x.test', 'h', 993, 'tls', 'u', 'p', 'h', 465, 'tls', 'u', 'p', 0);
             insert into folders (id, account_id, path, name, special_use) values (1, 'a', 'INBOX', 'Inbox', '\\Inbox');
             insert into folders (id, account_id, path, name, special_use) values (2, 'a', 'Sent', 'Sent', '\\Sent');
             insert into folders (id, account_id, path, name, special_use) values (3, 'a', 'Junk', 'Junk', '\\Junk');",
        )
        .unwrap();
        std::mem::forget(dir);
        c
    }

    /// Adds a message and threads it; returns its id.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add(
        c: &rusqlite::Connection,
        folder: i64,
        uid: i64,
        mid: &str,
        irt: &str,
        refs: &[&str],
        from: &str,
        date: i64,
    ) -> i64 {
        c.execute(
            "insert into messages (folder_id, uid, message_id, in_reply_to, refs, subject, from_name, from_addr, to_addrs, cc_addrs, date, flags, seen, flagged, size, has_attachments, search_text)
             values (?1, ?2, ?3, nullif(?4, ''), ?5, 'Offert', '', ?6, '[]', '[]', ?7, '[]', 0, 0, 1, 0, '')",
            params![folder, uid, mid, irt, serde_json::to_string(refs).unwrap(), from, date],
        )
        .unwrap();
        let id = c.last_insert_rowid();
        crate::threads::assign(c, "a", &[id]).unwrap();
        id
    }

    fn remind(c: &rusqlite::Connection, mid: &str, sent_at: i64) {
        c.execute(
            "insert into follow_ups (account_id, msgid, sent_at, due, created_at) values ('a', ?1, ?2, ?3, 0)",
            params![key_of(mid), sent_at, sent_at + 86_400_000],
        )
        .unwrap();
    }
    fn waiting(c: &rusqlite::Connection) -> i64 {
        c.query_row("select count(*) from follow_ups", [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn a_reply_from_someone_else_cancels_the_reminder() {
        let c = db();
        // Bo wrote, I answered and asked to be reminded
        add(&c, 1, 1, "<bo1@y.test>", "", &[], "bo@y.test", 1_000);
        add(&c, 2, 1, "<Me1@x.test>", "<bo1@y.test>", &["<bo1@y.test>"], "me@x.test", 2_000);
        remind(&c, "<Me1@x.test>", 2_000);
        // Bo's first message (before mine) and my own later note in the conversation are no answer
        add(&c, 2, 2, "<me2@x.test>", "<me1@x.test>", &["<bo1@y.test>", "<me1@x.test>"], "ME@x.test", 3_000);
        assert_eq!(cancel_replied(&c, Some("a")).unwrap(), 0);
        // an answer in Junk doesn't count either
        add(&c, 3, 1, "<spam@z.test>", "<me1@x.test>", &[], "eva@z.test", 4_000);
        assert_eq!(cancel_replied(&c, None).unwrap(), 0);
        assert_eq!(waiting(&c), 1);
        // Bo answers
        add(&c, 1, 2, "<bo2@y.test>", "<me1@x.test>", &["<bo1@y.test>", "<me1@x.test>"], "bo@y.test", 5_000);
        assert_eq!(cancel_replied(&c, Some("a")).unwrap(), 1);
        assert_eq!(waiting(&c), 0);
    }

    #[test]
    fn your_own_message_back_from_a_list_is_no_reply() {
        let c = db();
        add(&c, 2, 1, "<Me1@x.test>", "", &[], "me@x.test", 10_000);
        remind(&c, "<Me1@x.test>", 10_000);
        // the list sends it back to you, its From rewritten (DMARC): "Me via List <list@lists.test>", same Message-ID
        add(&c, 1, 1, " <me1@X.test> ", "", &[], "list@lists.test", 11_000);
        assert_eq!(cancel_replied(&c, None).unwrap(), 0);
        // someone's answer through the list does count
        add(&c, 1, 2, "<bo2@y.test>", "<me1@x.test>", &["<me1@x.test>"], "list@lists.test", 12_000);
        assert_eq!(cancel_replied(&c, None).unwrap(), 1);
    }

    #[test]
    fn a_reply_that_names_the_message_counts_even_with_an_early_clock() {
        let c = db();
        add(&c, 2, 1, "<me1@x.test>", "", &[], "me@x.test", 10_000);
        remind(&c, "<me1@x.test>", 10_000);
        // a reply whose sender's clock is behind, and one arriving before my sent copy was synced
        add(&c, 1, 1, "<bo2@y.test>", "", &["<me1@x.test>"], "bo@y.test", 9_000);
        assert_eq!(cancel_replied(&c, None).unwrap(), 1);
        remind(&c, "<other@x.test>", 10_000);
        add(&c, 1, 2, "<bo3@y.test>", "<OTHER@x.test>", &[], "bo@y.test", 1);
        assert_eq!(cancel_replied(&c, None).unwrap(), 1);
    }

    #[test]
    fn the_copy_brought_back_is_dated_now() {
        let raw = b"Message-ID: <me1@x.test>\r\nDATE: Mon, 7 Dec 2026 09:00:00 +0100\r\n (folded on)\r\nSubject: Offert\r\n\r\nDate: in the body stays\r\n";
        let out = String::from_utf8(dated(raw, "Sat, 12 Dec 2026 10:00:00 +0100")).unwrap();
        assert_eq!(
            out,
            "Date: Sat, 12 Dec 2026 10:00:00 +0100\r\nMessage-ID: <me1@x.test>\r\nSubject: Offert\r\n\r\nDate: in the body stays\r\n"
        );
        // bare newlines, and a message with no Date at all
        assert_eq!(
            String::from_utf8(dated(b"Subject: a\nDate: x\n\nbody", "D")).unwrap(),
            "Date: D\r\nSubject: a\n\nbody"
        );
        assert_eq!(String::from_utf8(dated(b"Subject: a\r\n\r\n", "D")).unwrap(), "Date: D\r\nSubject: a\r\n\r\n");
        // the new Date is what the list sorts by and what new-mail notifications look at
        let raw =
            dated(b"Date: Mon, 7 Dec 2026 09:00:00 +0100\r\nSubject: a\r\n\r\nx", "Sat, 12 Dec 2026 10:00:00 +0100");
        let f = crate::mail::headers::Fetched {
            uid: 1,
            flags: vec![],
            size: 1,
            has_attachments: false,
            invite: false,
            internal_date: Some(0),
            header_block: &raw,
        };
        assert_eq!(
            crate::mail::headers::to_row(f).date,
            chrono::DateTime::parse_from_rfc2822("Sat, 12 Dec 2026 10:00:00 +0100").unwrap().timestamp_millis()
        );
    }

    #[test]
    fn the_sent_copy_is_found_sent_first() {
        let c = db();
        // a copy to yourself in the Inbox is the one brought back when Sent has none
        add(&c, 1, 3, "<me1@x.test>", "", &[], "me@x.test", 10_000);
        assert_eq!(copy_of(&c, "a", "<me1@x.test>").unwrap(), Some((1, "INBOX".into(), 3, true)));
        add(&c, 2, 7, "<me1@x.test>", "", &[], "me@x.test", 10_000);
        assert_eq!(copy_of(&c, "a", "<me1@x.test>").unwrap(), Some((2, "Sent".into(), 7, false)));
        assert_eq!(copy_of(&c, "a", "<nothere@x.test>").unwrap(), None);
    }

    #[test]
    fn a_strangers_message_with_the_same_message_id_is_never_brought_back() {
        let c = db();
        // someone who got my message sends one of their own with its Message-ID: it is not my sent message
        add(&c, 1, 4, "<me1@x.test>", "", &[], "eva@z.test", 9_000);
        assert_eq!(copy_of(&c, "a", "<me1@x.test>").unwrap(), None);
        // my own copy in Sent is the one, even when theirs is in the Inbox
        add(&c, 2, 7, "<me1@x.test>", "", &[], "me@x.test", 10_000);
        assert_eq!(copy_of(&c, "a", "<me1@x.test>").unwrap(), Some((2, "Sent".into(), 7, false)));
    }

    #[tokio::test]
    async fn due_reminders_wait_while_the_message_cant_be_brought_back() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let account = core
            .read(|c| {
                c.execute_batch(
                    "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                       smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                     values ('a', 'Me', 'me@x.test', 'h', 993, 'tls', 'u', 'p', 'h', 465, 'tls', 'u', 'p', 0)",
                )?;
                Ok("a".to_string())
            })
            .await
            .unwrap();
        let now = store::now_ms();
        core.remember_follow_up(
            &account,
            "<Me1@x.test>",
            "Offert",
            &["bo@y.test".into()],
            now - 2 * 86_400_000,
            now - 1000,
        )
        .await;
        core.remember_follow_up(&account, "<later@x.test>", "Later", &[], now, now + 86_400_000).await;
        core.remember_follow_up(&account, "", "No id", &[], now, now + 86_400_000).await;
        let list = core.follow_ups().await.unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(
            (list[0].subject.as_str(), list[0].to.clone(), list[0].message_id.clone()),
            ("Offert", vec!["bo@y.test".to_string()], None)
        );
        // due, but its sent message isn't here: tried again in ten minutes, not dropped
        core.wake_follow_ups().await;
        let (due, attempts): (i64, i64) = core
            .read(|c| {
                c.query_row("select due, attempts from follow_ups where msgid = '<me1@x.test>'", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
            })
            .await
            .unwrap();
        assert!(due >= now + RETRY_MS - 1000 && attempts == 1, "{due} {attempts}");
        // its sent message is here now, but the mail server can't be reached (offline): tried again, no try used up
        let sealed = core.secrets.seal("pw").unwrap();
        core.read(move |c| {
            c.execute("update accounts set imap_password_enc = ?1, smtp_password_enc = ?1 where id = 'a'", [sealed])?;
            c.execute_batch(
                "update accounts set imap_host = '127.0.0.1', imap_port = 1, imap_security = 'none' where id = 'a';
                 insert into folders (id, account_id, path, name, special_use) values (1, 'a', 'INBOX', 'Inbox', '\\Inbox');
                 insert into folders (id, account_id, path, name, special_use) values (2, 'a', 'Sent', 'Sent', '\\Sent');
                 update follow_ups set due = 0 where msgid = '<me1@x.test>';",
            )?;
            c.execute(
                "insert into messages (folder_id, uid, message_id, subject, from_name, from_addr, to_addrs, cc_addrs, date, flags, seen, flagged, size, has_attachments, search_text)
                 values (2, 5, '<Me1@x.test>', 'Offert', '', 'me@x.test', '[]', '[]', 1, '[]', 1, 0, 1, 0, '')",
                [],
            )?;
            let id = c.last_insert_rowid();
            crate::threads::assign(c, "a", &[id])
        })
        .await
        .unwrap();
        core.wake_follow_ups().await;
        let (due, attempts): (i64, i64) = core
            .read(|c| {
                c.query_row("select due, attempts from follow_ups where msgid = '<me1@x.test>'", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
            })
            .await
            .unwrap();
        assert!(due >= now + RETRY_MS - 1000 && attempts == 1, "offline counted: {due} {attempts}");
        // the one not due is left alone; cancelling removes it
        let later = core.follow_ups().await.unwrap().into_iter().find(|f| f.subject == "Later").unwrap();
        core.cancel_follow_up(&later.id).await.unwrap();
        assert!(core.cancel_follow_up(&later.id).await.is_err());
        assert_eq!(core.follow_ups().await.unwrap().len(), 1);
    }
}
