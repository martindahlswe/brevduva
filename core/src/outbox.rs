//! The outbox (NCMail's outbox.ts): messages wait a few seconds before they go, which is what makes "Undo send" possible
//! and safe, or until a set time (send later). The finished message is stored, sealed for its account, so quitting the
//! app can't lose it or stop it from going.
//!  - each account sends one message at a time, so a slow server only holds up its own account; 8 at most in all
//!  - one attempt has two minutes; a message still "sending" after five minutes was being sent by a run that stopped,
//!    and is never sent again by itself: it is marked failed, with a word to check Sent first
//!  - what failed stays listed until it's removed, so a failure is never silent
//!  - a failure that may pass (the connection, a busy server) before the message itself went is tried again by itself after 1, 2, 5, 10 and 30
//!    minutes, then every 30 minutes for a day; with no network at all it waits for the connection without counting
//!    (the outgoing server's name not found while the incoming server's is counts as a failure that may pass).
//!  - encrypted mail with Bcc goes in parts (the main transaction, one per Bcc copy): what went is kept, and a try
//!    after a failure sends only the rest
//!    A refusal (no such address, the sign-in, too large) stops at once, with what to do, and so does a failure once
//!    the message itself went (the server may have taken it). "Send now" tries at once.

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use serde_json::{Value, json};

use crate::compose::{Part, Prepared};
use crate::store::rusqlite::params;
use crate::{Core, Error, Event, Refusal, store};

/// Messages that may wait at the same time (undo window and send later together), `BREVDUVA_OUTBOX_MAX`.
fn max_queued() -> i64 {
    std::env::var("BREVDUVA_OUTBOX_MAX").ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(100)
}
const MAX_IN_FLIGHT: usize = 8;
const SEND_DEADLINE: Duration = Duration::from_secs(120);
const STALE_SENDING_MS: i64 = 5 * 60_000;
/// The waits between tries of a message that failed for a reason that may pass, then [`RETRY_LAST`] each time.
const RETRY_MINUTES: [i64; 5] = [1, 2, 5, 10, 30];
const RETRY_LAST_MS: i64 = 30 * 60_000;
/// How long a message is tried again before it's given up on.
const RETRY_FOR_MS: i64 = 24 * 3_600_000;
/// How often a message waiting for the connection looks again.
const OFFLINE_LOOK_MS: i64 = 30_000;
use crate::mail::smtp::MAYBE_SENT;

/// Accounts with a delivery running.
#[derive(Default)]
pub(crate) struct Outbox {
    in_flight: Mutex<HashSet<String>>,
    busy: Mutex<bool>,
}

/// One waiting (or failed) message, for the page.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Waiting {
    pub id: String,
    pub account_id: String,
    pub subject: String,
    pub to: Vec<String>,
    pub send_at: String,
    pub status: String,
    pub error: Option<String>,
    pub scheduled: bool,
    /// A waiting message that failed before: "later" (tried again at `send_at`) or "offline" (when the connection is
    /// back); `error` says why it failed.
    pub retry: Option<String>,
    pub attempts: i64,
}

/// Said of a message stopped after a failure because a part of it went but that could not be noted.
const PART_WENT: &str = "Part of it had already gone, so it is not tried again by itself.";

/// What to do after a failed try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AfterFailure {
    /// No network: look again soon, without counting the try.
    WaitForConnection,
    /// It may pass: try again later, counted.
    TryLater,
    /// Trying again won't help: stop, and say why.
    Stop,
}

/// Sorts a failed send: what may pass (the connection, a busy server, the database busy) is tried again.
pub(crate) fn after_failure(e: &Error) -> AfterFailure {
    match e {
        Error::Refused(Refusal::Offline, _) => AfterFailure::WaitForConnection,
        Error::Refused(Refusal::Lost, _) | Error::Store(_) | Error::Stopped(_) => AfterFailure::TryLater,
        _ => AfterFailure::Stop,
    }
}

/// When to try again after `attempts` failed tries (counting the one just now) that began failing at `since`, or None
/// when it has been tried for long enough.
pub(crate) fn next_try(attempts: i64, since: i64, now: i64) -> Option<i64> {
    let wait = usize::try_from(attempts - 1)
        .ok()
        .and_then(|i| RETRY_MINUTES.get(i))
        .map(|m| m * 60_000)
        .unwrap_or(RETRY_LAST_MS);
    let at = now + wait;
    (at - since <= RETRY_FOR_MS).then_some(at)
}

pub(crate) fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// A claimed row: id, account, from, to (JSON), sealed raw, copies, draft uid, whether the main transaction went.
type Claimed = (i64, String, String, String, Option<Vec<u8>>, Option<String>, Option<i64>, bool);

struct Row {
    id: i64,
    account_id: String,
    from: String,
    to: Vec<String>,
    raw: Vec<u8>,
    copies: Option<String>,
    draft_uid: Option<u32>,
    main_sent: bool,
}

impl Core {
    /// Puts a finished message in the outbox: (id, when it goes). `follow_up`: when to remind you if nobody answers.
    pub(crate) async fn queue_outbox(
        &self,
        account_id: &str,
        p: &Prepared,
        subject: &str,
        send_at: i64,
        draft_uid: Option<u32>,
        follow_up: Option<i64>,
    ) -> Result<(String, String), Error> {
        let sealed = self.secrets.seal_for("outbox", &p.raw, account_id)?;
        let mut copies = Vec::new();
        for (to, raw) in &p.copies {
            copies.push(json!({ "to": to, "raw": STANDARD.encode(self.secrets.seal_for("outbox", raw, account_id)?) }));
        }
        let copies = (!copies.is_empty()).then(|| Value::Array(copies).to_string());
        let (a, from, to, subject) = (
            account_id.to_string(),
            p.from.clone(),
            serde_json::to_string(&p.to).unwrap_or_default(),
            subject.to_string(),
        );
        let mid = (!p.message_id.is_empty()).then(|| p.message_id.clone());
        let max = max_queued();
        let now = store::now_ms();
        let id = self
            .read(move |c| {
                // one transaction: parallel sends can't pass the limit together
                let tx = c.transaction()?;
                let n: i64 = tx.query_row("select count(*) from outbox where status in ('pending', 'sending')", [], |r| r.get(0))?;
                if n >= max {
                    return Ok(None);
                }
                tx.execute(
                    "insert into outbox (account_id, from_addr, to_addrs, subject, raw, send_at, draft_uid, created_at, copies, message_id, follow_up_at)
                     values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![a, from, to, subject, sealed, send_at, draft_uid, now, copies, mid, follow_up],
                )?;
                let id = tx.last_insert_rowid();
                tx.commit()?;
                Ok(Some(id))
            })
            .await?
            .ok_or_else(|| Error::Refused(Refusal::TooMany, format!("At most {max} messages can wait to be sent. Wait for some to go out, or cancel some first.")))?;
        self.publish(Event::Outbox { account_id: account_id.to_string() });
        Ok((id.to_string(), iso(send_at)))
    }

