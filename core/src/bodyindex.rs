//! An optional local index of message text (NCMail's bodyindex.ts), so search looks inside messages without asking
//! the server:
//!  - off by default; turned on per account (it downloads every message once), and off again deletes it
//!  - read only: messages are fetched without marking them read
//!  - newest first, folder by folder, in small batches with pauses; Junk and Trash are left out
//!  - kept in SQLite's FTS5 (`message_text`), tokens as written, no stemming: it works for any language

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::mail::body;
use crate::search::IndexInfo;
use crate::store::rusqlite::{OptionalExtension, params};
use crate::threads::READABLE;
use crate::{Core, Error, Issue, Refusal};

const BATCH: i64 = 50;
/// Bigger messages aren't downloaded for the index.
const MAX_FETCH_BYTES: i64 = 15 * 1024 * 1024;
/// The most one FETCH asks for, by the sizes the mirror knows: a batch of big messages is fetched in several goes
/// (each answer is held in memory whole), always at least one message a go.
const MAX_FETCH_BATCH_BYTES: i64 = 25 * 1024 * 1024;
const MAX_TEXT_CHARS: usize = 200_000;
/// A run stops after a while; the next tick goes on.
const SLICE: Duration = Duration::from_secs(5 * 60);
const PAUSE: Duration = Duration::from_millis(150);
const COUNTS_TTL: Duration = Duration::from_secs(30);
pub(crate) const TICK: Duration = Duration::from_secs(30);

fn scope() -> String {
    format!("f.selectable and (f.special_use is null or f.special_use not in ('\\Trash', '\\Junk')) and {READABLE}")
}

#[derive(Default)]
pub(crate) struct Indexer {
    running: Mutex<HashSet<String>>,
    /// account -> (when, total, indexed), kept a while: counting reads every message of the account
    counted: Mutex<HashMap<String, (Instant, i64, i64)>>,
    /// bumped on every change, so a count that raced with one isn't kept
    generation: Mutex<HashMap<String, u64>>,
}

/// What `GET /api/accounts/:id/index` answers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct IndexStatus {
    pub enabled: bool,
    pub total: i64,
    pub indexed: i64,
    pub running: bool,
}

impl Core {
    pub(crate) fn forget_index_counts(&self, account_id: &str) {
        self.index.counted.lock().unwrap_or_else(|p| p.into_inner()).remove(account_id);
        *self.index.generation.lock().unwrap_or_else(|p| p.into_inner()).entry(account_id.to_string()).or_default() +=
            1;
    }

