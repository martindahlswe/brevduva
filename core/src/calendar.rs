//! The calendar view (NCMail's calendar part of dav/routes.ts).
//!  - every shown calendar is copied here (only objects whose ETag changed are fetched), so the view opens at once and
//!    keeps working offline; the copy is brought up to date every few minutes and when the view asks for a range
//!  - changes go straight to the server with the ETag they were made on, so a change made meanwhile in another app is
//!    never overwritten; when the server can't be reached they're made on the copy and queued (`pending_dav_changes`),
//!    sent before the calendar's next sync
//!  - repeating events are expanded by the iCalendar engine in `brevduva-dav`, a port of the one NCMail uses (ical.js)

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::changes::{offline_changes, offline_wait};
use crate::compose::In;
use crate::contacts::{Col, b64, dav_refused, inside, name_in, refuse, text, unb64};
use crate::dav::client::{self, Creds, DavError};
use crate::dav::events::{self, Budget, EventFields};
use crate::dav::ical::IcalError;
use crate::store::rusqlite::{OptionalExtension, params};
use crate::{Core, Error, Refusal, store};

const CALENDAR_TYPE: &str = "text/calendar; charset=utf-8";
/// Objects asked for in one calendar-multiget.
const BATCH: usize = 50;
/// A copy younger than this is shown as it is.
const FRESH_MS: i64 = 60_000;
/// How long the view waits for a copy to be brought up to date (one never made is waited for).
const VIEW_WAIT: Duration = Duration::from_secs(4);
const DAY_MS: i64 = 86_400_000;

/// One sync of a calendar at a time: a second ask waits for the one running.
#[derive(Default)]
pub(crate) struct CalSyncs {
    running: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// A refusal from the iCalendar engine: 400 and 404 with their words, anything else is the engine failing (500).
pub(crate) fn ical_refused(e: IcalError) -> Error {
    match e.status {
        400 => refuse(Refusal::BadInput, &e.message),
        403 => refuse(Refusal::Forbidden, &e.message),
        404 => refuse(Refusal::NotFound, &e.message),
        _ => Error::Stopped(format!("calendar data: {}", e.message)),
    }
}

/// The server isn't there (as NCMail's unreachable(): could not connect, or the wait for an answer ran out).
fn dav_unreachable(e: &DavError) -> bool {
    e.unreachable && (e.message.starts_with("Could not reach") || e.message == WAITED)
}

const WAITED: &str = "The server did not answer in time";

/// Waits for the server only so long (offline changes on); past that it counts as not there.
async fn within_wait<T>(work: impl std::future::Future<Output = Result<T, DavError>>) -> Result<T, DavError> {
    if !offline_changes() {
        return work.await;
    }
    match tokio::time::timeout(offline_wait(), work).await {
        Ok(r) => r,
        Err(_) => Err(DavError { status: 502, message: WAITED.into(), unreachable: true }),
    }
}

fn key(cal_id: &str) -> String {
    format!("dav:{cal_id}")
}

fn event_id(cal_id: &str, cal_url: &str, url: &str, rid: &str) -> String {
    b64(&json!([cal_id, name_in(cal_url, url), rid]))
}

fn parse_event_id(id: &str) -> Result<(String, String, String), Error> {
    match unb64(id).as_deref() {
        Some([Value::String(c), Value::String(n), Value::String(r), ..]) => Ok((c.clone(), n.clone(), r.clone())),
        _ => Err(refuse(Refusal::NotFound, "That event was not found.")),
    }
}

fn read_only(cal: &Col) -> Error {
    refuse(Refusal::Forbidden, &format!("\"{}\" is read-only.", cal.name))
}

const REPEATS: [&str; 5] = ["none", "daily", "weekly", "monthly", "yearly"];

/// The event fields of a request body (as NCMail's zod schema).
fn fields_in(i: &mut In) -> EventFields {
    let f = EventFields {
        title: text(i, "title", 500),
        start: text(i, "start", 40),
        end: text(i, "end", 40),
        all_day: i.bool("allDay"),
        location: text(i, "location", 1000),
        description: text(i, "description", 20_000),
        repeat: i.string("repeat"),
    };
    if f.repeat.as_deref().is_some_and(|r| !REPEATS.contains(&r)) {
        i.issue(&["repeat"], "Invalid enum value. Expected 'none' | 'daily' | 'weekly' | 'monthly' | 'yearly'");
    }
    f
}

/// The object an event lives in, as the server has it now (or, offline, as the copy has it).
struct Target {
    rid: String,
    url: String,
    cal: Col,
    creds: Creds,
    etag: String,
    data: String,
}

impl Core {
    // ---- the copy of each calendar ----

