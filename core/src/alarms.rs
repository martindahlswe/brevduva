//! Event reminders for the desktop app's notifications (`/api/desktop/reminders`): the alarms (VALARM) of the events
//! in the copies of the shown calendars, worked out from the copies alone, so they come offline too.
//!  - an alarm's TRIGGER is a time before or after the event's start (or, with RELATED=END, its end), or a fixed time;
//!    only DISPLAY and AUDIO alarms (and ones that say no ACTION) are shown, not EMAIL; one with an ACKNOWLEDGED time
//!    after it was dismissed in another app
//!  - repeating events are expanded by the calendar's own engine (`dav::events::expand`); a changed occurrence has its
//!    own alarms (the series' when it has no VALARM at all); all-day events begin at midnight here, in this computer's
//!    time zone
//!  - each alarm is shown once: its key (the event's UID, the occurrence, the trigger time) is remembered in the
//!    `settings` table (`reminders_fired`), so a restart doesn't repeat it. Alarms more than 15 minutes late (the
//!    computer slept) aren't shown one by one: the app shows one "missed" notice for the events not over yet
//!  - "Snooze" keeps the reminder (`reminder_snoozes`) and hands it out again when its time comes
//!
//! Which events have an online meeting (Join) is found as the page finds it (talkLink.ts, meetingLink.ts): a Talk link
//! on the user's Nextcloud, or a Microsoft Teams or Google Meet link.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::compose::In;
use crate::contacts::{b64, name_in};
use crate::dav::events::{self, Budget};
use crate::dav::ical::{self, Comp, Duration, R, Rules, Time, Zone, Zones};
use crate::notices::EVENTS;
use crate::store::now_ms;
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::{Core, Error, Refusal, blocking, store};

const MINUTE: i64 = 60_000;
const DAY: i64 = 86_400_000;
/// An alarm later than this (the computer slept) counts as missed.
pub const LATE: i64 = 15 * MINUTE;
/// How far back a check looks for missed alarms.
const LOOK_BACK: i64 = DAY;
/// An alarm due this soon is shown now (the app asks at the turn of each minute).
const EARLY: i64 = 5_000;
/// The furthest before its event an alarm is looked for, and after.
const MAX_LEAD: i64 = 8 * DAY;
const MAX_AFTER: i64 = 2 * DAY;
/// Fired alarms are remembered this long after their time.
const KEEP_FIRED: i64 = 3 * DAY;

const FIRED: &str = "reminders_fired";
const CHECKED: &str = "reminders_checked_at";
/// How much expanding one calendar object may do for its reminders: steps through its series, and time (generous: a
/// slow or busy computer must not lose reminders; the steps are what keeps one object bounded). A daily
/// series 50 years old is about 18 000 steps.
const PER_OBJECT_STEPS: i64 = 40_000;
const PER_OBJECT_MS: u64 = 3000;

/// Notes that the reminders of the event at `url` can't be worked out, once per event while the app runs (they are
/// looked at every minute).
fn skipped(url: &str, why: &str) {
    static NOTED: std::sync::Mutex<Option<HashSet<String>>> = std::sync::Mutex::new(None);
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    if noted.get_or_insert_with(HashSet::new).insert(url.to_string()) {
        crate::note!("reminders of {url} skipped: {why}");
    }
}
const SNOOZES: &str = "reminder_snoozes";
/// The alarms read of one event: calendar apps offer a handful, and anyone who can write to a shown calendar could
/// otherwise add thousands to one event, a notification each.
const MAX_ALARMS_PER_EVENT: usize = 10;
/// The reminders shown one by one in one check (every minute); the rest come together in one notice, as missed ones do.
const MAX_DUE: usize = 20;

/// One alarm of one occurrence.
#[derive(Debug, Clone, PartialEq)]
pub struct Alarm {
    /// The event's UID, the occurrence and the trigger time: the same alarm has the same key.
    pub key: String,
    pub uid: String,
    pub recurrence_id: String,
    /// When it goes off (ms).
    pub trigger: i64,
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    pub title: String,
    pub location: String,
    pub description: String,
}

/// When an alarm goes off: before or after the start or the end, or at a fixed time.
#[derive(Debug, Clone, PartialEq)]
enum Trigger {
    Start(i64),
    End(i64),
    At(i64),
}

/// An event's alarms, each with when it was dismissed in another app.
type Triggers = Vec<(Trigger, Option<i64>)>;

/// The alarms worth showing of one VEVENT, each with when it was dismissed in another app (ACKNOWLEDGED, RFC 9074).
fn triggers(c: &Comp, z: &Zones) -> Triggers {
    let mut out = Vec::new();
    for a in c.subs("valarm") {
        if out.len() >= MAX_ALARMS_PER_EVENT {
            break;
        }
        let action = a.text("action").to_uppercase();
        if !(action.is_empty() || action == "DISPLAY" || action == "AUDIO") {
            continue;
        }
        let Some(p) = a.first("trigger") else { continue };
        let t = if p.param("value").is_some_and(|v| v.eq_ignore_ascii_case("date-time")) {
            match p.time(z, "valarm") {
                Ok(mut t) => Trigger::At(t.to_ms()),
                Err(_) => continue,
            }
        } else {
            let Ok(d) = Duration::from_string(p.value.trim()) else { continue };
            let ms = d.to_seconds() * 1000;
            if p.param("related").is_some_and(|r| r.eq_ignore_ascii_case("end")) {
                Trigger::End(ms)
            } else {
                Trigger::Start(ms)
            }
        };
        // always UTC (RFC 9074)
        let acknowledged = a.first("acknowledged").and_then(|p| brevduva_time::ical_utc_ms(p.value.trim()));
        out.push((t, acknowledged));
    }
    out
}