    /// `GET /api/outbox`: what is waiting, or failed.
    pub async fn outbox(&self) -> Result<Vec<Waiting>, Error> {
        self.read(|c| {
            c.prepare(
                "select id, account_id, subject, to_addrs, send_at, status, error, retry is null and send_at - created_at > 120000, retry, attempts from outbox
                 where status in ('pending', 'sending', 'failed') order by send_at, id",
            )?
            .query_map([], |r| {
                Ok(Waiting {
                    id: r.get::<_, i64>(0)?.to_string(),
                    account_id: r.get(1)?,
                    subject: r.get(2)?,
                    to: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                    send_at: iso(r.get(4)?),
                    status: r.get(5)?,
                    error: r.get(6)?,
                    scheduled: r.get(7)?,
                    retry: r.get(8)?,
                    attempts: r.get(9)?,
                })
            })?
            .collect()
        })
        .await
    }

    /// Undo send: only while it's still waiting.
    pub async fn cancel_outbox(&self, id: &str) -> Result<Value, Error> {
        let id = id.parse::<i64>().unwrap_or(-1);
        let account: Option<String> = self
            .read(move |c| {
                use crate::store::rusqlite::OptionalExtension;
                c.query_row("update outbox set status = 'cancelled', raw = null, copies = null where id = ?1 and status = 'pending' returning account_id", [id], |r| r.get(0))
                    .optional()
            })
            .await?;
        let Some(account) = account else {
            return Err(Error::Refused(Refusal::Conflict, "It has already been sent".into()));
        };
        self.publish(Event::Outbox { account_id: account });
        Ok(json!({ "cancelled": true }))
    }

    /// Sends a waiting message now (skips the rest of its wait, or the wait before the next try); a failed one is
    /// tried once more, from the start.
    pub async fn send_outbox_now(&self, id: &str) -> Result<Value, Error> {
        let id = id.parse::<i64>().unwrap_or(-1);
        let now = store::now_ms();
        let changed = self
            .read(move |c| {
                c.execute(
                    "update outbox set send_at = ?2,
                       retry = case when status = 'failed' then null else retry end,
                       attempts = case when status = 'failed' then 0 else attempts end,
                       failing_since = case when status = 'failed' then null else failing_since end,
                       error = case when status = 'failed' then null else error end,
                       status = 'pending'
                     where id = ?1 and (status = 'pending' or (status = 'failed' and raw is not null))",
                    params![id, now],
                )
            })
            .await?;
        if changed == 0 {
            return Err(Error::Refused(
                Refusal::Conflict,
                "It is being sent already, or it can no longer be sent.".into(),
            ));
        }
        self.outbox_tick().await;
        Ok(json!({ "ok": true }))
    }

    /// Removes a failed message from the list.
    pub async fn remove_outbox(&self, id: &str) -> Result<(), Error> {
        let id = id.parse::<i64>().unwrap_or(-1);
        self.read(move |c| c.execute("delete from outbox where id = ?1 and status = 'failed'", [id])).await?;
        Ok(())
    }

    /// Every second (from the background cycle): marks interrupted sends failed, starts what is due, clears old rows.
    pub(crate) async fn outbox_tick(&self) {
        {
            let mut busy = self.outbox.busy.lock().unwrap_or_else(|p| p.into_inner());
            if *busy {
                return;
            }
            *busy = true;
        }
        if let Err(e) = self.process_due().await {
            crate::note!("outbox failed: {e}");
        }
        *self.outbox.busy.lock().unwrap_or_else(|p| p.into_inner()) = false;
    }

