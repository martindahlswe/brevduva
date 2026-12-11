//! Calendar objects as events for the calendar view, and the changes the view makes to them (NCMail's dav/events.ts).
//! A change keeps every property it does not touch, so what other apps wrote (alarms, attendees, categories) survives
//! an edit here.

use std::time::{Duration as StdDuration, Instant};

use serde::Serialize;

use crate::ical::time::days_from_civil;
use crate::ical::{self, Comp, Duration, Prop, R, Recur, RecurExpansion, Time, Zone, Zones, err, js_slice, refuse};

pub const PRODID: &str = "-//Brevduva//Brevduva//EN";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Attendee {
    pub email: String,
    pub name: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Occurrence {
    pub uid: String,
    /// The original start of this occurrence of a repeating event; "" for a single event.
    pub recurrence_id: String,
    pub title: String,
    /// ISO times, or dates (YYYY-MM-DD) for all-day events, whose end is the day after the last day.
    pub start: String,
    pub end: String,
    pub all_day: bool,
    pub location: String,
    pub description: String,
    pub status: String,
    pub recurring: bool,
    pub repeat: String,
    pub organizer: String,
    pub attendees: Vec<Attendee>,
}

#[derive(Debug, Clone, Default)]
pub struct EventFields {
    pub title: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub all_day: Option<bool>,
    pub location: Option<String>,
    pub description: Option<String>,
    pub repeat: Option<String>,
}

/// A daily event over decades; past this a series is not expanded further.
const MAX_STEPS: usize = 20_000;

/// How much expanding one request may do, over all the objects it reads: steps through series, and time.
pub struct Budget {
    steps: i64,
    until: Instant,
}

impl Default for Budget {
    fn default() -> Budget {
        Budget::new(100_000, 1500)
    }
}

impl Budget {
    pub fn new(steps: i64, ms: u64) -> Budget {
        Budget { steps, until: Instant::now() + StdDuration::from_millis(ms) }
    }
    fn spend(&mut self) -> bool {
        self.steps -= 1;
        self.steps >= 0 && ((self.steps & 63) != 0 || Instant::now() < self.until)
    }
}

// ---- reading ----

fn is_master(c: &Comp) -> bool {
    !c.has("recurrence-id")
}

fn vevents(root: &Comp) -> Vec<usize> {
    root.comps.iter().enumerate().filter(|(_, c)| c.name == "vevent").map(|(i, _)| i).collect()
}

/// Every second or minute: not expanded (a few such rules would keep the service busy), shown as its first occurrence.
fn too_frequent(c: &Comp) -> R<bool> {
    for p in c.all("rrule") {
        if matches!(p.recur()?.freq.as_deref(), Some("SECONDLY") | Some("MINUTELY")) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn repeats(c: &Comp) -> R<bool> {
    Ok((c.has("rrule") || c.has("rdate")) && !too_frequent(c)?)
}

fn start_of(c: &Comp, z: &Zones) -> R<Option<Time>> {
    c.first("dtstart").map(|p| p.time(z, &c.name)).transpose()
}

fn no_start<T>() -> R<T> {
    err("Cannot read properties of null (reading 'clone')")
}

/// DTEND, or the start and DURATION, or (none) the start (a date: the next day).
fn end_of(c: &Comp, z: &Zones) -> R<Time> {
    if let Some(p) = c.first("dtend") {
        return p.time(z, &c.name);
    }
    let Some(mut end) = start_of(c, z)? else { return no_start() };
    if let Some(d) = c.first("duration") {
        end.add_duration(&d.duration()?);
    } else if end.is_date() {
        let d = end.day();
        end.set_day(d + 1);
    }
    Ok(end)
}

fn duration_of(c: &Comp, z: &Zones) -> R<Duration> {
    if let Some(d) = c.first("duration") {
        return d.duration();
    }
    let Some(start) = start_of(c, z)? else { return no_start() };
    Ok(Duration::from_seconds(end_of(c, z)?.subtract_date_tz(&start)))
}

fn rid_of(c: &Comp, z: &Zones) -> R<Option<Time>> {
    c.first("recurrence-id").map(|p| p.time(z, &c.name)).transpose()
}

/// A time as ms since 1970; an all-day date as its day at midnight UTC (all-day events have no time zone).
fn when(t: &Time) -> i64 {
    let mut t = t.clone();
    if t.is_date() {
        let f = t.fields();
        days_from_civil(f.year, f.month, f.day) * 86_400_000
    } else {
        t.to_ms()
    }
}

pub fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()).unwrap_or_default()
}

fn time_out(t: &Time) -> String {
    let mut t = t.clone();
    if t.is_date() { js_slice(&t.to_string(), 0, 10) } else { iso(t.to_ms()) }
}

fn repeat_of(c: &Comp) -> R<String> {
    let Some(p) = c.first("rrule") else { return Ok("none".into()) };
    let r = p.recur()?;
    let simple = r.interval == 1 && r.count == 0 && r.until.is_none() && r.parts.is_empty();
    Ok(match r.freq.as_deref() {
        Some(f @ ("DAILY" | "WEEKLY" | "MONTHLY" | "YEARLY")) if simple => f.to_lowercase(),
        _ => "custom".into(),
    })
}

fn strip_mailto(v: &str) -> String {
    if v.len() >= 7 && v[..7].eq_ignore_ascii_case("mailto:") { v[7..].to_string() } else { v.to_string() }
}

fn attendees(c: &Comp) -> Vec<Attendee> {
    c.all("attendee")
        .map(|p| Attendee {
            email: strip_mailto(&p.value),
            name: p.param("cn").unwrap_or_default(),
            status: p.param("partstat").filter(|s| !s.is_empty()).unwrap_or_else(|| "NEEDS-ACTION".into()).to_uppercase(),
        })
        .collect()
}

fn occurrence(item: &Comp, start: &Time, end: &Time, recurrence_id: String, recurring: bool, master: Option<&Comp>) -> R<Occurrence> {
    let title = item.text("summary");
    Ok(Occurrence {
        uid: item.text("uid"),
        recurrence_id,
        title: if title.is_empty() { "(no title)".into() } else { title },
        start: time_out(start),
        end: time_out(end),
        all_day: start.clone().is_date(),
        location: item.text("location"),
        description: item.text("description"),
        status: item.text("status").to_uppercase(),
        recurring,
        repeat: repeat_of(master.unwrap_or(item))?,
        organizer: strip_mailto(&item.first("organizer").map(|p| p.value.clone()).unwrap_or_default()),
        attendees: attendees(item),
    })
}

/// The changed occurrences of a series as ical.js relates them: by RECURRENCE-ID as written, and the THISANDFUTURE ones.
struct Related {
    by_id: std::collections::HashMap<String, usize>,
    ranges: Vec<(i64, String)>,
}

fn relate(root: &Comp, list: &[usize], z: &Zones, into: &mut Related) -> R<()> {
    for &i in list {
        let c = &root.comps[i];
        let Some(mut rid) = rid_of(c, z)? else { continue };
        let id = rid.to_string();
        into.by_id.insert(id.clone(), i);
        if c.first("recurrence-id").and_then(|p| p.param("range")).as_deref() == Some("THISANDFUTURE") {
            let item = (rid.unix(), id);
            let at = ical::time::binsearch_insert(&into.ranges, &item, |a, b| (a.0 > b.0) as i32 - (b.0 > a.0) as i32);
            into.ranges.insert(at, item);
        }
    }
    Ok(())
}

struct Details {
    item: usize,
    start: Time,
    end: Time,
}

/// Event.getOccurrenceDetails: the occurrence as changed on its own, by a THISANDFUTURE change, or as the series has it.
fn details(root: &Comp, master: usize, rel: &Related, occ: &Time, z: &Zones) -> R<Details> {
    let id = occ.clone().to_string();
    let utc_id = occ.convert_to_zone(&Zone::Utc).to_string();
    if let Some(&i) = rel.by_id.get(&id).or_else(|| rel.by_id.get(&utc_id)) {
        let c = &root.comps[i];
        let Some(start) = start_of(c, z)? else { return no_start() };
        return Ok(Details { item: i, start, end: end_of(c, z)? });
    }
    if !rel.ranges.is_empty() {
        let utc = occ.clone().unix();
        let at = ical::time::binsearch_insert(&rel.ranges, &utc, |a, b| (*a > b.0) as i32 - (b.0 > *a) as i32) as i64 - 1;
        if at >= 0 && utc >= rel.ranges[at as usize].0 {
            let i = rel.by_id[&rel.ranges[at as usize].1];
            let c = &root.comps[i];
            let (Some(mut original), Some(new_start)) = (rid_of(c, z)?, start_of(c, z)?) else { return no_start() };
            original.zone = new_start.zone.clone();
            let diff = Duration::from_seconds(new_start.clone().subtract_date(&original));
            let mut start = occ.clone();
            start.zone = new_start.zone.clone();
            start.add_duration(&diff);
            let mut end = start.clone();
            end.add_duration(&duration_of(c, z)?);
            return Ok(Details { item: i, start, end });
        }
    }
    let mut end = occ.clone();
    end.add_duration(&duration_of(&root.comps[master], z)?);
    Ok(Details { item: master, start: occ.clone(), end })
}

const DAY_MS: i64 = 86_400_000;

/// Where to start going through a series so that `from` is reached quickly: for an hourly, daily or weekly rule (one
/// RRULE, no COUNT, BYSETPOS, BYWEEKNO or BYYEARDAY, no RDATE) the series' start moved on by whole intervals to a
/// little before `from`; otherwise the series' own start. Whether it moved.
fn start_near(m: &Comp, start: &Time, end: &Time, from: i64) -> R<(Time, bool)> {
    let rules: Vec<&Prop> = m.all("rrule").collect();
    if rules.len() != 1 || m.has("rdate") {
        return Ok((start.clone(), false));
    }
    let r = rules[0].recur()?;
    let period = match r.freq.as_deref() {
        Some("HOURLY") => 3_600_000,
        Some("DAILY") => DAY_MS,
        Some("WEEKLY") => 7 * DAY_MS,
        _ => return Ok((start.clone(), false)),
    };
    if r.count != 0 || ["BYSETPOS", "BYWEEKNO", "BYYEARDAY"].iter().any(|k| r.part(k).is_some()) {
        return Ok((start.clone(), false));
    }
    let length = when(end) - when(start);
    let n = ((from - when(start) - length - 2 * DAY_MS) as f64 / (period * r.interval) as f64).floor() as i64; // a margin for DST and long events
    if n <= 0 {
        return Ok((start.clone(), false));
    }
    let mut t = start.clone();
    if r.freq.as_deref() == Some("HOURLY") {
        t.adjust(0, n * r.interval, 0, 0);
    } else {
        t.adjust(n * r.interval * if r.freq.as_deref() == Some("WEEKLY") { 7 } else { 1 }, 0, 0, 0);
    }
    Ok((t, true))
}

/// The events of one calendar object that overlap [from, to) (ms), repeating ones expanded.
pub fn expand(data: &str, from: i64, to: i64, budget: &mut Budget) -> R<Vec<Occurrence>> {
    let root = ical::parse(data)?;
    let z = Zones::of(&root);
    let all = vevents(&root);
    let mut out = Vec::new();
    let overlaps = |s: i64, e: i64| s < to && (e > from || (e == s && s >= from));
    let masters: Vec<usize> = all.iter().copied().filter(|&i| is_master(&root.comps[i])).collect();
    let exceptions: Vec<usize> = all.iter().copied().filter(|&i| !is_master(&root.comps[i])).collect();
    for &mi in &masters {
        let m = &root.comps[mi];
        let uid = m.text("uid");
        let own: Vec<usize> = exceptions.iter().copied().filter(|&i| root.comps[i].text("uid") == uid).collect();
        let mut rel = Related { by_id: Default::default(), ranges: Vec::new() };
        relate(&root, &exceptions, &z, &mut rel)?;
        relate(&root, &own, &z, &mut rel)?;
        let Some(start) = start_of(m, &z)? else { return no_start() };
        let end = end_of(m, &z)?;
        if !repeats(m)? {
            if overlaps(when(&start), when(&end)) {
                out.push(occurrence(m, &start, &end, String::new(), false, Some(m))?);
            }
            continue;
        }
        let (first, moved) = start_near(m, &start, &end, from)?;
        if moved {
            // the slots skipped: only changed occurrences moved from there into the range are shown
            for &xi in &own {
                let x = &root.comps[xi];
                let Some(mut rid) = rid_of(x, &z)? else { continue };
                if when(&rid) < when(&first) {
                    let Some(xs) = start_of(x, &z)? else { return no_start() };
                    let xe = end_of(x, &z)?;
                    if overlaps(when(&xs), when(&xe)) {
                        out.push(occurrence(x, &xs, &xe, rid.to_string(), true, Some(m))?);
                    }
                }
            }
        }
        let mut it = RecurExpansion::new(m, &z, &first)?;
        let mut n = 0;
        let mut next = it.next()?;
        while let Some(mut nx) = next {
            if n >= MAX_STEPS || !budget.spend() {
                break;
            }
            let d = details(&root, mi, &rel, &nx, &z)?;
            let s = when(&d.start);
            // a moved occurrence may start later than its slot: stop only when both are past
            if s >= to && when(&nx) >= to {
                break;
            }
            if overlaps(s, when(&d.end)) {
                out.push(occurrence(&root.comps[d.item], &d.start, &d.end, nx.to_string(), true, Some(m))?);
            }
            n += 1;
            next = it.next()?;
        }
    }
    // an occurrence changed by someone who was invited to just that one, without the series: an event of its own here
    for &xi in &exceptions {
        let x = &root.comps[xi];
        let uid = x.text("uid");
        if masters.iter().any(|&m| root.comps[m].text("uid") == uid) {
            continue;
        }
        let Some(start) = start_of(x, &z)? else { return no_start() };
        let end = end_of(x, &z)?;
        if overlaps(when(&start), when(&end)) {
            let rid = rid_of(x, &z)?.map(|mut r| r.to_string()).unwrap_or_default();
            out.push(occurrence(x, &start, &end, rid, false, None)?);
        }
    }
    Ok(out)
}

// ---- changing ----

/// Date.parse for the ISO forms the app sends: a date (UTC), or a date and time with Z, an offset, or none (local).
pub fn js_date_parse(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let num = |a: usize, n: usize| -> Option<i64> {
        let part = s.get(a..a + n)?;
        if part.bytes().all(|c| c.is_ascii_digit()) { part.parse().ok() } else { None }
    };
    let (y, mo, d) = (num(0, 4)?, if b.get(4) == Some(&b'-') { num(5, 2)? } else { return None }, if b.get(7) == Some(&b'-') { num(8, 2)? } else { return None });
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let days = days_from_civil(y, mo, d);
    if b.len() == 10 {
        return Some(days * DAY_MS);
    }
    if !matches!(b.get(10), Some(b'T') | Some(b't')) {
        return None;
    }
    let h = num(11, 2)?;
    if b.get(13) != Some(&b':') {
        return None;
    }
    let mi = num(14, 2)?;
    let mut i = 16;
    let mut sec = 0;
    let mut ms = 0;
    if b.get(i) == Some(&b':') {
        sec = num(i + 1, 2)?;
        i += 3;
        if b.get(i) == Some(&b'.') {
            let digits = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            if digits == 0 {
                return None;
            }
            let frac = &s[i + 1..i + 1 + digits];
            ms = format!("{:0<3}", &frac[..frac.len().min(3)]).parse().ok()?;
            i += 1 + digits;
        }
    }
    if h > 24 || mi > 59 || sec > 59 || (h == 24 && (mi > 0 || sec > 0 || ms > 0)) {
        return None;
    }
    let wall = days * DAY_MS + h * 3_600_000 + mi * 60_000 + sec * 1000 + ms;
    match &s[i..] {
        "" => Some(ical::time::local_ms(y, mo, d, h, mi, sec) + ms),
        "Z" | "z" => Some(wall),
        z if z.len() == 6 && matches!(z.as_bytes()[0], b'+' | b'-') && z.as_bytes()[3] == b':' => {
            let oh: i64 = z[1..3].parse().ok()?;
            let om: i64 = z[4..6].parse().ok()?;
            let off = (oh * 60 + om) * 60_000;
            Some(if z.starts_with('+') { wall - off } else { wall + off })
        }
        _ => None,
    }
}

/// A moment as a time in the zone of `like` (a series keeps its time zone when it is moved); UTC when it has none.
fn in_zone_of(ms: i64, like: Option<&Time>) -> Time {
    let zone = like.filter(|l| !(*l).clone().is_date()).map(|l| l.zone.clone());
    match zone {
        None | Some(Zone::Utc) => Time::from_ms(ms, true),
        Some(z) if z.is_floating() => Time::from_ms(ms, false),
        Some(z) => Time::from_ms(ms, true).convert_to_zone(&z),
    }
}

fn time_in(value: &str, all_day: bool, like: Option<&Time>) -> R<Time> {
    if all_day {
        return Time::from_date_string(&js_slice(value, 0, 10));
    }
    match js_date_parse(value) {
        Some(ms) => Ok(in_zone_of(ms, like)),
        None => refuse(400, format!("Not a valid time: {value}")),
    }
}

/// A time property written afresh, with its TZID when the time has a zone (none for UTC, floating times and dates).
fn set_time(c: &mut Comp, name: &str, t: &Time) {
    c.remove_all(name);
    let mut p = Prop::new(name, "");
    if !t.clone().is_date()
        && let Zone::Tz(z) = &t.zone
        && !t.zone.is_floating()
    {
        p.set_param("tzid", &z.tzid);
    }
    p.set_time(t);
    c.props.push(p);
}

/// The moment a value from the app stands for (an all-day date as its day at midnight UTC, like when()).
fn ms_of(value: &str, all_day: bool) -> Option<i64> {
    if all_day { js_date_parse(&format!("{}T00:00:00Z", js_slice(value, 0, 10))) } else { js_date_parse(value) }
}

/// RECURRENCE-ID and EXDATE are written in UTC (or as a date): valid whatever time zone the series uses.
fn portable(t: &Time) -> Time {
    if t.clone().is_date() || t.zone.is_floating() || t.zone.is_utc() { t.clone() } else { t.convert_to_zone(&Zone::Utc) }
}

fn sequence(c: &Comp) -> i64 {
    c.first("sequence").and_then(|p| ical::parse_int(&p.value)).unwrap_or(0)
}

fn stamp(c: &mut Comp, bump: bool) {
    let now = Time::now_utc();
    c.update_time("dtstamp", &now);
    c.update_time("last-modified", &now);
    if bump {
        let n = sequence(c) + 1;
        c.update_raw("sequence", &n.to_string());
    }
}

fn set_text(c: &mut Comp, name: &str, value: Option<&str>) {
    match value {
        None => {}
        Some(v) if v.trim().is_empty() => c.remove_all(name),
        Some(v) => c.update_text(name, v),
    }
}

fn set_times(c: &mut Comp, start: &str, end: &str, all_day: bool, z: &Zones) -> R<()> {
    let like = start_of(c, z)?;
    let s = time_in(start, all_day, like.as_ref())?;
    let mut e = time_in(end, all_day, like.as_ref())?;
    if e.compare(&s) <= 0 {
        // an end before the start: one day, or one hour
        e = s.clone();
        if all_day {
            let d = e.day();
            e.set_day(d + 1);
        } else {
            let h = e.hour();
            e.set_hour(h + 1);
        }
    }
    set_time(c, "dtstart", &s);
    c.remove_all("duration");
    set_time(c, "dtend", &e);
    Ok(())
}

/// The new start and end are not what the event has now (the app sends them with every change, also of just the title).
fn times_changed(c: &Comp, f: &EventFields, z: &Zones) -> R<bool> {
    let (Some(start), Some(end)) = (&f.start, &f.end) else { return Ok(false) };
    let Some(mut s0) = start_of(c, z)? else { return Ok(true) };
    let all_day = f.all_day.unwrap_or(false);
    if all_day != s0.is_date() {
        return Ok(true);
    }
    let (s, e) = (when(&s0), when(&end_of(c, z)?));
    Ok(ms_of(start, all_day) != Some(s) || ms_of(end, all_day) != Some(e))
}

fn set_repeat(c: &mut Comp, repeat: Option<&str>) -> R<()> {
    let Some(repeat) = repeat else { return Ok(()) };
    if repeat == "none" {
        c.remove_all("rrule");
        return Ok(());
    }
    if repeat_of(c)? == repeat {
        return Ok(());
    }
    c.update_raw("rrule", &Recur::freq(&repeat.to_uppercase()).to_ical());
    Ok(())
}

fn apply(c: &mut Comp, f: &EventFields, z: &Zones) -> R<()> {
    set_text(c, "summary", f.title.as_deref());
    set_text(c, "location", f.location.as_deref());
    set_text(c, "description", f.description.as_deref());
    if times_changed(c, f, z)? {
        set_times(c, f.start.as_deref().unwrap_or_default(), f.end.as_deref().unwrap_or_default(), f.all_day.unwrap_or(false), z)?;
    }
    Ok(())
}

/// A new calendar object holding one event.
pub fn new_object(uid: &str, f: &EventFields) -> R<String> {
    if f.start.as_deref().unwrap_or_default().is_empty() || f.end.as_deref().unwrap_or_default().is_empty() {
        return refuse(400, "An event needs a start and an end.");
    }
    let mut root = Comp::new("vcalendar");
    root.update_text("prodid", PRODID);
    root.update_text("version", "2.0");
    let z = Zones::of(&root);
    let mut ev = Comp::new("vevent");
    ev.update_text("uid", uid);
    ev.update_time("created", &Time::now_utc());
    let title = f.title.as_deref().map(str::trim).filter(|t| !t.is_empty()).unwrap_or("New event").to_string();
    apply(&mut ev, &EventFields { title: Some(title), ..f.clone() }, &z)?;
    set_repeat(&mut ev, f.repeat.as_deref())?;
    stamp(&mut ev, false);
    root.comps.push(ev);
    Ok(root.to_ics())
}

fn not_found<T>() -> R<T> {
    refuse(404, "This event could not be found in its calendar object.")
}

fn gone<T>() -> R<T> {
    refuse(404, "That occurrence is no longer part of the series.")
}

fn master_of(root: &Comp) -> Option<usize> {
    vevents(root).into_iter().find(|&i| is_master(&root.comps[i]))
}

/// The object holds the series itself, not only occurrences of it (someone invited to just one occurrence has only that).
pub fn has_master(data: &str) -> R<bool> {
    Ok(master_of(&ical::parse(data)?).is_some())
}

/// Without the series: the occurrence with this recurrence id, changed and deleted as an event of its own.
fn lone(root: &Comp, rid: &str, z: &Zones) -> R<usize> {
    let all = vevents(root);
    for &i in &all {
        if let Some(mut r) = rid_of(&root.comps[i], z)?
            && r.to_string() == rid
        {
            return Ok(i);
        }
    }
    if all.len() == 1 { Ok(all[0]) } else { not_found() }
}

/// The occurrence of a series with this recurrence id, with the time of its slot (in the series' own time zone).
fn slot(root: &Comp, mi: usize, rid: &str, z: &Zones) -> R<(Time, Details)> {
    let m = &root.comps[mi];
    let all = vevents(root);
    let exceptions: Vec<usize> = all.into_iter().filter(|&i| !is_master(&root.comps[i])).collect();
    let mut rel = Related { by_id: Default::default(), ranges: Vec::new() };
    relate(root, &exceptions, z, &mut rel)?;
    if too_frequent(m)? {
        return gone();
    }
    let date_only = rid.len() == 10 && rid.as_bytes()[4] == b'-' && rid.as_bytes()[7] == b'-' && rid.bytes().filter(u8::is_ascii_digit).count() == 8;
    let approx = if date_only { js_date_parse(rid) } else { js_date_parse(&if rid.ends_with('Z') { rid.to_string() } else { format!("{rid}Z") }) };
    let Some(start) = start_of(m, z)? else { return no_start() };
    let first = match approx {
        Some(a) => start_near(m, &start, &end_of(m, z)?, a)?.0,
        None => start,
    };
    let mut it = RecurExpansion::new(m, z, &first)?;
    let mut budget = Budget::default();
    let mut n = 0;
    let mut next = it.next()?;
    while let Some(mut nx) = next {
        if n >= MAX_STEPS || !budget.spend() {
            break;
        }
        if nx.to_string() == rid {
            let d = details(root, mi, &rel, &nx, z)?;
            return Ok((nx, d));
        }
        n += 1;
        next = it.next()?;
    }
    gone()
}

/// The same slot of a series, whether written in the series' time zone or in UTC.
fn same_slot(a: Option<Time>, b: &Time) -> bool {
    let Some(mut a) = a else { return false };
    let mut b = b.clone();
    a.to_string() == b.to_string() || (!a.is_date() && !b.is_date() && a.convert_to_zone(&Zone::Utc).to_string() == b.convert_to_zone(&Zone::Utc).to_string())
}

fn exception_for(root: &Comp, mi: usize, time: &Time, z: &Zones) -> R<Option<usize>> {
    let uid = root.comps[mi].text("uid");
    for i in vevents(root) {
        let x = &root.comps[i];
        if !is_master(x) && x.text("uid") == uid && same_slot(rid_of(x, z)?, time) {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

/// Change an event. A single event, or a whole series ("series"), changes its own properties; when a series is changed
/// from one of its occurrences, a new start or end moves every occurrence by the same amount. "occurrence" changes only
/// that one (an exception, RFC 5545 RECURRENCE-ID).
pub fn update(data: &str, rid: &str, scope: &str, f: &EventFields, occurrence_start: Option<&str>) -> R<String> {
    let mut root = ical::parse(data)?;
    let z = Zones::of(&root);
    let Some(mi) = master_of(&root) else {
        let i = lone(&root, rid, &z)?;
        apply(&mut root.comps[i], f, &z)?;
        stamp(&mut root.comps[i], true);
        return Ok(root.to_ics());
    };
    let recurring = repeats(&root.comps[mi])?;
    if rid.is_empty() || !recurring || scope == "series" {
        let times = f.start.is_some() && f.end.is_some();
        match occurrence_start.filter(|o| !o.is_empty()) {
            Some(occ) if !rid.is_empty() && recurring && times => {
                // move the series by as much as this occurrence moved, and give it the new length; it keeps its time zone
                let all_day = f.all_day.unwrap_or(false);
                let (start, end) = (f.start.as_deref().unwrap_or_default(), f.end.as_deref().unwrap_or_default());
                let (Some(s), Some(o), Some(e)) = (ms_of(start, all_day), ms_of(occ, all_day), ms_of(end, all_day)) else { return err("Invalid time value") };
                let (delta, length) = (s - o, e - s);
                let Some(ms) = start_of(&root.comps[mi], &z)? else { return no_start() };
                let s0 = when(&ms) + delta;
                let out = |ms: i64| if all_day { js_slice(&iso(ms), 0, 10) } else { iso(ms) };
                let g = EventFields { start: Some(out(s0)), end: Some(out(s0 + length)), ..f.clone() };
                apply(&mut root.comps[mi], &g, &z)?;
                if delta != 0 {
                    shift_slots(&mut root, mi, delta, &z)?;
                }
            }
            _ => apply(&mut root.comps[mi], f, &z)?,
        }
        set_repeat(&mut root.comps[mi], f.repeat.as_deref())?;
        stamp(&mut root.comps[mi], true);
        return Ok(root.to_ics());
    }
    let (time, d) = slot(&root, mi, rid, &z)?;
    let xi = match exception_for(&root, mi, &time, &z)? {
        Some(i) => i,
        None => {
            let m = &root.comps[mi];
            let mut x = Comp::new("vevent");
            for name in ["uid", "summary", "location", "description", "organizer", "status", "class", "transp", "attendee"] {
                x.props.extend(m.all(name).cloned());
            }
            x.update_time("recurrence-id", &portable(&time));
            set_time(&mut x, "dtstart", &d.start);
            set_time(&mut x, "dtend", &d.end);
            x.update_raw("sequence", &sequence(m).to_string());
            root.comps.push(x);
            root.comps.len() - 1
        }
    };
    apply(&mut root.comps[xi], f, &z)?;
    stamp(&mut root.comps[xi], true);
    Ok(root.to_ics())
}

/// The series moved: the occurrences changed or left out on their own (RECURRENCE-ID, EXDATE) name slots by their old
/// times, so they move along, or they would no longer match any occurrence.
fn shift_slots(root: &mut Comp, mi: usize, delta: i64, z: &Zones) -> R<()> {
    let moved = |t: &Time| -> Time {
        let mut t = t.clone();
        if t.is_date() {
            let d = t.day();
            t.set_day(d + (delta as f64 / DAY_MS as f64 + 0.5).floor() as i64);
            t
        } else {
            let ms = t.to_ms();
            in_zone_of(ms + delta, Some(&t)) // in the zone it was written in (its TZID stays)
        }
    };
    let uid = root.comps[mi].text("uid");
    for i in vevents(root) {
        if is_master(&root.comps[i]) || root.comps[i].text("uid") != uid {
            continue;
        }
        if let Some(rid) = rid_of(&root.comps[i], z)? {
            root.comps[i].update_time("recurrence-id", &moved(&rid));
        }
    }
    let m = &mut root.comps[mi];
    for p in m.props.iter_mut().filter(|p| p.name == "exdate") {
        let ts: Vec<Time> = p.times(z, "vevent")?.iter().map(moved).collect();
        p.set_times(&ts);
    }
    Ok(())
}

/// Leave one occurrence out of a series (EXDATE), dropping a change made to just that occurrence. Without the series
/// (only occurrences someone was invited to) that occurrence is removed; None when nothing is left, so the object goes.
pub fn remove_occurrence(data: &str, rid: &str) -> R<Option<String>> {
    let mut root = ical::parse(data)?;
    let z = Zones::of(&root);
    let Some(mut mi) = master_of(&root) else {
        let i = lone(&root, rid, &z)?;
        root.comps.remove(i);
        return Ok(if vevents(&root).is_empty() { None } else { Some(root.to_ics()) });
    };
    let (time, _) = slot(&root, mi, rid, &z)?;
    if let Some(x) = exception_for(&root, mi, &time, &z)? {
        root.comps.remove(x);
        if x < mi {
            mi -= 1;
        }
    }
    root.comps[mi].add_time("exdate", &portable(&time));
    stamp(&mut root.comps[mi], true);
    Ok(Some(root.to_ics()))
}

/// The UID of the (first) event in a calendar object.
pub fn uid_of(data: &str) -> R<String> {
    let root = ical::parse(data)?;
    Ok(vevents(&root).first().map(|&i| root.comps[i].text("uid")).unwrap_or_default())
}

/// Your answer to an invitation (RFC 5546 PARTSTAT) on your own attendee line, in the series and every changed
/// occurrence. Servers that handle scheduling (Nextcloud, Fastmail, iCloud) then send the reply to the organizer.
pub fn set_answer(data: &str, mine: &[String], partstat: &str) -> R<String> {
    let mut root = ical::parse(data)?;
    let me: Vec<String> = mine.iter().map(|e| e.to_lowercase()).collect();
    let mut found = false;
    for i in vevents(&root) {
        let ev = &mut root.comps[i];
        let mut changed = false;
        for p in ev.props.iter_mut().filter(|p| p.name == "attendee") {
            if !me.contains(&strip_mailto(&p.value).to_lowercase()) {
                continue;
            }
            p.set_param("partstat", partstat);
            p.remove_param("rsvp");
            changed = true;
            found = true;
        }
        if changed {
            stamp(ev, false);
        }
    }
    if !found {
        return refuse(400, "You are not on the guest list of this event, so there is nothing to answer.");
    }
    Ok(root.to_ics())
}

/// When the events of a calendar object can happen (ms): from the earliest start to the latest end, with the end None for
/// a series that repeats without end (or by a count, which is not worked out here).
pub fn bounds(data: &str) -> R<(Option<i64>, Option<i64>)> {
    let root = ical::parse(data)?;
    let z = Zones::of(&root);
    let (mut start, mut end, mut open): (Option<i64>, Option<i64>, bool) = (None, None, false);
    for i in vevents(&root) {
        let c = &root.comps[i];
        let Some(st) = start_of(c, &z)? else { return no_start() };
        let (s, e) = (when(&st), when(&end_of(c, &z)?));
        if start.is_none_or(|x| s < x) {
            start = Some(s);
        }
        if is_master(c) && repeats(c)? {
            let rule = c.first("rrule").map(Prop::recur).transpose()?;
            let until = rule.as_ref().and_then(|r| r.until.as_ref()).map(when);
            let mut rdates = Vec::new();
            for p in c.all("rdate") {
                if p.vtype() != "period" {
                    rdates.extend(p.times(&z, &c.name)?.iter().map(when));
                }
            }
            if let Some(r) = &rule
                && (r.count != 0 || until.is_none())
            {
                open = true;
            }
            if let Some(last_start) = until.into_iter().chain(rdates).max() {
                let last = last_start + (e - s);
                if end.is_none_or(|x| last > x) {
                    end = Some(last);
                }
            }
        }
        if end.is_none_or(|x| e > x) {
            end = Some(e);
        }
    }
    Ok((start, if open { None } else { end }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:w\r\nSUMMARY:Standup\r\nDTSTART:20240101T090000Z\r\nDTEND:20240101T091500Z\r\n\
        RRULE:FREQ=WEEKLY;BYDAY=MO,WE\r\nEXDATE:20240103T090000Z\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:w\r\nRECURRENCE-ID:20240108T090000Z\r\nSUMMARY:Moved\r\n\
        DTSTART:20240108T100000Z\r\nDTEND:20240108T101500Z\r\nEND:VEVENT\r\nEND:VCALENDAR";

    #[test]
    fn expanding() {
        let from = js_date_parse("2024-01-01T00:00:00Z").unwrap();
        let to = js_date_parse("2024-01-15T00:00:00Z").unwrap();
        let ev = expand(DAY, from, to, &mut Budget::default()).unwrap();
        let got: Vec<(String, String)> = ev.iter().map(|e| (e.title.clone(), e.start.clone())).collect();
        assert_eq!(
            got,
            [
                ("Standup".into(), "2024-01-01T09:00:00.000Z".into()),
                ("Moved".into(), "2024-01-08T10:00:00.000Z".into()),
                ("Standup".into(), "2024-01-10T09:00:00.000Z".into()),
            ]
        );
        assert_eq!(ev[1].recurrence_id, "2024-01-08T09:00:00Z");
        assert_eq!(ev[0].repeat, "custom");
        assert_eq!(bounds(DAY).unwrap(), (Some(from + 9 * 3_600_000), None));
    }

    #[test]
    fn changing() {
        let f = EventFields { title: Some("Lunch".into()), start: Some("2024-05-01T11:00:00.000Z".into()), end: Some("2024-05-01T12:00:00.000Z".into()), repeat: Some("daily".into()), ..Default::default() };
        let data = new_object("u1", &f).unwrap();
        assert!(data.contains("DTSTART:20240501T110000Z\r\n") && data.contains("RRULE:FREQ=DAILY\r\n"));
        // one occurrence moved on its own, one left out
        let one = EventFields { start: Some("2024-05-02T13:00:00.000Z".into()), end: Some("2024-05-02T14:00:00.000Z".into()), ..Default::default() };
        let data = update(&data, "2024-05-02T11:00:00Z", "occurrence", &one, None).unwrap();
        let data = remove_occurrence(&data, "2024-05-03T11:00:00Z").unwrap().unwrap();
        let from = js_date_parse("2024-05-01T00:00:00Z").unwrap();
        let ev = expand(&data, from, from + 4 * DAY_MS, &mut Budget::default()).unwrap();
        let starts: Vec<&str> = ev.iter().map(|e| e.start.as_str()).collect();
        assert_eq!(starts, ["2024-05-01T11:00:00.000Z", "2024-05-02T13:00:00.000Z", "2024-05-04T11:00:00.000Z"]);
        // the whole series moved an hour from one of its occurrences: the moved one moves along
        let all = EventFields { start: Some("2024-05-04T12:00:00.000Z".into()), end: Some("2024-05-04T13:00:00.000Z".into()), ..Default::default() };
        let data = update(&data, "2024-05-04T11:00:00Z", "series", &all, Some("2024-05-04T11:00:00.000Z")).unwrap();
        let ev = expand(&data, from, from + 4 * DAY_MS, &mut Budget::default()).unwrap();
        let starts: Vec<&str> = ev.iter().map(|e| e.start.as_str()).collect();
        assert_eq!(starts, ["2024-05-01T12:00:00.000Z", "2024-05-02T13:00:00.000Z", "2024-05-04T12:00:00.000Z"]);
        assert!(set_answer(&data, &["me@x".into()], "ACCEPTED").is_err());
    }
}

/// Compares with ical.js: `BREVDUVA_ICAL_CASES` names a file of cases (data, from, to and what NCMail answered) made by a
/// script that runs NCMail's events.ts; prints the cases answered differently. Not run by default.
#[cfg(test)]
mod same_as_ical_js {
    use super::*;

    #[test]
    #[ignore]
    fn cases() {
        let Ok(path) = std::env::var("BREVDUVA_ICAL_CASES") else { return };
        let cases: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (mut same, mut different) = (0, 0);
        for (i, c) in cases.iter().enumerate() {
            let (data, from, to) = (c["data"].as_str().unwrap(), c["from"].as_i64().unwrap(), c["to"].as_i64().unwrap());
            if c["events"] == "hang" {
                // ical.js never answers these (NCMail's request would hang): here they must end, whatever they answer
                let t = Instant::now();
                let _ = expand(data, from, to, &mut Budget::default());
                println!("case {i}: ical.js hangs, ours took {:?}", t.elapsed());
                continue;
            }
            let ours = match expand(data, from, to, &mut Budget::new(i64::MAX, 60_000)) {
                Ok(e) => serde_json::to_value(e).unwrap(),
                Err(_) => serde_json::json!("error"),
            };
            let b = match bounds(data) {
                Ok((s, e)) => serde_json::json!([s, e]),
                Err(_) => serde_json::json!("error"),
            };
            if ours == c["events"] && b == c["bounds"] {
                same += 1;
                continue;
            }
            different += 1;
            if different <= 8 {
                println!("--- case {i}\n{data}\nfrom {} to {}", iso(from), iso(to));
                if ours != c["events"] {
                    let (a, b) = (c["events"].as_array(), ours.as_array());
                    match (a, b) {
                        (Some(a), Some(b)) => {
                            let k = a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
                            println!("{} vs {} events, first different at {k}\nical.js: {}\nours:    {}", a.len(), b.len(), a.get(k).map(|v| v.to_string()).unwrap_or_default(), b.get(k).map(|v| v.to_string()).unwrap_or_default());
                        }
                        _ => println!("ical.js: {}\nours:    {}", c["events"].to_string().chars().take(600).collect::<String>(), ours.to_string().chars().take(600).collect::<String>()),
                    }
                }
                if b != c["bounds"] {
                    println!("bounds ical.js {} ours {}", c["bounds"], b);
                }
            }
        }
        println!("{same} the same, {different} different");
        assert_eq!(different, 0);
    }
}

/// The changes compared with ical.js: `BREVDUVA_ICAL_WRITES` names a file of cases made by running NCMail's events.ts
/// (new, update, remove an occurrence, answer). Not run by default.
#[cfg(test)]
mod writes_as_ical_js {
    use super::*;
    use serde_json::{Value, json};

    fn norm(s: &str) -> String {
        s.split("\r\n").filter(|l| !["DTSTAMP:", "LAST-MODIFIED:", "CREATED:", "PRODID:"].iter().any(|p| l.starts_with(p))).collect::<Vec<_>>().join("\r\n")
    }

    fn fields(f: &Value) -> EventFields {
        let s = |k: &str| f[k].as_str().map(str::to_string);
        EventFields { title: s("title"), start: s("start"), end: s("end"), all_day: f["allDay"].as_bool(), location: s("location"), description: s("description"), repeat: s("repeat") }
    }

    fn out<T>(r: R<T>, ok: impl FnOnce(T) -> Value) -> Value {
        match r {
            Ok(v) => ok(v),
            Err(e) => json!({ "error": e.status, "message": if e.status == 500 { String::new() } else { e.message } }),
        }
    }

    #[test]
    #[ignore]
    fn cases() {
        let Ok(path) = std::env::var("BREVDUVA_ICAL_WRITES") else { return };
        let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (mut same, mut different) = (0, 0);
        for (i, c) in cases.iter().enumerate() {
            let data = c["data"].as_str().unwrap();
            let (op, rid, f) = (&c["op"], c["rid"].as_str().unwrap_or_default(), fields(&c["f"]));
            let text = |s: String| json!(norm(&s));
            let ours = match c["kind"].as_str().unwrap() {
                "new" => {
                    let g = EventFields { start: op["ns"].as_str().map(str::to_string), end: op["ne"].as_str().map(str::to_string), all_day: op["nd"].as_bool(), repeat: op["f"]["repeat"].as_str().map(str::to_string), ..f };
                    out(new_object("uid-1", &g), text)
                }
                "update" => out(update(data, rid, op["scope"].as_str().unwrap(), &f, c["occ"].as_str()), text),
                "remove" => out(remove_occurrence(data, rid), |s| s.map(|s| json!(norm(&s))).unwrap_or(Value::Null)),
                "answer" => out(set_answer(data, &["me@example.org".into()], op["partstat"].as_str().unwrap()), text),
                _ => out(has_master(data).and_then(|m| Ok(json!([m, uid_of(data)?]))), |v| v),
            };
            if ours == c["out"] {
                same += 1;
                continue;
            }
            different += 1;
            if different <= 6 {
                println!("--- case {i} {} rid {rid:?} f {} occ {}\n{data}\nical.js: {}\nours:    {}", c["kind"], c["f"], c["occ"], c["out"], ours);
            }
        }
        println!("{same} the same, {different} different");
        assert_eq!(different, 0);
    }
}