    /// How much of an account is indexed: (total, indexed).
    async fn index_counts(&self, account_id: &str) -> Result<(i64, i64), Error> {
        if let Some((at, t, i)) = self.index.counted.lock().unwrap_or_else(|p| p.into_inner()).get(account_id)
            && at.elapsed() < COUNTS_TTL
        {
            return Ok((*t, *i));
        }
        let generation = self.index.generation.lock().unwrap_or_else(|p| p.into_inner()).get(account_id).copied();
        let id = account_id.to_string();
        let (total, indexed): (i64, i64) = self
            .read(move |c| {
                c.query_row(
                    &format!(
                        "select count(*), count(t.rowid) from messages m join folders f on f.id = m.folder_id
                         left join message_text t on t.rowid = m.id where f.account_id = ?1 and {}",
                        scope()
                    ),
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
            })
            .await?;
        if self.index.generation.lock().unwrap_or_else(|p| p.into_inner()).get(account_id).copied() == generation {
            self.index
                .counted
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(account_id.to_string(), (Instant::now(), total, indexed));
        }
        Ok((total, indexed))
    }

    async fn index_enabled(&self, account_id: &str) -> Result<Option<bool>, Error> {
        let id = account_id.to_string();
        self.read(move |c| {
            c.query_row("select index_bodies from accounts where id = ?1", [&id], |r| r.get::<_, bool>(0)).optional()
        })
        .await
    }

    /// The index part of a search answer.
    pub(crate) async fn index_info(&self, account_id: &str) -> Result<IndexInfo, Error> {
        if self.index_enabled(account_id).await? != Some(true) {
            return Ok(IndexInfo::Off { enabled: false, indexed: 0, total: 0 });
        }
        let (total, indexed) = self.index_counts(account_id).await?;
        Ok(IndexInfo::On { enabled: true, total, indexed })
    }

    fn index_running(&self, account_id: &str) -> bool {
        self.index.running.lock().unwrap_or_else(|p| p.into_inner()).contains(account_id)
    }

    pub async fn index_status(&self, account_id: &str) -> Result<IndexStatus, Error> {
        let Some(enabled) = self.index_enabled(account_id).await? else {
            return Err(Error::Refused(Refusal::NotFound, "Account not found".into()));
        };
        let (total, indexed) = self.index_counts(account_id).await?;
        Ok(IndexStatus { enabled, total, indexed, running: self.index_running(account_id) })
    }

    /// Turns the index on (it starts filling) or off (it is deleted; turning it on again rebuilds it).
    pub async fn set_index(&self, account_id: &str, input: Value) -> Result<IndexStatus, Error> {
        let enabled = match input.get("enabled") {
            Some(Value::Bool(b)) => *b,
            other => {
                let message = match other {
                    None => "Required".to_string(),
                    Some(v) => format!("Expected boolean, received {}", crate::reading::js_type(v)),
                };
                return Err(Error::Invalid(vec![Issue { path: vec!["enabled".into()], message }]));
            }
        };
        let id = account_id.to_string();
        let changed = self
            .read(move |c| c.execute("update accounts set index_bodies = ?2 where id = ?1", params![id, enabled]))
            .await?;
        if changed == 0 {
            return Err(Error::Refused(Refusal::NotFound, "Account not found".into()));
        }
        if enabled {
            self.kick_indexer(account_id);
        } else {
            let id = account_id.to_string();
            self.read(move |c| {
                c.execute(
                    "delete from message_text where rowid in (select m.id from messages m join folders f on f.id = m.folder_id where f.account_id = ?1)",
                    [&id],
                )
            })
            .await?;
        }
        self.forget_index_counts(account_id);
        let (total, indexed) = self.index_counts(account_id).await?;
        Ok(IndexStatus { enabled, total, indexed, running: self.index_running(account_id) })
    }

    /// Starts indexing an account if it's on and has work left. Safe to call often.
    pub(crate) fn kick_indexer(&self, account_id: &str) {
        if !self.index.running.lock().unwrap_or_else(|p| p.into_inner()).insert(account_id.to_string()) {
            return;
        }
        let (core, id) = (self.clone(), account_id.to_string());
        tokio::spawn(async move {
            let run = async {
                if core.index_enabled(&id).await? != Some(true) {
                    return Ok(());
                }
                let (total, indexed) = core.index_counts(&id).await?;
                if indexed >= total {
                    return Ok(());
                }
                core.run_index(&id).await
            };
            if let Err(e) = run.await {
                crate::note!("body indexing failed: {e}");
            }
            core.index.running.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
        });
    }

    /// Every account with the index on, every half minute (from the background cycle).
    pub(crate) async fn index_tick(&self) {
        let Ok(ids) = self
            .read(|c| {
                let mut q = c.prepare("select id from accounts where index_bodies")?;
                q.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()
            })
            .await
        else {
            return;
        };
        for id in ids {
            self.kick_indexer(&id);
        }
    }

    /// Stores one message's text, but only while its account still has the index on (in one statement, so a batch
    /// running when the index was turned off writes nothing after the delete).
    async fn put_text(&self, message_id: i64, text: String) -> Result<(), Error> {
        let clipped: String = text.chars().take(MAX_TEXT_CHARS).filter(|c| *c != '\0').collect();
        self.read(move |c| {
            let tx = c.transaction()?;
            tx.execute("delete from message_text where rowid = ?1", [message_id])?;
            tx.execute(
                "insert into message_text (rowid, text) select m.id, ?2 from messages m join folders f on f.id = m.folder_id
                 join accounts a on a.id = f.account_id where m.id = ?1 and a.index_bodies",
                params![message_id, clipped],
            )?;
            tx.commit()
        })
        .await
    }

    async fn run_index(&self, account_id: &str) -> Result<(), Error> {
        let (imap, _) = self.account_servers(account_id).await?;
        let id = account_id.to_string();
        let folders: Vec<(i64, String, Option<i64>)> = self
            .read(move |c| {
                let mut q = c.prepare(&format!(
                    "select f.id, f.path, f.uidvalidity from folders f where f.account_id = ?1 and {}
                     order by coalesce(f.special_use, '') = '\\Inbox' desc, f.name",
                    scope()
                ))?;
                q.query_map([&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect()
            })
            .await?;
        let started = Instant::now();
        let mut s = self.imap_session(&imap).await.map_err(crate::sync::refused)?;
        let result = async {
            for (fid, path, kept) in folders {
                let mut cursor: Option<(i64, i64)> = None;
                loop {
                    if started.elapsed() > SLICE || self.index_enabled(account_id).await? != Some(true) {
                        return Ok(());
                    }
                    let rows: Vec<(i64, u32, i64, i64)> = self
                        .read(move |c| {
                            let mut q = c.prepare(
                                "select m.id, m.uid, m.size, m.date from messages m
                                 where m.folder_id = ?1 and (?2 is null or (m.date, m.id) < (?2, ?3))
                                   and not exists (select 1 from message_text t where t.rowid = m.id)
                                 order by m.date desc, m.id desc limit ?4",
                            )?;
                            q.query_map(params![fid, cursor.map(|c| c.0), cursor.map(|c| c.1), BATCH], |r| {
                                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                            })?
                            .collect()
                        })
                        .await?;
                    let Some(last) = rows.last() else { break };
                    cursor = Some((last.3, last.0));
                    for r in rows.iter().filter(|r| r.2 > MAX_FETCH_BYTES) {
                        self.put_text(r.0, String::new()).await?;
                    }
                    let small: Vec<&(i64, u32, i64, i64)> = rows.iter().filter(|r| r.2 <= MAX_FETCH_BYTES).collect();
                    if !small.is_empty() {
                        // the rows' UIDs are the mirror's: a renumbered folder waits for its sync (which empties the mirror)
                        match s.examine_kept(&path, crate::sync::kept_uidvalidity(kept)).await {
                            Err(crate::mail::imap::ImapError::UidsChanged(_)) => {
                                self.sync_soon(fid);
                                break;
                            }
                            r => r.map_err(crate::sync::refused)?,
                        };
                        for part in fetch_groups(&small) {
                            let uids: Vec<u32> = part.iter().map(|r| r.1).collect();
                            let mut got: HashMap<u32, Vec<u8>> =
                                s.fetch_raws(&uids).await.map_err(crate::sync::refused)?.into_iter().collect();
                            for r in part {
                                // gone from the server since the last sync, too big after all, or unreadable: done, with nothing
                                let text = match got.remove(&r.1) {
                                    Some(raw) if raw.len() as i64 <= MAX_FETCH_BYTES => {
                                        crate::blocking(move || text_of(&raw)).await?
                                    }
                                    _ => String::new(),
                                };
                                self.put_text(r.0, text).await?;
                            }
                        }
                    }
                    self.forget_index_counts(account_id);
                    tokio::time::sleep(PAUSE).await;
                }
            }
            Ok::<(), Error>(())
        }
        .await;
        self.imap_done(&imap, s).await;
        result
    }
}

/// A batch (id, uid, size, date) in groups for one FETCH each: as many as fit in [`MAX_FETCH_BATCH_BYTES`] by size,
/// in order, and at least one each.
fn fetch_groups<'a>(rows: &[&'a (i64, u32, i64, i64)]) -> Vec<Vec<&'a (i64, u32, i64, i64)>> {
    let mut out: Vec<Vec<&(i64, u32, i64, i64)>> = Vec::new();
    let mut total = 0;
    for &r in rows {
        let size = r.2.max(0);
        match out.last_mut() {
            Some(group) if total + size <= MAX_FETCH_BATCH_BYTES => {
                group.push(r);
                total += size;
            }
            _ => {
                out.push(vec![r]);
                total = size;
            }
        }
    }
    out
}