    /// Tests: waits until every delivery a run started has ended, its last step done and its account free for the
    /// next run. A row reads "sent" before that (the draft is removed and notes go out after), so its status alone
    /// doesn't say a run is over.
    #[cfg(test)]
    pub(crate) async fn outbox_settled(&self) {
        for _ in 0..1200 {
            if self.outbox.in_flight.lock().unwrap_or_else(|p| p.into_inner()).is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("a delivery that never ends");
    }

    async fn process_due(&self) -> Result<(), Error> {
        let now = store::now_ms();
        let in_flight: Vec<String> =
            self.outbox.in_flight.lock().unwrap_or_else(|p| p.into_inner()).iter().cloned().collect();
        // a row still 'sending' that no delivery of this run holds was being sent by one that stopped
        let held = serde_json::to_string(&in_flight).unwrap_or_default();
        let stale = format!("Sending was interrupted. {MAYBE_SENT}");
        self.read(move |c| {
            c.execute(
                "update outbox set status = 'failed', retry = null, error = ?1 where status = 'sending'
                   and (claimed_at is null or claimed_at < ?2 or account_id not in (select value from json_each(?3)))",
                params![stale, now - STALE_SENDING_MS, held],
            )
        })
        .await?;
        let free = MAX_IN_FLIGHT.saturating_sub(in_flight.len());
        if free > 0 {
            let held = serde_json::to_string(&in_flight).unwrap_or_default();
            let rows: Vec<Claimed> = self
                .read(move |c| {
                    let tx = c.transaction()?;
                    // the oldest due message of each account that isn't sending one already, oldest first
                    let picked: Vec<i64> = tx
                        .prepare(
                            "select min(id) from (select id, account_id from outbox o where status = 'pending' and send_at <= ?1
                               and account_id not in (select value from json_each(?2))
                               and not exists (select 1 from outbox s where s.account_id = o.account_id and s.status = 'sending')
                               order by send_at, id)
                             group by account_id order by min(id) limit ?3",
                        )?
                        .query_map(params![now, held, free as i64], |r| r.get(0))?
                        .collect::<Result<_, _>>()?;
                    let mut out = Vec::new();
                    for id in picked {
                        out.push(tx.query_row(
                            "update outbox set status = 'sending', claimed_at = ?2 where id = ?1 and status = 'pending'
                             returning id, account_id, from_addr, to_addrs, raw, copies, draft_uid, main_sent",
                            params![id, now],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
                        )?);
                    }
                    tx.commit()?;
                    Ok(out)
                })
                .await?;
            for (id, account_id, from, to, raw, copies, draft_uid, main_sent) in rows {
                self.outbox.in_flight.lock().unwrap_or_else(|p| p.into_inner()).insert(account_id.clone());
                let raw = raw.and_then(|r| self.secrets.open_for("outbox", &r, &account_id).ok()).unwrap_or_default();
                let row = Row {
                    id,
                    account_id,
                    from,
                    to: serde_json::from_str(&to).unwrap_or_default(),
                    raw,
                    copies,
                    draft_uid: draft_uid.map(|u| u as u32),
                    main_sent,
                };
                let core = self.clone();
                tokio::spawn(async move { core.deliver_row(row).await });
            }
        }
        let hour_ago = now - 3_600_000;
        self.read(move |c| {
            c.execute("delete from outbox where status in ('sent', 'cancelled') and created_at < ?1", [hour_ago])
        })
        .await?;
        Ok(())
    }