    async fn store_object(&self, cal_id: &str, url: &str, etag: &str, data: &str) -> Result<(), Error> {
        // not readable here: kept, and shown in no range
        let (start, end) = events::bounds(data).unwrap_or((None, None));
        let sealed = self.secrets.seal_for("dav", data.as_bytes(), url)?;
        let (c, u, e) = (cal_id.to_string(), url.to_string(), etag.to_string());
        self.read(move |db| {
            db.execute(
                "insert into dav_objects (collection_id, url, etag, sealed, starts_at, ends_at) values (?1, ?2, ?3, ?4, ?5, ?6)
                 on conflict (collection_id, url) do update set etag = excluded.etag, sealed = excluded.sealed, starts_at = excluded.starts_at, ends_at = excluded.ends_at",
                params![c, u, e, sealed, start, end],
            )
        })
        .await?;
        Ok(())
    }

    /// The copied objects of a calendar that may have events in [from, to).
    async fn cached_objects(&self, cal_id: &str, from: i64, to: i64) -> Result<Vec<(String, String)>, Error> {
        let c = cal_id.to_string();
        let rows: Vec<(String, Vec<u8>)> = self
            .read(move |db| {
                db.prepare(
                    "select url, sealed from dav_objects where collection_id = ?1 and (starts_at is null or starts_at < ?3)
                       and (ends_at is null or ends_at > ?2 or ends_at = starts_at)",
                )?
                .query_map(params![c, from, to], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
            })
            .await?;
        let mut out = Vec::new();
        for (url, sealed) in rows {
            match self.secrets.open_for("dav", &sealed, &url) {
                Ok(b) => out.push((url, String::from_utf8_lossy(&b).into_owned())),
                Err(_) => {
                    // read again at the next sync
                    let (c, u) = (cal_id.to_string(), url.clone());
                    let _ = self.read(move |db| db.execute("update dav_objects set etag = '' where collection_id = ?1 and url = ?2", params![c, u])).await;
                }
            }
        }
        Ok(out)
    }

    /// Brings the copy of one calendar up to date: the server lists every object with its ETag, and only new or changed
    /// ones are fetched (in batches); objects gone from the server are dropped. A failure leaves the copy as it was and
    /// is remembered on the calendar, so the view shows the copy and says when it was made.
    pub(crate) async fn sync_calendar(&self, cal: &Col) -> Result<(), Error> {
        let lock = self.cal_syncs.running.lock().unwrap_or_else(|p| p.into_inner()).entry(cal.id.clone()).or_default().clone();
        let Ok(_held) = lock.try_lock() else {
            // one is running: its result is this one's
            let _ = lock.lock().await;
            return Ok(());
        };
        let r = self.sync_calendar_now(cal).await;
        if let Err(e) = &r {
            let message: String = e.to_string().chars().take(500).collect();
            let id = cal.id.clone();
            let _ = self.read(move |db| db.execute("update dav_collections set last_error = ?2 where id = ?1", params![id, message])).await;
        }
        r
    }

    async fn sync_calendar_now(&self, cal: &Col) -> Result<(), Error> {
        let c = self.dav_creds(&cal.account).await?;
        let down = |e: DavError| {
            if dav_unreachable(&e) {
                self.mark_down(&key(&cal.id));
            }
            dav_refused(e)
        };
        // what was changed here while offline goes first
        self.replay_dav(&cal.id, &c).await.map_err(down)?;
        let remote = client::list_etags(&c, &cal.url, "calendar").await.map_err(down)?;
        let id = cal.id.clone();
        let (have, pending): (HashMap<String, String>, HashSet<String>) = self
            .read(move |db| {
                let have = db.prepare("select url, etag from dav_objects where collection_id = ?1")?.query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
                // changed here and not sent yet: left as they are here
                let pending = db.prepare("select distinct url from pending_dav_changes where collection_id = ?1")?.query_map([&id], |r| r.get(0))?.collect::<Result<_, _>>()?;
                Ok((have, pending))
            })
            .await?;
        let want: Vec<String> = remote.iter().filter(|(u, e)| !pending.contains(u) && (e.is_empty() || have.get(u) != Some(e))).map(|(u, _)| u.clone()).collect();
        for batch in want.chunks(BATCH) {
            let mut objs = client::multiget(&c, &cal.url, batch).await.unwrap_or_default();
            if objs.len() < batch.len() {
                // a server without calendar-multiget (or that left some out): one at a time
                let got: HashSet<String> = objs.iter().map(|o| o.url.clone()).collect();
                for u in batch.iter().filter(|u| !got.contains(*u)) {
                    if let Some(o) = client::get_object(&c, u).await.map_err(down)? {
                        objs.push(o);
                    }
                }
            }
            for o in objs {
                self.store_object(&cal.id, &o.url, &o.etag, &o.data).await?;
            }
        }
        let there: HashSet<&String> = remote.iter().map(|(u, _)| u).collect();
        let gone: Vec<String> = have.into_keys().filter(|u| !pending.contains(u) && !there.contains(u)).collect();
        let (id, now) = (cal.id.clone(), store::now_ms());
        self.read(move |db| {
            let tx = db.transaction()?;
            for u in &gone {
                tx.execute("delete from dav_objects where collection_id = ?1 and url = ?2", params![id, u])?;
            }
            tx.execute("update dav_collections set calendar_synced_at = ?2, last_error = null where id = ?1", params![id, now])?;
            tx.commit()
        })
        .await?;
        self.mark_up(&key(&cal.id));
        Ok(())
    }

    // ---- changes made offline ----

    /// Queues a change to one calendar object on top of what's already queued for it: several edits are one, an edit
    /// after creating it is still a creation, removing something created offline removes both.
    async fn queue_dav(&self, cal_id: &str, url: &str, kind: &str, data: Option<&str>, base_etag: &str) -> Result<(), Error> {
        let sealed = data.map(|d| self.secrets.seal_for("davq", d.as_bytes(), url)).transpose()?;
        let (c, u, k, e, now) = (cal_id.to_string(), url.to_string(), kind.to_string(), base_etag.to_string(), store::now_ms());
        self.read(move |db| {
            let prior: Option<(i64, String)> = db
                .query_row("select id, kind from pending_dav_changes where collection_id = ?1 and url = ?2 order by id desc limit 1", params![c, u], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            match prior {
                Some((id, pk)) if k == "delete" && pk == "create" => db.execute("delete from pending_dav_changes where id = ?1", [id])?,
                Some((id, _)) if k != "delete" => db.execute("update pending_dav_changes set sealed = ?2 where id = ?1", params![id, sealed])?,
                Some((id, _)) => db.execute("update pending_dav_changes set kind = 'delete', sealed = null where id = ?1", [id])?,
                None => db.execute(
                    "insert into pending_dav_changes (collection_id, url, kind, sealed, base_etag, created_at) values (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![c, u, k, sealed, e, now],
                )?,
            };
            if k == "delete" {
                db.execute("delete from dav_objects where collection_id = ?1 and url = ?2", params![c, u])?;
            }
            Ok(())
        })
        .await?;
        if let Some(d) = data {
            self.store_object(cal_id, url, base_etag, d).await?;
        }
        Ok(())
    }

    /// Writes an object (None: removes it) now, or, when the server can't be reached, here now and on the server at the
    /// next sync. Whether it waits.
    async fn write_object(&self, cal_id: &str, c: &Creds, url: &str, data: Option<&str>, create: bool, etag: &str) -> Result<bool, Error> {
        let k = key(cal_id);
        let kind = if data.is_none() { "delete" } else if create { "create" } else { "update" };
        if offline_changes() && self.is_down(&k) {
            self.queue_dav(cal_id, url, kind, data, etag).await?;
            return Ok(true);
        }
        let etag_opt = Some(etag).filter(|e| !e.is_empty());
        let sent = match data {
            None => within_wait(client::delete_object(c, url, etag_opt)).await.map(|_| None),
            Some(d) => within_wait(client::put_object(c, url, d, create, etag_opt, CALENDAR_TYPE)).await.map(Some),
        };
        match sent {
            Ok(None) => {
                let (ci, u) = (cal_id.to_string(), url.to_string());
                self.read(move |db| db.execute("delete from dav_objects where collection_id = ?1 and url = ?2", params![ci, u])).await?;
            }
            Ok(Some(new_etag)) => self.store_object(cal_id, url, &new_etag, data.unwrap_or_default()).await?,
            Err(e) => {
                if !offline_changes() || !dav_unreachable(&e) {
                    return Err(dav_refused(e));
                }
                self.mark_down(&k);
                self.queue_dav(cal_id, url, kind, data, etag).await?;
                return Ok(true);
            }
        }
        self.mark_up(&k);
        Ok(false)
    }

    /// Sends the queued changes of one calendar, oldest first, each only onto the version it was made on (If-Match): a
    /// change made in another app meanwhile wins, and the one made here is reported instead of overwriting it.
    #[allow(clippy::type_complexity)]
    async fn replay_dav(&self, cal_id: &str, c: &Creds) -> Result<(), DavError> {
        let id = cal_id.to_string();
        let rows: Vec<(i64, String, String, Option<Vec<u8>>, String)> = self
            .read(move |db| {
                db.prepare("select id, url, kind, sealed, base_etag from pending_dav_changes where collection_id = ?1 order by id")?
                    .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                    .collect()
            })
            .await
            .map_err(|e| client::fail(500, e.to_string()))?;
        for (change, url, kind, sealed, base) in rows {
            let data = sealed.and_then(|s| self.secrets.open_for("davq", &s, &url).ok()).map(|b| String::from_utf8_lossy(&b).into_owned());
            let base_opt = Some(base.as_str()).filter(|b| !b.is_empty());
            let sent = if kind == "delete" {
                client::delete_object(c, &url, base_opt).await.map(|_| None)
            } else {
                let d = data.clone().unwrap_or_default();
                client::put_object(c, &url, &d, kind == "create", if kind == "create" { None } else { base_opt }, CALENDAR_TYPE).await.map(Some)
            };
            let mut failure = None;
            let mut stored = false;
            match sent {
                Ok(Some(etag)) => {
                    let _ = self.store_object(cal_id, &url, &etag, data.as_deref().unwrap_or_default()).await;
                    stored = true;
                }
                Ok(None) => stored = true,
                Err(e) if dav_unreachable(&e) => return Err(e),
                Err(e) => {
                    // the first try, given up on while the server was slow, did arrive after all
                    let arrived = e.status == 409 && kind != "delete" && already_there(c, &url, data.as_deref().unwrap_or_default()).await;
                    if !arrived {
                        let what = if e.status == 409 { "it was changed somewhere else meanwhile, so the calendar's version was kept".to_string() } else { e.message.clone() };
                        failure = Some(format!("A change made offline was not saved: {what}"));
                    }
                }
            }
            let (ci, now) = (cal_id.to_string(), store::now_ms());
            let _ = self
                .read(move |db| {
                    if let Some(f) = &failure {
                        db.execute("insert into pending_dav_failures (collection_id, error, at) values (?1, ?2, ?3)", params![ci, f, now])?;
                    }
                    if !stored {
                        // read again at the next sync
                        db.execute("update dav_objects set etag = '' where collection_id = ?1 and url = ?2", params![ci, url])?;
                    }
                    db.execute("delete from pending_dav_changes where id = ?1", [change])
                })
                .await;
        }
        Ok(())
    }

    /// Every few minutes the shown calendars are brought up to date; changes made offline are tried every half minute.
    pub(crate) async fn calendar_tick(&self, all: bool) {
        let sql = if all {
            "select c.id from dav_collections c where c.kind = 'calendar' and c.enabled"
        } else {
            "select distinct p.collection_id from pending_dav_changes p"
        };
        let ids: Vec<String> = self.read(move |db| db.prepare(sql)?.query_map([], |r| r.get(0))?.collect()).await.unwrap_or_default();
        for id in ids {
            if let Ok(cal) = self.collection(&id, None).await {
                let _ = self.sync_calendar(&cal).await;
            }
        }
    }

    // ---- the calendar view ----

    /// `GET /api/calendar/calendars`
    pub async fn calendars(&self) -> Result<Value, Error> {
        let rows: Vec<Value> = self
            .read(|db| {
                db.prepare(
                    "select c.id, c.name, c.color, c.enabled, c.read_only, a.name from dav_collections c join dav_accounts a on a.id = c.dav_account_id
                     where c.kind = 'calendar' order by a.created_at, a.rowid, ulower(c.name)",
                )?
                .query_map([], |r| {
                    Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "color": r.get::<_, String>(2)?, "enabled": r.get::<_, bool>(3)?,
                        "readOnly": r.get::<_, bool>(4)?, "account": r.get::<_, String>(5)? }))
                })?
                .collect()
            })
            .await?;
        Ok(Value::Array(rows))
    }

