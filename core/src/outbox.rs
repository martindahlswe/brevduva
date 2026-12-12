//! The outbox (NCMail's outbox.ts): messages wait a few seconds before they go, which is what makes "Undo send" possible
//! and safe, or until a set time (send later). The finished message is stored, sealed for its account, so quitting the
//! app can't lose it or stop it from going.
//!  - each account sends one message at a time, so a slow server only holds up its own account; 8 at most in all
//!  - one attempt has two minutes; a message still "sending" after five minutes was being sent by a run that stopped,
//!    and is never sent again by itself: it is marked failed, with a word to check Sent first
//!  - what failed stays listed until it's removed, so a failure is never silent

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use serde_json::{Value, json};

use crate::compose::Prepared;
use crate::store::rusqlite::params;
use crate::{Core, Error, Event, Refusal, store};

/// Messages that may wait at the same time (undo window and send later together), `BREVDUVA_OUTBOX_MAX`.
fn max_queued() -> i64 {
    std::env::var("BREVDUVA_OUTBOX_MAX").ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(100)
}
const MAX_IN_FLIGHT: usize = 8;
const SEND_DEADLINE: Duration = Duration::from_secs(120);
const STALE_SENDING_MS: i64 = 5 * 60_000;
const MAYBE_SENT: &str = "It may have been delivered: check Sent before sending it again.";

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
}

pub(crate) fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// A claimed row: id, account, from, to (JSON), sealed raw, copies, draft uid.
type Claimed = (i64, String, String, String, Option<Vec<u8>>, Option<String>, Option<i64>);

struct Row {
    id: i64,
    account_id: String,
    from: String,
    to: Vec<String>,
    raw: Vec<u8>,
    copies: Option<String>,
    draft_uid: Option<u32>,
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
        let (a, from, to, subject) = (account_id.to_string(), p.from.clone(), serde_json::to_string(&p.to).unwrap_or_default(), subject.to_string());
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
                "select id, account_id, subject, to_addrs, send_at, status, error, send_at - created_at > 120000 from outbox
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
        let Some(account) = account else { return Err(Error::Refused(Refusal::Conflict, "It has already been sent".into())) };
        self.publish(Event::Outbox { account_id: account });
        Ok(json!({ "cancelled": true }))
    }

    /// Sends a waiting message now (skips the rest of its wait).
    pub async fn send_outbox_now(&self, id: &str) -> Result<Value, Error> {
        let id = id.parse::<i64>().unwrap_or(-1);
        let now = store::now_ms();
        self.read(move |c| c.execute("update outbox set send_at = ?2 where id = ?1 and status = 'pending'", params![id, now])).await?;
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

    async fn process_due(&self) -> Result<(), Error> {
        let now = store::now_ms();
        let in_flight: Vec<String> = self.outbox.in_flight.lock().unwrap_or_else(|p| p.into_inner()).iter().cloned().collect();
        // a row still 'sending' that no delivery of this run holds was being sent by one that stopped
        let held = serde_json::to_string(&in_flight).unwrap_or_default();
        let stale = format!("Sending was interrupted. {MAYBE_SENT}");
        self.read(move |c| {
            c.execute(
                "update outbox set status = 'failed', error = ?1 where status = 'sending'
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
                             returning id, account_id, from_addr, to_addrs, raw, copies, draft_uid",
                            params![id, now],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
                        )?);
                    }
                    tx.commit()?;
                    Ok(out)
                })
                .await?;
            for (id, account_id, from, to, raw, copies, draft_uid) in rows {
                self.outbox.in_flight.lock().unwrap_or_else(|p| p.into_inner()).insert(account_id.clone());
                let raw = raw.and_then(|r| self.secrets.open_for("outbox", &r, &account_id).ok()).unwrap_or_default();
                let row = Row { id, account_id, from, to: serde_json::from_str(&to).unwrap_or_default(), raw, copies, draft_uid: draft_uid.map(|u| u as u32) };
                let core = self.clone();
                tokio::spawn(async move { core.deliver_row(row).await });
            }
        }
        let hour_ago = now - 3_600_000;
        self.read(move |c| c.execute("delete from outbox where status in ('sent', 'cancelled') and created_at < ?1", [hour_ago])).await?;
        Ok(())
    }

    async fn deliver_row(&self, r: Row) {
        let delivered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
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
            let p = Prepared { raw: r.raw.clone(), from: r.from.clone(), to: r.to.clone(), copies, message_id: String::new() };
            let (id, account, draft) = (r.id, r.account_id.clone(), r.draft_uid);
            let flag = delivered.clone();
            self.deliver(&r.account_id, &p, async || {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                self.read(move |c| c.execute("update outbox set status = 'sent', raw = null, copies = null where id = ?1 and status = 'sending'", [id])).await?;
                self.follow_up_sent(id).await;
                if let Some(uid) = draft
                    && let Err(e) = self.delete_draft(&account, uid).await
                {
                    crate::note!("could not remove sent draft: {e}");
                }
                Ok(())
            })
            .await
        };
        let result = match tokio::time::timeout(SEND_DEADLINE, attempt).await {
            Ok(r) => r,
            Err(_) => Err(Error::Refused(Refusal::Unavailable, format!("Sending took too long. {MAYBE_SENT}"))),
        };
        if let Err(e) = result {
            if delivered.load(std::sync::atomic::Ordering::SeqCst) {
                crate::note!("queued message {} was sent, but the copy in Sent was not saved: {e}", r.id);
            } else {
                crate::note!("queued message {} could not be sent: {e}", r.id);
                let (id, msg) = (r.id, e.to_string());
                if let Err(e2) = self.read(move |c| c.execute("update outbox set status = 'failed', error = ?2 where id = ?1 and status = 'sending'", params![id, msg])).await {
                    crate::note!("could not mark queued message as failed: {e2}");
                }
            }
        }
        self.outbox.in_flight.lock().unwrap_or_else(|p| p.into_inner()).remove(&r.account_id);
        self.publish(Event::Outbox { account_id: r.account_id });
    }
}