    async fn deliver_row(&self, r: Row) {
        let delivered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        // a part went but that could not be kept: a later try would send it again, so this one is not retried by itself
        let unkept = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let attempt = async {
            if r.raw.is_empty() {
                return Err(Error::Refused(Refusal::Unavailable, "The waiting message could not be read.".into()));
            }
            let copies: Vec<(String, Vec<u8>)> = r
                .copies
                .as_deref()
                .and_then(|c| serde_json::from_str::<Vec<Value>>(c).ok())
                .unwrap_or_default()
                .iter()
                .filter_map(|c| {
                    let to = c.get("to")?.as_str()?.to_string();
                    let sealed = STANDARD.decode(c.get("raw")?.as_str()?).ok()?;
                    Some((to, self.secrets.open_for("outbox", &sealed, &r.account_id).ok()?))
                })
                .collect();
            // the Date says when it actually goes (send later, a try after a failure), not when it was written
            let now = store::now_ms();
            let copies = copies.into_iter().map(|(to, raw)| (to, crate::mail::compose::with_date(&raw, now))).collect();
            let p = Prepared {
                raw: crate::mail::compose::with_date(&r.raw, now),
                from: r.from.clone(),
                to: r.to.clone(),
                copies,
                message_id: String::new(),
            };
            let (id, account, draft) = (r.id, r.account_id.clone(), r.draft_uid);
            let flag = delivered.clone();
            // what an earlier try sent is kept, so that this one sends only the rest
            let part_sent = |part: Part| {
                let (core, unkept) = (self.clone(), unkept.clone());
                async move {
                    let r = match part {
                        Part::Main => core.read(move |c| c.execute("update outbox set main_sent = 1 where id = ?1", [id])).await,
                        Part::Copy(to) => {
                            core.read(move |c| {
                                c.execute(
                                    "update outbox set copies = (select json_group_array(json(value)) from json_each(copies) where json_extract(value, '$.to') is not ?2)
                                     where id = ?1 and copies is not null",
                                    params![id, to],
                                )
                            })
                            .await
                        }
                    };
                    if let Err(e) = r {
                        crate::note!("could not keep what of queued message {id} went: {e}");
                        unkept.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            };
            let unsaved = self
                .deliver_parts(&r.account_id, &p, r.main_sent, part_sent, async || {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                    self.read(move |c| c.execute("update outbox set status = 'sent', raw = null, copies = null where id = ?1 and status = 'sending'", [id])).await?;
                    self.follow_up_sent(id).await;
                    Ok(())
                })
                .await?;
            match unsaved {
                // no copy of what was sent anywhere: the draft stays as one
                Some(u) => self.tell_copy_not_saved(&account, u, draft.is_some()),
                None => {
                    if let Some(uid) = draft
                        && let Err(e) = self.delete_draft(&account, uid).await
                    {
                        crate::note!("could not remove sent draft: {e}");
                    }
                }
            }
            Ok(())
        };
        let result = match tokio::time::timeout(SEND_DEADLINE, attempt).await {
            Ok(r) => r,
            Err(_) => Err(Error::Refused(Refusal::Unavailable, format!("Sending took too long. {MAYBE_SENT}"))),
        };
        let result = result.map_err(|e| {
            if unkept.load(std::sync::atomic::Ordering::SeqCst) && after_failure(&e) != AfterFailure::Stop {
                Error::Refused(Refusal::Unavailable, format!("{e} {PART_WENT} {MAYBE_SENT}"))
            } else {
                e
            }
        });
        if let Err(e) = result {
            if delivered.load(std::sync::atomic::Ordering::SeqCst) {
                crate::note!("queued message {} was sent, but the copy in Sent was not saved: {e}", r.id);
            } else {
                crate::note!("queued message {} could not be sent: {e}", r.id);
                if let Err(e2) = self.failed_try(r.id, &e).await {
                    crate::note!("could not mark queued message as failed: {e2}");
                }
            }
        }
        self.outbox.in_flight.lock().unwrap_or_else(|p| p.into_inner()).remove(&r.account_id);
        self.publish(Event::Outbox { account_id: r.account_id });
    }

    /// A try that failed: waits again (for the connection, or until the next try), or stops with the reason.
    async fn failed_try(&self, id: i64, e: &Error) -> Result<(), Error> {
        let (msg, now) = (e.to_string(), store::now_ms());
        let after = after_failure(e);
        self.read(move |c| {
            use crate::store::rusqlite::OptionalExtension;
            let Some((attempts, since)): Option<(i64, Option<i64>)> =
                c.query_row("select attempts, failing_since from outbox where id = ?1 and status = 'sending'", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?
            else {
                return Ok(0);
            };
            let since = since.unwrap_or(now);
            match after {
                AfterFailure::WaitForConnection => c.execute(
                    "update outbox set status = 'pending', retry = 'offline', error = ?2, send_at = ?3, claimed_at = null where id = ?1 and status = 'sending'",
                    params![id, msg, now + OFFLINE_LOOK_MS],
                ),
                AfterFailure::TryLater => match next_try(attempts + 1, since, now) {
                    Some(at) => c.execute(
                        "update outbox set status = 'pending', retry = 'later', error = ?2, send_at = ?3, attempts = ?4, failing_since = ?5, claimed_at = null
                         where id = ?1 and status = 'sending'",
                        params![id, msg, at, attempts + 1, since],
                    ),
                    None => c.execute(
                        "update outbox set status = 'failed', retry = null, error = ?2, attempts = ?3 where id = ?1 and status = 'sending'",
                        params![id, format!("Brevduva tried for a day and gave up. The last try failed: {msg}"), attempts + 1],
                    ),
                },
                AfterFailure::Stop => c.execute("update outbox set status = 'failed', retry = null, error = ?2 where id = ?1 and status = 'sending'", params![id, msg]),
            }
        })
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    #[test]
    fn the_waits_grow_then_stay_at_half_an_hour() {
        let start = 1_000_000;
        let waits: Vec<i64> = (1..=7).map(|n| next_try(n, start, start).unwrap() - start).collect();
        assert_eq!(waits, [MIN, 2 * MIN, 5 * MIN, 10 * MIN, 30 * MIN, 30 * MIN, 30 * MIN]);
    }

    #[test]
    fn it_stops_after_a_day() {
        let start = 0;
        assert_eq!(next_try(40, start, 23 * 60 * MIN), Some(23 * 60 * MIN + 30 * MIN));
        assert_eq!(next_try(41, start, 23 * 60 * MIN + 31 * MIN), None);
        // from the first failure: the 1 + 2 + 5 + 10 + 30 minutes, then every half hour, about 50 tries in a day
        let (mut now, mut n) = (start, 0);
        while let Some(at) = next_try(n + 1, start, now) {
            now = at;
            n += 1;
        }
        assert!((48..=52).contains(&n), "{n} tries");
        assert!(now <= start + RETRY_FOR_MS);
    }

    #[tokio::test]
    async fn a_failed_try_waits_again_or_stops() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.read(|c| {
            c.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@x.test', 'h', 993, 'tls', 'u', 'p', 'h', 465, 'tls', 'u', 'p', 0);
                 insert into outbox (id, account_id, from_addr, to_addrs, subject, raw, send_at, status, created_at)
                   values (1, 'a', 'me@x.test', '[\"bo@x.test\"]', 'Hi', x'00', 0, 'sending', 0);",
            )
        })
        .await
        .unwrap();
        let sending = |core: &Core| {
            let core = core.clone();
            async move { core.read(|c| c.execute("update outbox set status = 'sending' where id = 1", [])).await.unwrap() }
        };
        let now = store::now_ms();
        // the server busy: tried again in a minute, counted
        core.failed_try(1, &Error::Refused(Refusal::Lost, "The outgoing mail server is busy.".into())).await.unwrap();
        let w = core.outbox().await.unwrap().remove(0);
        assert_eq!(
            (w.status.as_str(), w.retry.as_deref(), w.attempts, w.error.as_deref(), w.scheduled),
            ("pending", Some("later"), 1, Some("The outgoing mail server is busy."), false)
        );
        let at = chrono::DateTime::parse_from_rfc3339(&w.send_at).unwrap().timestamp_millis();
        assert!((now + MIN - 1000..=now + MIN + 5000).contains(&at), "{at}");
        // no network: waits for the connection, not counted
        sending(&core).await;
        core.failed_try(1, &Error::Refused(Refusal::Offline, "No network.".into())).await.unwrap();
        let w = core.outbox().await.unwrap().remove(0);
        assert_eq!((w.retry.as_deref(), w.attempts), (Some("offline"), 1));
        // a day of failing: given up
        sending(&core).await;
        core.read(|c| c.execute("update outbox set failing_since = 0 where id = 1", [])).await.unwrap();
        core.failed_try(1, &Error::Refused(Refusal::Lost, "Busy.".into())).await.unwrap();
        let w = core.outbox().await.unwrap().remove(0);
        assert_eq!((w.status.as_str(), w.retry), ("failed", None));
        assert!(w.error.unwrap().starts_with("Brevduva tried for a day"));
        // a refusal stops at once, with the reason
        sending(&core).await;
        core.failed_try(
            1,
            &Error::Refused(Refusal::Unavailable, "The server refused bo@x.test: no such address.".into()),
        )
        .await
        .unwrap();
        let w = core.outbox().await.unwrap().remove(0);
        assert_eq!(
            (w.status.as_str(), w.retry, w.error.as_deref()),
            ("failed", None, Some("The server refused bo@x.test: no such address."))
        );
    }

    #[test]
    fn failures_are_sorted() {
        let r = |why, m: &str| Error::Refused(why, m.into());
        assert_eq!(after_failure(&r(Refusal::Offline, "no network")), AfterFailure::WaitForConnection);
        assert_eq!(after_failure(&r(Refusal::Lost, "busy")), AfterFailure::TryLater);
        assert_eq!(
            after_failure(&r(Refusal::Unavailable, "The server refused bo@x: no such address.")),
            AfterFailure::Stop
        );
        assert_eq!(after_failure(&r(Refusal::NotFound, "no account")), AfterFailure::Stop);
        // a real refusal from the server, through the core's error
        let e = crate::compose::smtp_refused(crate::mail::smtp::refused(550, "5.1.1 <bo@x.test>: User unknown"));
        assert_eq!(after_failure(&e), AfterFailure::Stop);
        assert_eq!(
            e.to_string(),
            "The server refused bo@x.test: no such address. Check the address, then send it again."
        );
        assert_eq!(
            after_failure(&crate::compose::smtp_refused(crate::mail::smtp::refused(421, "try later"))),
            AfterFailure::TryLater
        );
        // lost once the message itself went: it may have been delivered, so it is never sent again by itself
        let maybe = crate::mail::smtp::SmtpError(
            format!("The connection was lost. {MAYBE_SENT}"),
            crate::mail::smtp::Failure::MaybeSent,
        );
        assert_eq!(after_failure(&crate::compose::smtp_refused(maybe)), AfterFailure::Stop);
    }

    type Took = std::sync::Arc<Mutex<Vec<Vec<String>>>>;

    /// A test SMTP server: the recipients of each message it took, in order, and each message's Date lines; a recipient
    /// in `refuse_once` is answered 451 (busy) the first time.
    async fn fake_smtp(refuse_once: &'static str) -> (u16, Took, Took) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (took, dates) = (std::sync::Arc::new(Mutex::new(Vec::new())), std::sync::Arc::new(Mutex::new(Vec::new())));
        let (t, d, refused) =
            (took.clone(), dates.clone(), std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
        tokio::spawn(async move {
            loop {
                let Ok((s, _)) = listener.accept().await else { return };
                let (t, d, refused) = (t.clone(), d.clone(), refused.clone());
                tokio::spawn(async move {
                    let (r, mut w) = s.into_split();
                    let mut r = BufReader::new(r);
                    let _ = w.write_all(b"220 test ESMTP\r\n").await;
                    let (mut rcpts, mut in_data, mut line, mut date) = (Vec::new(), false, String::new(), Vec::new());
                    while {
                        line.clear();
                        r.read_line(&mut line).await.unwrap_or(0) > 0
                    } {
                        if in_data {
                            if line.to_ascii_lowercase().starts_with("date:") {
                                date.push(line.trim_end().to_string());
                            }
                            if line == ".\r\n" {
                                in_data = false;
                                t.lock().unwrap().push(std::mem::take(&mut rcpts));
                                d.lock().unwrap().push(std::mem::take(&mut date));
                                let _ = w.write_all(b"250 queued\r\n").await;
                            }
                            continue;
                        }
                        let upper = line.to_uppercase();
                        let reply: &[u8] = if upper.starts_with("EHLO") {
                            b"250-test\r\n250 8BITMIME\r\n"
                        } else if upper.starts_with("RCPT") {
                            let a = line.split(['<', '>']).nth(1).unwrap_or("").to_string();
                            if a == refuse_once && !refused.swap(true, std::sync::atomic::Ordering::SeqCst) {
                                b"451 4.3.0 busy\r\n"
                            } else {
                                rcpts.push(a);
                                b"250 ok\r\n"
                            }
                        } else if upper.starts_with("DATA") {
                            in_data = true;
                            b"354 go on\r\n"
                        } else if upper.starts_with("QUIT") {
                            b"221 bye\r\n"
                        } else {
                            b"250 ok\r\n"
                        };
                        let _ = w.write_all(reply).await;
                    }
                });
            }
        });
        (port, took, dates)
    }

    /// A message that went but whose copy the mail server didn't save (the "failed to write whole buffer" report: the
    /// copy in Sent failed after the message was delivered) is sent: no error in the composer that would make the user
    /// send it again. The draft stays in Drafts as the copy, and a note says both.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_that_went_is_sent_even_when_its_copy_is_not_saved() {
        use crate::pool::tests::{SaveScript, saving_server};
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (smtp_port, took, _) = fake_smtp("").await;
        let (imap_port, imap, _) = saving_server(SaveScript { refuse_append: true, ..Default::default() }).await;
        let pw = core.secrets.seal("pw").unwrap();
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@x.test', '127.0.0.1', ?3, 'none', 'u', ?1, '127.0.0.1', ?2, 'none', 'u', ?1, 0)",
                params![pw, smtp_port, imap_port],
            )?;
            c.execute("insert into identities (id, account_id, name, email, is_default, created_at) values ('i', 'a', 'Me', 'me@x.test', 1, 0)", [])?;
            c.execute("insert into folders (account_id, path, name, special_use) values ('a', 'Sent', 'Sent', '\\Sent'), ('a', 'Drafts', 'Drafts', '\\Drafts')", [])
        })
        .await
        .unwrap();
        let mut events = core.events();
        let r = core
            .send("a", json!({ "to": ["bo@x.test"], "subject": "Report", "text": "Attached.", "draftUid": 7 }))
            .await
            .unwrap();
        assert_eq!(r, json!({ "ok": true }));
        assert_eq!(*took.lock().unwrap(), [vec!["bo@x.test".to_string()]]);
        let told = loop {
            match tokio::time::timeout(Duration::from_secs(5), events.recv()).await.expect("a note").unwrap() {
                Event::SentCopy { folder, saved, error, draft_kept, .. } => break (folder, saved, error, draft_kept),
                _ => continue,
            }
        };
        assert_eq!((told.0.as_str(), told.1, told.3), ("Sent", false, true));
        assert!(told.2.as_deref().is_some_and(|e| e.contains("internal error")), "{:?}", told.2);
        // the draft was not deleted: nothing but the copy was asked of the mail server
        let commands = imap.commands.lock().unwrap().clone();
        assert!(
            commands.iter().all(|c| [
                "AUTHENTICATE",
                "LOGIN",
                "ID",
                "CAPABILITY",
                "NOOP",
                "APPEND",
                "UNSELECT",
                "LOGOUT"
            ]
            .contains(&c.as_str())),
            "{commands:?}"
        );
        assert_eq!(commands.iter().filter(|c| *c == "APPEND").count(), 1, "{commands:?}");
    }

    #[test]
    fn a_failed_send_says_whether_it_went() {
        use crate::compose::{NOT_SENT, PARTLY_SENT, not_sent};
        let lost = || Error::Refused(Refusal::Lost, "The outgoing mail server could not be reached.".into());
        assert_eq!(
            not_sent(lost(), false).to_string(),
            format!("The outgoing mail server could not be reached. {NOT_SENT}")
        );
        assert_eq!(
            not_sent(lost(), true).to_string(),
            format!("The outgoing mail server could not be reached. {PARTLY_SENT}")
        );
        // in doubt already: said as it is
        let maybe = Error::Refused(Refusal::Unavailable, format!("The connection was lost. {MAYBE_SENT}"));
        assert_eq!(not_sent(maybe, false).to_string(), format!("The connection was lost. {MAYBE_SENT}"));
    }

    /// A message that waited (send later) goes with the Date of when it actually went, not of when it was written; a
    /// Bcc copy too.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_that_waited_is_dated_when_it_goes() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (port, took, dates) = fake_smtp("").await;
        let pw = core.secrets.seal("pw").unwrap();
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@x.test', '127.0.0.1', 993, 'tls', 'u', ?1, '127.0.0.1', ?2, 'none', 'u', ?1, 0)",
                params![pw, port],
            )
        })
        .await
        .unwrap();
        let raw = b"From: me@x.test\r\nTo: bo@x.test\r\nSubject: Hi\r\nDate: Wed, 01 Jan 2020 10:00:00\r\n +0000\r\n\r\nDate: in the text stays\r\n".to_vec();
        let p = Prepared {
            raw: raw.clone(),
            from: "me@x.test".into(),
            to: vec!["bo@x.test".into()],
            copies: vec![("cy@x.test".into(), raw)],
            message_id: String::new(),
        };
        core.queue_outbox("a", &p, "Hi", 0, None, None).await.unwrap();
        core.outbox_tick().await;
        for _ in 0..200 {
            if took.lock().unwrap().len() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let today = chrono::Utc::now().format("%d %b %Y").to_string();
        let dates = dates.lock().unwrap().clone();
        assert_eq!(dates.len(), 2, "{dates:?}");
        for d in dates {
            assert_eq!(d.len(), 2, "{d:?}");
            assert!(d[0].starts_with("Date: ") && d[0].contains(&today) && d[0].ends_with(" +0000"), "{d:?}");
            assert_eq!(d[1], "Date: in the text stays");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_try_after_a_failure_sends_only_what_did_not_go() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (port, took, _) = fake_smtp("dy@x.test").await;
        let pw = core.secrets.seal("pw").unwrap();
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@x.test', '127.0.0.1', 993, 'tls', 'u', ?1, '127.0.0.1', ?2, 'none', 'u', ?1, 0)",
                params![pw, port],
            )
        })
        .await
        .unwrap();
        let raw = b"From: me@x.test\r\nTo: bo@x.test\r\nSubject: Hi\r\n\r\nHello\r\n".to_vec();
        let p = Prepared {
            raw: raw.clone(),
            from: "me@x.test".into(),
            to: vec!["bo@x.test".into()],
            copies: vec![("cy@x.test".into(), raw.clone()), ("dy@x.test".into(), raw)],
            message_id: String::new(),
        };
        core.queue_outbox("a", &p, "Hi", 0, None, None).await.unwrap();
        let settled = async || {
            core.outbox_settled().await;
            for _ in 0..200 {
                let w = core.outbox().await.unwrap();
                if w.iter().all(|w| w.status != "sending") {
                    return w;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("still sending");
        };
        core.outbox_tick().await;
        // the main transaction and the first Bcc copy went, the second copy found the server busy: tried again later
        let w = settled().await;
        assert_eq!((w[0].status.as_str(), w[0].retry.as_deref()), ("pending", Some("later")), "{:?}", w[0].error);
        let one = |a: &str| vec![a.to_string()];
        assert_eq!(*took.lock().unwrap(), [one("bo@x.test"), one("cy@x.test")]);
        core.read(|c| c.execute("update outbox set send_at = 0", [])).await.unwrap();
        core.outbox_tick().await;
        // the next try sends only the copy that didn't go
        assert!(settled().await.is_empty());
        assert_eq!(*took.lock().unwrap(), [one("bo@x.test"), one("cy@x.test"), one("dy@x.test")]);
    }

    /// The main transaction went but that could not be noted: a busy server for a Bcc copy afterwards doesn't bring a
    /// try that would send the message to everyone again. It stops, saying it may have been delivered.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_part_that_went_unnoted_is_not_sent_again() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (port, took, _) = fake_smtp("cy@x.test").await;
        let pw = core.secrets.seal("pw").unwrap();
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@x.test', '127.0.0.1', 993, 'tls', 'u', ?1, '127.0.0.1', ?2, 'none', 'u', ?1, 0)",
                params![pw, port],
            )?;
            // the database refuses to note it
            c.execute_batch("create temp trigger no_main_sent before update of main_sent on outbox begin select raise(abort, 'disk full'); end;")
        })
        .await
        .unwrap();
        let raw = b"From: me@x.test\r\nTo: bo@x.test\r\nSubject: Hi\r\n\r\nHello\r\n".to_vec();
        let p = Prepared {
            raw: raw.clone(),
            from: "me@x.test".into(),
            to: vec!["bo@x.test".into()],
            copies: vec![("cy@x.test".into(), raw)],
            message_id: String::new(),
        };
        core.queue_outbox("a", &p, "Hi", 0, None, None).await.unwrap();
        let settled = async || {
            core.outbox_settled().await;
            for _ in 0..200 {
                let w = core.outbox().await.unwrap();
                if w.iter().all(|w| w.status != "sending") {
                    return w;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("still sending");
        };
        core.outbox_tick().await;
        let w = settled().await;
        assert_eq!((w[0].status.as_str(), w[0].retry.as_deref()), ("failed", None), "{:?}", w[0].error);
        let error = w[0].error.clone().unwrap_or_default();
        assert!(error.contains(PART_WENT) && error.ends_with(MAYBE_SENT), "{error}");
        core.read(|c| c.execute("update outbox set send_at = 0", [])).await.unwrap();
        core.outbox_tick().await;
        settled().await;
        assert_eq!(*took.lock().unwrap(), [vec!["bo@x.test".to_string()]]);
    }
}