/// A message's text for the index: its text (or its HTML as text) and its attachments' names.
fn text_of(raw: &[u8]) -> String {
    let b = body::parse(raw);
    let text = b.text.trim();
    let text =
        if text.is_empty() { b.html.as_deref().map(body::html_to_text).unwrap_or_default() } else { text.to_string() };
    let names: Vec<&str> = b
        .attachments
        .iter()
        .filter(|a| a.filename != body::given_name(&a.content_type, a.idx)) // a name the app made up is not in the message
        .map(|a| a.filename.as_str())
        .collect();
    format!("{text} {}", names.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_messages_are_fetched_a_few_at_a_time() {
        const MB: i64 = 1024 * 1024;
        let rows: Vec<(i64, u32, i64, i64)> = (0..50).map(|i| (i, i as u32, 14 * MB, 0)).collect();
        let refs: Vec<&(i64, u32, i64, i64)> = rows.iter().collect();
        let groups = fetch_groups(&refs);
        // 50 messages of 14 MB: one a go (two would be over 25 MB), every one of them, in order
        assert_eq!(groups.len(), 50);
        assert!(groups.iter().all(|g| g.iter().map(|r| r.2).sum::<i64>() <= MAX_FETCH_BATCH_BYTES || g.len() == 1));
        assert_eq!(groups.concat().iter().map(|r| r.0).collect::<Vec<_>>(), (0..50).collect::<Vec<_>>());
        // small ones go together; one bigger than the limit still goes, on its own
        let rows = [
            (1, 1, 10 * MB, 0),
            (2, 2, 10 * MB, 0),
            (3, 3, 10 * MB, 0),
            (4, 4, 40 * MB, 0),
            (5, 5, 1000, 0),
            (6, 6, -1, 0),
        ];
        let refs: Vec<&(i64, u32, i64, i64)> = rows.iter().collect();
        let ids: Vec<Vec<i64>> = fetch_groups(&refs).iter().map(|g| g.iter().map(|r| r.0).collect()).collect();
        assert_eq!(ids, vec![vec![1, 2], vec![3], vec![4], vec![5, 6]]);
    }
}
