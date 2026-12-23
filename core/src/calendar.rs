//! The calendar view (NCMail's calendar part of dav/routes.ts).
//!  - every shown calendar is copied here (only objects whose ETag changed are fetched), so the view opens at once and
//!    keeps working offline; the copy is brought up to date every few minutes and when the view asks for a range
//!  - changes go straight to the server with the ETag they were made on, so a change made meanwhile in another app is
//!    never overwritten; when the server can't be reached they're made on the copy and queued (`pending_dav_changes`),
//!    sent before the calendar's next sync
//!  - repeating events are expanded by the iCalendar engine in `brevduva-dav`, a port of the one NCMail uses (ical.js)

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{Value, json};

use crate::changes::{offline_changes, offline_wait};
use crate::compose::In;
use crate::contacts::{Col, b64, dav_refused, inside, name_in, refuse, text, unb64};
use crate::dav::client::{self, Creds, DavError};
use crate::dav::events::{self, Budget, Busy, EventFields, Person};
use crate::dav::ical::{IcalError, Rules};
use crate::store::rusqlite::{OptionalExtension, params};
use crate::{Core, Error, Refusal, blocking, store};

const CALENDAR_TYPE: &str = "text/calendar; charset=utf-8";
/// Objects asked for in one calendar-multiget.
const BATCH: usize = 50;
/// A copy younger than this is shown as it is.
pub(crate) const FRESH_MS: i64 = 60_000;
/// A calendar or address book whose sync-token or CTag says nothing changed is still listed whole this often, in case
/// a server's token doesn't follow every change.
pub(crate) const FULL_EVERY: Duration = Duration::from_secs(3600);
/// How long the view waits for a copy to be brought up to date (one never made is waited for).
pub(crate) const VIEW_WAIT: Duration = Duration::from_secs(4);
const DAY_MS: i64 = 86_400_000;

/// How long what a server said about invitations is believed.
const SCHEDULING_FOR: Duration = Duration::from_secs(6 * 3600);
/// People invited to one event, at most.
const MAX_ATTENDEES: usize = 100;
/// A reminder at most four weeks before.
const MAX_REMINDER: i64 = 40_320;
const DEFAULT_REMINDER: &str = "calendar_default_reminder";

/// One sync of a calendar at a time: a second ask waits for the one running. And what each connected server does
/// about invitations (by DAV account), asked once in a while.
#[derive(Default)]
pub(crate) struct CalSyncs {
    running: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    scheduling: Mutex<HashMap<String, (Instant, client::Scheduling)>>,
    /// Each connected server's schedule outbox (free/busy questions go there), by DAV account; None for none.
    outboxes: Mutex<HashMap<String, (Instant, Option<String>)>>,
    /// What servers said of people's busy times lately: by address and range; None when no server knew them.
    free_busy: Mutex<HashMap<String, (Instant, Known)>>,
    /// Each calendar's sync-token or CTag at its last full sync (client::collection_state), by calendar id, and the
    /// invitation calendars' at their last answer check, by "answers:<account>": the same value now means nothing
    /// changed, so nothing is listed. Kept in memory only: after a restart the first sync lists everything once.
    pub(crate) states: Mutex<HashMap<String, (String, Instant)>>,
}

/// Someone's busy times as a server answered them; None when no server knew them.
type Known = Option<Vec<Busy>>;

/// How long busy times asked for are believed (the editor asks again as the time is changed).
const FREE_BUSY_FOR: Duration = Duration::from_secs(120);
/// How long one free/busy question may take.
const FREE_BUSY_WAIT: Duration = Duration::from_secs(8);
/// People asked about at once, and the longest range (ms).
const FREE_BUSY_PEOPLE: usize = 30;
const FREE_BUSY_RANGE: i64 = 8 * DAY_MS;
/// Events one .ics file may bring in (import_objects refuses a file with more before it does much else).
const MAX_IMPORT: usize = events::MAX_IMPORT;

/// Looks like an address mail can go to: one @, something on each side, no spaces or brackets.
fn email_ok(a: &str) -> bool {
    let Some((l, d)) = a.split_once('@') else { return false };
    a.len() <= 254
        && !l.is_empty()
        && d.contains('.')
        && !d.starts_with('.')
        && !d.ends_with('.')
        && !d.contains('@')
        && !a.chars().any(|c| c.is_whitespace() || c.is_control() || "<>\",;:()[]".contains(c))
}

fn people_in(i: &mut In) -> Option<Vec<Person>> {
    match i.get("attendees") {
        None => return None,
        Some(Value::Null) => return Some(Vec::new()),
        _ => {}
    }
    let list = i.array("attendees");
    if list.len() > MAX_ATTENDEES {
        i.issue(&["attendees"], &format!("Array must contain at most {MAX_ATTENDEES} element(s)"));
    }
    let mut out: Vec<Person> = Vec::new();
    for (n, v) in list.into_iter().enumerate() {
        let k = n.to_string();
        let email = v.get("email").and_then(Value::as_str).map(str::trim).unwrap_or_default();
        let name =
            v.get("name").and_then(Value::as_str).map(|s| s.trim().replace(['\r', '\n'], " ")).unwrap_or_default();
        if !email_ok(email) {
            i.issue(&["attendees", &k, "email"], &format!("Not an email address: {email}"));
            continue;
        }
        if name.chars().count() > 200 {
            i.issue(&["attendees", &k, "name"], "String must contain at most 200 character(s)");
        }
        if !out.iter().any(|p| p.email.eq_ignore_ascii_case(email)) {
            out.push(Person { email: email.to_string(), name });
        }
    }
    Some(out)
}

fn reminder_in(i: &mut In) -> Option<Option<i64>> {
    match i.get("reminder") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(_) => {
            let m = i.int("reminder")?;
            if !(0..=MAX_REMINDER).contains(&m) {
                i.issue(&["reminder"], &format!("Number must be between 0 and {MAX_REMINDER}"));
            }
            Some(Some(m))
        }
    }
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
pub(crate) fn dav_unreachable(e: &DavError) -> bool {
    e.unreachable && (e.message.starts_with("Could not reach") || e.message == WAITED)
}

const WAITED: &str = "The server did not answer in time";

/// Waits for the server only so long (offline changes on); past that it counts as not there.
pub(crate) async fn within_wait<T>(
    work: impl std::future::Future<Output = Result<T, DavError>>,
) -> Result<T, DavError> {
    if !offline_changes() {
        return work.await;
    }
    match tokio::time::timeout(offline_wait(), work).await {
        Ok(r) => r,
        Err(_) => Err(DavError { status: 502, message: WAITED.into(), unreachable: true }),
    }
}