/// The outbox end to end: a queued message from its row to the SMTP server and its copy to Sent, against the test
/// servers (testkit.rs).
#[cfg(test)]
mod end_to_end {
    use super::*;
    use crate::mail::fake_smtp::Reply;
    use crate::testkit::{Kit, ME, kit};

    const RAW: &[u8] = b"From: me@example.test\r\nTo: bo@example.test\r\nSubject: Minutes\r\nMessage-ID: <minutes@example.test>\r\n\r\nAttached.\r\n";

    /// An account with its folders listed, and a draft of the message in Drafts (UID 1).
    async fn ready() -> Kit {
        let k = kit().await;
        k.imap.deliver("Drafts", RAW, &["\\Draft", "\\Seen"]);
        k.core.sync_account("a").await.unwrap();
        k.core.sync_folder(&k.folder("Drafts").await.to_string()).await.unwrap();
        k
    }

    fn prepared(to: &[&str]) -> Prepared {
        Prepared {
            raw: RAW.to_vec(),
            from: ME.into(),
            to: to.iter().map(|s| s.to_string()).collect(),
            copies: Vec::new(),
            message_id: String::new(),
        }
    }

    async fn queue(k: &Kit, to: &[&str], send_at: i64) -> String {
        k.core.queue_outbox("a", &prepared(to), "Minutes", send_at, Some(1), None).await.unwrap().0
    }