/// An occurrence's start or end as the engine gives it (an ISO time, or a date for an all-day event: midnight here).
pub fn occurrence_ms(s: &str, all_day: bool) -> Option<i64> {
    if all_day || s.len() == 10 {
        let mut t = Time::from_date_string(s).ok()?;
        let f = t.fields();
        return Some(ical::time::local_ms(f.year, f.month, f.day, 0, 0, 0));
    }
    brevduva_time::rfc3339_ms(s)
}

/// The alarms of one calendar object's events that go off in [from, to).
/// `me`: your own addresses (lower case); an event you declined has no alarms, unless you organise it. `rules`: how its
/// repeat rules are read (Nextcloud's server's for a calendar on a Nextcloud connection).
pub fn alarms_in(
    data: &str,
    from: i64,
    to: i64,
    budget: &mut Budget,
    me: &HashSet<String>,
    rules: Rules,
) -> R<Vec<Alarm>> {
    if !data.contains("VALARM") && !data.to_ascii_uppercase().contains("BEGIN:VALARM") {
        return Ok(Vec::new());
    }
    let root = ical::parse(data)?;
    let z = budget.zones(&root);
    // each VEVENT's alarms: the series' by UID, a changed occurrence's by UID and its original start (None when it has
    // no VALARM at all: it has the series' alarms, as the calendar view shows them and as Brevduva up to 1.1.1 wrote
    // occurrences changed on their own, without copying the series' alarms)
    let mut series: HashMap<String, (Triggers, Option<Zone>)> = HashMap::new();
    let mut changed: HashMap<(String, i64), Option<Triggers>> = HashMap::new();
    for c in root.comps.iter().filter(|c| c.name == "vevent") {
        let uid = c.text("uid");
        let alarms = triggers(c, &z);
        match c.first("recurrence-id") {
            None => {
                let zone = c.first("dtstart").and_then(|p| p.time(&z, "vevent").ok()).map(|t| t.zone);
                series.insert(uid, (alarms, zone));
            }
            Some(p) => {
                if let Ok(mut rid) = p.time(&z, "vevent") {
                    changed.insert((uid, rid.to_ms()), c.subs("valarm").next().is_some().then_some(alarms));
                }
            }
        }
    }
    budget.charge(&z);
    z.check()?;
    if series.values().all(|s| s.0.is_empty()) && changed.values().all(|c| c.as_ref().is_none_or(Vec::is_empty)) {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for o in events::expand_by(data, from - MAX_AFTER, to + MAX_LEAD, budget, rules)? {
        let declined = o.attendees.iter().any(|a| a.status == "DECLINED" && me.contains(&a.email.to_lowercase()))
            && !me.contains(&o.organizer.to_lowercase());
        if o.status == "CANCELLED" || declined {
            continue;
        }
        let (Some(start), Some(end)) = (occurrence_ms(&o.start, o.all_day), occurrence_ms(&o.end, o.all_day)) else {
            continue;
        };
        let master = series.get(&o.uid);
        // the occurrence's original start, in the series' time zone (as the engine writes it)
        let rid_ms = (!o.recurrence_id.is_empty())
            .then(|| {
                let mut t = Time::from_string(&o.recurrence_id).ok()?;
                if !o.recurrence_id.ends_with('Z')
                    && let Some((_, Some(zone))) = master
                {
                    t.zone = zone.clone();
                }
                Some(t.to_ms())
            })
            .flatten();
        let own = rid_ms.and_then(|r| changed.get(&(o.uid.clone(), r))).and_then(Option::as_ref);
        let list = match (own, master) {
            (Some(c), _) => c,
            (None, Some(m)) => &m.0,
            (None, None) => continue,
        };
        for (t, ack) in list {
            let (trigger, rid) = match t {
                Trigger::Start(d) => (start + d, o.recurrence_id.as_str()),
                Trigger::End(d) => (end + d, o.recurrence_id.as_str()),
                // a fixed time is one alarm, however often the event repeats
                Trigger::At(at) => (*at, ""),
            };
            if trigger < from || trigger >= to || ack.is_some_and(|a| a >= trigger) {
                continue;
            }
            let key = format!("{}|{rid}|{trigger}", o.uid);
            if !seen.insert(key.clone()) {
                continue;
            }
            out.push(Alarm {
                key,
                uid: o.uid.clone(),
                recurrence_id: o.recurrence_id.clone(),
                trigger,
                start,
                end,
                all_day: o.all_day,
                title: o.title.clone(),
                location: o.location.clone(),
                description: o.description.clone(),
            });
        }
    }
    out.sort_by_key(|a| a.trigger);
    Ok(out)
}

/// Which alarms to show: ones not shown before, due now (`due`, at most [`MAX_DUE`], the earliest) or later than
/// [`LATE`] (`missed`; only for events not over yet). Due ones past the limit go with the missed ones, which the app
/// shows as one notice. Every one is remembered as shown, and ones long past are forgotten.
pub fn sort_out(fired: &mut HashMap<String, i64>, alarms: Vec<Alarm>, now: i64) -> (Vec<Alarm>, Vec<Alarm>) {
    let (mut due, mut missed) = (Vec::new(), Vec::new());
    for a in alarms {
        if fired.contains_key(&a.key) || a.trigger > now + EARLY {
            continue;
        }
        fired.insert(a.key.clone(), a.trigger);
        if a.trigger >= now - LATE {
            due.push(a);
        } else if a.end > now {
            missed.push(a);
        }
    }
    if due.len() > MAX_DUE {
        due.sort_by_key(|a| a.trigger);
        missed.extend(due.split_off(MAX_DUE));
    }
    fired.retain(|_, t| *t > now - KEEP_FIRED);
    (due, missed)
}

/// A moment in this computer's zone (1970 where there is none).
fn local(ms: i64) -> brevduva_time::ZonedDateTime {
    brevduva_time::local(ms)
}

/// "today", "tomorrow", or the day ("Tue 15 Dec").
fn day_word(now: i64, t: i64) -> String {
    let days = brevduva_time::days_between(local(now).date(), local(t).date());
    match days {
        0 => "today".into(),
        1 => "tomorrow".into(),
        -1 => "yesterday".into(),
        _ => local(t).strftime("%a %-d %b").to_string(),
    }
}

/// The line under the event's title: "in 10 min · 13:00–14:00 · Room 4", "tomorrow · all day".
pub fn describe(now: i64, start: i64, end: i64, all_day: bool, location: &str) -> String {
    let mut parts = Vec::new();
    if all_day {
        parts.push(day_word(now, start));
        parts.push("all day".to_string());
    } else {
        let until = start - now;
        let mins = (until.abs() + MINUTE / 2) / MINUTE;
        let span = |m: i64| {
            if m < 60 {
                format!("{m} min")
            } else if m % 60 == 0 {
                format!("{} h", m / 60)
            } else {
                format!("{} h {} min", m / 60, m % 60)
            }
        };
        parts.push(if mins == 0 {
            "now".into()
        } else if until > 0 && mins < 24 * 60 {
            format!("in {}", span(mins))
        } else if until > 0 {
            day_word(now, start)
        } else if mins < 24 * 60 {
            format!("started {} ago", span(mins))
        } else {
            format!("started {}", day_word(now, start))
        });
        let same_day = local(start).date() == local(end).date();
        let (s, e) =
            (local(start).strftime("%H:%M"), local(end).strftime(if same_day { "%H:%M" } else { "%a %-d %b %H:%M" }));
        parts.push(if same_day { format!("{s}–{e}") } else { format!("{s} – {e}") });
    }
    let place: String = location.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
    if !place.is_empty() {
        parts.push(place);
    }
    parts.join(" · ")
}

// ---- online meetings, as talkLink.ts and meetingLink.ts find them ----

static TALK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)https?://[^\s"'<>]+?/(?:index\.php/)?call/[a-z0-9]{4,64}(?:#message_\d+)?"#)
        .expect("a valid pattern")
});
static TEAMS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)https://(?:teams\.microsoft\.com/(?:l/meetup-join/|meet/)|teams\.live\.com/meet/)[^\s"'<>]+"#)
        .expect("a valid pattern")
});
static MEET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)https://meet\.google\.com/[a-z]{3}-[a-z]{4}-[a-z]{3}"#).expect("a valid pattern")
});