pub(crate) fn key(cal_id: &str) -> String {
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

pub(crate) fn read_only(cal: &Col) -> Error {
    refuse(Refusal::Forbidden, &format!("\"{}\" is read-only.", cal.name))
}

/// The calendars (on `c`) that hold events: lists of tasks alone are the Tasks view's (tasks.rs).
pub(crate) const EVENTS: &str = "(c.components = '' or instr(c.components, 'VEVENT') > 0)";

const REPEATS: [&str; 6] = ["none", "daily", "weekly", "monthly", "yearly", "custom"];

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
        attendees: people_in(i),
        organizer: None,
        time_zone: text(i, "timeZone", 100),
        reminder: reminder_in(i),
        rrule: text(i, "rrule", 500),
    };
    if f.repeat.as_deref().is_some_and(|r| !REPEATS.contains(&r)) {
        i.issue(
            &["repeat"],
            "Invalid enum value. Expected 'none' | 'daily' | 'weekly' | 'monthly' | 'yearly' | 'custom'",
        );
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

    pub(crate) async fn store_object(&self, cal_id: &str, url: &str, etag: &str, data: &str) -> Result<(), Error> {
        self.store_object_by(cal_id, url, etag, data, &mut Budget::default()).await
    }

    /// One of many objects stored in one go, which share what `budget` allows for working out when they happen.
    pub(crate) async fn store_object_by(
        &self,
        cal_id: &str,
        url: &str,
        etag: &str,
        data: &str,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        let (text, mut b) = (data.to_string(), std::mem::take(budget));
        let bounds;
        (*budget, bounds) = blocking(move || {
            let r = events::bounds_by(&text, &mut b);
            (b, r)
        })
        .await?;
        // not readable here: kept, and shown in no range
        let (start, end) = bounds.unwrap_or((None, None));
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
                    let _ = self
                        .read(move |db| {
                            db.execute(
                                "update dav_objects set etag = '' where collection_id = ?1 and url = ?2",
                                params![c, u],
                            )
                        })
                        .await;
                }
            }
        }
        Ok(out)
    }

    /// The events of a calendar's copy in [from, to), by the address of their object.
    async fn expanded(
        &self,
        cal: &Col,
        from: i64,
        to: i64,
        budget: &mut Budget,
    ) -> Result<Vec<(String, Vec<events::Occurrence>)>, Error> {
        let objects = self.cached_objects(&cal.id, from, to).await?;
        let (rules, mut b) = (Rules::for_calendar(cal.account.use_nextcloud), std::mem::take(budget));
        let found;
        (*budget, found) = blocking(move || {
            // one object the engine can't read doesn't hide the rest
            let found = objects
                .into_iter()
                .filter_map(|(url, data)| Some((url, events::expand_by(&data, from, to, &mut b, rules).ok()?)))
                .collect();
            (b, found)
        })
        .await?;
        Ok(found)
    }

    /// Brings the copy of one calendar up to date: the server lists every object with its ETag, and only new or changed
    /// ones are fetched (in batches); objects gone from the server are dropped. A failure leaves the copy as it was and
    /// is remembered on the calendar, so the view shows the copy and says when it was made.
    pub(crate) async fn sync_calendar(&self, cal: &Col) -> Result<(), Error> {
        let lock =
            self.cal_syncs.running.lock().unwrap_or_else(|p| p.into_inner()).entry(cal.id.clone()).or_default().clone();
        let Ok(_held) = lock.try_lock() else {
            // one is running: its result is this one's
            let _ = lock.lock().await;
            return Ok(());
        };
        let r = self.sync_calendar_now(cal).await;
        if let Err(e) = &r {
            let message: String = e.to_string().chars().take(500).collect();
            let id = cal.id.clone();
            let _ = self
                .read(move |db| {
                    db.execute("update dav_collections set last_error = ?2 where id = ?1", params![id, message])
                })
                .await;
        }
        r
    }

    async fn sync_calendar_now(&self, cal: &Col) -> Result<(), Error> {
        if cal.account.subscription {
            return self.sync_subscription(cal, false).await;
        }
        let c = self.dav_creds(&cal.account).await?;
        let down = |e: DavError| {
            if dav_unreachable(&e) {
                self.mark_down(&key(&cal.id));
            }
            dav_refused(e)
        };
        // what was changed here while offline goes first
        self.replay_dav(&cal.id, &c).await.map_err(down)?;
        // asked first whether anything changed: a few hundred bytes instead of every event's ETag
        let state = client::collection_state(&c, &cal.url).await.map_err(down)?;
        let known = self
            .cal_syncs
            .states
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&cal.id)
            .filter(|(_, at)| at.elapsed() < FULL_EVERY)
            .map(|(s, _)| s.clone());
        // an object marked to be read again (a change the server refused, one that didn't decrypt) is read again even
        // when the server's state is the same
        let cid = cal.id.clone();
        let reread: bool = self
            .read(move |db| {
                db.query_row(
                    "select exists(select 1 from dav_objects where collection_id = ?1 and etag = '')",
                    [cid],
                    |r| r.get(0),
                )
            })
            .await?;
        if state.is_some() && state == known && !reread {
            let (id, now) = (cal.id.clone(), store::now_ms());
            self.read(move |db| {
                db.execute(
                    "update dav_collections set calendar_synced_at = ?2, last_error = null where id = ?1",
                    params![id, now],
                )
            })
            .await?;
            self.mark_up(&key(&cal.id));
            return Ok(());
        }
        let remote = client::list_etags(&c, &cal.url, "calendar").await.map_err(down)?;
        let id = cal.id.clone();
        let (have, pending): (HashMap<String, String>, HashSet<String>) = self
            .read(move |db| {
                let have = db
                    .prepare("select url, etag from dav_objects where collection_id = ?1")?
                    .query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<_, _>>()?;
                // changed here and not sent yet: left as they are here
                let pending = db
                    .prepare("select distinct url from pending_dav_changes where collection_id = ?1")?
                    .query_map([&id], |r| r.get(0))?
                    .collect::<Result<_, _>>()?;
                Ok((have, pending))
            })
            .await?;
        let want: Vec<String> = remote
            .iter()
            .filter(|(u, e)| !pending.contains(u) && (e.is_empty() || have.get(u) != Some(e)))
            .map(|(u, _)| u.clone())
            .collect();
        let mut budget = Budget::default();
        for batch in want.chunks(BATCH) {
            let mut objs = client::multiget(&c, &cal.url, batch).await.unwrap_or_default();
            if objs.len() < batch.len() {
                // a server without calendar-multiget (or that left some out): one at a time
                let got: HashSet<String> = objs.iter().map(|o| o.url.clone()).collect();
                for u in batch.iter().filter(|u| !got.contains(*u)) {
                    match client::get_object(&c, u).await {
                        Ok(o) => objs.extend(o),
                        // one object too large to read doesn't keep the rest of the calendar from being copied
                        Err(e) if e.too_large() => {}
                        Err(e) => return Err(down(e)),
                    }
                }
            }
            for o in objs {
                self.store_object_by(&cal.id, &o.url, &o.etag, &o.data, &mut budget).await?;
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
            tx.execute(
                "update dav_collections set calendar_synced_at = ?2, last_error = null where id = ?1",
                params![id, now],
            )?;
            tx.commit()
        })
        .await?;
        // the state from before the listing: a change during it shows as another state next time
        let mut states = self.cal_syncs.states.lock().unwrap_or_else(|p| p.into_inner());
        match state {
            Some(s) => states.insert(cal.id.clone(), (s, Instant::now())),
            None => states.remove(&cal.id),
        };
        drop(states);
        self.mark_up(&key(&cal.id));
        Ok(())
    }

    // ---- changes made offline ----

    /// Queues a change to one calendar object on top of what's already queued for it: several edits are one, an edit
    /// after creating it is still a creation, removing something created offline removes both, and writing it again
    /// after removing it replaces what the server has (the new data wins over the removal).
    async fn queue_dav(
        &self,
        cal_id: &str,
        url: &str,
        kind: &str,
        data: Option<&str>,
        base_etag: &str,
    ) -> Result<(), Error> {
        let sealed = data.map(|d| self.secrets.seal_for("davq", d.as_bytes(), url)).transpose()?;
        let (c, u, k, e, now) =
            (cal_id.to_string(), url.to_string(), kind.to_string(), base_etag.to_string(), store::now_ms());
        self.read(move |db| {
            let prior: Option<(i64, String)> = db
                .query_row("select id, kind from pending_dav_changes where collection_id = ?1 and url = ?2 order by id desc limit 1", params![c, u], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            match prior {
                Some((id, pk)) if k == "delete" && pk == "create" => db.execute("delete from pending_dav_changes where id = ?1", [id])?,
                Some((id, pk)) if k != "delete" => {
                    // the server still has the version the removal was made on: written over it, onto that version
                    let kind = if pk == "delete" { "update" } else { pk.as_str() };
                    db.execute("update pending_dav_changes set sealed = ?2, kind = ?3 where id = ?1", params![id, sealed, kind])?
                }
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
    pub(crate) async fn write_object(
        &self,
        cal_id: &str,
        c: &Creds,
        url: &str,
        data: Option<&str>,
        create: bool,
        etag: &str,
    ) -> Result<bool, Error> {
        let k = key(cal_id);
        let kind = if data.is_none() {
            "delete"
        } else if create {
            "create"
        } else {
            "update"
        };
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
                self.read(move |db| {
                    db.execute("delete from dav_objects where collection_id = ?1 and url = ?2", params![ci, u])
                })
                .await?;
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
            let data = sealed
                .and_then(|s| self.secrets.open_for("davq", &s, &url).ok())
                .map(|b| String::from_utf8_lossy(&b).into_owned());
            let base_opt = Some(base.as_str()).filter(|b| !b.is_empty());
            // its data can't be read (sealed with a key this device no longer has): never sent as an empty event
            if kind != "delete" && data.is_none() {
                let (ci, now) = (cal_id.to_string(), store::now_ms());
                let _ = self
                    .read(move |db| {
                        let f = "A change made offline was not saved: its data could not be read on this device.";
                        db.execute(
                            "insert into pending_dav_failures (collection_id, error, at) values (?1, ?2, ?3)",
                            params![ci, f, now],
                        )?;
                        // read again at the next sync
                        db.execute(
                            "update dav_objects set etag = '' where collection_id = ?1 and url = ?2",
                            params![ci, url],
                        )?;
                        db.execute("delete from pending_dav_changes where id = ?1", [change])
                    })
                    .await;
                continue;
            }
            let sent = if kind == "delete" {
                client::delete_object(c, &url, base_opt).await.map(|_| None)
            } else {
                let d = data.clone().unwrap_or_default();
                client::put_object(
                    c,
                    &url,
                    &d,
                    kind == "create",
                    if kind == "create" { None } else { base_opt },
                    CALENDAR_TYPE,
                )
                .await
                .map(Some)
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
                    let arrived = e.status == 409
                        && kind != "delete"
                        && already_there(c, &url, data.as_deref().unwrap_or_default()).await;
                    if !arrived {
                        let what = if e.status == 409 {
                            "it was changed somewhere else meanwhile, so the calendar's version was kept".to_string()
                        } else {
                            e.message.clone()
                        };
                        failure = Some(format!("A change made offline was not saved: {what}"));
                    }
                }
            }
            let (ci, now) = (cal_id.to_string(), store::now_ms());
            let _ = self
                .read(move |db| {
                    if let Some(f) = &failure {
                        db.execute(
                            "insert into pending_dav_failures (collection_id, error, at) values (?1, ?2, ?3)",
                            params![ci, f, now],
                        )?;
                    }
                    if !stored {
                        // read again at the next sync
                        db.execute(
                            "update dav_objects set etag = '' where collection_id = ?1 and url = ?2",
                            params![ci, url],
                        )?;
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
        let ids: Vec<String> =
            self.read(move |db| db.prepare(sql)?.query_map([], |r| r.get(0))?.collect()).await.unwrap_or_default();
        for id in ids {
            if let Ok(cal) = self.collection(&id, None).await {
                let _ = self.sync_calendar(&cal).await;
            }
        }
    }

    // ---- the calendar view ----

    /// `GET /api/calendar/calendars`; `nextcloudId`: the connection a calendar on a connected Nextcloud is reached through
    /// (its id), else null.
    pub async fn calendars(&self) -> Result<Value, Error> {
        let rows: Vec<(Value, Option<String>)> = self
            .read(|db| {
                db.prepare(&format!(
                    "select c.id, c.name, c.color, c.enabled, c.read_only, a.name, case when a.use_nextcloud then a.base_url end, a.subscription, c.sharing
                     from dav_collections c join dav_accounts a on a.id = c.dav_account_id
                     where c.kind = 'calendar' and {EVENTS} order by a.created_at, a.rowid, ulower(c.name)"
                ))?
                .query_map([], |r| {
                    Ok((
                        json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "color": r.get::<_, String>(2)?, "enabled": r.get::<_, bool>(3)?,
                            "readOnly": r.get::<_, bool>(4)?, "account": r.get::<_, String>(5)?, "subscription": r.get::<_, bool>(7)?,
                            "canShare": r.get::<_, i64>(8)? & 1 != 0, "canPublish": r.get::<_, i64>(8)? & 2 != 0 }),
                        r.get::<_, Option<String>>(6)?,
                    ))
                })?
                .collect()
            })
            .await?;
        let conns = self.nc_conns().await?;
        let rows = rows
            .into_iter()
            .map(|(mut v, url)| {
                let nc = url.and_then(|u| {
                    conns.iter().find(|c| crate::cloud::under_link(&u, &c.link.base)).map(|c| c.id.clone())
                });
                v["nextcloudId"] = json!(nc);
                v
            })
            .collect();
        Ok(Value::Array(rows))
    }

    async fn shown_calendars(&self) -> Result<Vec<Col>, Error> {
        let ids: Vec<String> = self
            .read(|db| {
                db.prepare(&format!(
                    "select id from dav_collections c where kind = 'calendar' and enabled and {EVENTS} order by rowid"
                ))?
                .query_map([], |r| r.get(0))?
                .collect()
            })
            .await?;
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
            tasks.push((
                cal.id.clone(),
                cal.calendar_synced_at.is_none(),
                tokio::spawn(async move { core.sync_calendar(&c).await }),
            ));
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
                    if let Some(r) = db
                        .query_row(
                            "select id, last_error, calendar_synced_at from dav_collections where id = ?1",
                            [id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?
                    {
                        out.push(r);
                    }
                }
                Ok(out)
            })
            .await?;
        let me: HashSet<String> =
            self.my_addresses(cals.iter().map(|c| c.account.username.clone()).collect()).await?.into_iter().collect();
        let my_status = |e: &events::Occurrence| -> Value {
            if me.contains(&e.organizer.to_lowercase()) {
                return Value::Null;
            }
            e.attendees
                .iter()
                .find(|a| me.contains(&a.email.to_lowercase()))
                .map(|a| json!(a.status))
                .unwrap_or(Value::Null)
        };
        // for all of this request's repeating events together: a few odd series can't keep the service busy
        let mut budget = Budget::default();
        let mut list: Vec<(String, Value)> = Vec::new();
        for cal in &cals {
            for (url, found) in self.expanded(cal, from, to, &mut budget).await? {
                for e in found {
                    let mut v = serde_json::to_value(&e).unwrap_or_default();
                    if let Value::Object(o) = &mut v {
                        o.insert("id".into(), json!(event_id(&cal.id, &cal.url, &url, &e.recurrence_id)));
                        o.insert("calendarId".into(), json!(cal.id));
                        o.insert("color".into(), json!(cal.color));
                        o.insert("readOnly".into(), json!(cal.read_only));
                        o.insert("myStatus".into(), my_status(&e));
                        // you organize it: you may move it for everyone (the calendar lets you drag it)
                        o.insert(
                            "isOrganizer".into(),
                            json!(!e.organizer.is_empty() && me.contains(&e.organizer.to_lowercase())),
                        );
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
                let error = if ids_waiting.contains(&id) {
                    "The calendar server is not answering.".to_string()
                } else {
                    err.unwrap_or_default()
                };
                json!({ "calendarId": id, "error": error, "syncedAt": at.map(store::iso) })
            })
            .collect();
        let ids = all_ids;
        let (pending, failed): (i64, Vec<String>) = self
            .read(move |db| {
                let mut n = 0;
                let mut failed = Vec::new();
                for id in &ids {
                    n +=
                        db.query_row("select count(*) from pending_dav_changes where collection_id = ?1", [id], |r| {
                            r.get::<_, i64>(0)
                        })?;
                    failed.extend(
                        db.prepare("delete from pending_dav_failures where collection_id = ?1 returning error")?
                            .query_map([id], |r| r.get::<_, String>(0))?
                            .collect::<Result<Vec<_>, _>>()?,
                    );
                }
                Ok((n, failed))
            })
            .await?;
        Ok(
            json!({ "events": list.into_iter().map(|(_, v)| v).collect::<Vec<_>>(), "errors": errors, "pending": pending, "failed": failed }),
        )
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
        let mut f = f;
        if f.attendees.as_ref().is_some_and(|l| !l.is_empty()) {
            f.organizer = Some(self.organizer_for(&cal).await?.ok_or_else(|| refuse(Refusal::BadInput, NO_SENDER))?);
        }
        let uid = store::new_id();
        let url = object_url(&cal, &uid)?;
        let data = events::new_object(&uid, &f).map_err(ical_refused)?;
        let c = self.dav_creds(&cal.account).await?;
        let queued = self.write_object(&cal.id, &c, &url, Some(&data), true, "").await?;
        let mut out = json!({ "id": event_id(&cal.id, &cal.url, &url, ""), "queued": queued });
        self.tell_people(&cal, None, Some(&data), queued, f.attendees.as_deref(), &mut out).await;
        Ok(out)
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
                let row: Option<(String, Vec<u8>)> = self
                    .read(move |db| {
                        db.query_row(
                            "select etag, sealed from dav_objects where collection_id = ?1 and url = ?2",
                            params![ci, u],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()
                    })
                    .await?;
                let Some((etag, sealed)) = row else { return Err(dav_refused(e)) };
                let data = self.secrets.open_for("dav", &sealed, &url)?;
                Some((etag, String::from_utf8_lossy(&data).into_owned()))
            }
        };
        let Some((etag, data)) = obj else {
            return Err(refuse(Refusal::NotFound, "That event was deleted in the meantime."));
        };
        Ok(Target { rid, url, cal, creds, etag, data })
    }

    /// `PATCH /api/calendar/event?id`
    pub async fn update_event(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let f = fields_in(&mut i);
        let mut scope = i.string("scope").unwrap_or_else(|| "series".into());
        if !["series", "occurrence", "following"].contains(&scope.as_str()) {
            i.issue(&["scope"], "Invalid enum value. Expected 'series' | 'occurrence' | 'following'");
        }
        let occurrence_start = text(&mut i, "occurrenceStart", 40);
        // false: the people invited are not mailed about this change (you chose not to tell them)
        let notify = i.bool("notify").unwrap_or(true);
        i.done()?;
        let t = self.target(id).await?;
        let mut f = f;
        if f.attendees.is_some() {
            f.organizer = self.organizer_for(&t.cal).await?; // (also learns what the server knows you by)
            // only the organizer changes who is invited
            let (org, _) = events::people(&t.data).map_err(ical_refused)?;
            let mine = self.mine_for(&t.cal).await?;
            if !org.is_empty() && !mine.contains(&org.to_lowercase()) {
                return Err(refuse(
                    Refusal::BadInput,
                    &format!("Only the organizer ({org}) can change who is invited."),
                ));
            }
            if f.organizer.is_none() && f.attendees.as_ref().is_some_and(|l| !l.is_empty()) {
                return Err(refuse(Refusal::BadInput, NO_SENDER));
            }
        }
        // an invitation you only changed for yourself keeps the organizer's SEQUENCE (RFC 5546 §2.1.4)
        let mine = self.mine_for(&t.cal).await?;
        if scope == "following" {
            if !t.rid.is_empty() && events::has_master(&t.data).map_err(ical_refused)? {
                let uid = store::new_id();
                let (data, rid, new_uid) = (t.data.clone(), t.rid.clone(), uid.clone());
                let (g, at, who) = (f.clone(), occurrence_start.clone(), mine.clone());
                let cut = blocking(move || {
                    let split = events::split(&data, &rid, &new_uid)?;
                    let Some(before) = split.before else { return Ok(None) };
                    let after = events::update_by(&split.after, &rid, "series", &g, at.as_deref(), &who)?;
                    Ok(Some((before, after)))
                })
                .await?
                .map_err(ical_refused)?;
                if let Some((before, after)) = cut {
                    return self.split_series(&t, &before, &uid, &after, f.attendees.as_deref()).await;
                }
            }
            // its first occurrence (or one not of a series): what follows is all of it
            scope = "series".into();
        }
        let (was, rid, g) = (t.data.clone(), t.rid.clone(), f.clone());
        let data = blocking(move || events::update_by(&was, &rid, &scope, &g, occurrence_start.as_deref(), &mine))
            .await?
            .map_err(ical_refused)?;
        let queued = self.write_object(&t.cal.id, &t.creds, &t.url, Some(&data), false, &t.etag).await?;
        let mut out = json!({ "ok": true, "queued": queued });
        if notify {
            self.tell_people(&t.cal, Some(&t.data), Some(&data), queued, f.attendees.as_deref(), &mut out).await;
        }
        Ok(out)
    }

    /// `GET /api/calendar/event/telling?id`: how the people invited to an event would hear of a change to it, asked
    /// before one is made (moving an event asks whether to tell them): "server" (the calendar server emails them
    /// itself, whatever is chosen here), "mail" (from here, so it can be left out), or "none" (nobody to tell from here:
    /// nobody invited, someone else's event, or offline, where nobody is told until the server has the change).
    pub async fn event_telling(&self, id: &str) -> Result<Value, Error> {
        let t = self.target(id).await?;
        let (org, people) = events::people(&t.data).map_err(ical_refused)?;
        let mine = self.mine_for(&t.cal).await?;
        if people.is_empty() || !mine.contains(&org.to_lowercase()) {
            return Ok(json!({ "by": "none" }));
        }
        let s = if offline_changes() && self.is_down(&key(&t.cal.id)) {
            None
        } else {
            self.scheduling_of(&t.cal).await.ok()
        };
        let by = match telling(s.as_ref(), &org, s.is_none()) {
            Telling::Server => "server",
            Telling::Mail => "mail",
            Telling::Offline => "none",
        };
        Ok(json!({ "by": by }))
    }

    /// "This and following events" changed: the new series is saved first (so nothing is lost if the server then
    /// refuses the old one's end), then the old series ends before it. The people invited are sent the shortened series
    /// and the new one.
    async fn split_series(
        &self,
        t: &Target,
        before: &str,
        uid: &str,
        after: &str,
        chosen: Option<&[Person]>,
    ) -> Result<Value, Error> {
        let url = object_url(&t.cal, uid)?;
        let q_new = self.write_object(&t.cal.id, &t.creds, &url, Some(after), true, "").await?;
        let q_old = match self.write_object(&t.cal.id, &t.creds, &t.url, Some(before), false, &t.etag).await {
            Ok(q) => q,
            Err(e) => {
                // the old series stays whole: the copy made of its end goes again
                let _ = self.write_object(&t.cal.id, &t.creds, &url, None, false, "").await;
                return Err(e);
            }
        };
        let mut out = json!({ "ok": true, "queued": q_new || q_old, "id": event_id(&t.cal.id, &t.cal.url, &url, "") });
        self.tell_people(&t.cal, Some(&t.data), Some(before), q_old, None, &mut out).await;
        // the new series' people were invited from here as far as the old one's were; of those named in this change,
        // only the ones the old series didn't have are new
        let old = events::uid_of(&t.data).unwrap_or_default();
        let kept = self.invited_here(&t.cal.id, &old).await.unwrap_or_default();
        let _ = self.set_invited_here(&t.cal.id, uid, kept).await;
        let (_, had) = events::people(&t.data).unwrap_or_default();
        let new: Option<Vec<Person>> = chosen.map(|c| {
            c.iter().filter(|p| !had.iter().any(|h| h.email.eq_ignore_ascii_case(&p.email))).cloned().collect()
        });
        let mut more = json!({});
        self.tell_people(&t.cal, None, Some(after), q_new, new.as_deref(), &mut more).await;
        if let (Value::Object(o), Value::Object(m)) = (&mut out, more) {
            for (k, v) in m {
                o.entry(k).or_insert(v);
            }
        }
        Ok(out)
    }

    /// `POST /api/calendar/event/answer?id`: your answer to an invitation in your calendar (all of its occurrences).
    pub async fn answer_event(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let answer = i.string("answer");
        match &answer {
            None if input.is_object() => i.issue(&["answer"], "Required"),
            Some(a) if !["ACCEPTED", "TENTATIVE", "DECLINED"].contains(&a.as_str()) => {
                i.issue(&["answer"], "Invalid enum value. Expected 'ACCEPTED' | 'TENTATIVE' | 'DECLINED'")
            }
            _ => {}
        }
        i.done()?;
        let t = self.target(id).await?;
        let mine = self.my_addresses(vec![t.cal.account.username.clone()]).await?;
        let data = events::set_answer(&t.data, &mine, &answer.unwrap_or_default()).map_err(ical_refused)?;
        let queued = self.write_object(&t.cal.id, &t.creds, &t.url, Some(&data), false, &t.etag).await?;
        let mut out = json!({ "ok": true, "queued": queued });
        // offline: what the server said last
        let sched = if queued {
            Ok(self.known_scheduling(&t.cal.account.id))
        } else {
            self.scheduling_of(&t.cal).await.map(Some)
        };
        let r = match sched {
            Ok(s) => {
                let mine = self.mine_for(&t.cal).await?;
                self.send_reply(&data, &mine, s.as_ref(), queued, Some(&t.cal.id), None).await
            }
            Err(e) => Err(format!("the calendar server could not be asked whether it sends it itself ({e}).")),
        };
        reply_outcome(r, &mut out);
        Ok(out)
    }

    /// An answer mailed to you to an invitation you sent (METHOD:REPLY, RFC 6047), from `sender`: put on the event with
    /// this UID in your calendars, on the sender's own attendee line (see [`events::apply_reply`]). Ok(Err(why)) when
    /// nothing was changed.
    pub(crate) async fn apply_mailed_reply(
        &self,
        reply_ics: &str,
        uid: &str,
        sender: &str,
    ) -> Result<Result<(), String>, Error> {
        for cal in self.all_calendars().await? {
            if cal.read_only {
                continue;
            }
            let Some((url, _, _)) = self
                .all_objects(&cal.id)
                .await?
                .into_iter()
                .find(|(_, _, d)| events::uid_of(d).is_ok_and(|u| u == uid))
            else {
                continue;
            };
            let creds = self.dav_creds(&cal.account).await?;
            // the server's copy, as answers come in one after another
            let Some(o) = within_wait(client::get_object(&creds, &url)).await.map_err(dav_refused)? else {
                return Ok(Err("the event was deleted".into()));
            };
            let mine = self.mine_for(&cal).await?;
            let (data, reply, from) = (o.data.clone(), reply_ics.to_string(), sender.to_string());
            return Ok(match blocking(move || events::apply_reply(&data, &reply, &mine, &from)).await? {
                Err(e) => Err(e.message),
                Ok(None) => Err("nothing to change (not someone invited, or an answer to an older version)".into()),
                Ok(Some(data)) => {
                    self.write_object(&cal.id, &creds, &url, Some(&data), false, &o.etag).await?;
                    Ok(())
                }
            });
        }
        Ok(Err("no event of yours has it".into()))
    }

    /// What a calendar server said last about invitations (None: not asked yet).
    fn known_scheduling(&self, key: &str) -> Option<client::Scheduling> {
        self.cal_syncs.scheduling.lock().unwrap_or_else(|p| p.into_inner()).get(key).map(|(_, s)| s.clone())
    }

    /// After you answered an invitation (`answered`: the event as answered): its organizer is told. A server that
    /// schedules for the address you were invited at sends the answer itself (RFC 6638); otherwise (Radicale, Baïkal,
    /// DAViCal) it is mailed to the organizer from here (RFC 6047 iMIP, METHOD:REPLY), from your sender address that
    /// was invited (else the mail account the calendar belongs to, `cal_id` or `account_id`). "server", "mail", or
    /// None when there's no one to tell (your own event, or you're not on it).
    pub(crate) async fn send_reply(
        &self,
        answered: &str,
        mine: &[String],
        sched: Option<&client::Scheduling>,
        queued: bool,
        cal_id: Option<&str>,
        account_id: Option<&str>,
    ) -> Result<Option<&'static str>, String> {
        let Some(r) = events::reply(answered, mine).map_err(|e| e.message)? else { return Ok(None) };
        match telling(sched, &r.attendee, queued) {
            Telling::Server => return Ok(Some("server")),
            Telling::Offline => return Err(OFFLINE_REPLY.into()),
            Telling::Mail => {}
        }
        // the organizer's address comes from the invitation: one with a line break in it would add a header line
        if !email_ok(&r.organizer) {
            return Err(format!(
                "the organizer's address ({}) can't be mailed.",
                r.organizer.chars().filter(|c| !c.is_control()).collect::<String>()
            ));
        }
        let (c, a) = (cal_id.unwrap_or_default().to_string(), account_id.unwrap_or_default().to_string());
        let ids: Vec<(String, String, String)> = self
            .read(move |db| {
                db.prepare(
                    "select i.account_id, i.name, i.email from identities i join accounts a on a.id = i.account_id where i.email <> ''
                     order by i.account_id = ?2 desc, exists (select 1 from calendar_links l where l.account_id = i.account_id and l.collection_id = ?1) desc,
                       i.is_default desc, a.created_at, a.rowid",
                )?
                .query_map(params![c, a], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
            })
            .await
            .map_err(|e| e.to_string())?;
        let Some((account, name, email)) =
            ids.iter().find(|i| i.2.eq_ignore_ascii_case(&r.attendee)).or(ids.first()).cloned()
        else {
            return Err("no mail account here can send it.".into());
        };
        let to = vec![r.organizer.clone()];
        let raw = itip_mail(&name, &email, &to, "REPLY", &r.ics);
        let p =
            crate::compose::Prepared { raw, from: email.clone(), to, copies: Vec::new(), message_id: String::new() };
        self.deliver(&account, &p, async || Ok(())).await.map_err(|e| e.to_string())?;
        Ok(Some("mail"))
    }

    /// `DELETE /api/calendar/event?id&scope`: one occurrence of a series, or (an object with only occurrences, someone
    /// invited to just those) that one; otherwise the whole event.
    pub async fn remove_event(&self, id: &str, scope: Option<&str>) -> Result<Value, Error> {
        let t = self.target(id).await?;
        let master = t.rid.is_empty() || events::has_master(&t.data).map_err(ical_refused)?;
        let one = !t.rid.is_empty() && (scope == Some("occurrence") || !master);
        let (was, rid) = (t.data.clone(), t.rid.clone());
        let data = if one {
            blocking(move || events::remove_occurrence(&was, &rid)).await?.map_err(ical_refused)?
        } else if scope == Some("following") && !t.rid.is_empty() {
            // the series ends before it (from its first occurrence: all of it goes)
            blocking(move || events::split(&was, &rid, &store::new_id())).await?.map_err(ical_refused)?.before
        } else {
            None
        };
        let queued = self.write_object(&t.cal.id, &t.creds, &t.url, data.as_deref(), false, &t.etag).await?;
        let mut out = json!({ "ok": true });
        self.tell_people(&t.cal, Some(&t.data), data.as_deref(), queued, None, &mut out).await;
        Ok(out)
    }

    // ---- the people invited ----

    /// What the calendar's server does about invitations: asked (OPTIONS) once in a while per connected server.
    async fn scheduling_of(&self, cal: &Col) -> Result<client::Scheduling, Error> {
        let c = self.dav_creds(&cal.account).await?;
        let home =
            if cal.account.calendar_home.is_empty() { cal.url.clone() } else { cal.account.calendar_home.clone() };
        self.scheduling_at(&cal.account.id, &c, &home).await.map_err(dav_refused)
    }

    /// What a server does about invitations, asked at `home` and kept for a while under `key` (a connection's id).
    pub(crate) async fn scheduling_at(&self, key: &str, c: &Creds, home: &str) -> Result<client::Scheduling, DavError> {
        if let Some((at, s)) = self.cal_syncs.scheduling.lock().unwrap_or_else(|p| p.into_inner()).get(key)
            && at.elapsed() < SCHEDULING_FOR
        {
            return Ok(s.clone());
        }
        let s = within_wait(client::scheduling(c, home)).await?;
        self.cal_syncs
            .scheduling
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key.to_string(), (Instant::now(), s.clone()));
        Ok(s)
    }

    /// The people you invited to an event (by its UID) from this app: the only ones it mails about the event.
    async fn invited_here(&self, cal_id: &str, uid: &str) -> Result<Vec<String>, Error> {
        let (c, u) = (cal_id.to_string(), uid.to_string());
        self.read(move |db| {
            db.prepare("select email from invited_here where collection_id = ?1 and uid = ?2")?
                .query_map(params![c, u], |r| r.get(0))?
                .collect()
        })
        .await
    }

    /// Writes down who has been invited to an event from here (none: the event is forgotten).
    async fn set_invited_here(&self, cal_id: &str, uid: &str, emails: Vec<String>) -> Result<(), Error> {
        let (c, u) = (cal_id.to_string(), uid.to_string());
        self.read(move |db| {
            db.execute("delete from invited_here where collection_id = ?1 and uid = ?2", params![c, u])?;
            for e in emails.iter().take(MAX_ATTENDEES) {
                db.execute(
                    "insert into invited_here (collection_id, uid, email) values (?1, ?2, ?3) on conflict do nothing",
                    params![c, u, e.to_lowercase()],
                )?;
            }
            Ok::<_, store::rusqlite::Error>(())
        })
        .await?;
        Ok(())
    }

    /// Your addresses (lower case) for events in this calendar: your sender addresses, your Nextcloud address, the
    /// connection's user name, and what its server knows you by when it has said so.
    async fn mine_for(&self, cal: &Col) -> Result<Vec<String>, Error> {
        let mut extra = vec![cal.account.username.clone()];
        if let Some((_, s)) = self.cal_syncs.scheduling.lock().unwrap_or_else(|p| p.into_inner()).get(&cal.account.id) {
            extra.extend(s.addresses.iter().cloned());
        }
        self.my_addresses(extra).await
    }

    /// Your sender identities, the one of the mail account whose invitations go to this calendar first, then each
    /// account's default: (account id, name, email).
    async fn identities_for(&self, cal_id: &str) -> Result<Vec<(String, String, String)>, Error> {
        let c = cal_id.to_string();
        self.read(move |db| {
            db.prepare(
                "select i.account_id, i.name, i.email from identities i join accounts a on a.id = i.account_id where i.email <> ''
                 order by exists (select 1 from calendar_links l where l.account_id = i.account_id and l.collection_id = ?1) desc, i.is_default desc, a.created_at, a.rowid",
            )?
            .query_map([c], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
        })
        .await
    }

    /// Who invites people to an event in this calendar. A server that sends the invitations itself only does so for
    /// one of the addresses it knows for you; otherwise the address you send mail from (the account whose invitations
    /// go to this calendar, else your first). None when there is none.
    async fn organizer_for(&self, cal: &Col) -> Result<Option<Person>, Error> {
        let ids = self.identities_for(&cal.id).await?;
        let person = |(_, name, email): &(String, String, String)| Person { email: email.clone(), name: name.clone() };
        if let Ok(s) = self.scheduling_of(cal).await
            && s.auto
            && !s.addresses.is_empty()
        {
            return Ok(Some(match ids.iter().find(|i| s.addresses.iter().any(|a| a.eq_ignore_ascii_case(&i.2))) {
                Some(i) => person(i),
                None => {
                    Person { email: s.addresses[0].clone(), name: ids.first().map(|i| i.1.clone()).unwrap_or_default() }
                }
            }));
        }
        if let Some(i) = ids.first() {
            return Ok(Some(person(i)));
        }
        let u = &cal.account.username;
        Ok(email_ok(u).then(|| Person { email: u.clone(), name: String::new() }))
    }

    /// After a change to an event you organize: a server that schedules (RFC 6638: Nextcloud, Fastmail, iCloud) has
    /// emailed the people invited itself; for one that doesn't (Radicale, Baïkal), they are sent the invitation, the
    /// change or the cancellation here (RFC 6047 iMIP), from your mail account with the organizer's address. What was
    /// done goes into `out` ("invitations": "server" or "mail", or "invitationError"); the change itself stands.
    /// `queued`: the server couldn't be reached and the change waits to be sent (see [`telling`]).
    ///
    /// Mail goes only to people invited from this app on this device: `chosen`, the people named in this change (of
    /// those, the ones the event didn't have before), and those written down when they were ([`Core::invited_here`]).
    /// Anyone else on the event was put there by someone else (a shared calendar, another app, a file), and the
    /// organizer it names proves nothing, as whoever wrote the event chose it: mail from your account to people you
    /// never invited would be theirs, not yours. They are left out, and `out` says so.
    async fn tell_people(
        &self,
        cal: &Col,
        before: Option<&str>,
        after: Option<&str>,
        queued: bool,
        chosen: Option<&[Person]>,
        out: &mut Value,
    ) {
        let r = self.tell_people_now(cal, before, after, queued, chosen).await;
        if let Value::Object(o) = out {
            match r {
                Ok((how, left_out)) => {
                    if let Some(how) = how {
                        o.insert("invitations".into(), json!(how));
                    }
                    if left_out {
                        o.insert("invitationError".into(), json!(LEFT_OUT));
                    }
                }
                Err(e) => {
                    crate::note!("invitations not sent: {e}");
                    o.insert("invitationError".into(), json!(format!("The people invited were not emailed: {e}")));
                }
            }
        }
    }

    /// What was done ("server", "mail" or nothing), and whether someone on the event was left out (see [`Core::tell_people`]).
    async fn tell_people_now(
        &self,
        cal: &Col,
        before: Option<&str>,
        after: Option<&str>,
        queued: bool,
        chosen: Option<&[Person]>,
    ) -> Result<(Option<&'static str>, bool), String> {
        let read =
            |d: Option<&str>| d.map(events::people).transpose().map(Option::unwrap_or_default).map_err(|e| e.message);
        let ((org_b, mut was), (org_a, mut now)) = (read(before)?, read(after)?);
        // the guest list comes from the calendar object, which others can write: an address that isn't one (a line
        // break in it would add a header line to the mail) is nobody to mail
        was.retain(|p| email_ok(&p.email));
        now.retain(|p| email_ok(&p.email));
        let uid = after.or(before).and_then(|d| events::uid_of(d).ok()).unwrap_or_default();
        if was.is_empty() && now.is_empty() {
            if after.is_none() {
                let _ = self.set_invited_here(&cal.id, &uid, Vec::new()).await;
            }
            return Ok((None, false));
        }
        let org = if org_a.is_empty() { org_b } else { org_a };
        let mine = self.mine_for(cal).await.map_err(|e| e.to_string())?;
        if !mine.contains(&org.to_lowercase()) {
            return Ok((None, false)); // someone else's event: telling people is up to them
        }
        let has = |list: &[Person], p: &Person| list.iter().any(|x| x.email.eq_ignore_ascii_case(&p.email));
        // who was invited from here: as written down, and whom this change adds
        let mut allowed = self.invited_here(&cal.id, &uid).await.map_err(|e| e.to_string())?;
        allowed.extend(chosen.unwrap_or_default().iter().filter(|p| !has(&was, p)).map(|p| p.email.to_lowercase()));
        let still: Vec<String> =
            allowed.iter().filter(|e| now.iter().any(|p| p.email.eq_ignore_ascii_case(e))).cloned().collect();
        self.set_invited_here(&cal.id, &uid, if after.is_some() { still } else { Vec::new() })
            .await
            .map_err(|e| e.to_string())?;
        let s =
            if queued {
                // offline: what the server said last
                self.cal_syncs
                    .scheduling
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(&cal.account.id)
                    .map(|(_, s)| s.clone())
            } else {
                Some(self.scheduling_of(cal).await.map_err(|e| {
                    format!("the calendar server could not be asked whether it sends them itself ({e}).")
                })?)
            };
        let how = telling(s.as_ref(), &org, queued);
        if how == Telling::Server {
            return Ok((Some("server"), false));
        }
        let mut left_out = false;
        let mut mailable = |to: Vec<String>| {
            let (to, out) = mailable(to, &allowed);
            left_out |= out > 0;
            to
        };
        let removed: Vec<String> = was.iter().filter(|p| !has(&now, p)).map(|p| p.email.clone()).collect();
        let mut mails: Vec<(&str, String, Vec<String>)> = Vec::new();
        match (before, after) {
            (_, Some(a)) => {
                let changed = match before {
                    Some(b) => events::invitation_text(b).ok() != events::invitation_text(a).ok(),
                    None => true,
                };
                let to = mailable(now.iter().filter(|p| changed || !has(&was, p)).map(|p| p.email.clone()).collect());
                if !to.is_empty() {
                    mails.push(("REQUEST", events::request(a).map_err(|e| e.message)?, to));
                }
                let removed = mailable(removed);
                if !removed.is_empty()
                    && let Some(b) = before
                {
                    mails.push(("CANCEL", events::cancel(b, Some(&removed)).map_err(|e| e.message)?, removed));
                }
            }
            (Some(b), None) => {
                let to = mailable(was.iter().map(|p| p.email.clone()).collect());
                if !to.is_empty() {
                    mails.push(("CANCEL", events::cancel(b, Some(&to)).map_err(|e| e.message)?, to));
                }
            }
            (None, None) => {}
        }
        if mails.is_empty() {
            return Ok((None, left_out));
        }
        if how == Telling::Offline {
            return Err(OFFLINE_INVITES.into());
        }
        let ids = self.identities_for(&cal.id).await.map_err(|e| e.to_string())?;
        let Some((account, name, email)) = ids.into_iter().find(|i| i.2.eq_ignore_ascii_case(&org)) else {
            return Err(format!("no mail account here sends as {org}."));
        };
        for (method, ics, to) in mails {
            let raw = itip_mail(&name, &email, &to, method, &ics);
            let p = crate::compose::Prepared {
                raw,
                from: email.clone(),
                to,
                copies: Vec::new(),
                message_id: String::new(),
            };
            self.deliver(&account, &p, async || Ok(())).await.map_err(|e| e.to_string())?;
        }
        Ok((Some("mail"), left_out))
    }

    // ---- free and busy ----

    /// The schedule outbox of a calendar's server (asked once in a while), when the server schedules.
    async fn outbox_of(&self, cal: &Col) -> Option<String> {
        let key = cal.account.id.clone();
        if let Some((at, o)) = self.cal_syncs.outboxes.lock().unwrap_or_else(|p| p.into_inner()).get(&key)
            && at.elapsed() < SCHEDULING_FOR
        {
            return o.clone();
        }
        let c = self.dav_creds(&cal.account).await.ok()?;
        let home =
            if cal.account.calendar_home.is_empty() { cal.url.clone() } else { cal.account.calendar_home.clone() };
        let o = match tokio::time::timeout(FREE_BUSY_WAIT, client::schedule_outbox(&c, &home)).await {
            Ok(Ok(o)) => o,
            _ => return None, // asked again next time
        };
        self.cal_syncs.outboxes.lock().unwrap_or_else(|p| p.into_inner()).insert(key, (Instant::now(), o.clone()));
        o
    }

    /// `POST /api/calendar/freebusy`: when you and the people asked about are busy in [from, to). Yours from your shown
    /// calendars here (the event `uid` being edited left out, and what you said no to, all-day and free-time events);
    /// theirs from the calendar servers that answer free/busy questions (RFC 6638: Nextcloud, and others that schedule),
    /// the calendar `calendarId`'s server first. `busy` null: no server knows them.
    pub async fn free_busy(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let (from_s, to_s) = (text(&mut i, "from", 40), text(&mut i, "to", 40));
        let cal_id = i.string("calendarId");
        let uid = text(&mut i, "uid", 1000).unwrap_or_default();
        let asked: Vec<String> = i
            .array("people")
            .into_iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_lowercase())
            .filter(|s| email_ok(s))
            .collect();
        i.done()?;
        let (Some(from), Some(to)) =
            (from_s.as_deref().and_then(events::js_date_parse), to_s.as_deref().and_then(events::js_date_parse))
        else {
            return Err(refuse(Refusal::BadInput, "Give a time range (from, to)."));
        };
        if to <= from || to - from > FREE_BUSY_RANGE {
            return Err(refuse(Refusal::BadInput, "Ask for at most a week at a time."));
        }
        let cals = self.shown_calendars().await?;
        let me: HashSet<String> =
            self.my_addresses(cals.iter().map(|c| c.account.username.clone()).collect()).await?.into_iter().collect();
        let mut mine: Vec<Busy> = Vec::new();
        let mut budget = Budget::default();
        for cal in &cals {
            for (_, found) in self.expanded(cal, from, to, &mut budget).await? {
                for e in found {
                    if e.all_day || e.transparent || e.status == "CANCELLED" || (!uid.is_empty() && e.uid == uid) {
                        continue;
                    }
                    let answer = if me.contains(&e.organizer.to_lowercase()) {
                        None
                    } else {
                        e.attendees.iter().find(|a| me.contains(&a.email.to_lowercase())).map(|a| a.status.clone())
                    };
                    if answer.as_deref() == Some("DECLINED") {
                        continue;
                    }
                    let (Some(s), Some(en)) = (events::js_date_parse(&e.start), events::js_date_parse(&e.end)) else {
                        continue;
                    };
                    mine.push(Busy {
                        start: s.max(from),
                        end: en.min(to),
                        tentative: answer.as_deref() == Some("TENTATIVE") || e.status == "TENTATIVE",
                    });
                }
            }
        }
        mine.sort_by_key(|b| (b.start, b.end));
        let mut people: Vec<String> = Vec::new();
        for p in asked {
            if !me.contains(&p) && !people.contains(&p) && people.len() < FREE_BUSY_PEOPLE {
                people.push(p);
            }
        }
        let key = |p: &str| format!("{p} {from} {to}");
        let mut known: HashMap<String, Option<Vec<Busy>>> = HashMap::new();
        {
            let cache = self.cal_syncs.free_busy.lock().unwrap_or_else(|p| p.into_inner());
            for p in &people {
                if let Some((at, v)) = cache.get(&key(p))
                    && at.elapsed() < FREE_BUSY_FOR
                {
                    known.insert(p.clone(), v.clone());
                }
            }
        }
        let mut left: Vec<String> = people.iter().filter(|p| !known.contains_key(*p)).cloned().collect();
        if !left.is_empty() {
            // one calendar per server, the event's own first
            let mut servers: Vec<&Col> = Vec::new();
            let all = self.all_calendars().await.unwrap_or_default();
            for c in cals.iter().chain(all.iter()) {
                if !servers.iter().any(|s| s.account.id == c.account.id) {
                    servers.push(c);
                }
            }
            if let Some(id) = &cal_id {
                servers.sort_by_key(|c| c.id != *id);
            }
            for cal in servers {
                if left.is_empty() {
                    break;
                }
                let Ok(s) = self.scheduling_of(cal).await else { continue };
                if !s.auto {
                    continue;
                }
                let Some(outbox) = self.outbox_of(cal).await else { continue };
                let Ok(Some(org)) = self.organizer_for(cal).await else { continue };
                let Ok(c) = self.dav_creds(&cal.account).await else { continue };
                let ics = events::free_busy_request(&store::new_id(), &org.email, &left, from, to);
                let Ok(Ok(answers)) = tokio::time::timeout(FREE_BUSY_WAIT, client::free_busy(&c, &outbox, &ics)).await
                else {
                    continue;
                };
                for a in answers {
                    let who = a.recipient.to_lowercase();
                    if !a.status.starts_with("2.") || !left.contains(&who) {
                        continue;
                    }
                    let Ok(list) = events::busy_times(&a.data) else { continue };
                    known.insert(
                        who.clone(),
                        Some(
                            list.into_iter()
                                .map(|b| Busy { start: b.start.max(from), end: b.end.min(to), ..b })
                                .filter(|b| b.end > b.start)
                                .collect(),
                        ),
                    );
                    left.retain(|p| *p != who);
                }
            }
            let mut cache = self.cal_syncs.free_busy.lock().unwrap_or_else(|p| p.into_inner());
            cache.retain(|_, (at, _)| at.elapsed() < FREE_BUSY_FOR);
            for p in &people {
                let v = known.entry(p.clone()).or_insert(None).clone();
                cache.insert(key(p), (Instant::now(), v));
            }
        }
        let list: Vec<Value> =
            people.iter().map(|p| json!({ "email": p, "busy": known.get(p).cloned().flatten() })).collect();
        Ok(json!({ "me": mine, "people": list }))
    }

    /// Every calendar connected (shown or not).
    async fn all_calendars(&self) -> Result<Vec<Col>, Error> {
        let ids: Vec<String> = self
            .read(|db| {
                db.prepare(&format!(
                    "select id from dav_collections c where kind = 'calendar' and {EVENTS} order by rowid"
                ))?
                .query_map([], |r| r.get(0))?
                .collect()
            })
            .await?;
        let mut out = Vec::new();
        for id in ids {
            out.push(self.collection(&id, Some("calendar")).await?);
        }
        Ok(out)
    }

    // ---- .ics files ----

    /// Every object copied of a calendar: (url, etag, data).
    async fn all_objects(&self, cal_id: &str) -> Result<Vec<(String, String, String)>, Error> {
        let c = cal_id.to_string();
        let rows: Vec<(String, String, Vec<u8>)> = self
            .read(move |db| {
                db.prepare("select url, etag, sealed from dav_objects where collection_id = ?1 order by url")?
                    .query_map([c], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect()
            })
            .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(url, etag, sealed)| {
                self.secrets
                    .open_for("dav", &sealed, &url)
                    .ok()
                    .map(|b| (url, etag, String::from_utf8_lossy(&b).into_owned()))
            })
            .collect())
    }

    /// The copy of a calendar brought up to date when the server answers soon; otherwise it is used as it is.
    async fn fresh_copy(&self, cal: &Col) {
        let (core, c) = (self.clone(), cal.clone());
        let task = tokio::spawn(async move { core.sync_calendar(&c).await });
        let _ = tokio::time::timeout(VIEW_WAIT, task).await;
    }

    /// `GET /api/calendar/calendars/{id}/export`: the calendar as one .ics file (file name, content).
    pub async fn export_calendar(&self, id: &str) -> Result<(String, Vec<u8>), Error> {
        let cal = self.collection(id, Some("calendar")).await?;
        self.fresh_copy(&cal).await;
        let objects: Vec<String> = self.all_objects(&cal.id).await?.into_iter().map(|o| o.2).collect();
        Ok((file_name(&cal.name, "Calendar"), events::merge(&objects, &cal.name).into_bytes()))
    }

    /// `GET /api/calendar/event/export?id`: the event (a series with its changed occurrences) as an .ics file.
    pub async fn export_event(&self, id: &str) -> Result<(String, Vec<u8>), Error> {
        let (cal_id, name, _) = parse_event_id(id)?;
        let cal = self.collection(&cal_id, Some("calendar")).await?;
        let url = inside(&cal.url, &name, "That event was not found.")?;
        let (ci, u) = (cal.id.clone(), url.clone());
        let sealed: Option<Vec<u8>> = self
            .read(move |db| {
                db.query_row(
                    "select sealed from dav_objects where collection_id = ?1 and url = ?2",
                    params![ci, u],
                    |r| r.get(0),
                )
                .optional()
            })
            .await?;
        let data = match sealed.and_then(|s| self.secrets.open_for("dav", &s, &url).ok()) {
            Some(b) => String::from_utf8_lossy(&b).into_owned(),
            None => {
                let c = self.dav_creds(&cal.account).await?;
                within_wait(client::get_object(&c, &url))
                    .await
                    .map_err(dav_refused)?
                    .ok_or_else(|| refuse(Refusal::NotFound, "That event was not found."))?
                    .data
            }
        };
        let root = crate::dav::ical::parse(&data).map_err(ical_refused)?;
        let title = root.subs("vevent").next().map(|e| e.text("summary")).unwrap_or_default();
        Ok((file_name(&title, "Event"), events::merge(&[data], "").into_bytes()))
    }

    /// `POST /api/calendar/import` { calendarId, ics }: the events of an .ics file into a calendar; one it already has
    /// (the same UID) is replaced by the file's. Nobody invited is emailed: the events are copied, not sent, and without
    /// their organizer and the people they invite ([`events::import_objects`]), so a server that sends invitations itself
    /// has nobody to send them to.
    pub async fn import_events(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let cal_id = i.string("calendarId");
        let ics = i.string("ics");
        if input.is_object() {
            if cal_id.is_none() {
                i.issue(&["calendarId"], "Required");
            }
            if ics.is_none() {
                i.issue(&["ics"], "Required");
            }
        }
        i.done()?;
        let cal = self.collection(&cal_id.unwrap_or_default(), Some("calendar")).await?;
        if cal.read_only {
            return Err(read_only(&cal));
        }
        let objects = blocking(move || events::import_objects(&ics.unwrap_or_default(), store::new_id))
            .await?
            .map_err(ical_refused)?;
        if objects.is_empty() {
            return Err(refuse(Refusal::BadInput, "There are no events in this file."));
        }
        if objects.len() > MAX_IMPORT {
            return Err(refuse(
                Refusal::BadInput,
                &format!("This file has {} events; at most {MAX_IMPORT} can be imported at once.", objects.len()),
            ));
        }
        self.fresh_copy(&cal).await;
        let mut have: HashMap<String, (String, String)> = HashMap::new();
        for (url, etag, data) in self.all_objects(&cal.id).await? {
            if let Ok(uid) = events::uid_of(&data) {
                have.insert(uid, (url, etag));
            }
        }
        let c = self.dav_creds(&cal.account).await?;
        let (mut added, mut updated, mut queued) = (0, 0, false);
        let mut failed: Vec<String> = Vec::new();
        for (uid, data) in &objects {
            let r = match have.get(uid) {
                Some((url, etag)) => {
                    self.write_object(&cal.id, &c, url, Some(data), false, etag).await.map(|q| (q, true))
                }
                None => match object_url(&cal, &object_name(uid)) {
                    Ok(url) => self.write_object(&cal.id, &c, &url, Some(data), true, "").await.map(|q| (q, false)),
                    Err(e) => Err(e),
                },
            };
            match r {
                Ok((q, was)) => {
                    queued |= q;
                    if was { updated += 1 } else { added += 1 }
                }
                Err(e) => {
                    if failed.len() < 20 {
                        let title = crate::dav::ical::parse(data)
                            .ok()
                            .and_then(|r| r.subs("vevent").next().map(|e| e.text("summary")))
                            .filter(|t| !t.trim().is_empty())
                            .unwrap_or_else(|| "(no title)".into());
                        failed.push(format!("{title}: {e}"));
                    }
                }
            }
        }
        let n_failed = objects.len() - added - updated;
        Ok(json!({ "added": added, "updated": updated, "failed": n_failed, "errors": failed, "queued": queued }))
    }

    // ---- colours ----

    /// `PATCH /api/calendar/calendars/{id}` { color }: the calendar's colour, here and (where the server allows it) on
    /// the server, so other apps show it too.
    pub async fn set_calendar_color(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let color = i.string("color").map(|c| c.to_lowercase());
        match &color {
            None if input.is_object() => i.issue(&["color"], "Required"),
            Some(c) if !color_ok(c) => i.issue(&["color"], "Invalid"),
            _ => {}
        }
        i.done()?;
        let cal = self.collection(id, Some("calendar")).await?;
        let color = color.unwrap_or_default();
        let (cid, c) = (cal.id.clone(), color.clone());
        self.read(move |db| db.execute("update dav_collections set color = ?2 where id = ?1", params![cid, c])).await?;
        let on_server = self.color_to_server(&cal, &color).await;
        Ok(json!({ "ok": true, "color": color, "onServer": on_server }))
    }

    /// Writes a calendar's colour to its server (PROPPATCH calendar-color); whether the server took it. A calendar
    /// shared read-only, or a server that refuses or isn't there, keeps the colour here only.
    pub(crate) async fn color_to_server(&self, cal: &Col, color: &str) -> bool {
        if cal.read_only || !color_ok(color) {
            return false;
        }
        let Ok(c) = self.dav_creds(&cal.account).await else { return false };
        matches!(
            tokio::time::timeout(FREE_BUSY_WAIT, client::set_calendar_color(&c, &cal.url, color)).await,
            Ok(Ok(true))
        )
    }

    // ---- reminders ----

    /// `GET /api/calendar/settings`: the reminder new events start with (minutes before; null for none).
    pub async fn calendar_settings(&self) -> Result<Value, Error> {
        let v = self.setting(DEFAULT_REMINDER).await?;
        let r = match v.as_deref() {
            None => Some(15),
            Some("none") => None,
            Some(n) => n.parse::<i64>().ok().filter(|n| (0..=MAX_REMINDER).contains(n)).or(Some(15)),
        };
        Ok(json!({ "defaultReminder": r }))
    }

    /// `PATCH /api/calendar/settings`
    pub async fn set_calendar_settings(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let r = match i.get("defaultReminder") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(_) => {
                let m = i.int("defaultReminder");
                if m.is_some_and(|m| !(0..=MAX_REMINDER).contains(&m)) {
                    i.issue(&["defaultReminder"], &format!("Number must be between 0 and {MAX_REMINDER}"));
                }
                m.map(Some)
            }
        };
        i.done()?;
        if let Some(r) = r {
            let v = r.map(|m| m.to_string()).unwrap_or_else(|| "none".into());
            self.set_setting(DEFAULT_REMINDER, Some(&v)).await?;
        }
        self.calendar_settings().await
    }
}

/// `#rrggbb`.
fn color_ok(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// Where a new object with this name goes in a calendar.
pub(crate) fn object_url(cal: &Col, name: &str) -> Result<String, Error> {
    let base = url::Url::parse(&if cal.url.ends_with('/') { cal.url.clone() } else { format!("{}/", cal.url) })
        .map_err(|_| refuse(Refusal::NotFound, "That calendar was not found."))?;
    Ok(base
        .join(&format!("{name}.ics"))
        .map_err(|_| refuse(Refusal::NotFound, "That calendar was not found."))?
        .to_string())
}

/// The name of an imported object: its UID when that is a plain one, otherwise a new name.
fn object_name(uid: &str) -> String {
    if !uid.is_empty()
        && uid.len() <= 120
        && uid.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && !uid.starts_with('.')
    {
        uid.to_string()
    } else {
        store::new_id()
    }
}

/// A file name for a download: the name without what file systems refuse, and .ics.
fn file_name(name: &str, fallback: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let clean: String = clean.chars().take(80).collect();
    format!("{}.ics", if clean.is_empty() { fallback } else { &clean })
}

const NO_SENDER: &str = "Add a mail account first: invitations are sent from your email address.";
const OFFLINE_INVITES: &str = "the calendar server could not be reached (offline). The change is saved here and goes to the server later; tell \
    them yourself, or change the event again once you are online.";

const OFFLINE_REPLY: &str = "the calendar server could not be reached (offline). Your answer is saved here and goes to the server later; \
    tell the organizer yourself, or answer again once you are online.";

/// How the organizer heard of your answer, into a response: "reply" ("server" or "mail"), or "invitationError".
pub(crate) fn reply_outcome(r: Result<Option<&'static str>, String>, out: &mut Value) {
    let Value::Object(o) = out else { return };
    match r {
        Ok(Some(how)) => {
            o.insert("reply".into(), json!(how));
        }
        Ok(None) => {}
        Err(e) => {
            crate::note!("answer not sent to the organizer: {e}");
            o.insert("invitationError".into(), json!(format!("The organizer was not emailed your answer: {e}")));
        }
    }
}

const LEFT_OUT: &str =
    "Some people on this event were not emailed, as they were not invited from Brevduva on this device.";

/// Of `to`, the people mail may go to: invited from here (`allowed`, lower case), with an address mail can go to, each
/// once, at most [`MAX_ATTENDEES`]. And how many were left out.
fn mailable(to: Vec<String>, allowed: &[String]) -> (Vec<String>, usize) {
    let n = to.len();
    let mut out: Vec<String> = Vec::new();
    for e in to {
        if out.len() < MAX_ATTENDEES
            && email_ok(&e)
            && allowed.contains(&e.to_lowercase())
            && !out.iter().any(|x| x.eq_ignore_ascii_case(&e))
        {
            out.push(e);
        }
    }
    let left = n - out.len();
    (out, left)
}

/// How the people invited hear of a change.
#[derive(Debug, PartialEq)]
enum Telling {
    /// The calendar server emails them: it schedules (RFC 6638), and the organizer is one of the addresses it knows for
    /// you (it schedules for no other).
    Server,
    /// Mail from here (RFC 6047).
    Mail,
    /// Nobody now: the change only waits to be sent (offline), and mailing them a change the server may yet refuse
    /// would tell them of one that never happened.
    Offline,
}

/// `s`: what the server does about invitations (None: not known, offline); `org`: the event's organizer.
fn telling(s: Option<&client::Scheduling>, org: &str, queued: bool) -> Telling {
    match s {
        Some(s) if s.auto && s.addresses.iter().any(|a| a.eq_ignore_ascii_case(org)) => Telling::Server,
        _ if queued => Telling::Offline,
        _ => Telling::Mail,
    }
}

/// An invitation, change or cancellation as an email (RFC 6047): a few plain words, and the iCalendar part calendar
/// apps act on (text/calendar with its METHOD).
fn itip_mail(from_name: &str, from_email: &str, to: &[String], method: &str, ics: &str) -> Vec<u8> {
    use crate::mail::compose::{encode_header_text, new_message_id, one_line};
    let root = crate::dav::ical::parse(ics).ok();
    let ev = root.as_ref().and_then(|r| r.subs("vevent").next());
    let field = |k: &str| ev.map(|e| e.text(k)).unwrap_or_default();
    let title = Some(field("summary")).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "(no title)".into());
    let when = ev.and_then(|e| e.first("dtstart")).map(when_text).unwrap_or_default();
    let who = if from_name.trim().is_empty() { from_email.to_string() } else { from_name.trim().to_string() };
    let updated =
        ev.and_then(|e| e.first("sequence")).and_then(|p| p.value.trim().parse::<i64>().ok()).unwrap_or(0) > 0;
    let answer =
        ev.and_then(|e| e.first("attendee")).and_then(|a| a.param("partstat")).unwrap_or_default().to_uppercase();
    let (subject, lead) = match method {
        "CANCEL" => (format!("Cancelled: {title}"), format!("{who} has cancelled this event.")),
        "REPLY" => match answer.as_str() {
            "ACCEPTED" => (format!("Accepted: {title}"), format!("{who} has accepted this invitation.")),
            "DECLINED" => (format!("Declined: {title}"), format!("{who} has declined this invitation.")),
            _ => (format!("Tentative: {title}"), format!("{who} has tentatively accepted this invitation.")),
        },
        _ if updated => (format!("Updated invitation: {title}"), format!("{who} has changed this event.")),
        _ => (format!("Invitation: {title}"), format!("{who} invites you to this event.")),
    };
    let mut text = format!("{lead}\n\n{title}\nWhen: {when}\n");
    let place = field("location");
    if !place.trim().is_empty() {
        text.push_str(&format!("Where: {place}\n"));
    }
    let notes = field("description");
    if !notes.trim().is_empty() && method == "REQUEST" {
        text.push_str(&format!("\n{notes}\n"));
    }
    if method == "REQUEST" {
        text.push_str("\nAnswer in your calendar app: it reads the invitation in this message.\n");
    }
    let b64 = |s: &str| {
        let e = base64::engine::general_purpose::STANDARD.encode(s.as_bytes());
        e.as_bytes().chunks(76).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join("\r\n")
    };
    let mut rnd = [0u8; 12];
    let _ = getrandom::fill(&mut rnd);
    let boundary = format!("--_brevduva_itip_{}", rnd.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let from_email = one_line(from_email);
    let from_email = from_email.trim();
    let from = crate::mail::compose::mailbox(from_name, from_email);
    let date = brevduva_time::format_utc(store::now_ms(), "%a, %d %b %Y %H:%M:%S +0000");
    let ics = ics.replace("\r\n", "\n").replace('\n', "\r\n");
    let head = [
        format!("From: {from}"),
        format!("To: {}", to.iter().map(|t| one_line(t)).collect::<Vec<_>>().join(",\r\n ")),
        format!("Subject: {}", encode_header_text(&one_line(&subject))),
        format!("Message-ID: {}", new_message_id(from_email)),
        format!("Date: {date}"),
        "MIME-Version: 1.0".into(),
        format!("Content-Type: multipart/alternative; boundary=\"{boundary}\""),
    ];
    let parts = [
        head.join("\r\n"),
        String::new(),
        format!("--{boundary}"),
        "Content-Type: text/plain; charset=utf-8".into(),
        "Content-Transfer-Encoding: base64".into(),
        String::new(),
        b64(&text.replace('\n', "\r\n")),
        format!("--{boundary}"),
        format!("Content-Type: text/calendar; charset=utf-8; method={method}"),
        "Content-Transfer-Encoding: base64".into(),
        String::new(),
        b64(&ics),
        format!("--{boundary}--"),
        String::new(),
    ];
    parts.join("\r\n").into_bytes()
}

/// A DTSTART as people read it: 2026-03-19 09:00 (Europe/Stockholm), or the day.
fn when_text(p: &crate::dav::ical::Prop) -> String {
    let v = p.value.trim();
    let d = |a: usize, b: usize| v.get(a..b).unwrap_or_default();
    if v.len() < 15 {
        return format!("{}-{}-{}", d(0, 4), d(4, 6), d(6, 8));
    }
    let zone = if v.ends_with('Z') { "UTC".to_string() } else { p.param("tzid").unwrap_or_default() };
    let zone = if zone.is_empty() { String::new() } else { format!(" ({zone})") };
    format!("{}-{}-{} {}:{}{zone}", d(0, 4), d(4, 6), d(6, 8), d(9, 11), d(11, 13))
}

/// The server's copy is the one made here: it carries the same LAST-MODIFIED stamp (written with each change here).
async fn already_there(c: &Creds, url: &str, ours: &str) -> bool {
    let Some(stamp) = ours
        .split(['\r', '\n'])
        .find_map(|l| l.strip_prefix("LAST-MODIFIED:"))
        .and_then(|s| s.split_whitespace().next())
    else {
        return false;
    };
    match client::get_object(c, url).await {
        Ok(Some(o)) => o.data.contains(&format!("LAST-MODIFIED:{stamp}")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_from_the_page() {
        let v = json!({ "title": "Meet", "start": "2026-05-01T09:00:00.000Z", "end": "2026-05-01T10:00:00.000Z", "timeZone": "Europe/Stockholm", "reminder": 30,
            "attendees": [{ "email": "ann@example.org", "name": "Ann" }, { "email": "ANN@example.org" }, { "email": "bo@example.org" }] });
        let mut i = In::new(&v);
        let f = fields_in(&mut i);
        assert!(i.issues.is_empty());
        assert_eq!(
            f.attendees.unwrap().iter().map(|p| p.email.as_str()).collect::<Vec<_>>(),
            ["ann@example.org", "bo@example.org"]
        );
        assert_eq!((f.time_zone.as_deref(), f.reminder), (Some("Europe/Stockholm"), Some(Some(30))));
        // not sent: left alone; null: none
        let v = json!({ "reminder": null });
        let f = fields_in(&mut In::new(&v));
        assert_eq!((f.attendees, f.reminder), (None, Some(None)));
        for bad in [
            json!({ "attendees": [{ "email": "not an address" }] }),
            json!({ "reminder": -5 }),
            json!({ "reminder": "15" }),
        ] {
            let mut i = In::new(&bad);
            fields_in(&mut i);
            assert!(!i.issues.is_empty(), "{bad}");
        }
        assert!(email_ok("a.b+c@sub.example.org") && !email_ok("a@b") && !email_ok("<a@b.c>") && !email_ok("a b@c.d"));
    }

    #[test]
    fn who_sends_the_invitations() {
        let auto = |addresses: &[&str]| client::Scheduling {
            auto: true,
            addresses: addresses.iter().map(|a| a.to_string()).collect(),
        };
        let known = auto(&["me@example.org"]);
        assert_eq!(telling(Some(&known), "Me@Example.org", false), Telling::Server);
        // an organizer the scheduling server doesn't know, or it knows no address: it won't send them, so mail does
        assert_eq!(telling(Some(&known), "other@example.org", false), Telling::Mail);
        assert_eq!(telling(Some(&auto(&[])), "me@example.org", false), Telling::Mail);
        assert_eq!(
            telling(
                Some(&client::Scheduling { auto: false, addresses: vec!["me@example.org".into()] }),
                "me@example.org",
                false
            ),
            Telling::Mail
        );
        // offline (the change queued): the server sends them once it has the change; otherwise nobody now
        assert_eq!(telling(Some(&known), "me@example.org", true), Telling::Server);
        assert_eq!(telling(None, "me@example.org", true), Telling::Offline);
        assert_eq!(telling(Some(&auto(&[])), "me@example.org", true), Telling::Offline);
    }

    #[test]
    fn invitation_mail() {
        let ics = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:x\r\nSUMMARY:Planning\r\nDTSTART;TZID=Europe/Stockholm:20260319T090000\r\nLOCATION:Room 1\r\nEND:VEVENT\r\nEND:VCALENDAR";
        let raw = String::from_utf8(itip_mail(
            "Åsa Ek",
            "asa@example.org",
            &["ann@example.org".into(), "bo@example.org".into()],
            "REQUEST",
            ics,
        ))
        .unwrap();
        assert!(
            raw.contains("Subject: Invitation: Planning\r\n")
                && raw.contains("To: ann@example.org,\r\n bo@example.org\r\n"),
            "{raw}"
        );
        assert!(
            raw.contains("Content-Type: text/calendar; charset=utf-8; method=REQUEST\r\n")
                && raw.contains("<asa@example.org>"),
            "{raw}"
        );
        let p = mail_parser::MessageParser::default().parse(raw.as_bytes()).unwrap();
        assert!(p.body_text(0).unwrap().contains("When: 2026-03-19 09:00 (Europe/Stockholm)\r\nWhere: Room 1"));
        assert_eq!(p.from().and_then(|f| f.first()).and_then(|a| a.name()), Some("Åsa Ek"));
        // quotes in the organizer's name are kept, as in any other message
        let raw = itip_mail("Anna \"AJ\" Berg", "asa@example.org", &["ann@example.org".into()], "REQUEST", ics);
        let p = mail_parser::MessageParser::default().parse(&raw).unwrap();
        assert_eq!(p.from().and_then(|f| f.first()).and_then(|a| a.name()), Some("Anna \"AJ\" Berg"));
        let cancel =
            String::from_utf8(itip_mail("", "asa@example.org", &["ann@example.org".into()], "CANCEL", ics)).unwrap();
        assert!(cancel.contains("Subject: Cancelled: Planning") && cancel.contains("method=CANCEL"));
        // your answer, to the organizer
        let answered = "BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nBEGIN:VEVENT\r\nUID:x\r\nSUMMARY:Planning\r\nDTSTART:20260319T080000Z\r\n\
            ATTENDEE;PARTSTAT=DECLINED:mailto:ann@example.org\r\nDESCRIPTION:secret\r\nEND:VEVENT\r\nEND:VCALENDAR";
        let raw =
            String::from_utf8(itip_mail("Ann", "ann@example.org", &["asa@example.org".into()], "REPLY", answered))
                .unwrap();
        assert!(raw.contains("Subject: Declined: Planning\r\n") && raw.contains("method=REPLY\r\n"), "{raw}");
        let p = mail_parser::MessageParser::default().parse(raw.as_bytes()).unwrap();
        let text = p.body_text(0).unwrap();
        assert!(
            text.contains("Ann has declined this invitation.")
                && !text.contains("secret")
                && !text.contains("Answer in your calendar app"),
            "{text}"
        );
    }

    #[test]
    fn a_line_break_in_a_name_or_guest_address_adds_no_header_line_to_an_invitation() {
        let ics = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:x\r\nSUMMARY:Plan\\nX-Evil: 1\r\nDTSTART:20260319T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR";
        let raw = String::from_utf8(itip_mail(
            "Åsa\rX-Evil: 2",
            "asa@example.org\nX-Evil: 3",
            &["ann@example.org\r\nX-Evil: 4".into()],
            "REQUEST",
            ics,
        ))
        .unwrap();
        let head = raw.split("\r\n\r\n").next().unwrap();
        assert!(!head.split(['\r', '\n']).any(|l| l.trim_start().starts_with("X-Evil")), "{head}");
        let raw = String::from_utf8(itip_mail(
            "Ann \"A\"\r\nX-Evil: 5",
            "asa@example.org",
            &["ann@example.org".into()],
            "CANCEL",
            ics,
        ))
        .unwrap();
        let head = raw.split("\r\n\r\n").next().unwrap();
        assert!(!head.split(['\r', '\n']).any(|l| l.trim_start().starts_with("X-Evil")), "{head}");
        // a guest whose address isn't one is nobody to mail
        assert!(!email_ok("ann@example.org\rX-Evil: 6") && email_ok("ann@example.org"));
    }

    #[test]
    fn only_people_invited_from_here_with_good_addresses_are_mailed() {
        let allowed = vec!["bo@example.org".to_string(), "ek@example.org".into()];
        let (to, left) = mailable(
            vec!["Bo@Example.org".into(), "stranger@example.org".into(), "bo@example.org".into(), "ek@example".into()],
            &allowed,
        );
        assert_eq!((to, left), (vec!["Bo@Example.org".to_string()], 3));
        // at most as many as one event may invite
        let many: Vec<String> = (0..MAX_ATTENDEES + 5).map(|n| format!("p{n}@example.org")).collect();
        let (to, left) = mailable(many.clone(), &many);
        assert_eq!((to.len(), left), (MAX_ATTENDEES, 5));
    }

    /// An event someone else wrote into your calendar, naming you as organizer and strangers as attendees: deleting or
    /// changing it mails none of them. People you invited here are still told.
    #[tokio::test]
    async fn deleting_an_event_someone_else_wrote_mails_nobody() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (acc, cal) = (store::new_id(), store::new_id());
        let (a, c) = (acc.clone(), cal.clone());
        core.read(move |db| {
            db.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values ('m', 'M', 'me@x.org', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 0);
                 insert into identities (id, account_id, name, email, is_default, created_at) values ('i', 'm', 'Me', 'me@x.org', 1, 0);",
            )?;
            db.execute("insert into dav_accounts (id, name, base_url, created_at) values (?1, 'Test', 'http://127.0.0.1:9/', 0)", [&a])?;
            db.execute("insert into dav_collections (id, dav_account_id, kind, url, name) values (?1, ?2, 'calendar', 'http://127.0.0.1:9/cal/', 'Cal')", params![c, a])
        })
        .await
        .unwrap();
        let col = core.collection(&cal, Some("calendar")).await.unwrap();
        let ev = |uid: &str, people: &[&str]| {
            let att: String = people.iter().map(|p| format!("ATTENDEE;RSVP=TRUE:mailto:{p}\r\n")).collect();
            format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20261201T100000Z\r\nSUMMARY:Hi\r\nORGANIZER:mailto:me@x.org\r\n{att}END:VEVENT\r\nEND:VCALENDAR\r\n"
            )
        };
        // offline (queued, nothing known of the server): mail that would go is refused as waiting, so an Err here means
        // someone would have been mailed
        let planted = ev("planted", &["a@victims.example", "b@victims.example"]);
        assert_eq!(core.tell_people_now(&col, Some(&planted), None, true, None).await, Ok((None, true)));
        let fixed = planted.replace("SUMMARY:Hi", "SUMMARY:Fixed");
        assert_eq!(core.tell_people_now(&col, Some(&planted), Some(&fixed), true, None).await, Ok((None, true)));

        // one you made here, inviting Bo: Bo is told of it, and of its cancellation
        let bo = Person { email: "bo@example.org".into(), name: String::new() };
        let mine = ev("mine", &["bo@example.org"]);
        assert!(core.tell_people_now(&col, None, Some(&mine), true, Some(std::slice::from_ref(&bo))).await.is_err());
        assert_eq!(core.invited_here(&cal, "mine").await.unwrap(), vec!["bo@example.org".to_string()]);
        // someone adds a stranger to it: Bo hears of the change, the stranger doesn't
        let more = ev("mine", &["bo@example.org", "c@victims.example"]).replace("SUMMARY:Hi", "SUMMARY:Moved");
        assert!(core.tell_people_now(&col, Some(&mine), Some(&more), true, None).await.is_err());
        assert_eq!(core.invited_here(&cal, "mine").await.unwrap(), vec!["bo@example.org".to_string()]);
        assert!(core.tell_people_now(&col, Some(&more), None, true, None).await.is_err());
        assert!(core.invited_here(&cal, "mine").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn reminders_due_and_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert_eq!(core.calendar_settings().await.unwrap(), json!({ "defaultReminder": 15 }));
        assert_eq!(
            core.set_calendar_settings(json!({ "defaultReminder": null })).await.unwrap(),
            json!({ "defaultReminder": null })
        );
        assert_eq!(
            core.set_calendar_settings(json!({ "defaultReminder": 60 })).await.unwrap(),
            json!({ "defaultReminder": 60 })
        );
        assert!(core.set_calendar_settings(json!({ "defaultReminder": -1 })).await.is_err());

        let (acc, cal) = (store::new_id(), store::new_id());
        let (a, c) = (acc.clone(), cal.clone());
        core.read(move |db| {
            db.execute("insert into dav_accounts (id, name, base_url, created_at) values (?1, 'Test', 'https://dav.test/', 0)", [&a])?;
            db.execute("insert into dav_collections (id, dav_account_id, kind, url, name) values (?1, ?2, 'calendar', 'https://dav.test/cal/', 'Cal')", params![c, a])
        })
        .await
        .unwrap();
        // a weekly meeting with a reminder 15 minutes before, one without, and a cancelled one
        let weekly = events::new_object(
            "w",
            &EventFields {
                title: Some("Weekly".into()),
                start: Some("2026-05-04T09:00:00.000Z".into()),
                end: Some("2026-05-04T10:00:00.000Z".into()),
                repeat: Some("weekly".into()),
                reminder: Some(Some(15)),
                ..Default::default()
            },
        )
        .unwrap();
        let plain = events::new_object(
            "p",
            &EventFields {
                start: Some("2026-05-11T08:50:00.000Z".into()),
                end: Some("2026-05-11T09:50:00.000Z".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let off = events::new_object(
            "c",
            &EventFields {
                start: Some("2026-05-11T09:00:00.000Z".into()),
                end: Some("2026-05-11T10:00:00.000Z".into()),
                reminder: Some(Some(15)),
                ..Default::default()
            },
        )
        .unwrap()
        .replace("END:VEVENT", "STATUS:CANCELLED\r\nEND:VEVENT");
        for (u, d) in [("w", &weekly), ("p", &plain), ("c", &off)] {
            core.store_object(&cal, &format!("https://dav.test/cal/{u}.ics"), "e", d).await.unwrap();
        }
        let at = events::js_date_parse("2026-05-11T08:45:00Z").unwrap();
        // the notifier's reader (alarms.rs) finds what the editor wrote
        let due = core.alarms_between(at - 60_000, at + 60_000).await.unwrap();
        assert_eq!(due.len(), 1);
        let a = &due[0].0;
        assert_eq!(
            (a.title.as_str(), a.start, a.trigger),
            ("Weekly", events::js_date_parse("2026-05-11T09:00:00Z").unwrap(), at)
        );
        assert_eq!(a.recurrence_id, "2026-05-11T09:00:00Z");

        // old daily series that can't be skipped through (a COUNT) are expanded from their start (about 9 600 steps each,
        // more than a shared budget of 50 000 for all eight); each has its own budget, so none hides the others' reminders
        for n in 0..8 {
            let daily = events::new_object(
                &format!("d{n}"),
                &EventFields {
                    title: Some(format!("Daily {n}")),
                    start: Some("2000-01-01T09:00:00.000Z".into()),
                    end: Some("2000-01-01T09:15:00.000Z".into()),
                    repeat: Some("daily".into()),
                    reminder: Some(Some(15)),
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(daily.contains("RRULE:FREQ=DAILY\r\n"), "{daily}");
            let daily = daily.replace("RRULE:FREQ=DAILY\r\n", "RRULE:FREQ=DAILY;COUNT=10000\r\n");
            core.store_object(&cal, &format!("https://dav.test/cal/d{n}.ics"), "e", &daily).await.unwrap();
        }
        let due = core.alarms_between(at - 60_000, at + 60_000).await.unwrap();
        assert_eq!(due.len(), 9, "{:?}", due.iter().map(|d| &d.0.title).collect::<Vec<_>>());
    }

    /// An event with two RRULEs: a calendar on a Nextcloud connection shows and reminds of what Nextcloud's server
    /// reads (the first rule only), any other calendar what the standard does (both rules).
    #[tokio::test]
    async fn a_nextcloud_calendar_reads_repeat_rules_as_its_server_does() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (cp, cn) = (store::new_id(), store::new_id());
        let (p, n) = (cp.clone(), cn.clone());
        core.read(move |db| {
            db.execute_batch(
                "insert into dav_accounts (id, name, base_url, use_nextcloud, created_at) values ('plain', 'DAV', 'http://127.0.0.1:9/dav/', 0, 0);
                 insert into dav_accounts (id, name, base_url, use_nextcloud, created_at) values ('nc', 'Cloud', 'http://127.0.0.1:9/nc/', 1, 0);",
            )?;
            db.execute("insert into dav_collections (id, dav_account_id, kind, url, name) values (?1, 'plain', 'calendar', 'http://127.0.0.1:9/dav/cal/', 'Plain')", [&p])?;
            db.execute("insert into dav_collections (id, dav_account_id, kind, url, name) values (?1, 'nc', 'calendar', 'http://127.0.0.1:9/nc/cal/', 'Cloud')", [&n])?;
            // just copied: the view reads the copies
            db.execute("update dav_collections set calendar_synced_at = 9999999999999", [])
        })
        .await
        .unwrap();
        // Monday 5 January 2026: weekly on Mondays, and daily twice; a reminder 15 minutes before
        let two_rules = |uid: &str| {
            format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20260101T000000Z\r\nSUMMARY:Two rules\r\n\
                 DTSTART:20260105T090000Z\r\nDTEND:20260105T100000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=MO\r\nRRULE:FREQ=DAILY;COUNT=2\r\n\
                 BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:x\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            )
        };
        core.store_object(&cp, "http://127.0.0.1:9/dav/cal/p.ics", "e", &two_rules("p")).await.unwrap();
        core.store_object(&cn, "http://127.0.0.1:9/nc/cal/n.ics", "e", &two_rules("n")).await.unwrap();

        let v = core.calendar_events("2026-01-01T00:00:00Z", "2026-01-13T00:00:00Z", false).await.unwrap();
        let starts = |cal: &str| -> Vec<String> {
            let mut out: Vec<String> = v["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["calendarId"] == cal)
                .map(|e| e["start"].as_str().unwrap().to_string())
                .collect();
            out.sort();
            out
        };
        assert_eq!(starts(&cp), ["2026-01-05T09:00:00.000Z", "2026-01-06T09:00:00.000Z", "2026-01-12T09:00:00.000Z"]);
        assert_eq!(starts(&cn), ["2026-01-05T09:00:00.000Z", "2026-01-12T09:00:00.000Z"]);

        // Tuesday's occurrence comes only from the second rule: only the plain calendar reminds of it
        let at = events::js_date_parse("2026-01-06T08:45:00Z").unwrap();
        let due: Vec<String> =
            core.alarms_between(at - 60_000, at + 60_000).await.unwrap().into_iter().map(|d| d.1.0).collect();
        assert_eq!(due, std::slice::from_ref(&cp));
        // Monday's comes from the first rule: both remind of it
        let at = events::js_date_parse("2026-01-12T08:45:00Z").unwrap();
        let mut due: Vec<String> =
            core.alarms_between(at - 60_000, at + 60_000).await.unwrap().into_iter().map(|d| d.1.0).collect();
        let mut both = vec![cp.clone(), cn.clone()];
        due.sort();
        both.sort();
        assert_eq!(due, both);
    }

    /// Dragging an event: it says when you organize it; the people invited are told of the move only when you choose
    /// to tell them; one occurrence moves alone (an exception), or the whole series moves by as much.
    #[tokio::test]
    async fn moving_an_event_by_dragging() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (acc, cal) = (store::new_id(), store::new_id());
        let (a, c) = (acc.clone(), cal.clone());
        core.read(move |db| {
            db.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values ('m', 'M', 'me@x.org', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 0);
                 insert into identities (id, account_id, name, email, is_default, created_at) values ('i', 'm', 'Me', 'me@x.org', 1, 0);",
            )?;
            db.execute("insert into dav_accounts (id, name, base_url, created_at) values (?1, 'Test', 'http://127.0.0.1:9/', 0)", [&a])?;
            db.execute("insert into dav_collections (id, dav_account_id, kind, url, name) values (?1, ?2, 'calendar', 'http://127.0.0.1:9/cal/', 'Cal')", params![c, a])
        })
        .await
        .unwrap();
        let events = |core: Core| async move {
            core.calendar_events("2026-01-01T00:00:00Z", "2026-03-01T00:00:00Z", false).await.unwrap()["events"]
                .as_array()
                .unwrap()
                .clone()
        };
        // a meeting you organize, inviting Bo (offline: mail that would go is said to be waiting, as invitationError)
        let r = core
            .add_event(json!({ "calendarId": cal, "title": "Plan", "start": "2026-01-07T09:00:00.000Z", "end": "2026-01-07T10:00:00.000Z", "timeZone": "Europe/Stockholm", "attendees": [{ "email": "bo@example.org" }] }))
            .await
            .unwrap();
        assert!(r["invitationError"].is_string(), "{r}");
        let list = events(core.clone()).await;
        let plan = list.iter().find(|e| e["title"] == "Plan").unwrap();
        assert_eq!((plan["isOrganizer"].as_bool(), plan["myStatus"].is_null()), (Some(true), true), "{plan}");
        let id = plan["id"].as_str().unwrap().to_string();
        // offline, nobody is told from here (the server has the change first)
        assert_eq!(core.event_telling(&id).await.unwrap(), json!({ "by": "none" }));
        // moved without telling Bo: nothing would be mailed, so nothing is said about it
        let r = core.update_event(&id, json!({ "start": "2026-01-08T13:00:00.000Z", "end": "2026-01-08T14:00:00.000Z", "allDay": false, "notify": false })).await.unwrap();
        assert!(r.get("invitationError").is_none(), "{r}");
        // moved, telling Bo: the mail would go (here it waits, being offline)
        let r = core
            .update_event(
                &id,
                json!({ "start": "2026-01-09T13:00:00.000Z", "end": "2026-01-09T14:00:00.000Z", "allDay": false }),
            )
            .await
            .unwrap();
        assert!(r["invitationError"].is_string(), "{r}");
        let list = events(core.clone()).await;
        let plan = list.iter().find(|e| e["title"] == "Plan").unwrap();
        // the same length, in its own time zone, a newer version
        assert_eq!(
            (plan["start"].as_str(), plan["end"].as_str(), plan["timeZone"].as_str()),
            (Some("2026-01-09T13:00:00.000Z"), Some("2026-01-09T14:00:00.000Z"), Some("Europe/Stockholm")),
            "{plan}"
        );
        let (_, one) = core.export_event(&id).await.unwrap();
        let one = String::from_utf8(one).unwrap();
        assert!(one.contains("SEQUENCE:2") && one.contains("DTSTART;TZID=Europe/Stockholm:20260109T140000"), "{one}");

        // a weekly series of your own, nobody invited
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//x//EN\r\nBEGIN:VEVENT\r\nUID:weekly-2\r\nSUMMARY:Gym\r\nDTSTART:20260105T170000Z\r\nDTEND:20260105T180000Z\r\n\
            RRULE:FREQ=WEEKLY;COUNT=4\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        core.import_events(json!({ "calendarId": cal, "ics": ics })).await.unwrap();
        let gym = |list: &[Value]| {
            list.iter()
                .filter(|e| e["title"] == "Gym")
                .map(|e| (e["start"].as_str().unwrap().to_string(), e["id"].as_str().unwrap().to_string()))
                .collect::<Vec<_>>()
        };
        let g = gym(&events(core.clone()).await);
        assert_eq!(
            events(core.clone()).await.iter().find(|e| e["title"] == "Gym").unwrap()["isOrganizer"],
            json!(false)
        );
        // only the second: a day later, the others stay
        let (occ, id2) = g[1].clone();
        core.update_event(&id2, json!({ "scope": "occurrence", "start": "2026-01-13T17:00:00.000Z", "end": "2026-01-13T18:00:00.000Z", "allDay": false, "occurrenceStart": occ })).await.unwrap();
        let starts: Vec<String> = gym(&events(core.clone()).await).into_iter().map(|x| x.0).collect();
        assert_eq!(
            starts,
            [
                "2026-01-05T17:00:00.000Z",
                "2026-01-13T17:00:00.000Z",
                "2026-01-19T17:00:00.000Z",
                "2026-01-26T17:00:00.000Z"
            ]
        );
        // all of them, dragged from the third: two hours earlier each; the one moved on its own keeps its own time
        let g = gym(&events(core.clone()).await);
        let (occ, id3) = g[2].clone();
        core.update_event(&id3, json!({ "scope": "series", "start": "2026-01-19T15:00:00.000Z", "end": "2026-01-19T16:00:00.000Z", "allDay": false, "occurrenceStart": occ })).await.unwrap();
        let starts: Vec<String> = gym(&events(core.clone()).await).into_iter().map(|x| x.0).collect();
        assert_eq!(
            starts,
            [
                "2026-01-05T15:00:00.000Z",
                "2026-01-13T17:00:00.000Z",
                "2026-01-19T15:00:00.000Z",
                "2026-01-26T15:00:00.000Z"
            ]
        );
        // all of them, dragged from the one moved on its own: it goes where it was dropped, the others by as much
        let g = gym(&events(core.clone()).await);
        let (occ, id2) = g[1].clone();
        core.update_event(&id2, json!({ "scope": "series", "start": "2026-01-13T16:00:00.000Z", "end": "2026-01-13T17:00:00.000Z", "allDay": false, "occurrenceStart": occ })).await.unwrap();
        let starts: Vec<String> = gym(&events(core.clone()).await).into_iter().map(|x| x.0).collect();
        assert_eq!(
            starts,
            [
                "2026-01-05T14:00:00.000Z",
                "2026-01-13T16:00:00.000Z",
                "2026-01-19T14:00:00.000Z",
                "2026-01-26T14:00:00.000Z"
            ]
        );
    }

    /// Import, "this and following", free/busy and export against a calendar whose server can't be reached: the
    /// changes are made on the copy and queued, as they are offline.
    #[tokio::test]
    async fn files_series_and_busy_times_offline() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (acc, cal) = (store::new_id(), store::new_id());
        let (a, c) = (acc.clone(), cal.clone());
        core.read(move |db| {
            db.execute("insert into dav_accounts (id, name, base_url, created_at) values (?1, 'Test', 'http://127.0.0.1:9/', 0)", [&a])?;
            db.execute("insert into dav_collections (id, dav_account_id, kind, url, name, color) values (?1, ?2, 'calendar', 'http://127.0.0.1:9/cal/', 'Work', '#112233')", params![c, a])
        })
        .await
        .unwrap();
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//x//EN\r\nBEGIN:VEVENT\r\nUID:weekly-1\r\nSUMMARY:Standup\r\nDTSTART:20260105T090000Z\r\nDTEND:20260105T100000Z\r\n\
            RRULE:FREQ=WEEKLY;COUNT=6\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:odd/uid@x\r\nSUMMARY:Lunch\r\nDTSTART:20260106T110000Z\r\nDTEND:20260106T120000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let r = core.import_events(json!({ "calendarId": cal, "ics": ics })).await.unwrap();
        assert_eq!(
            (r["added"].as_i64(), r["updated"].as_i64(), r["failed"].as_i64(), r["queued"].as_bool()),
            (Some(2), Some(0), Some(0), Some(true)),
            "{r}"
        );
        // the same UIDs again: replaced, not doubled
        let r =
            core.import_events(json!({ "calendarId": cal, "ics": ics.replace("Lunch", "Long lunch") })).await.unwrap();
        assert_eq!((r["added"].as_i64(), r["updated"].as_i64()), (Some(0), Some(2)), "{r}");
        assert!(core.import_events(json!({ "calendarId": cal, "ics": "nope" })).await.is_err());

        let events = |core: Core| async move {
            let v = core.calendar_events("2026-01-01T00:00:00Z", "2026-03-01T00:00:00Z", false).await.unwrap();
            v["events"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    (
                        e["title"].as_str().unwrap().to_string(),
                        e["start"].as_str().unwrap().to_string(),
                        e["id"].as_str().unwrap().to_string(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let list = events(core.clone()).await;
        assert_eq!(list.len(), 7, "{list:?}");
        assert_eq!(list[1].0, "Long lunch");
        // from the third standup on: an hour later
        let third = list.iter().filter(|e| e.0 == "Standup").nth(2).unwrap().2.clone();
        let r = core
            .update_event(&third, json!({ "scope": "following", "start": "2026-01-19T10:00:00.000Z", "end": "2026-01-19T11:00:00.000Z", "occurrenceStart": "2026-01-19T09:00:00.000Z" }))
            .await
            .unwrap();
        assert!(r["id"].is_string(), "{r}");
        let list = events(core.clone()).await;
        let standups: Vec<&str> = list.iter().filter(|e| e.0 == "Standup").map(|e| e.1.as_str()).collect();
        assert_eq!(
            standups,
            [
                "2026-01-05T09:00:00.000Z",
                "2026-01-12T09:00:00.000Z",
                "2026-01-19T10:00:00.000Z",
                "2026-01-26T10:00:00.000Z",
                "2026-02-02T10:00:00.000Z",
                "2026-02-09T10:00:00.000Z"
            ]
        );
        // and the last two deleted
        let fifth = list.iter().filter(|e| e.0 == "Standup").nth(4).unwrap().2.clone();
        core.remove_event(&fifth, Some("following")).await.unwrap();
        let list = events(core.clone()).await;
        assert_eq!(list.iter().filter(|e| e.0 == "Standup").count(), 4);

        // your busy times from the copy (nobody's server answers here)
        let b = core.free_busy(json!({ "from": "2026-01-06T00:00:00Z", "to": "2026-01-07T00:00:00Z", "people": ["ann@example.org", "nope"] })).await.unwrap();
        assert_eq!(
            b["me"],
            json!([{ "start": events::js_date_parse("2026-01-06T11:00:00Z").unwrap(), "end": events::js_date_parse("2026-01-06T12:00:00Z").unwrap(), "tentative": false }])
        );
        assert_eq!(b["people"], json!([{ "email": "ann@example.org", "busy": null }]));
        assert!(core.free_busy(json!({ "from": "2026-01-06T00:00:00Z", "to": "2026-02-07T00:00:00Z" })).await.is_err());

        let (name, file) = core.export_calendar(&cal).await.unwrap();
        let file = String::from_utf8(file).unwrap();
        assert_eq!(name, "Work.ics");
        assert_eq!(file.matches("BEGIN:VEVENT").count(), 3, "{file}");
        let (name, one) = core.export_event(&list[0].2).await.unwrap();
        assert_eq!(
            (name.as_str(), String::from_utf8(one).unwrap().matches("BEGIN:VEVENT").count()),
            ("Standup.ics", 1)
        );

        // a colour of your own: kept here when the server can't take it
        let r = core.set_calendar_color(&cal, json!({ "color": "#AA0011" })).await.unwrap();
        assert_eq!((r["color"].as_str(), r["onServer"].as_bool()), (Some("#aa0011"), Some(false)));
        assert_eq!(core.calendars().await.unwrap()[0]["color"], "#aa0011");
        assert!(core.set_calendar_color(&cal, json!({ "color": "red" })).await.is_err());
        assert_eq!((object_name("weekly-1"), object_name("odd/uid@x").len() > 10), ("weekly-1".to_string(), true));
        assert_eq!(file_name("Q1: plan / review", "x"), "Q1 plan review.ics");
    }

    async fn core_with_calendar() -> (tempfile::TempDir, Core, String) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (acc, cal) = (store::new_id(), store::new_id());
        let (a, c) = (acc.clone(), cal.clone());
        core.read(move |db| {
            db.execute("insert into dav_accounts (id, name, base_url, created_at) values (?1, 'Test', 'http://127.0.0.1:9/', 0)", [&a])?;
            db.execute("insert into dav_collections (id, dav_account_id, kind, url, name) values (?1, ?2, 'calendar', 'http://127.0.0.1:9/cal/', 'Cal')", params![c, a])
        })
        .await
        .unwrap();
        (dir, core, cal)
    }

    /// Offline, an event removed and then written again at the same address is written (onto the version the server
    /// has), not removed; one written and then removed stays removed.
    #[tokio::test]
    async fn writing_after_removing_offline_wins() {
        let (_dir, core, cal) = core_with_calendar().await;
        let url = "http://127.0.0.1:9/cal/a.ics";
        let ev = |title: &str| {
            events::new_object(
                "a",
                &EventFields {
                    title: Some(title.into()),
                    start: Some("2026-05-04T09:00:00.000Z".into()),
                    end: Some("2026-05-04T10:00:00.000Z".into()),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let queued = |core: Core, cal: String| async move {
            core.read(move |db| {
                db.query_row(
                    "select kind, base_etag, sealed from pending_dav_changes where collection_id = ?1",
                    [cal],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<Vec<u8>>>(2)?)),
                )
            })
            .await
            .unwrap()
        };
        core.queue_dav(&cal, url, "delete", None, "e1").await.unwrap();
        let again = ev("Again");
        core.queue_dav(&cal, url, "create", Some(&again), "").await.unwrap();
        let (kind, base, sealed) = queued(core.clone(), cal.clone()).await;
        assert_eq!((kind.as_str(), base.as_str()), ("update", "e1"));
        let data = core.secrets.open_for("davq", &sealed.unwrap(), url).unwrap();
        assert_eq!(String::from_utf8(data).unwrap(), again);

        let (_dir, core, cal) = core_with_calendar().await;
        core.queue_dav(&cal, url, "update", Some(&ev("Changed")), "e1").await.unwrap();
        core.queue_dav(&cal, url, "delete", None, "e1").await.unwrap();
        let (kind, _, sealed) = queued(core.clone(), cal.clone()).await;
        assert_eq!((kind.as_str(), sealed), ("delete", None));
    }

    /// A queued change whose data can't be read here is reported and dropped, never sent as an empty event (the server
    /// isn't asked at all: this one can't be reached).
    #[tokio::test]
    async fn queued_data_that_cannot_be_read_is_not_sent() {
        let (_dir, core, cal) = core_with_calendar().await;
        let c = cal.clone();
        core.read(move |db| {
            db.execute("insert into pending_dav_changes (collection_id, url, kind, sealed, base_etag, created_at) values (?1, 'http://127.0.0.1:9/cal/a.ics', 'update', x'00', 'e1', 0)", [c])
        })
        .await
        .unwrap();
        let creds = Creds { username: "u".into(), password: "p".into() };
        assert!(core.replay_dav(&cal, &creds).await.is_ok());
        let (left, failed): (i64, i64) = core
            .read(|db| {
                db.query_row(
                    "select (select count(*) from pending_dav_changes), (select count(*) from pending_dav_failures)",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
            })
            .await
            .unwrap();
        assert_eq!((left, failed), (0, 1));
    }
}