    /// One run of the outbox, waited for until each delivery it started is over (not only marked sent).
    async fn tick(k: &Kit) {
        k.core.outbox_tick().await;
        k.core.outbox_settled().await;
    }

    async fn status(k: &Kit, id: &str) -> (String, Option<String>, Option<String>, i64) {
        let id: i64 = id.parse().unwrap();
        k.with(move |c| {
            c.query_row("select status, retry, error, attempts from outbox where id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
        })
        .await
    }

    /// A queued message goes once: to its envelope's recipients as written, with its copy in Sent (read) and its
    /// draft removed. It is not listed as waiting any more, its content isn't kept, and later runs don't send it again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_message_is_sent_once() {
        let k = ready().await;
        let id = queue(&k, &["bo@example.test", "hidden@example.test"], 0).await;
        assert_eq!(k.core.outbox().await.unwrap().len(), 1);
        tick(&k).await;
        let taken = k.smtp.taken();
        assert_eq!(taken.len(), 1);
        assert_eq!(
            (taken[0].from.as_str(), taken[0].to.clone()),
            (ME, vec!["bo@example.test".to_string(), "hidden@example.test".into()])
        );
        let body = String::from_utf8_lossy(&taken[0].data).into_owned();
        assert!(body.contains("Subject: Minutes") && body.contains("Attached."), "{body}");
        assert_eq!(status(&k, &id).await.0, "sent");
        assert_eq!(k.number("select count(*) from outbox where raw is not null").await, 0);
        assert!(k.core.outbox().await.unwrap().is_empty());
        let sent = k.imap.messages("Sent");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].flags, ["\\Seen"]);
        assert!(String::from_utf8_lossy(&sent[0].raw).contains("Subject: Minutes"));
        assert!(k.imap.uids("Drafts").is_empty());
        for _ in 0..3 {
            k.sql("update outbox set send_at = 0").await;
            tick(&k).await;
        }
        assert_eq!(k.smtp.taken().len(), 1);
    }

    /// A message waits its turn: nothing goes before it's due, and Undo send before then means it never goes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_cancelled_while_it_waits_never_goes() {
        let k = ready().await;
        let id = queue(&k, &["bo@example.test"], store::now_ms() + 3_600_000).await;
        tick(&k).await;
        assert_eq!(status(&k, &id).await.0, "pending");
        assert_eq!(k.core.cancel_outbox(&id).await.unwrap(), json!({ "cancelled": true }));
        assert!(matches!(k.core.cancel_outbox(&id).await, Err(Error::Refused(Refusal::Conflict, _))));
        k.sql("update outbox set send_at = 0").await;
        tick(&k).await;
        assert!(k.smtp.taken().is_empty() && k.smtp.connections() == 0);
        assert!(k.core.outbox().await.unwrap().is_empty());
        // Send now on a sent or cancelled message: nothing to do
        assert!(matches!(k.core.send_outbox_now(&id).await, Err(Error::Refused(Refusal::Conflict, _))));
    }

    /// A recipient the server refuses stops the message at once, with the reason; it is not tried again by itself,
    /// and nothing went to anyone. "Send now" tries it once more, as asked.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_recipient_stops_the_message() {
        let k = ready().await;
        k.smtp.on(
            "RCPT nobody@example.test",
            Reply::Say("550 5.1.1 <nobody@example.test>: Recipient address rejected: User unknown".into()),
        );
        let id = queue(&k, &["bo@example.test", "nobody@example.test"], 0).await;
        tick(&k).await;
        let (st, retry, error, _) = status(&k, &id).await;
        assert_eq!((st.as_str(), retry), ("failed", None));
        assert!(error.as_deref().unwrap_or("").contains("nobody@example.test: no such address"), "{error:?}");
        assert!(k.smtp.taken().is_empty());
        let connections = k.smtp.connections();
        k.sql("update outbox set send_at = 0").await;
        tick(&k).await;
        assert_eq!(k.smtp.connections(), connections);
        // nothing went: no copy in Sent, the draft stays
        assert!(k.imap.messages("Sent").is_empty());
        assert_eq!(k.imap.uids("Drafts"), [1]);
        k.core.send_outbox_now(&id).await.unwrap();
        tick(&k).await;
        assert_eq!(k.smtp.connections(), connections + 1);
        assert_eq!(status(&k, &id).await.0, "failed");
    }

    /// The server hangs up after the whole message went, before saying it took it: it may have been delivered, so it
    /// is stopped with that said, and never sent again by itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hang_up_after_the_message_went_is_never_sent_again_by_itself() {
        let k = ready().await;
        k.smtp.once(".", Reply::HangUp);
        let id = queue(&k, &["bo@example.test"], 0).await;
        tick(&k).await;
        let (st, retry, error, _) = status(&k, &id).await;
        assert_eq!((st.as_str(), retry), ("failed", None));
        assert!(error.unwrap_or_default().ends_with(MAYBE_SENT));
        for _ in 0..3 {
            k.sql("update outbox set send_at = 0").await;
            tick(&k).await;
        }
        assert_eq!(k.smtp.commands().iter().filter(|c| *c == ".").count(), 1);
    }

    /// The server hangs up before the message went: nothing was delivered, so it is tried again later (counted), and
    /// the next try sends it once.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hang_up_before_the_message_went_is_tried_again_and_sent_once() {
        let k = ready().await;
        k.smtp.once("RCPT", Reply::HangUp);
        let id = queue(&k, &["bo@example.test"], 0).await;
        tick(&k).await;
        let (st, retry, _, attempts) = status(&k, &id).await;
        assert_eq!((st.as_str(), retry.as_deref(), attempts), ("pending", Some("later"), 1));
        // not before its time
        tick(&k).await;
        assert!(k.smtp.taken().is_empty());
        k.sql("update outbox set send_at = 0").await;
        tick(&k).await;
        assert_eq!(status(&k, &id).await.0, "sent");
        assert_eq!(k.smtp.taken().len(), 1);
        k.sql("update outbox set send_at = 0").await;
        tick(&k).await;
        assert_eq!(k.smtp.taken().len(), 1);
        assert_eq!(k.imap.messages("Sent").len(), 1);
    }

    /// The message went but its copy couldn't be saved in Sent: it counts as sent (never sent again), the draft is
    /// kept as the copy, and a note says so.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_whose_copy_failed_is_still_sent() {
        let k = ready().await;
        k.imap.refuse_next("APPEND", "[SERVERBUG] internal error");
        let mut events = k.core.events();
        let id = queue(&k, &["bo@example.test"], 0).await;
        tick(&k).await;
        assert_eq!(status(&k, &id).await.0, "sent");
        assert_eq!(k.smtp.taken().len(), 1);
        assert!(k.imap.messages("Sent").is_empty());
        assert_eq!(k.imap.uids("Drafts"), [1]);
        let note = loop {
            match events.try_recv().expect("a note about the copy") {
                Event::SentCopy { folder, saved, draft_kept, error, .. } => break (folder, saved, draft_kept, error),
                _ => continue,
            }
        };
        assert_eq!((note.0.as_str(), note.1, note.2), ("Sent", false, true));
        assert!(note.3.unwrap_or_default().contains("internal error"));
        k.sql("update outbox set send_at = 0").await;
        tick(&k).await;
        assert_eq!(k.smtp.taken().len(), 1);
    }

    /// The outgoing server can't be reached (nothing listens): a failure that may pass, tried again later and
    /// counted, then sent once it's back.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_server_that_cannot_be_reached_is_tried_again_later() {
        let k = ready().await;
        let port = crate::testkit::dead_port().await;
        k.with(move |c| c.execute("update accounts set smtp_port = ?1", [port])).await;
        let id = queue(&k, &["bo@example.test"], 0).await;
        tick(&k).await;
        let (st, retry, error, attempts) = status(&k, &id).await;
        assert_eq!((st.as_str(), retry.as_deref(), attempts), ("pending", Some("later"), 1), "{error:?}");
        let smtp_port = k.smtp.port;
        k.with(move |c| c.execute("update accounts set smtp_port = ?1", [smtp_port])).await;
        k.sql("update outbox set send_at = 0").await;
        tick(&k).await;
        assert_eq!(status(&k, &id).await.0, "sent");
        assert_eq!(k.smtp.taken().len(), 1);
    }

    /// A message still "sending" that no run holds was being sent when the app stopped: it may have gone, so it is
    /// marked failed with that said, never sent again by itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_send_interrupted_by_a_stop_is_not_sent_again() {
        let k = ready().await;
        let id = queue(&k, &["bo@example.test"], 0).await;
        k.sql("update outbox set status = 'sending', claimed_at = 0").await;
        tick(&k).await;
        let (st, _, error, _) = status(&k, &id).await;
        assert_eq!(st, "failed");
        assert!(error.unwrap_or_default().starts_with("Sending was interrupted."));
        assert_eq!(k.smtp.connections(), 0);
        k.core.remove_outbox(&id).await.unwrap();
        assert!(k.core.outbox().await.unwrap().is_empty());
    }

    /// An account sends one message at a time, oldest first: the next goes in a later run.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_account_sends_one_message_at_a_time_oldest_first() {
        let k = ready().await;
        let first = k.core.queue_outbox("a", &prepared(&["one@example.test"]), "One", 0, None, None).await.unwrap().0;
        let second = k.core.queue_outbox("a", &prepared(&["two@example.test"]), "Two", 0, None, None).await.unwrap().0;
        tick(&k).await;
        assert_eq!((status(&k, &first).await.0.as_str(), status(&k, &second).await.0.as_str()), ("sent", "pending"));
        tick(&k).await;
        assert_eq!(status(&k, &second).await.0, "sent");
        let to: Vec<Vec<String>> = k.smtp.taken().into_iter().map(|t| t.to).collect();
        assert_eq!(to, [vec!["one@example.test".to_string()], vec!["two@example.test".to_string()]]);
    }
}