    async fn shown_calendars(&self) -> Result<Vec<Col>, Error> {
        let ids: Vec<String> = self.read(|db| db.prepare("select id from dav_collections where kind = 'calendar' and enabled order by rowid")?.query_map([], |r| r.get(0))?.collect()).await?;
        let mut out = Vec::new();
        for id in ids {
            out.push(self.collection(&id, Some("calendar")).await?);
        }
        Ok(out)
    }

    /// `GET /api/calendar/events?from&to&refresh`: the events of the shown calendars in a time range, from their copies. A
    /// copy older than a minute is brought up to date first, waiting only briefly: when the server is slow or out of reach,
    /// the copy is shown as it is, with when it was made.
    pub async fn calendar_events(&self, from: &str, to: &str, refresh: bool) -> Result<Value, Error> {
        let (Some(from), Some(to)) = (events::js_date_parse(from), events::js_date_parse(to)) else {
            return Err(refuse(Refusal::BadInput, "Give a time range (from, to)."));
        };
        if to <= from {
            return Err(refuse(Refusal::BadInput, "Give a time range (from, to)."));
        }
        if to - from > 400 * DAY_MS {
            return Err(refuse(Refusal::BadInput, "Ask for at most about a year at a time."));
        }
        let cals = self.shown_calendars().await?;
        // still trying when we answer: the server is slow or not answering at all
        let deadline = tokio::time::Instant::now() + VIEW_WAIT;
        let mut tasks = Vec::new();
        for cal in &cals {
            if !refresh && cal.calendar_synced_at.is_some_and(|t| store::now_ms() - t < FRESH_MS) {
                continue;
            }
            let (core, c) = (self.clone(), cal.clone());
            tasks.push((cal.id.clone(), cal.calendar_synced_at.is_none(), tokio::spawn(async move { core.sync_calendar(&c).await })));
        }
        let mut ids_waiting: Vec<String> = Vec::new();
        for (id, never, task) in tasks {
            // never copied: wait for it (there is nothing else to show); otherwise a few seconds at most
            if never {
                let _ = task.await;
            } else if tokio::time::timeout_at(deadline, task).await.is_err() {
                ids_waiting.push(id);
            }
        }
        let all_ids: Vec<String> = cals.iter().map(|c| c.id.clone()).collect();
        let ids = all_ids.clone();
        let state: Vec<(String, Option<String>, Option<i64>)> = self
            .read(move |db| {
                let mut out = Vec::new();
                for id in &ids {
                    if let Some(r) = db.query_row("select id, last_error, calendar_synced_at from dav_collections where id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()? {
                        out.push(r);
                    }
                }
                Ok(out)
            })
            .await?;
        let me: HashSet<String> = self.my_addresses(cals.iter().map(|c| c.account.username.clone()).collect()).await?.into_iter().collect();
        let my_status = |e: &events::Occurrence| -> Value {
            if me.contains(&e.organizer.to_lowercase()) {
                return Value::Null;
            }
            e.attendees.iter().find(|a| me.contains(&a.email.to_lowercase())).map(|a| json!(a.status)).unwrap_or(Value::Null)
        };
        // for all of this request's repeating events together: a few odd series can't keep the service busy
        let mut budget = Budget::default();
        let mut list: Vec<(String, Value)> = Vec::new();
        for cal in &cals {
            for (url, data) in self.cached_objects(&cal.id, from, to).await? {
                // one object the engine can't read doesn't hide the rest
                let Ok(found) = events::expand(&data, from, to, &mut budget) else { continue };
                for e in found {
                    let mut v = serde_json::to_value(&e).unwrap_or_default();
                    if let Value::Object(o) = &mut v {
                        o.insert("id".into(), json!(event_id(&cal.id, &cal.url, &url, &e.recurrence_id)));
                        o.insert("calendarId".into(), json!(cal.id));
                        o.insert("color".into(), json!(cal.color));
                        o.insert("readOnly".into(), json!(cal.read_only));
                        o.insert("myStatus".into(), my_status(&e));
                    }
                    list.push((e.start.clone(), v));
                }
            }
        }
        list.sort_by(|a, b| a.0.cmp(&b.0));
        // calendars that couldn't be brought up to date: shown from their copy, with when it was made
        let errors: Vec<Value> = state
            .into_iter()
            .filter(|(id, err, _)| err.is_some() || ids_waiting.contains(id))
            .map(|(id, err, at)| {
                let error = if ids_waiting.contains(&id) { "The calendar server is not answering.".to_string() } else { err.unwrap_or_default() };
                json!({ "calendarId": id, "error": error, "syncedAt": at.map(store::iso) })
            })
            .collect();
        let ids = all_ids;
        let (pending, failed): (i64, Vec<String>) = self
            .read(move |db| {
                let mut n = 0;
                let mut failed = Vec::new();
                for id in &ids {
                    n += db.query_row("select count(*) from pending_dav_changes where collection_id = ?1", [id], |r| r.get::<_, i64>(0))?;
                    failed.extend(db.prepare("delete from pending_dav_failures where collection_id = ?1 returning error")?.query_map([id], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?);
                }
                Ok((n, failed))
            })
            .await?;
        Ok(json!({ "events": list.into_iter().map(|(_, v)| v).collect::<Vec<_>>(), "errors": errors, "pending": pending, "failed": failed }))
    }

    /// `POST /api/calendar/events`
    pub async fn add_event(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let f = fields_in(&mut i);
        let cal_id = i.string("calendarId");
        if cal_id.is_none() && input.is_object() {
            i.issue(&["calendarId"], "Required");
        }
        i.done()?;
        let cal = self.collection(&cal_id.unwrap_or_default(), Some("calendar")).await?;
        if cal.read_only {
            return Err(read_only(&cal));
        }
        let uid = store::new_id();
        let base = url::Url::parse(&if cal.url.ends_with('/') { cal.url.clone() } else { format!("{}/", cal.url) }).map_err(|_| refuse(Refusal::NotFound, "That calendar was not found."))?;
        let url = base.join(&format!("{uid}.ics")).map_err(|_| refuse(Refusal::NotFound, "That calendar was not found."))?.to_string();
        let data = events::new_object(&uid, &f).map_err(ical_refused)?;
        let c = self.dav_creds(&cal.account).await?;
        let queued = self.write_object(&cal.id, &c, &url, Some(&data), true, "").await?;
        Ok(json!({ "id": event_id(&cal.id, &cal.url, &url, ""), "queued": queued }))
    }

    /// The object an event id names, as the server has it (offline: as the copy has it).
    async fn target(&self, id: &str) -> Result<Target, Error> {
        let (cal_id, name, rid) = parse_event_id(id)?;
        let cal = self.collection(&cal_id, Some("calendar")).await?;
        let url = inside(&cal.url, &name, "That event was not found.")?;
        if cal.read_only {
            return Err(read_only(&cal));
        }
        let creds = self.dav_creds(&cal.account).await?;
        let k = key(&cal.id);
        let fetched = if offline_changes() && self.is_down(&k) {
            Err(DavError { status: 502, message: "Could not reach the calendar server.".into(), unreachable: true })
        } else {
            within_wait(client::get_object(&creds, &url)).await
        };
        let obj = match fetched {
            Ok(o) => o.map(|o| (o.etag, o.data)),
            Err(e) => {
                if !offline_changes() || !dav_unreachable(&e) {
                    return Err(dav_refused(e));
                }
                self.mark_down(&k);
                // offline: change the copy (and what's queued for it), sent to the server at the next sync
                let (ci, u) = (cal.id.clone(), url.clone());
                let row: Option<(String, Vec<u8>)> =
                    self.read(move |db| db.query_row("select etag, sealed from dav_objects where collection_id = ?1 and url = ?2", params![ci, u], |r| Ok((r.get(0)?, r.get(1)?))).optional()).await?;
                let Some((etag, sealed)) = row else { return Err(dav_refused(e)) };
                let data = self.secrets.open_for("dav", &sealed, &url)?;
                Some((etag, String::from_utf8_lossy(&data).into_owned()))
            }
        };
        let Some((etag, data)) = obj else { return Err(refuse(Refusal::NotFound, "That event was deleted in the meantime.")) };
        Ok(Target { rid, url, cal, creds, etag, data })
    }

    /// `PATCH /api/calendar/event?id`
    pub async fn update_event(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let f = fields_in(&mut i);
        let scope = i.string("scope").unwrap_or_else(|| "series".into());
        if scope != "series" && scope != "occurrence" {
            i.issue(&["scope"], "Invalid enum value. Expected 'series' | 'occurrence'");
        }
        let occurrence_start = text(&mut i, "occurrenceStart", 40);
        i.done()?;
        let t = self.target(id).await?;
        let data = events::update(&t.data, &t.rid, &scope, &f, occurrence_start.as_deref()).map_err(ical_refused)?;
        let queued = self.write_object(&t.cal.id, &t.creds, &t.url, Some(&data), false, &t.etag).await?;
        Ok(json!({ "ok": true, "queued": queued }))
    }

    /// `POST /api/calendar/event/answer?id`: your answer to an invitation in your calendar (all of its occurrences).
    pub async fn answer_event(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let answer = i.string("answer");
        match &answer {
            None if input.is_object() => i.issue(&["answer"], "Required"),
            Some(a) if !["ACCEPTED", "TENTATIVE", "DECLINED"].contains(&a.as_str()) => i.issue(&["answer"], "Invalid enum value. Expected 'ACCEPTED' | 'TENTATIVE' | 'DECLINED'"),
            _ => {}
        }
        i.done()?;
        let t = self.target(id).await?;
        let mine = self.my_addresses(vec![t.cal.account.username.clone()]).await?;
        let data = events::set_answer(&t.data, &mine, &answer.unwrap_or_default()).map_err(ical_refused)?;
        let queued = self.write_object(&t.cal.id, &t.creds, &t.url, Some(&data), false, &t.etag).await?;
        Ok(json!({ "ok": true, "queued": queued }))
    }

    /// `DELETE /api/calendar/event?id&scope`: one occurrence of a series, or (an object with only occurrences, someone
    /// invited to just those) that one; otherwise the whole event.
    pub async fn remove_event(&self, id: &str, scope: Option<&str>) -> Result<(), Error> {
        let t = self.target(id).await?;
        let one = !t.rid.is_empty() && (scope == Some("occurrence") || !events::has_master(&t.data).map_err(ical_refused)?);
        let data = if one { events::remove_occurrence(&t.data, &t.rid).map_err(ical_refused)? } else { None };
        self.write_object(&t.cal.id, &t.creds, &t.url, data.as_deref(), false, &t.etag).await?;
        Ok(())
    }
}

/// The server's copy is the one made here: it carries the same LAST-MODIFIED stamp (written with each change here).
async fn already_there(c: &Creds, url: &str, ours: &str) -> bool {
    let Some(stamp) = ours.split(['\r', '\n']).find_map(|l| l.strip_prefix("LAST-MODIFIED:")).and_then(|s| s.split_whitespace().next()) else { return false };
    match client::get_object(c, url).await {
        Ok(Some(o)) => o.data.contains(&format!("LAST-MODIFIED:{stamp}")),
        _ => false,
    }
}