/// What may follow a link (the end of the text, a space, a quote, a bracket or punctuation).
fn ends(text: &str, at: usize, more: &str) -> bool {
    text[at..].chars().next().is_none_or(|c| c.is_whitespace() || "\"'<>)]".contains(c) || more.contains(c))
}

/// The link is on the Nextcloud at `base` (same origin, inside its path).
fn on_nextcloud(link: &str, base: &str) -> bool {
    let (Ok(u), Ok(b)) = (url::Url::parse(link), url::Url::parse(base)) else { return false };
    u.origin() == b.origin() && u.path().starts_with(&format!("{}/", b.path().trim_end_matches('/')))
}

/// The online meeting of an event (a Talk link on the user's Nextcloud at `nc_base`, a Teams or Google Meet link).
pub fn meeting_link(location: &str, description: &str, nc_base: &str) -> Option<String> {
    let texts = [location, description];
    if !nc_base.is_empty() {
        for t in texts {
            for m in TALK.find_iter(t) {
                if ends(t, m.end(), ".,;") && on_nextcloud(m.as_str(), nc_base) {
                    return Some(m.as_str().to_string());
                }
            }
        }
    }
    for t in texts {
        if let Some(m) = TEAMS.find(t) {
            return Some(m.as_str().trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']).to_string());
        }
    }
    for t in texts {
        if let Some(m) = MEET.find_iter(t).find(|m| ends(t, m.end(), "?")) {
            return Some(m.as_str().to_lowercase());
        }
    }
    None
}

// ---- what the app asks ----

/// A reminder for the app to show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reminder {
    pub key: String,
    /// The event's id as the calendar view knows it.
    pub event_id: String,
    pub title: String,
    /// "in 10 min · 13:00–14:00 · Room 4"
    pub body: String,
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    #[serde(default)]
    pub location: String,
    /// The event has an online meeting to join.
    pub joinable: bool,
    pub trigger: i64,
}

/// What `POST /api/desktop/reminders` answers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reminders {
    pub due: Vec<Reminder>,
    pub missed: Vec<Reminder>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Snoozed {
    until: i64,
    reminder: Reminder,
}

fn get(c: &rusqlite::Connection, key: &str) -> rusqlite::Result<Option<String>> {
    c.query_row("select value from settings where key = ?1", [key], |r| r.get(0)).optional()
}

fn put(c: &rusqlite::Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    c.execute(
        "insert into settings (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn sql(e: rusqlite::Error) -> Error {
    Error::Store(store::StoreError::from(e))
}

/// The snoozes handed out taken off the list as it is now: one snoozed while the reminders were worked out stays.
fn drop_snoozes(c: &rusqlite::Connection, taken: &[(String, i64)]) -> rusqlite::Result<()> {
    if taken.is_empty() {
        return Ok(());
    }
    let mut list: Vec<Snoozed> = get(c, SNOOZES)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    list.retain(|s| !taken.iter().any(|(k, u)| *k == s.reminder.key && *u == s.until));
    put(c, SNOOZES, &serde_json::to_string(&list).unwrap_or_default())
}

impl Core {
    /// `POST /api/desktop/reminders`: the alarms due now, not shown before (and remembered as shown), the ones missed
    /// while the computer slept, and snoozed ones whose time has come. Asked every minute.
    pub async fn desktop_reminders(&self) -> Result<Reminders, Error> {
        self.reminders_at(now_ms()).await
    }

    pub(crate) async fn reminders_at(&self, now: i64) -> Result<Reminders, Error> {
        let store = self.store.clone();
        let (on, checked, mut fired, snoozes) = blocking(move || {
            store.with(|c| -> rusqlite::Result<_> {
                let on = get(c, EVENTS)?.as_deref() != Some("false");
                let checked = get(c, CHECKED)?.and_then(|s| s.parse::<i64>().ok());
                let fired: HashMap<String, i64> =
                    get(c, FIRED)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
                let snoozes: Vec<Snoozed> =
                    get(c, SNOOZES)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
                Ok((on, checked, fired, snoozes))
            })
        })
        .await?
        .map_err(sql)?;
        let mut out = Reminders { due: Vec::new(), missed: Vec::new() };
        // the snoozed ones handed out (or, switched off, dropped): by key and time
        let mut taken: Vec<(String, i64)> =
            if on { Vec::new() } else { snoozes.iter().map(|s| (s.reminder.key.clone(), s.until)).collect() };
        if on {
            // from the last check (a day at most), so what was missed while asleep is found
            let from = checked.map_or(now - LATE, |t| t.clamp(now - LOOK_BACK, now - LATE).min(now - LATE));
            let found = self.alarms_between(from, now + EARLY).await?;
            let mut cals: HashMap<String, (String, String, String)> = HashMap::new();
            let mut alarms = Vec::new();
            for (a, src) in found {
                cals.insert(a.key.clone(), src);
                alarms.push(a);
            }
            let base = self.nextcloud().await.map(|n| n.url).unwrap_or_default();
            let (due, missed) = sort_out(&mut fired, alarms, now);
            let shown = |a: Alarm, cal: &(String, String, String)| Reminder {
                key: a.key,
                event_id: b64(&json!([cal.0, name_in(&cal.1, &cal.2), a.recurrence_id])),
                body: describe(now, a.start, a.end, a.all_day, &a.location),
                joinable: meeting_link(&a.location, &a.description, &base).is_some(),
                title: a.title,
                start: a.start,
                end: a.end,
                all_day: a.all_day,
                location: a.location,
                trigger: a.trigger,
            };
            out.due = due.into_iter().filter_map(|a| cals.remove(&a.key).map(|c| shown(a, &c))).collect();
            out.missed = missed.into_iter().filter_map(|a| cals.remove(&a.key).map(|c| shown(a, &c))).collect();
            for s in snoozes {
                if s.until <= now + EARLY {
                    taken.push((s.reminder.key.clone(), s.until));
                    let mut r = s.reminder;
                    r.body = describe(now, r.start, r.end, r.all_day, &r.location);
                    out.due.push(r);
                }
            }
        }
        let store = self.store.clone();
        blocking(move || {
            store.with(|c| -> rusqlite::Result<()> {
                let tx = c.transaction()?;
                put(&tx, FIRED, &serde_json::to_string(&fired).unwrap_or_default())?;
                put(&tx, CHECKED, &now.to_string())?;
                drop_snoozes(&tx, &taken)?;
                tx.commit()
            })
        })
        .await?
        .map_err(sql)?;
        Ok(out)
    }

    /// The alarms in the copies of the shown calendars going off in [from, to), each with where it came from (calendar
    /// id, calendar address, object address), for the event's id.
    pub(crate) async fn alarms_between(
        &self,
        from: i64,
        to: i64,
    ) -> Result<Vec<(Alarm, (String, String, String))>, Error> {
        let store = self.store.clone();
        let rows: Vec<(String, String, String, Vec<u8>, bool)> = blocking(move || {
            store.with(|c| -> rusqlite::Result<_> {
                c.prepare(
                    "select c.id, c.url, o.url, o.sealed, a.use_nextcloud from dav_objects o join dav_collections c on c.id = o.collection_id
                       join dav_accounts a on a.id = c.dav_account_id
                      where c.kind = 'calendar' and c.enabled and (o.starts_at is null or o.starts_at < ?2)
                        and (o.ends_at is null or o.ends_at > ?1 or o.ends_at = o.starts_at)",
                )?
                .query_map(params![from - MAX_AFTER, to + MAX_LEAD], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                .collect()
            })
        })
        .await?
        .map_err(sql)?;
        let me: HashSet<String> = self.my_addresses(Vec::new()).await?.into_iter().collect();
        let core = self.clone();
        blocking(move || core.alarms_of(rows, from, to, &me)).await
    }

    fn alarms_of(
        &self,
        rows: Vec<(String, String, String, Vec<u8>, bool)>,
        from: i64,
        to: i64,
        me: &HashSet<String>,
    ) -> Vec<(Alarm, (String, String, String))> {
        let mut out = Vec::new();
        let mut budget = Budget::default();
        for (cal, cal_url, url, sealed, on_nextcloud) in rows {
            let Ok(bytes) = self.secrets.open_for("dav", &sealed, &url) else { continue };
            let data = String::from_utf8_lossy(&bytes);
            // each object its own steps and time (a series is expanded from its start, so a few old daily ones mustn't use up
            // everyone's); one the engine can't read, or that is too much to expand, doesn't hide the rest
            budget.renew(PER_OBJECT_STEPS, PER_OBJECT_MS);
            let found = match alarms_in(&data, from, to, &mut budget, me, Rules::for_calendar(on_nextcloud)) {
                Ok(found) => found,
                Err(e) => {
                    skipped(&url, &e.to_string());
                    continue;
                }
            };
            out.extend(found.into_iter().map(|a| (a, (cal.clone(), cal_url.clone(), url.clone()))));
        }
        out.sort_by_key(|(a, _)| a.trigger);
        out
    }

    /// `POST /api/desktop/reminders/snooze` `{ reminder, minutes }`: shown again in so many minutes (1 to 1440).
    pub async fn snooze_reminder(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let minutes = i.int("minutes").unwrap_or(5);
        if !(1..=1440).contains(&minutes) {
            i.issue(&["minutes"], "Number must be between 1 and 1440");
        }
        let reminder = i.get("reminder").cloned().map(serde_json::from_value::<Reminder>);
        i.done()?;
        let Some(Ok(reminder)) = reminder else {
            return Err(Error::Refused(Refusal::BadInput, "Which reminder?".into()));
        };
        let until = now_ms() + minutes * MINUTE;
        let store = self.store.clone();
        blocking(move || {
            store.with(|c| -> rusqlite::Result<()> {
                let mut list: Vec<Snoozed> =
                    get(c, SNOOZES)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
                list.retain(|s| s.reminder.key != reminder.key);
                list.push(Snoozed { until, reminder });
                put(c, SNOOZES, &serde_json::to_string(&list).unwrap_or_default())
            })
        })
        .await?
        .map_err(sql)?;
        Ok(json!({ "until": store::iso(until) }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn occurrence_times_are_read_as_before() {
        assert_eq!(occurrence_ms("2026-12-14T09:00:00Z", false), Some(1_797_238_800_000));
        assert_eq!(occurrence_ms("2026-12-14T10:00:00+01:00", false), Some(1_797_238_800_000));
        assert_eq!(occurrence_ms("2026-12-14T09:00", false), None);
        assert_eq!(occurrence_ms("2026-12-14", true), Some(ical::time::local_ms(2026, 12, 14, 0, 0, 0)));
    }

    const H: i64 = 3_600_000;

    fn utc(s: &str) -> i64 {
        brevduva_time::rfc3339_ms(s).unwrap()
    }

    fn ics(events: &str) -> String {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\n{events}END:VCALENDAR\r\n")
    }

    fn alarm(trigger: &str) -> String {
        format!("BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:x\r\n{trigger}\r\nEND:VALARM\r\n")
    }

    fn event(uid: &str, extra: &str, alarms: &str) -> String {
        format!(
            "BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\nSUMMARY:Standup\r\nLOCATION:Room 4\r\n{extra}{alarms}END:VEVENT\r\n"
        )
    }

    fn all(data: &str, from: &str, to: &str) -> Vec<Alarm> {
        alarms_in(data, utc(from), utc(to), &mut Budget::default(), &HashSet::new(), Rules::Standard).unwrap()
    }

    #[test]
    fn an_event_you_declined_has_no_reminder_unless_you_organise_it() {
        let when = "DTSTART:20261215T090000Z\r\nDTEND:20261215T100000Z\r\n";
        let people = |organizer: &str| {
            format!("{when}ORGANIZER:mailto:{organizer}\r\nATTENDEE;PARTSTAT=DECLINED:mailto:Me@Example.com\r\n")
        };
        let me: HashSet<String> = ["me@example.com".to_string()].into();
        let got = |extra: String| {
            alarms_in(
                &ics(&event("d", &extra, &alarm("TRIGGER:-PT15M"))),
                utc("2026-12-15T08:00:00Z"),
                utc("2026-12-15T09:00:00Z"),
                &mut Budget::default(),
                &me,
                Rules::Standard,
            )
            .unwrap()
        };
        assert!(got(people("boss@example.com")).is_empty());
        assert_eq!(got(people("me@example.com")).len(), 1);
        assert_eq!(got(when.to_string()).len(), 1);
    }

    #[test]
    fn before_the_start() {
        let d = ics(&event("a", "DTSTART:20261214T120000Z\r\nDTEND:20261214T130000Z\r\n", &alarm("TRIGGER:-PT10M")));
        let got = all(&d, "2026-12-14T00:00:00Z", "2026-12-15T00:00:00Z");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].trigger, utc("2026-12-14T11:50:00Z"));
        assert_eq!(got[0].key, format!("a||{}", utc("2026-12-14T11:50:00Z")));
        assert_eq!((got[0].title.as_str(), got[0].location.as_str()), ("Standup", "Room 4"));
        // outside the window: nothing
        assert!(all(&d, "2026-12-14T11:51:00Z", "2026-12-15T00:00:00Z").is_empty());
        // no alarms at all: nothing, without expanding
        assert!(
            all(&ics(&event("b", "DTSTART:20261214T120000Z\r\n", "")), "2026-12-01T00:00:00Z", "2027-01-01T00:00:00Z")
                .is_empty()
        );
    }

    #[test]
    fn related_to_the_end_and_fixed_times() {
        let alarms = alarm("TRIGGER;RELATED=END:-PT5M") + &alarm("TRIGGER;VALUE=DATE-TIME:20261214T080000Z");
        let d = ics(&(event("a", "DTSTART;TZID=Europe/Stockholm:20261214T130000\r\nDURATION:PT1H\r\n", &alarms)
            + "BEGIN:VTIMEZONE\r\nTZID:Europe/Stockholm\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nEND:STANDARD\r\nBEGIN:DAYLIGHT\r\nDTSTART:19700329T020000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n"));
        let got: Vec<i64> = all(&d, "2026-12-14T00:00:00Z", "2026-12-15T00:00:00Z").iter().map(|a| a.trigger).collect();
        // 13:00–14:00 in Stockholm is 12:00–13:00 UTC: 5 minutes before the end, and the fixed time
        assert_eq!(got, vec![utc("2026-12-14T08:00:00Z"), utc("2026-12-14T12:55:00Z")]);
    }

    #[test]
    fn email_alarms_and_dismissed_ones_are_not_shown() {
        let email = "BEGIN:VALARM\r\nACTION:EMAIL\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n";
        let dismissed =
            "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT30M\r\nACKNOWLEDGED:20261214T113500Z\r\nEND:VALARM\r\n";
        let d = ics(&event(
            "a",
            "DTSTART:20261214T120000Z\r\nDTEND:20261214T130000Z\r\n",
            &format!("{email}{dismissed}{}", alarm("TRIGGER:-PT15M")),
        ));
        let got: Vec<i64> = all(&d, "2026-12-14T00:00:00Z", "2026-12-15T00:00:00Z").iter().map(|a| a.trigger).collect();
        assert_eq!(got, vec![utc("2026-12-14T11:45:00Z")]);
    }

    #[test]
    fn a_repeating_series_and_a_changed_occurrence() {
        let series = event(
            "s",
            "DTSTART:20261214T090000Z\r\nDTEND:20261214T091500Z\r\nRRULE:FREQ=DAILY;COUNT=5\r\n",
            &alarm("TRIGGER:-PT10M"),
        );
        // the third one moved an hour later, with its own alarm 30 minutes before
        let moved = event(
            "s",
            "RECURRENCE-ID:20261216T090000Z\r\nDTSTART:20261216T100000Z\r\nDTEND:20261216T101500Z\r\n",
            &alarm("TRIGGER:-PT30M"),
        );
        let d = ics(&(series + &moved));
        let got = all(&d, "2026-12-14T00:00:00Z", "2026-12-20T00:00:00Z");
        let times: Vec<i64> = got.iter().map(|a| a.trigger).collect();
        assert_eq!(
            times,
            vec![
                utc("2026-12-14T08:50:00Z"),
                utc("2026-12-15T08:50:00Z"),
                utc("2026-12-16T09:30:00Z"),
                utc("2026-12-17T08:50:00Z"),
                utc("2026-12-18T08:50:00Z"),
            ]
        );
        // each occurrence's own key
        assert_eq!(got.iter().map(|a| a.key.clone()).collect::<HashSet<_>>().len(), 5);
        assert!(got[2].key.starts_with("s|2026-12-16T09:00:00Z|"));
        // a window in the middle of the series
        let mid: Vec<i64> = all(&d, "2026-12-17T00:00:00Z", "2026-12-17T23:00:00Z").iter().map(|a| a.trigger).collect();
        assert_eq!(mid, vec![utc("2026-12-17T08:50:00Z")]);
    }

    #[test]
    fn a_changed_occurrence_without_alarms_has_the_series_ones_as_the_editor_shows() {
        let series = event(
            "s",
            "DTSTART:20261214T090000Z\r\nDTEND:20261214T091500Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\n",
            &alarm("TRIGGER:-PT10M"),
        );
        // moved an hour later without any VALARM (as Brevduva up to 1.1.1 wrote it); another with only an EMAIL alarm
        let bare =
            event("s", "RECURRENCE-ID:20261215T090000Z\r\nDTSTART:20261215T100000Z\r\nDTEND:20261215T101500Z\r\n", "");
        let email = event(
            "s",
            "RECURRENCE-ID:20261216T090000Z\r\nDTSTART:20261216T100000Z\r\nDTEND:20261216T101500Z\r\n",
            "BEGIN:VALARM\r\nACTION:EMAIL\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n",
        );
        let d = ics(&(series + &bare + &email));
        let times: Vec<i64> =
            all(&d, "2026-12-14T00:00:00Z", "2026-12-20T00:00:00Z").iter().map(|a| a.trigger).collect();
        assert_eq!(times, vec![utc("2026-12-14T08:50:00Z"), utc("2026-12-15T09:50:00Z")]);
        // the reminder the editor shows is the one that goes off
        let shown: Vec<Option<i64>> =
            events::expand(&d, utc("2026-12-14T00:00:00Z"), utc("2026-12-20T00:00:00Z"), &mut Budget::default())
                .unwrap()
                .iter()
                .map(|o| o.reminder)
                .collect();
        assert_eq!(shown, vec![Some(10), Some(10), None]);
    }

    #[test]
    fn a_fixed_time_in_a_series_is_one_alarm() {
        let d = ics(&event(
            "s",
            "DTSTART:20261214T090000Z\r\nDTEND:20261214T091500Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\n",
            &alarm("TRIGGER;VALUE=DATE-TIME:20261214T070000Z"),
        ));
        assert_eq!(all(&d, "2026-12-14T00:00:00Z", "2026-12-20T00:00:00Z").len(), 1);
    }

    #[test]
    fn all_day_events_begin_at_midnight_here() {
        let d = ics(&event(
            "d",
            "DTSTART;VALUE=DATE:20261214\r\nDTEND;VALUE=DATE:20261215\r\n",
            &(alarm("TRIGGER:-PT15H") + &alarm("TRIGGER:PT9H")),
        ));
        let midnight = ical::time::local_ms(2026, 12, 14, 0, 0, 0);
        let got: Vec<Alarm> =
            alarms_in(&d, midnight - DAY, midnight + DAY, &mut Budget::default(), &HashSet::new(), Rules::Standard)
                .unwrap();
        // the evening before at 9 (local), and at 9 in the morning (local)
        assert_eq!(got.iter().map(|a| a.trigger).collect::<Vec<_>>(), vec![midnight - 15 * H, midnight + 9 * H]);
        assert!(got[0].all_day);
        assert_eq!(got[0].start, midnight);
        assert_eq!(occurrence_ms("2026-12-14", true), Some(midnight));
    }

    #[test]
    fn each_alarm_once_and_late_ones_as_missed() {
        let a = |key: &str, trigger: i64, end: i64| Alarm {
            key: key.into(),
            uid: key.into(),
            recurrence_id: String::new(),
            trigger,
            start: trigger + 10 * MINUTE,
            end,
            all_day: false,
            title: key.into(),
            location: String::new(),
            description: String::new(),
        };
        let now = utc("2026-12-14T12:00:00Z");
        let mut fired = HashMap::from([("old".to_string(), now - 4 * DAY), ("shown".to_string(), now - MINUTE)]);
        let list = vec![
            a("shown", now - MINUTE, now + H),
            a("due", now - 2 * MINUTE, now + H),
            a("soon", now + 2_000, now + H),
            a("later", now + MINUTE, now + H),
            a("missed", now - H, now + H),
            a("over", now - 3 * H, now - H),
        ];
        let (due, missed) = sort_out(&mut fired, list.clone(), now);
        assert_eq!(due.iter().map(|a| a.key.as_str()).collect::<Vec<_>>(), vec!["due", "soon"]);
        assert_eq!(missed.iter().map(|a| a.key.as_str()).collect::<Vec<_>>(), vec!["missed"]);
        // remembered (the one long past forgotten); "later" isn't due yet
        let mut keys: Vec<&str> = fired.keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, vec!["due", "missed", "over", "shown", "soon"]);
        // asked again: nothing new, until "later" is due
        assert_eq!(sort_out(&mut fired, list.clone(), now), (vec![], vec![]));
        let (due, _) = sort_out(&mut fired, list, now + MINUTE);
        assert_eq!(due.iter().map(|a| a.key.as_str()).collect::<Vec<_>>(), vec!["later"]);
    }

    #[test]
    fn an_event_with_hundreds_of_alarms_gives_only_the_first_few() {
        let many: String = (1..=500).map(|i| alarm(&format!("TRIGGER:-PT{i}S"))).collect();
        let d = ics(&event("a", "DTSTART:20261214T120000Z\r\nDTEND:20261214T130000Z\r\n", &many));
        let got = all(&d, "2026-12-14T00:00:00Z", "2026-12-15T00:00:00Z");
        assert_eq!(got.len(), MAX_ALARMS_PER_EVENT);
        // the first ones written: 1 to 10 seconds before the start
        assert_eq!(got.last().map(|a| a.trigger), Some(utc("2026-12-14T11:59:59Z")));
    }

    #[test]
    fn many_reminders_due_at_once_are_shown_one_by_one_only_up_to_a_limit() {
        let now = utc("2026-12-14T12:00:00Z");
        let list: Vec<Alarm> = (0..50)
            .map(|i| Alarm {
                key: format!("k{i}"),
                uid: format!("u{i}"),
                recurrence_id: String::new(),
                trigger: now - 50_000 + i * 1000,
                start: now + H,
                end: now + 2 * H,
                all_day: false,
                title: format!("t{i}"),
                location: String::new(),
                description: String::new(),
            })
            .collect();
        let mut fired = HashMap::new();
        let (due, missed) = sort_out(&mut fired, list, now);
        assert_eq!(due.len(), MAX_DUE);
        assert_eq!(due[0].key, "k0", "the earliest are shown on their own");
        // the rest come as the one notice the app makes of the missed ones, and none of them comes again
        assert_eq!(missed.len(), 50 - MAX_DUE);
        assert_eq!(fired.len(), 50);
    }

    #[test]
    fn the_line_under_the_title() {
        let at = |h: i8, m: i8| {
            brevduva_time::local_moment(brevduva_time::Date::new(2026, 12, 14).unwrap().at(h, m, 0, 0))
                .unwrap()
                .as_millisecond()
        };
        assert_eq!(describe(at(12, 50), at(13, 0), at(14, 0), false, "Room 4"), "in 10 min · 13:00–14:00 · Room 4");
        assert_eq!(describe(at(11, 30), at(13, 0), at(14, 0), false, ""), "in 1 h 30 min · 13:00–14:00");
        assert_eq!(describe(at(13, 0), at(13, 0), at(14, 0), false, ""), "now · 13:00–14:00");
        assert_eq!(describe(at(13, 5), at(13, 0), at(14, 0), false, ""), "started 5 min ago · 13:00–14:00");
        let midnight = ical::time::local_ms(2026, 12, 15, 0, 0, 0);
        assert_eq!(describe(at(9, 0), midnight, midnight + DAY, true, ""), "tomorrow · all day");
    }

    #[test]
    fn online_meetings() {
        let nc = "https://cloud.example.com";
        assert_eq!(
            meeting_link("https://cloud.example.com/call/abcd1234", "", nc).as_deref(),
            Some("https://cloud.example.com/call/abcd1234")
        );
        assert_eq!(
            meeting_link("", "Join: https://cloud.example.com/index.php/call/abcd1234.", nc).as_deref(),
            Some("https://cloud.example.com/index.php/call/abcd1234")
        );
        // a Talk link elsewhere doesn't count
        assert_eq!(meeting_link("https://evil.example.com/call/abcd1234", "", nc), None);
        assert_eq!(meeting_link("https://cloud.example.com/call/abcd1234", "", ""), None);
        assert!(
            meeting_link(
                "Microsoft Teams Meeting",
                "Join: https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0?context=%7b%7d",
                nc
            )
            .is_some()
        );
        assert_eq!(
            meeting_link("", "https://meet.google.com/ABC-defg-hij", nc).as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        assert_eq!(meeting_link("Room 4", "Bring cake", nc), None);
    }

    #[tokio::test]
    async fn reminders_from_the_copies_once_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let data = ics(&event("a", "DTSTART:20261214T120000Z\r\nDTEND:20261214T130000Z\r\n", &alarm("TRIGGER:-PT10M")));
        let url = "https://dav.example.com/cal/home/a.ics";
        let sealed = core.secrets().seal_for("dav", data.as_bytes(), url).unwrap();
        core.store.with(|c| {
            c.execute_batch(
                "insert into dav_accounts (id, name, base_url, created_at) values ('d', 'DAV', 'https://dav.example.com', 0);
                 insert into dav_collections (id, dav_account_id, kind, url, name) values ('c', 'd', 'calendar', 'https://dav.example.com/cal/home/', 'Home');",
            )
            .unwrap();
            c.execute(
                "insert into dav_objects (collection_id, url, sealed, starts_at, ends_at) values ('c', ?1, ?2, ?3, ?4)",
                params![url, sealed, utc("2026-12-14T12:00:00Z"), utc("2026-12-14T13:00:00Z")],
            )
            .unwrap();
        });
        let now = utc("2026-12-14T11:50:00Z");
        assert!(core.reminders_at(now - MINUTE).await.unwrap().due.is_empty());
        let r = core.reminders_at(now).await.unwrap();
        assert_eq!(r.due.len(), 1);
        assert_eq!(r.due[0].title, "Standup");
        assert_eq!(r.due[0].event_id, b64(&json!(["c", "a.ics", ""])));
        assert!(r.due[0].body.starts_with("in 10 min · "), "{}", r.due[0].body);
        assert!(!r.due[0].joinable);
        // not again, after a restart either
        assert!(core.reminders_at(now + MINUTE).await.unwrap().due.is_empty());
        drop(core);
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert!(core.reminders_at(now + 2 * MINUTE).await.unwrap().due.is_empty());
        // snoozed: back when its time comes
        core.snooze_reminder(json!({ "reminder": r.due[0], "minutes": 5 })).await.unwrap();
        assert!(core.reminders_at(now_ms()).await.unwrap().due.is_empty());
        let back = core.reminders_at(now_ms() + 5 * MINUTE).await.unwrap();
        assert_eq!(back.due.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), vec![r.due[0].key.as_str()]);
        // one snoozed while a check works out the reminders (it read the list before) is kept by the check's write
        let mut other = r.due[0].clone();
        other.key = "b|x|1".into();
        let early = Snoozed { until: now_ms() - MINUTE, reminder: r.due[0].clone() };
        let during = Snoozed { until: now_ms() + 5 * MINUTE, reminder: other };
        core.store.with(|c| {
            put(c, SNOOZES, &serde_json::to_string(&[early.clone(), during]).unwrap()).unwrap();
            drop_snoozes(c, &[(early.reminder.key.clone(), early.until)]).unwrap();
            let left: Vec<Snoozed> = serde_json::from_str(&get(c, SNOOZES).unwrap().unwrap()).unwrap();
            assert_eq!(left.iter().map(|s| s.reminder.key.as_str()).collect::<Vec<_>>(), ["b|x|1"]);
        });
        assert_eq!(core.reminders_at(now_ms() + 6 * MINUTE).await.unwrap().due.len(), 1);
        // switched off: nothing
        core.set_notify_settings(json!({ "eventReminders": false })).await.unwrap();
        core.snooze_reminder(json!({ "reminder": r.due[0], "minutes": 1 })).await.unwrap();
        assert!(core.reminders_at(now_ms() + 2 * MINUTE).await.unwrap().due.is_empty());
    }

    #[tokio::test]
    async fn after_sleep_one_missed_not_each() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let data =
            ics(&(event("a", "DTSTART:20261214T120000Z\r\nDTEND:20261214T130000Z\r\n", &alarm("TRIGGER:-PT10M"))
                + &event("b", "DTSTART:20261214T090000Z\r\nDTEND:20261214T093000Z\r\n", &alarm("TRIGGER:-PT10M"))));
        let url = "https://dav.example.com/cal/home/x.ics";
        let sealed = core.secrets().seal_for("dav", data.as_bytes(), url).unwrap();
        core.store.with(|c| {
            c.execute_batch(
                "insert into dav_accounts (id, name, base_url, created_at) values ('d', 'DAV', 'https://dav.example.com', 0);
                 insert into dav_collections (id, dav_account_id, kind, url, name) values ('c', 'd', 'calendar', 'https://dav.example.com/cal/home/', 'Home');",
            )
            .unwrap();
            c.execute("insert into dav_objects (collection_id, url, sealed) values ('c', ?1, ?2)", params![url, sealed]).unwrap();
        });
        core.reminders_at(utc("2026-12-14T08:00:00Z")).await.unwrap();
        // asleep from 8 to 12:30: "a" is 40 minutes late and its event not over (missed); "b" is over (dropped)
        let r = core.reminders_at(utc("2026-12-14T12:30:00Z")).await.unwrap();
        assert!(r.due.is_empty());
        assert_eq!(r.missed.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), vec!["Standup"]);
        assert!(core.reminders_at(utc("2026-12-14T12:31:00Z")).await.unwrap().missed.is_empty());
    }
}
