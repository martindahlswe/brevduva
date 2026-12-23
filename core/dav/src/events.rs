//! Calendar objects as events for the calendar view, and the changes the view makes to them (NCMail's dav/events.ts).
//! A change keeps every property it does not touch, so what other apps wrote (alarms, attendees, categories) survives
//! an edit here.

use std::time::{Duration as StdDuration, Instant};

use serde::Serialize;

use std::rc::Rc;

use crate::ical::time::days_from_civil;
use crate::ical::{
    self, Comp, Duration, Prop, R, Recur, RecurExpansion, Time, Tz, Zone, Zones, err, js_slice, refuse, tzdb,
};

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
    /// The time zone the event is written in: an IANA name (or the TZID as written), "UTC", or "" (floating, all-day).
    pub time_zone: String,
    /// The first DISPLAY or AUDIO alarm, in minutes before the start (0 at the start, negative after it); None without.
    pub reminder: Option<i64>,
    /// The series' rule (RRULE) as written, when it has exactly one; "" otherwise.
    pub rrule: String,
    /// TRANSP:TRANSPARENT: the time is not shown as busy to others.
    pub transparent: bool,
}

/// Someone invited, or the one who invites.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Person {
    pub email: String,
    pub name: String,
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
    /// The people invited, when the list is to be replaced (answers kept for those who stay).
    pub attendees: Option<Vec<Person>>,
    /// Who invites them: written as ORGANIZER when there are people invited and the event names nobody yet.
    pub organizer: Option<Person>,
    /// The IANA time zone to write the times in (with a VTIMEZONE); the event's own zone, or UTC, when not given.
    pub time_zone: Option<String>,
    /// The reminder in minutes before the start, None inside for none; when not sent the alarms stay as they are.
    pub reminder: Option<Option<i64>>,
    /// A repeat rule of its own (an RRULE value, as the custom repeat dialog writes it); before `repeat` when both are given.
    pub rrule: Option<String>,
}

/// A daily event over decades; past this a series is not expanded further.
const MAX_STEPS: usize = 20_000;

/// The work ([`ical::Work`]) one request may do over all the objects it reads. Past it each object still gets
/// SMALL_WORK, enough for an ordinary event with its time zone, so a few costly objects don't hide the rest.
const REQUEST_WORK: u64 = 20 * ical::limits::MAX_OBJECT_WORK;
const SMALL_WORK: u64 = 60_000;

/// How much expanding one request may do, over all the objects it reads: steps through series, work, and time.
pub struct Budget {
    steps: i64,
    until: Instant,
    work: u64,
}

impl Default for Budget {
    fn default() -> Budget {
        Budget::new(100_000, 1500)
    }
}

impl Budget {
    pub fn new(steps: i64, ms: u64) -> Budget {
        Budget { steps, until: Instant::now() + StdDuration::from_millis(ms), work: REQUEST_WORK }
    }
    /// The same work left, with steps and time afresh (for the next object, where each has its own).
    pub fn renew(&mut self, steps: i64, ms: u64) {
        *self = Budget { work: self.work, ..Budget::new(steps, ms) };
    }
    /// The zones of an object, which may take what is left here.
    pub fn zones(&self, root: &Comp) -> Zones {
        Zones::counted(root, ical::Work::up_to(self.work.clamp(SMALL_WORK, ical::limits::MAX_OBJECT_WORK)))
    }
    /// What an object read with these zones took.
    pub fn charge(&mut self, z: &Zones) {
        self.work = self.work.saturating_sub(z.work().done());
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
    brevduva_time::utc_datetime(ms).map(|_| brevduva_time::iso_millis(ms)).unwrap_or_default()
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

/// The one RRULE of a series, as written ("" without one, or with several).
fn rule_of(c: &Comp) -> String {
    let mut rules = c.all("rrule");
    match (rules.next(), rules.next()) {
        (Some(p), None) => p.value.clone(),
        _ => String::new(),
    }
}

fn strip_mailto(v: &str) -> String {
    // get(): byte 7 may fall inside a letter such as é, and slicing there would panic
    match v.get(..7) {
        Some(p) if p.eq_ignore_ascii_case("mailto:") => v[7..].to_string(),
        _ => v.to_string(),
    }
}

fn attendees(c: &Comp) -> Vec<Attendee> {
    c.all("attendee")
        .map(|p| Attendee {
            email: strip_mailto(&p.value),
            name: p.param("cn").unwrap_or_default(),
            status: p
                .param("partstat")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "NEEDS-ACTION".into())
                .to_uppercase(),
        })
        .collect()
}

/// The zone a time is written in, as the Occurrence names it.
fn zone_name(t: &Time) -> String {
    if t.clone().is_date() {
        return String::new();
    }
    match &t.zone {
        Zone::Utc => "UTC".into(),
        z if z.is_floating() => String::new(),
        z => z.tzid().to_string(),
    }
}

fn is_reminder(a: &Comp) -> bool {
    a.name == "valarm" && matches!(a.text("action").to_uppercase().as_str(), "DISPLAY" | "AUDIO")
}

/// The first DISPLAY or AUDIO alarm of an event, in minutes before its start (RFC 5545 TRIGGER: before or after the
/// start or the end, or at a time of its own).
fn reminder_of(item: &Comp, start: &Time, end: &Time) -> Option<i64> {
    let (s, e) = (when(start), when(end));
    for a in item.comps.iter().filter(|a| is_reminder(a)) {
        let Some(t) = a.first("trigger") else { continue };
        let at = if t.param("value").is_some_and(|v| v.eq_ignore_ascii_case("date-time")) {
            let Ok(mut at) = Prop::new("dtstart", t.value.clone()).time(&Zones::of(&Comp::new("valarm")), "valarm")
            else {
                continue;
            };
            at.to_ms()
        } else {
            let Ok(d) = t.duration() else { continue };
            let from_end = t.param("related").is_some_and(|r| r.eq_ignore_ascii_case("end"));
            (if from_end { e } else { s }) + d.to_seconds() * 1000
        };
        return Some((s - at).div_euclid(60_000));
    }
    None
}

fn occurrence(
    item: &Comp,
    start: &Time,
    end: &Time,
    recurrence_id: String,
    recurring: bool,
    master: Option<&Comp>,
) -> R<Occurrence> {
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
        time_zone: zone_name(start),
        // an occurrence changed on its own without alarms of its own has the series' reminder
        reminder: match master {
            Some(m) if !std::ptr::eq(m, item) && !item.comps.iter().any(|a| a.name == "valarm") => {
                reminder_of(m, start, end)
            }
            _ => reminder_of(item, start, end),
        },
        rrule: rule_of(master.unwrap_or(item)),
        transparent: item.text("transp").eq_ignore_ascii_case("transparent"),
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
        let at =
            ical::time::binsearch_insert(&rel.ranges, &utc, |a, b| (*a > b.0) as i32 - (b.0 > *a) as i32) as i64 - 1;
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
    // INTERVAL is at most ical::limits::MAX_INTERVAL, but the products are checked anyway: one that doesn't fit leaves
    // the start where it is (the step limits then apply) instead of wrapping round to a wild day count
    let Some(step) = period.checked_mul(r.interval) else { return Ok((start.clone(), false)) };
    let n = ((from - when(start) - length - 2 * DAY_MS) as f64 / step as f64).floor() as i64; // a margin for DST and long events
    if n <= 0 {
        return Ok((start.clone(), false));
    }
    let unit = if r.freq.as_deref() == Some("WEEKLY") { 7 } else { 1 };
    let Some(by) = n.checked_mul(r.interval).and_then(|x| x.checked_mul(unit)) else {
        return Ok((start.clone(), false));
    };
    let mut t = start.clone();
    if r.freq.as_deref() == Some("HOURLY") {
        t.adjust(0, by, 0, 0);
    } else {
        t.adjust(by, 0, 0, 0);
    }
    Ok((t, true))
}

/// The events of one calendar object that overlap [from, to) (ms), repeating ones expanded.
pub fn expand(data: &str, from: i64, to: i64, budget: &mut Budget) -> R<Vec<Occurrence>> {
    expand_by(data, from, to, budget, ical::Rules::Standard)
}

/// As [`expand`], reading repeat rules by `rules`: Nextcloud's server's for a calendar on a Nextcloud connection.
pub fn expand_by(data: &str, from: i64, to: i64, budget: &mut Budget, rules: ical::Rules) -> R<Vec<Occurrence>> {
    let root = ical::parse(data)?;
    let z = budget.zones(&root);
    let mut out = Vec::new();
    let r = expand_in(&root, &z, from, to, budget, rules, &mut out);
    budget.charge(&z);
    if z.work().spent() {
        // what was found before that stands
        eprintln!("brevduva: a calendar object's repeat rules and time zones take too long to show it all");
        return Ok(out);
    }
    r.map(|()| out)
}

/// The repeat rules and time zones of this object take more work than an object may, so its times can't be worked out.
pub fn too_costly(data: &str) -> bool {
    let Ok(root) = ical::parse(data) else { return false };
    let z = Zones::of(&root);
    let Ok((start, _)) = bounds_in(&root, &z) else { return z.work().spent() };
    // the first year of it, as a calendar shows it
    let from = start.unwrap_or(0);
    let _ =
        expand_in(&root, &z, from, from + 366 * DAY_MS, &mut Budget::default(), ical::Rules::Standard, &mut Vec::new());
    z.work().spent()
}

/// The events overlapping [from, to) put into `out`, each only when it was worked out within what the object may take.
fn expand_in(
    root: &Comp,
    z: &Zones,
    from: i64,
    to: i64,
    budget: &mut Budget,
    rules: ical::Rules,
    out: &mut Vec<Occurrence>,
) -> R<()> {
    let all = vevents(root);
    let mut add = |o: Occurrence| -> R<()> {
        z.check()?;
        z.work().spend((o.description.len() + o.location.len() + o.title.len()) as u64 / 64 + o.attendees.len() as u64);
        out.push(o);
        Ok(())
    };
    let overlaps = |s: i64, e: i64| s < to && (e > from || (e == s && s >= from));
    let masters: Vec<usize> = all.iter().copied().filter(|&i| is_master(&root.comps[i])).collect();
    let exceptions: Vec<usize> = all.iter().copied().filter(|&i| !is_master(&root.comps[i])).collect();
    // worked out once, not once per series: an object with thousands of series and changed occurrences would otherwise
    // read every RECURRENCE-ID thousands of times over
    let mut by_uid: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
    for &i in &exceptions {
        by_uid.entry(root.comps[i].text("uid")).or_default().push(i);
    }
    let master_uids: std::collections::HashSet<String> = masters.iter().map(|&m| root.comps[m].text("uid")).collect();
    for &mi in &masters {
        let m = &root.comps[mi];
        let uid = m.text("uid");
        let own: Vec<usize> = by_uid.get(&uid).cloned().unwrap_or_default();
        // relating is work too: charged to the request's budget, one step per 64 changed occurrences
        if !(0..=own.len() / 64).all(|_| budget.spend()) {
            eprintln!("brevduva: a calendar object has too many series and changed occurrences to show them all");
            break;
        }
        // only the series' own changes: another series in the object may have changed an occurrence at the same time
        let mut rel = Related { by_id: Default::default(), ranges: Vec::new() };
        relate(root, &own, z, &mut rel)?;
        let Some(start) = start_of(m, z)? else { return no_start() };
        let end = end_of(m, z)?;
        if !repeats(m)? {
            if overlaps(when(&start), when(&end)) {
                add(occurrence(m, &start, &end, String::new(), false, Some(m))?)?;
            }
            continue;
        }
        let (first, moved) = start_near(m, &start, &end, from)?;
        if moved {
            // the slots skipped: only changed occurrences moved from there into the range are shown
            for &xi in &own {
                let x = &root.comps[xi];
                let Some(mut rid) = rid_of(x, z)? else { continue };
                if when(&rid) < when(&first) {
                    let Some(xs) = start_of(x, z)? else { return no_start() };
                    let xe = end_of(x, z)?;
                    if overlaps(when(&xs), when(&xe)) {
                        add(occurrence(x, &xs, &xe, rid.to_string(), true, Some(m))?)?;
                    }
                }
            }
        }
        let mut it = RecurExpansion::with_rules(m, z, &first, rules)?;
        let mut n = 0;
        let mut next = it.next()?;
        while let Some(mut nx) = next {
            if n >= MAX_STEPS || !budget.spend() {
                break;
            }
            let d = details(root, mi, &rel, &nx, z)?;
            let s = when(&d.start);
            // a moved occurrence may start later than its slot: stop only when both are past
            if s >= to && when(&nx) >= to {
                break;
            }
            if overlaps(s, when(&d.end)) {
                add(occurrence(&root.comps[d.item], &d.start, &d.end, nx.to_string(), true, Some(m))?)?;
            }
            n += 1;
            next = it.next()?;
        }
    }
    // an occurrence changed by someone who was invited to just that one, without the series: an event of its own here
    for &xi in &exceptions {
        let x = &root.comps[xi];
        if master_uids.contains(&x.text("uid")) {
            continue;
        }
        let Some(start) = start_of(x, z)? else { return no_start() };
        let end = end_of(x, z)?;
        if overlaps(when(&start), when(&end)) {
            let rid = rid_of(x, z)?.map(|mut r| r.to_string()).unwrap_or_default();
            add(occurrence(x, &start, &end, rid, false, None)?)?;
        }
    }
    Ok(())
}

// ---- changing ----

/// Date.parse for the ISO forms the app sends: a date (UTC), or a date and time with Z, an offset, or none (local).
pub fn js_date_parse(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let num = |a: usize, n: usize| -> Option<i64> {
        let part = s.get(a..a + n)?;
        if part.bytes().all(|c| c.is_ascii_digit()) { part.parse().ok() } else { None }
    };
    let (y, mo, d) = (
        num(0, 4)?,
        if b.get(4) == Some(&b'-') { num(5, 2)? } else { return None },
        if b.get(7) == Some(&b'-') { num(8, 2)? } else { return None },
    );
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
    if t.clone().is_date() || t.zone.is_floating() || t.zone.is_utc() {
        t.clone()
    } else {
        t.convert_to_zone(&Zone::Utc)
    }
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

/// `zone`: the zone to write the times in, instead of the one the event has.
fn set_times(c: &mut Comp, start: &str, end: &str, all_day: bool, z: &Zones, zone: Option<&Zone>) -> R<()> {
    let like = match zone {
        Some(zone) => Some(Time::new(2000, 1, 1, 0, 0, 0, false, zone.clone())),
        None => start_of(c, z)?,
    };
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

fn set_repeat(c: &mut Comp, repeat: Option<&str>, rule: Option<&str>, z: &Zones) -> R<()> {
    if let Some(rule) = rule.map(str::trim).filter(|r| !r.is_empty()) {
        return set_rule(c, rule, z);
    }
    let Some(repeat) = repeat else { return Ok(()) };
    if repeat == "custom" {
        return Ok(()); // as it is
    }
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

/// The parts a repeat rule written here may have: what the custom repeat dialog makes (and WKST).
const RULE_PARTS: [&str; 4] = ["BYDAY", "BYMONTHDAY", "BYMONTH", "BYSETPOS"];

/// A repeat rule of the event's own (RFC 5545 RRULE), checked: daily to yearly, an interval and a count within reason,
/// not both COUNT and UNTIL. An UNTIL given as a day is the end of that day: a date for an all-day event, otherwise the
/// last second of that day on the event's clock (in UTC, as RFC 5545 asks when the start has a time zone). The rule
/// already there stays as written when it is the same one.
fn set_rule(c: &mut Comp, rule: &str, z: &Zones) -> R<()> {
    let mut r = match Recur::from_ical(rule) {
        Ok(r) => r,
        Err(e) => return refuse(400, format!("Not a repeat rule: {}", e.message)),
    };
    if !matches!(r.freq.as_deref(), Some("DAILY" | "WEEKLY" | "MONTHLY" | "YEARLY")) {
        return refuse(400, "An event repeats daily, weekly, monthly or yearly.");
    }
    if let Some((k, _)) = r.parts.iter().find(|(k, _)| !RULE_PARTS.contains(&k.as_str())) {
        return refuse(400, format!("A repeat rule with {k} can't be written here."));
    }
    if r.count < 0 || r.count > 10_000 || r.interval > 1000 {
        return refuse(400, "Repeat at most 10000 times, at most every 1000 days, weeks, months or years.");
    }
    if r.count != 0 && r.until.is_some() {
        return refuse(400, "A repeat ends after a number of times or on a day, not both.");
    }
    let Some(start) = start_of(c, z)? else { return no_start() };
    if let Some(mut u) = r.until.take() {
        let f = u.fields();
        let until = if start.clone().is_date() {
            Time::date(f.year, f.month, f.day)
        } else if !u.is_date() && u.zone.is_utc() {
            u // a moment already
        } else if start.zone.is_floating() {
            Time::new(f.year, f.month, f.day, 23, 59, 59, false, Zone::Floating)
        } else {
            Time::new(f.year, f.month, f.day, 23, 59, 59, false, start.zone.clone()).convert_to_zone(&Zone::Utc)
        };
        if when(&until) < when(&start) {
            return refuse(400, "The repeat ends before the event starts.");
        }
        r.until = Some(until);
    }
    let text = r.to_ical();
    if c.first("rrule").is_some_and(|p| p.value == text) && c.all("rrule").count() == 1 {
        return Ok(());
    }
    c.remove_all("rrule");
    c.props.push(Prop::new("rrule", text));
    Ok(())
}

/// The time zone asked for is not the one the event's times are in (all-day events have none).
fn zone_changed(c: &Comp, f: &EventFields, z: &Zones, zone: Option<&Zone>) -> R<bool> {
    let (Some(zone), Some(_), Some(_)) = (zone, &f.start, &f.end) else { return Ok(false) };
    if f.all_day.unwrap_or(false) {
        return Ok(false);
    }
    Ok(match start_of(c, z)? {
        Some(s) if !s.clone().is_date() => s.zone.tzid() != zone.tzid() || s.zone.is_floating(),
        _ => true,
    })
}

/// `zone`: the zone asked for (EventFields::time_zone, its VTIMEZONE already in the object).
fn apply(c: &mut Comp, f: &EventFields, z: &Zones, zone: Option<&Zone>) -> R<()> {
    set_text(c, "summary", f.title.as_deref());
    set_text(c, "location", f.location.as_deref());
    set_text(c, "description", f.description.as_deref());
    let rezone = zone_changed(c, f, z, zone)?;
    if rezone || times_changed(c, f, z)? {
        set_times(
            c,
            f.start.as_deref().unwrap_or_default(),
            f.end.as_deref().unwrap_or_default(),
            f.all_day.unwrap_or(false),
            z,
            if rezone { zone } else { None },
        )?;
    }
    if let Some(list) = &f.attendees {
        set_people(c, list, f.organizer.as_ref());
    }
    if let Some(r) = f.reminder {
        set_reminder(c, r);
    }
    Ok(())
}

fn mailto(email: &str) -> String {
    format!("mailto:{email}")
}

/// The people invited become `list`: those who stay keep their line (and answer), new ones are asked to answer (RFC
/// 5545 ROLE, PARTSTAT, RSVP). The organizer's own line, as some servers write it, stays. With people invited the
/// event names its organizer; with nobody left, the organizer goes too when it is the one given here.
fn set_people(c: &mut Comp, list: &[Person], organizer: Option<&Person>) {
    let org = c
        .first("organizer")
        .map(|p| strip_mailto(&p.value).to_lowercase())
        .or_else(|| organizer.map(|o| o.email.to_lowercase()));
    let old: Vec<Prop> = c.all("attendee").cloned().collect();
    c.remove_all("attendee");
    let mut out: Vec<Prop> = old
        .iter()
        .filter(|p| org.as_deref() == Some(strip_mailto(&p.value).to_lowercase().as_str()) && !list.is_empty())
        .cloned()
        .collect();
    for person in list {
        let email = person.email.to_lowercase();
        if org.as_deref() == Some(email.as_str()) || out.iter().any(|p| strip_mailto(&p.value).to_lowercase() == email)
        {
            continue;
        }
        let p = match old.iter().find(|p| strip_mailto(&p.value).to_lowercase() == email) {
            Some(p) => {
                let mut p = p.clone();
                if !person.name.is_empty() {
                    p.set_param("cn", &person.name);
                }
                p
            }
            None => {
                let mut p = Prop::new("attendee", mailto(&person.email));
                if !person.name.is_empty() {
                    p.set_param("cn", &person.name);
                }
                for (k, v) in [
                    ("cutype", "INDIVIDUAL"),
                    ("role", "REQ-PARTICIPANT"),
                    ("partstat", "NEEDS-ACTION"),
                    ("rsvp", "TRUE"),
                ] {
                    p.set_param(k, v);
                }
                p
            }
        };
        out.push(p);
    }
    if out.is_empty() {
        if let (Some(o), Some(given)) = (c.first("organizer"), organizer)
            && strip_mailto(&o.value).eq_ignore_ascii_case(&given.email)
        {
            c.remove_all("organizer");
        }
        return;
    }
    if !c.has("organizer")
        && let Some(o) = organizer
    {
        let mut p = Prop::new("organizer", mailto(&o.email));
        if !o.name.is_empty() {
            p.set_param("cn", &o.name);
        }
        c.props.push(p);
    }
    c.props.extend(out);
}

/// TRIGGER for a reminder `minutes` before the start: -PT15M, -PT1H, -P1D, PT0S at the start.
fn trigger(minutes: i64) -> String {
    let a = minutes.abs();
    let d = if a == 0 {
        "PT0S".to_string()
    } else if a % 1440 == 0 {
        format!("P{}D", a / 1440)
    } else if a % 60 == 0 {
        format!("PT{}H", a / 60)
    } else {
        format!("PT{a}M")
    };
    if minutes > 0 { format!("-{d}") } else { d }
}

/// One reminder (a DISPLAY alarm) instead of the DISPLAY and AUDIO alarms there are; other alarms (EMAIL) stay.
fn set_reminder(c: &mut Comp, minutes: Option<i64>) {
    c.comps.retain(|a| !is_reminder(a));
    let Some(m) = minutes else { return };
    let mut a = Comp::new("valarm");
    a.props.push(Prop::new("action", "DISPLAY"));
    a.props.push(Prop::new("trigger", trigger(m)));
    let title = c.text("summary");
    a.update_text("description", if title.trim().is_empty() { "Reminder" } else { &title });
    c.comps.push(a);
}

/// The zone asked for, its VTIMEZONE added to the object when it has none for it yet (UTC needs none). None for a
/// zone the time zone database doesn't know: the times are written as before.
fn zone_for(root: &mut Comp, f: &EventFields, z: &Zones) -> R<Option<Zone>> {
    let Some(tzid) = f.time_zone.as_deref().map(str::trim).filter(|t| !t.is_empty()) else { return Ok(None) };
    if f.all_day.unwrap_or(false) {
        return Ok(None);
    }
    if tzdb::is_utc(tzid) {
        return Ok(Some(Zone::Utc));
    }
    if let Some(tz) = z.by_id(tzid)? {
        return Ok(Some(Zone::Tz(tz)));
    }
    let year = f
        .start
        .as_deref()
        .and_then(js_date_parse)
        .and_then(brevduva_time::utc_date)
        .map(|d| i64::from(d.year()))
        .unwrap_or(2026);
    let Some(vtz) = tzdb::vtimezone(tzid, year) else { return Ok(None) };
    let at = root.comps.iter().position(|c| c.name != "vtimezone").unwrap_or(root.comps.len());
    root.comps.insert(at, vtz.clone());
    Ok(Some(Zone::Tz(Rc::new(Tz::new(tzid, vtz)))))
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
    let zone = zone_for(&mut root, f, &z)?;
    let mut ev = Comp::new("vevent");
    ev.update_text("uid", uid);
    ev.update_time("created", &Time::now_utc());
    let title = f.title.as_deref().map(str::trim).filter(|t| !t.is_empty()).unwrap_or("New event").to_string();
    apply(&mut ev, &EventFields { title: Some(title), ..f.clone() }, &z, zone.as_ref())?;
    set_repeat(&mut ev, f.repeat.as_deref(), f.rrule.as_deref(), &Zones::of(&root))?;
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
    // the series' own changed occurrences, not another series' at the same time
    let uid = m.text("uid");
    let exceptions: Vec<usize> =
        all.into_iter().filter(|&i| !is_master(&root.comps[i]) && root.comps[i].text("uid") == uid).collect();
    let mut rel = Related { by_id: Default::default(), ranges: Vec::new() };
    relate(root, &exceptions, z, &mut rel)?;
    if too_frequent(m)? {
        return gone();
    }
    let date_only = rid.len() == 10
        && rid.as_bytes()[4] == b'-'
        && rid.as_bytes()[7] == b'-'
        && rid.bytes().filter(u8::is_ascii_digit).count() == 8;
    let approx = if date_only {
        js_date_parse(rid)
    } else {
        js_date_parse(&if rid.ends_with('Z') { rid.to_string() } else { format!("{rid}Z") })
    };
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
        // two days past the time asked for (written on a clock at most a day from UTC) it is not there
        if n >= MAX_STEPS || !budget.spend() || approx.is_some_and(|a| when(&nx) > a + 2 * DAY_MS) {
            break;
        }
        if nx.to_string() == rid {
            let d = details(root, mi, &rel, &nx, z)?;
            z.check()?;
            return Ok((nx, d));
        }
        n += 1;
        next = it.next()?;
    }
    z.check()?;
    gone()
}

/// The same slot of a series, whether written in the series' time zone or in UTC.
fn same_slot(a: Option<Time>, b: &Time) -> bool {
    let Some(mut a) = a else { return false };
    let mut b = b.clone();
    a.to_string() == b.to_string()
        || (!a.is_date()
            && !b.is_date()
            && a.convert_to_zone(&Zone::Utc).to_string() == b.convert_to_zone(&Zone::Utc).to_string())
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
/// that one (an exception, RFC 5545 RECURRENCE-ID). SEQUENCE goes up, as for the organizer; see [`update_by`].
pub fn update(data: &str, rid: &str, scope: &str, f: &EventFields, occurrence_start: Option<&str>) -> R<String> {
    update_by(data, rid, scope, f, occurrence_start, &[])
}

/// Someone else organizes it and you are one of those invited (`mine`: your addresses, lower case).
fn invited_only(c: &Comp, mine: &[String]) -> bool {
    let Some(org) = c.first("organizer") else { return false };
    let is_mine = |v: &str| mine.contains(&strip_mailto(v).trim().to_lowercase());
    !is_mine(&org.value) && c.all("attendee").any(|a| is_mine(&a.value))
}

/// Stamped as changed; SEQUENCE goes up only for the organizer's changes (RFC 5546 §2.1.4): your own reminder or
/// title on an invitation must not make the organizer's next update look old.
fn stamp_by(c: &mut Comp, mine: &[String]) {
    let bump = !invited_only(c, mine);
    stamp(c, bump);
}

/// [`update`] by someone with these addresses (lower case): on an event they were only invited to, SEQUENCE stays.
pub fn update_by(
    data: &str,
    rid: &str,
    scope: &str,
    f: &EventFields,
    occurrence_start: Option<&str>,
    mine: &[String],
) -> R<String> {
    let mut root = ical::parse(data)?;
    let z = Zones::of(&root);
    update_in(&mut root, &z, rid, scope, f, occurrence_start, mine)?;
    z.check()?;
    Ok(root.to_ics())
}

fn update_in(
    root: &mut Comp,
    z: &Zones,
    rid: &str,
    scope: &str,
    f: &EventFields,
    occurrence_start: Option<&str>,
    mine: &[String],
) -> R<()> {
    let zone = zone_for(root, f, z)?;
    let zone = zone.as_ref();
    let Some(mi) = master_of(root) else {
        let i = lone(root, rid, z)?;
        apply(&mut root.comps[i], f, z, zone)?;
        stamp_by(&mut root.comps[i], mine);
        return Ok(());
    };
    let recurring = repeats(&root.comps[mi])?;
    if rid.is_empty() || !recurring || scope == "series" {
        let times = f.start.is_some() && f.end.is_some();
        // a series written in another zone: its occurrences keep their wall-clock times, in the new zone
        let old = root.comps[mi].clone();
        let old_start = start_of(&old, z)?;
        let rezone =
            recurring && old_start.as_ref().is_some_and(|s| !s.clone().is_date()) && zone_changed(&old, f, z, zone)?;
        match occurrence_start.filter(|o| !o.is_empty()) {
            Some(occ) if !rid.is_empty() && recurring && times => {
                // move the series by as much as this occurrence moved, and give it the new length; it keeps its time zone
                let all_day = f.all_day.unwrap_or(false);
                let (start, end) = (f.start.as_deref().unwrap_or_default(), f.end.as_deref().unwrap_or_default());
                let (Some(s), Some(o), Some(e)) = (ms_of(start, all_day), ms_of(occ, all_day), ms_of(end, all_day))
                else {
                    return err("Invalid time value");
                };
                let (delta, length) = (s - o, e - s);
                let Some(ms) = old_start.clone() else { return no_start() };
                // the occurrence it is changed from, when it was changed on its own before: it goes where it is put, as
                // the rest go by as much (it would otherwise stay behind, keeping its own time)
                let own = match slot(root, mi, rid, z) {
                    Ok((t, _)) => exception_for(root, mi, &t, z)?,
                    Err(_) => None,
                };
                let s0 = match zone {
                    // as much on the clock: the occurrence's wall-clock time where it was, to the new one in the new zone
                    Some(zone) if rezone => {
                        let moved = wall(&in_zone_of(s, Some(&Time::new(2000, 1, 1, 0, 0, 0, false, zone.clone()))))
                            - wall(&in_zone_of(o, Some(&ms)));
                        at_wall(wall(&ms) + moved, zone).to_ms()
                    }
                    _ => when(&ms) + delta,
                };
                let out = |ms: i64| if all_day { js_slice(&iso(ms), 0, 10) } else { iso(ms) };
                let g = EventFields { start: Some(out(s0)), end: Some(out(s0 + length)), ..f.clone() };
                apply(&mut root.comps[mi], &g, z, zone)?;
                if rezone {
                    rezone_slots(root, mi, &old, z)?;
                } else if delta != 0 {
                    shift_slots(root, mi, delta, z)?;
                }
                if let Some(xi) = own.filter(|_| !rezone) {
                    let h = EventFields {
                        start: f.start.clone(),
                        end: f.end.clone(),
                        all_day: f.all_day,
                        ..Default::default()
                    };
                    apply(&mut root.comps[xi], &h, z, None)?;
                    stamp_by(&mut root.comps[xi], mine);
                }
            }
            _ => {
                apply(&mut root.comps[mi], f, z, zone)?;
                if rezone {
                    rezone_slots(root, mi, &old, z)?;
                }
            }
        }
        let z2 = Zones::of(root);
        set_repeat(&mut root.comps[mi], f.repeat.as_deref(), f.rrule.as_deref(), &z2)?;
        z2.check()?;
        stamp_by(&mut root.comps[mi], mine);
        // the people and the reminder of the series are those of its changed occurrences too
        if f.attendees.is_some() || f.reminder.is_some() {
            let uid = root.comps[mi].text("uid");
            let g = EventFields {
                attendees: f.attendees.clone(),
                organizer: f.organizer.clone(),
                reminder: f.reminder,
                ..Default::default()
            };
            for i in vevents(root) {
                if i != mi && root.comps[i].text("uid") == uid {
                    apply(&mut root.comps[i], &g, z, None)?;
                    stamp_by(&mut root.comps[i], mine);
                }
            }
        }
        return Ok(());
    }
    let (time, d) = slot(root, mi, rid, z)?;
    let xi = match exception_for(root, mi, &time, z)? {
        Some(i) => i,
        None => {
            let m = &root.comps[mi];
            let mut x = Comp::new("vevent");
            for name in
                ["uid", "summary", "location", "description", "organizer", "status", "class", "transp", "attendee"]
            {
                x.props.extend(m.all(name).cloned());
            }
            x.update_time("recurrence-id", &portable(&time));
            set_time(&mut x, "dtstart", &d.start);
            set_time(&mut x, "dtend", &d.end);
            x.update_raw("sequence", &sequence(m).to_string());
            x.comps.extend(m.subs("valarm").cloned()); // the series' reminders
            root.comps.push(x);
            root.comps.len() - 1
        }
    };
    apply(&mut root.comps[xi], f, z, zone)?;
    stamp_by(&mut root.comps[xi], mine);
    Ok(())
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

/// A time's date and time of day on the clock of its own zone, as ms (as if that clock were UTC).
fn wall(t: &Time) -> i64 {
    let f = t.clone().fields();
    Time::new(f.year, f.month, f.day, f.hour, f.minute, f.second, false, Zone::Utc).to_ms()
}

/// A wall-clock time (as wall() gives it) in a zone.
fn at_wall(ms: i64, zone: &Zone) -> Time {
    let f = Time::from_ms(ms, true).fields();
    Time::new(f.year, f.month, f.day, f.hour, f.minute, f.second, false, zone.clone())
}

/// The occurrences of a series (its EXDATEs not left out) up to the wall-clock time `until`, by wall-clock time in the
/// series' zone.
fn slots_until(m: &Comp, z: &Zones, until: i64) -> R<std::collections::HashSet<i64>> {
    let mut m = m.clone();
    m.remove_all("exdate");
    let Some(start) = start_of(&m, z)? else { return no_start() };
    let mut it = RecurExpansion::new(&m, z, &start)?;
    let mut out = std::collections::HashSet::new();
    let mut budget = Budget::default();
    while let Some(t) = it.next()? {
        let w = wall(&t.convert_to_zone(&start.zone));
        if w > until || out.len() >= MAX_STEPS || !budget.spend() {
            break;
        }
        out.insert(w);
    }
    z.check()?;
    Ok(out)
}

/// The series is written in another zone now (`old` is it before): the occurrences changed or left out on their own
/// (RECURRENCE-ID, EXDATE) name their slots by the moments they had, so each is moved to the same slot of the series in
/// its new zone, the one at the same wall-clock time (moved by as much on the clock as the series' start was). A slot
/// that is no longer one of the series' (a time the clocks skip in the new zone, an RDATE) refuses the change, as the
/// changed or left-out occurrence would come apart from it.
fn rezone_slots(root: &mut Comp, mi: usize, old: &Comp, z: &Zones) -> R<()> {
    let z2 = Zones::of(root);
    let (Some(s0), Some(s1)) = (start_of(old, z)?, start_of(&root.comps[mi], &z2)?) else { return no_start() };
    let moved = wall(&s1) - wall(&s0);
    let uid = root.comps[mi].text("uid");
    let exceptions: Vec<usize> =
        vevents(root).into_iter().filter(|&i| !is_master(&root.comps[i]) && root.comps[i].text("uid") == uid).collect();
    // every slot named, as its wall-clock time in the old zone
    let mut named: Vec<(Time, i64)> = Vec::new();
    for &i in &exceptions {
        if let Some(t) = rid_of(&root.comps[i], z)? {
            named.push((t.clone(), wall(&t.convert_to_zone(&s0.zone))));
        }
    }
    for p in old.all("exdate") {
        for t in p.times(z, "vevent")? {
            named.push((t.clone(), wall(&t.convert_to_zone(&s0.zone))));
        }
    }
    if named.is_empty() || named.iter().any(|(t, _)| t.clone().is_date()) {
        return Ok(());
    }
    let until = named.iter().map(|n| n.1).max().unwrap_or(0);
    let before = slots_until(old, z, until)?;
    let after = slots_until(&root.comps[mi], &z2, until + moved + DAY_MS)?;
    let to = |t: &Time, w: i64| -> R<Time> {
        if !before.contains(&w) {
            return Ok(portable(t)); // named no slot before either: left as it is
        }
        if !after.contains(&(w + moved)) {
            return refuse(
                400,
                "This repeating event has occurrences changed or deleted on their own that its new time zone has no matching time for, so its time zone can't be changed. Change the time zone of a copy of it instead.",
            );
        }
        Ok(portable(&at_wall(w + moved, &s1.zone)))
    };
    let mut k = 0;
    for &i in &exceptions {
        if rid_of(&root.comps[i], z)?.is_some() {
            let t = to(&named[k].0, named[k].1)?;
            if let Some(p) = root.comps[i].first_mut("recurrence-id") {
                p.remove_param("tzid"); // written in UTC now
                p.set_time(&t);
            }
            k += 1;
        }
    }
    let mut ex = Vec::new();
    for (t, w) in &named[k..] {
        ex.push(to(t, *w)?);
    }
    let m = &mut root.comps[mi];
    m.remove_all("exdate");
    for t in &ex {
        m.add_time("exdate", t);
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
        z.check()?;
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
    z.check()?;
    stamp(&mut root.comps[mi], true);
    Ok(Some(root.to_ics()))
}

/// An invitation for single occurrences (iTIP REQUEST or CANCEL whose events all have a RECURRENCE-ID, RFC 5546
/// §3.2.2.4 and §3.2.5) put into the stored object: each occurrence replaces the one with the same RECURRENCE-ID, or
/// is added; the series and its other changed occurrences stay. One that is not newer than what is stored (by
/// SEQUENCE: the stored occurrence's own, else the series') is left out unless `force`. None when nothing is left.
pub fn merge_occurrences(stored: &str, incoming: &str, cancel: bool, force: bool) -> R<Option<String>> {
    let mut root = ical::parse(stored)?;
    let new = ical::parse(incoming)?;
    // the time zones the occurrences are written in, where the stored object lacks them
    for tz in new.subs("vtimezone") {
        let id = tz.text("tzid");
        if !root.subs("vtimezone").any(|t| t.text("tzid") == id) {
            let at = root.comps.iter().position(|c| c.name == "vevent").unwrap_or(root.comps.len());
            root.comps.insert(at, tz.clone());
        }
    }
    let z = Zones::of(&root);
    let mut merged = false;
    for x in new.subs("vevent") {
        let Some(rid) = rid_of(x, &z)? else { continue };
        let uid = x.text("uid");
        let mut x = x.clone();
        let master =
            vevents(&root).into_iter().find(|&i| is_master(&root.comps[i]) && root.comps[i].text("uid") == uid);
        let mut stored_x = None;
        for i in vevents(&root) {
            let o = &root.comps[i];
            if !is_master(o) && o.text("uid") == uid && same_slot(rid_of(o, &z)?, &rid) {
                stored_x = Some(i);
            }
        }
        let seq = sequence(&x);
        let stale = match (stored_x, master) {
            (Some(i), _) if cancel => sequence(&root.comps[i]) > seq,
            (Some(i), _) => sequence(&root.comps[i]) >= seq,
            // a first change to this occurrence may carry the series' SEQUENCE
            (None, Some(m)) => sequence(&root.comps[m]) > seq,
            (None, None) => false,
        };
        if stale && !force {
            continue;
        }
        // a cancellation may name only the occurrence: it has the series' title and place, starts at its slot, and
        // lasts as long as the series' occurrences
        if let Some(m) = master {
            for name in ["summary", "location", "description", "class", "transp"] {
                if !x.has(name) {
                    x.props.extend(root.comps[m].all(name).cloned());
                }
            }
        }
        if !x.has("dtstart")
            && let Some(mut p) = x.first("recurrence-id").cloned()
        {
            p.name = "dtstart".into();
            p.remove_param("range");
            x.props.push(p);
        }
        if !x.has("dtend")
            && !x.has("duration")
            && let Some(m) = master
            && let Some(mut end) = start_of(&x, &z)?
            && !end.clone().is_date()
        {
            end.add_duration(&duration_of(&root.comps[m], &z)?);
            set_time(&mut x, "dtend", &end);
        }
        match stored_x {
            Some(i) => root.comps[i] = x,
            None => root.comps.push(x),
        }
        merged = true;
    }
    z.check()?;
    Ok(merged.then(|| root.to_ics()))
}

/// A series cut in two at one of its occurrences ("this and following events").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    /// The series as it is before that occurrence (its rule ends just before it); None when that occurrence is its
    /// first, so the whole series is what follows.
    pub before: Option<String>,
    /// From that occurrence on, as a series of its own with a new UID (RFC 5545 asks a new one for a new series).
    pub after: String,
}

/// Cuts a series at the occurrence with this recurrence id: the series ends before it (its rule's UNTIL just before,
/// a COUNT made the number before), and a new series with `new_uid` starts at its slot, with what is left of the count,
/// the same end, and the occurrences changed or left out on their own (RECURRENCE-ID, EXDATE) and the extra dates
/// (RDATE) from there on. Each part keeps its own; neither gets the other's.
pub fn split(data: &str, rid: &str, new_uid: &str) -> R<Split> {
    let root = ical::parse(data)?;
    let z = Zones::of(&root);
    let Some(mi) = master_of(&root) else {
        return refuse(
            400,
            "Only this occurrence of the event is in your calendar, so there is nothing that follows it.",
        );
    };
    if !repeats(&root.comps[mi])? {
        return refuse(400, "This event does not repeat.");
    }
    let (time, _) = slot(&root, mi, rid, &z)?;
    let at = when(&time);
    let m = &root.comps[mi];
    let uid = m.text("uid");
    let Some(start) = start_of(m, &z)? else { return no_start() };
    let first = RecurExpansion::new(m, &z, &start)?.next()?;
    let after_cut = |t: &Time| when(t) >= at;

    // how many times the rule made before the cut (COUNT counts what EXDATE leaves out too, RFC 5545 3.8.5.1)
    let mut made = 0;
    if m.all("rrule").any(|p| p.recur().is_ok_and(|r| r.count != 0)) {
        let mut bare = m.clone();
        bare.remove_all("exdate");
        bare.remove_all("rdate");
        let mut it = RecurExpansion::new(&bare, &z, &start)?;
        let mut budget = Budget::default();
        while let Some(t) = it.next()? {
            if after_cut(&t) || made >= MAX_STEPS as i64 || !budget.spend() {
                break;
            }
            made += 1;
        }
    }
    let changed: Vec<usize> =
        vevents(&root).into_iter().filter(|&i| i != mi && root.comps[i].text("uid") == uid).collect();
    let mut later = Vec::new();
    for &i in &changed {
        if rid_of(&root.comps[i], &z)?.is_some_and(|r| after_cut(&r)) {
            later.push(i);
        }
    }
    // the dates of EXDATE and RDATE on one side of the cut
    let dates = |c: &Comp, name: &str, keep_after: bool| -> R<Vec<Prop>> {
        let mut out = Vec::new();
        for p in c.all(name) {
            let kept: Vec<Time> = p.times(&z, "vevent")?.into_iter().filter(|t| after_cut(t) == keep_after).collect();
            if !kept.is_empty() {
                let mut q = p.clone();
                q.set_times(&kept);
                out.push(q);
            }
        }
        Ok(out)
    };

    // from the cut on: a series of its own
    let mut new_root = Comp::new("vcalendar");
    new_root.props.extend(root.props.iter().filter(|p| p.name != "method").cloned());
    new_root.comps.extend(root.subs("vtimezone").cloned());
    let mut nm = m.clone();
    nm.update_text("uid", new_uid);
    let length = duration_of(m, &z)?;
    set_time(&mut nm, "dtstart", &time);
    if nm.has("dtend") || !nm.has("duration") {
        let mut end = time.clone();
        end.add_duration(&length);
        nm.remove_all("duration");
        set_time(&mut nm, "dtend", &end);
    }
    let mut rules = Vec::new();
    for p in m.all("rrule") {
        let mut r = p.recur()?;
        if r.count != 0 {
            r.count = (r.count - made).max(1);
        }
        rules.push(Prop::new("rrule", r.to_ical()));
    }
    nm.remove_all("rrule");
    nm.props.extend(rules);
    for name in ["exdate", "rdate"] {
        nm.remove_all(name);
        nm.props.extend(dates(m, name, true)?);
    }
    nm.remove_all("created");
    nm.update_time("created", &Time::now_utc());
    nm.update_raw("sequence", "0");
    stamp(&mut nm, false);
    new_root.comps.push(nm);
    for &i in &later {
        let mut x = root.comps[i].clone();
        x.update_text("uid", new_uid);
        new_root.comps.push(x);
    }
    z.check()?;
    let after = new_root.to_ics();
    if !first.is_some_and(|f| when(&f) < at) {
        return Ok(Split { before: None, after });
    }

    // before the cut: the series ends there
    let mut old = root.clone();
    let mut om = old.comps[mi].clone();
    let until = if time.clone().is_date() {
        let mut d = time.clone();
        let day = d.day();
        d.set_day(day - 1);
        d
    } else if time.zone.is_floating() {
        let mut t = time.clone();
        t.adjust(0, 0, 0, -1);
        t
    } else {
        let mut t = time.convert_to_zone(&Zone::Utc);
        t.adjust(0, 0, 0, -1);
        t
    };
    let mut rules = Vec::new();
    for p in m.all("rrule") {
        let mut r = p.recur()?;
        if r.count != 0 {
            r.count = 0;
        }
        // a rule that ended before already keeps its end
        if r.until.as_ref().is_none_or(|u| when(u) > when(&until)) {
            r.until = Some(until.clone());
        }
        rules.push(Prop::new("rrule", r.to_ical()));
    }
    om.remove_all("rrule");
    om.props.extend(rules);
    for name in ["exdate", "rdate"] {
        om.remove_all(name);
        om.props.extend(dates(m, name, false)?);
    }
    z.check()?;
    stamp(&mut om, true);
    old.comps[mi] = om;
    let mut gone: Vec<usize> = later;
    gone.sort_unstable();
    for i in gone.into_iter().rev() {
        old.comps.remove(i);
    }
    Ok(Split { before: Some(old.to_ics()), after })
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

// ---- telling the people invited (RFC 5546 iTIP), for servers that don't (no RFC 6638 scheduling) ----

/// Who organizes the events of an object (its email, "" for nobody) and the people invited to any of them (the
/// organizer's own line left out), each once.
pub fn people(data: &str) -> R<(String, Vec<Person>)> {
    let root = ical::parse(data)?;
    let mut organizer = String::new();
    let mut out: Vec<Person> = Vec::new();
    for i in vevents(&root) {
        let c = &root.comps[i];
        if organizer.is_empty()
            && let Some(o) = c.first("organizer")
        {
            organizer = strip_mailto(&o.value);
        }
        for a in attendees(c) {
            if !a.email.eq_ignore_ascii_case(&organizer) && !out.iter().any(|p| p.email.eq_ignore_ascii_case(&a.email))
            {
                out.push(Person { email: a.email, name: a.name });
            }
        }
    }
    Ok((organizer, out))
}

fn itip_root(root: &Comp, method: &str) -> Comp {
    let mut out = Comp::new("vcalendar");
    out.update_text("prodid", PRODID);
    out.update_text("version", "2.0");
    out.update_raw("method", method);
    out.comps.extend(root.subs("vtimezone").cloned());
    out
}

/// The object as an invitation (METHOD:REQUEST): the series and its changed occurrences, without alarms (they are the
/// organizer's own, RFC 6047), stamped as sent now (DTSTAMP, RFC 5546 3.2.2).
pub fn request(data: &str) -> R<String> {
    let root = ical::parse(data)?;
    let mut out = itip_root(&root, "REQUEST");
    let now = Time::now_utc();
    for i in vevents(&root) {
        let mut c = root.comps[i].clone();
        c.comps.retain(|a| a.name != "valarm");
        c.update_time("dtstamp", &now);
        out.comps.push(c);
    }
    Ok(out.to_ics())
}

/// The event called off (METHOD:CANCEL) for `to` (None: everyone invited): its series, or without one each occurrence.
pub fn cancel(data: &str, to: Option<&[String]>) -> R<String> {
    let root = ical::parse(data)?;
    let mut out = itip_root(&root, "CANCEL");
    let list = match master_of(&root) {
        Some(m) => vec![m],
        None => vevents(&root),
    };
    for i in list {
        let c = &root.comps[i];
        let mut x = Comp::new("vevent");
        for name in ["uid", "recurrence-id", "dtstart", "dtend", "duration", "summary", "location", "organizer"] {
            x.props.extend(c.all(name).cloned());
        }
        x.props.extend(
            c.all("attendee")
                .filter(|p| to.is_none_or(|to| to.iter().any(|t| t.eq_ignore_ascii_case(&strip_mailto(&p.value)))))
                .cloned(),
        );
        x.update_raw("sequence", &(sequence(c) + 1).to_string());
        x.update_raw("status", "CANCELLED");
        x.update_time("dtstamp", &Time::now_utc());
        out.comps.push(x);
    }
    Ok(out.to_ics())
}

/// Your answer to an invitation as the organizer is sent it (METHOD:REPLY).
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    /// The organizer's address.
    pub organizer: String,
    /// The address you were invited at.
    pub attendee: String,
    /// Your answer (PARTSTAT): ACCEPTED, TENTATIVE or DECLINED.
    pub answer: String,
    pub ics: String,
}

/// Your answer to an invitation in `data` (as answered: [`set_answer`]) for its organizer, RFC 5546 §3.2.3: for the
/// series and each changed occurrence you're on, your own attendee line only, with UID, ORGANIZER, the organizer's
/// SEQUENCE, RECURRENCE-ID and DTSTAMP, and its times and title for the organizer's mail app to show. None when the
/// event has no organizer, you organize it, or you're not on it.
pub fn reply(data: &str, mine: &[String]) -> R<Option<Reply>> {
    let root = ical::parse(data)?;
    let me: Vec<String> = mine.iter().map(|e| e.to_lowercase()).collect();
    let mut out = itip_root(&root, "REPLY");
    let (mut organizer, mut attendee, mut answer) = (String::new(), String::new(), String::new());
    let now = Time::now_utc();
    for i in vevents(&root) {
        let c = &root.comps[i];
        let Some(org) = c.first("organizer").map(|o| strip_mailto(&o.value)) else { continue };
        if me.contains(&org.to_lowercase()) {
            return Ok(None);
        }
        let Some(line) = c.all("attendee").find(|p| me.contains(&strip_mailto(&p.value).to_lowercase())) else {
            continue;
        };
        let mut x = Comp::new("vevent");
        for name in ["uid", "recurrence-id", "dtstart", "dtend", "duration", "summary", "organizer", "sequence"] {
            x.props.extend(c.all(name).cloned());
        }
        let mut line = line.clone();
        line.remove_param("rsvp");
        if organizer.is_empty() {
            (organizer, attendee) = (org, strip_mailto(&line.value));
            answer = line.param("partstat").unwrap_or_default().to_uppercase();
        }
        x.props.push(line);
        x.update_time("dtstamp", &now);
        out.comps.push(x);
    }
    if organizer.is_empty() {
        return Ok(None);
    }
    Ok(Some(Reply { organizer, attendee, answer, ics: out.to_ics() }))
}

/// An answer from someone you invited (a METHOD:REPLY) put on your event: their attendee line in the series, or in the
/// changed occurrence the reply names, takes their PARTSTAT. Only someone already invited, and only from a reply no
/// older than the event (its SEQUENCE). None when there is nothing to change; Err when it isn't your event to change.
pub fn apply_reply(data: &str, reply_ics: &str, mine: &[String], from: &str) -> R<Option<String>> {
    let mut root = ical::parse(data)?;
    let answer = ical::parse(reply_ics)?;
    let me: Vec<String> = mine.iter().map(|e| e.to_lowercase()).collect();
    let z = Zones::of(&root);
    let za = Zones::of(&answer);
    let mut changed = false;
    for a in answer.subs("vevent") {
        let Some(line) = a.all("attendee").find(|p| strip_mailto(&p.value).eq_ignore_ascii_case(from)) else {
            continue;
        };
        let Some(partstat) = line
            .param("partstat")
            .map(|p| p.to_uppercase())
            .filter(|p| ["ACCEPTED", "TENTATIVE", "DECLINED", "DELEGATED", "NEEDS-ACTION"].contains(&p.as_str()))
        else {
            continue;
        };
        let rid = match a.first("recurrence-id") {
            Some(p) => Some(p.time(&za, "vevent")?),
            None => None,
        };
        // the series, or the changed occurrence the answer is for (one not changed yet: the series' line stands for it)
        let target = vevents(&root).into_iter().find(|&i| {
            let c = &root.comps[i];
            match &rid {
                None => is_master(c),
                Some(t) => rid_of(c, &z).ok().flatten().is_some_and(|r| same_slot(Some(r), t)),
            }
        });
        let Some(i) = target.or_else(|| rid.as_ref().and_then(|_| master_of(&root))) else { continue };
        let c = &mut root.comps[i];
        let org = c.first("organizer").map(|o| strip_mailto(&o.value).to_lowercase()).unwrap_or_default();
        if org.is_empty() || !me.contains(&org) {
            return refuse(400, "That event is not yours: only its organizer takes answers to it.");
        }
        if sequence(a) < sequence(c) {
            continue; // an answer to an older version of the event
        }
        let mut here = false;
        for p in
            c.props.iter_mut().filter(|p| p.name == "attendee" && strip_mailto(&p.value).eq_ignore_ascii_case(from))
        {
            if p.param("partstat").map(|x| x.to_uppercase()) != Some(partstat.clone()) {
                p.set_param("partstat", &partstat);
                p.remove_param("rsvp");
                here = true;
            }
        }
        if here {
            stamp(c, false);
            changed = true;
        }
    }
    z.check()?;
    za.check()?;
    Ok(changed.then(|| root.to_ics()))
}

/// What the people invited are sent of an event, without what changes with every save (stamps, the sequence) and the
/// answers: the same for two versions when a change doesn't need sending again (only a reminder, say).
pub fn invitation_text(data: &str) -> R<String> {
    let mut root = ical::parse(&request(data)?)?;
    for c in root.comps.iter_mut().filter(|c| c.name == "vevent") {
        for name in ["dtstamp", "last-modified", "sequence", "created"] {
            c.remove_all(name);
        }
        for p in c.props.iter_mut().filter(|p| p.name == "attendee") {
            p.remove_param("partstat");
            p.remove_param("rsvp");
        }
    }
    Ok(root.to_ics())
}

/// When the events of a calendar object can happen (ms): from the earliest start to the latest end, with the end None for
/// a series that repeats without end (or by a count, which is not worked out here).
pub fn bounds(data: &str) -> R<(Option<i64>, Option<i64>)> {
    bounds_by(data, &mut Budget::default())
}

/// [`bounds`] of one of many objects, which share what is left of `budget`.
pub fn bounds_by(data: &str, budget: &mut Budget) -> R<(Option<i64>, Option<i64>)> {
    let root = ical::parse(data)?;
    let z = budget.zones(&root);
    let r = bounds_in(&root, &z);
    budget.charge(&z);
    r
}

fn bounds_in(root: &Comp, z: &Zones) -> R<(Option<i64>, Option<i64>)> {
    let (mut start, mut end, mut open): (Option<i64>, Option<i64>, bool) = (None, None, false);
    for i in vevents(root) {
        let c = &root.comps[i];
        let Some(st) = start_of(c, z)? else { return no_start() };
        let (s, e) = (when(&st), when(&end_of(c, z)?));
        if start.is_none_or(|x| s < x) {
            start = Some(s);
        }
        if is_master(c) && repeats(c)? {
            // every RRULE counts (an object may have several), and an RDATE may come before DTSTART
            let mut lasts = Vec::new();
            for p in c.all("rrule") {
                let r = p.recur()?;
                match r.until.as_ref().map(when) {
                    Some(u) if r.count == 0 => lasts.push(u),
                    _ => open = true,
                }
            }
            for p in c.all("rdate") {
                for t in p.times(z, &c.name)? {
                    let at = when(&t);
                    if start.is_none_or(|x| at < x) {
                        start = Some(at);
                    }
                    if p.vtype() != "period" {
                        lasts.push(at);
                    }
                }
            }
            if let Some(last_start) = lasts.into_iter().max() {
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
    z.check()?;
    Ok((start, if open { None } else { end }))
}

// ---- .ics files: a calendar or an event out, a file in ----

/// The TZIDs a component's times name, its subcomponents' too.
fn tzids_in(c: &Comp, out: &mut std::collections::HashSet<String>) {
    for p in &c.props {
        if let Some(t) = p.param("tzid") {
            out.insert(t);
        }
    }
    for x in &c.comps {
        tzids_in(x, out);
    }
}

/// One iCalendar file of many calendar objects (a calendar exported): their events, and each time zone they name
/// once. An object that can't be read is left out.
pub fn merge(objects: &[String], name: &str) -> String {
    let mut root = Comp::new("vcalendar");
    root.update_text("prodid", PRODID);
    root.update_text("version", "2.0");
    root.update_text("calscale", "GREGORIAN");
    if !name.trim().is_empty() {
        root.update_text("x-wr-calname", name.trim());
    }
    let (mut zones, mut seen): (Vec<Comp>, std::collections::HashSet<String>) = Default::default();
    let mut events: Vec<Comp> = Vec::new();
    for data in objects {
        let Ok(r) = ical::parse(data) else { continue };
        for z in r.subs("vtimezone") {
            if seen.insert(z.text("tzid")) {
                zones.push(z.clone());
            }
        }
        events.extend(r.subs("vevent").cloned());
    }
    root.comps.extend(zones);
    root.comps.extend(events);
    root.to_ics()
}

/// The events of an iCalendar file as calendar objects to store, one per UID (a series with its changed
/// occurrences), each with the time zones it names: (UID, object). An event without a UID gets one from `new_uid`.
/// METHOD (an invitation's) is left out: what is imported is the events, not an answer to give. So are the organizer
/// and the people invited (in any form, with a group in front of the name too): a calendar server that sends
/// invitations itself (RFC 6638) would otherwise email everyone the file names, in your name, when the file names you
/// as the organizer. An imported event is your own copy, with nobody invited.
pub fn import_objects(ics: &str, mut new_uid: impl FnMut() -> String) -> R<Vec<(String, String)>> {
    let root = match ical::parse(ics) {
        Ok(r) if r.name == "vcalendar" => r,
        _ => return refuse(400, "This is not an iCalendar (.ics) file."),
    };
    // grouped through a map of UID to place, and refused as soon as there are more events than one import may bring
    // in, before any more work is done on them
    let mut groups: Vec<(String, Vec<Comp>)> = Vec::new();
    let mut place: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut vevents = 0;
    for ev in root.subs("vevent") {
        vevents += 1;
        if vevents > MAX_IMPORT_VEVENTS || groups.len() > MAX_IMPORT {
            return refuse(
                400,
                format!("This file has more than {MAX_IMPORT} events; at most {MAX_IMPORT} can be imported at once."),
            );
        }
        let mut ev = ev.clone();
        drop_people(&mut ev);
        let mut uid = ev.text("uid").trim().to_string();
        if uid.is_empty() {
            uid = new_uid();
            ev.update_text("uid", &uid);
        }
        // DTSTAMP is required (RFC 5545 §3.6.1), and servers that check (Nextcloud) refuse an event without it
        if !ev.has("dtstamp") {
            ev.update_time("dtstamp", &Time::now_utc());
        }
        match place.get(&uid) {
            Some(&i) => groups[i].1.push(ev),
            None => {
                place.insert(uid.clone(), groups.len());
                groups.push((uid, vec![ev]));
            }
        }
    }
    if groups.len() > MAX_IMPORT {
        return refuse(
            400,
            format!("This file has {} events; at most {MAX_IMPORT} can be imported at once.", groups.len()),
        );
    }
    // TZID -> where its VTIMEZONEs are in the file
    let mut zones: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
    for (i, c) in root.comps.iter().enumerate().filter(|(_, c)| c.name == "vtimezone") {
        zones.entry(c.text("tzid")).or_default().push(i);
    }
    // every object gets its own copy of the zones it names: together no more than MAX_IMPORT_ZONES, seen before a copy
    // is made
    let sizes: std::collections::HashMap<usize, usize> =
        zones.values().flatten().map(|&i| (i, root.comps[i].to_ics().len())).collect();
    let mut copied = 0;
    let mut out = Vec::new();
    for (uid, list) in groups {
        let mut obj = Comp::new("vcalendar");
        obj.update_text("prodid", PRODID);
        obj.update_text("version", "2.0");
        if let Some(p) = root.first("calscale") {
            copied += p.line().len();
            obj.props.push(p.clone());
        }
        let mut ids = std::collections::HashSet::new();
        for e in &list {
            tzids_in(e, &mut ids);
        }
        // the zones these events name, in the file's order
        let mut named: Vec<usize> = ids.iter().filter_map(|id| zones.get(id)).flatten().copied().collect();
        named.sort_unstable();
        copied += named.iter().map(|i| sizes[i]).sum::<usize>();
        if copied > MAX_IMPORT_ZONES {
            return refuse(400, "The time zones in this file are too large for its number of events.");
        }
        obj.comps.extend(named.into_iter().map(|i| root.comps[i].clone()));
        // the series first, as servers expect
        let (masters, rest): (Vec<Comp>, Vec<Comp>) = list.into_iter().partition(is_master);
        obj.comps.extend(masters);
        obj.comps.extend(rest);
        out.push((uid, obj.to_ics()));
    }
    Ok(out)
}

/// The organizer and attendee lines taken out of a component and everything inside it (an email alarm names people
/// too). A name is compared without a group in front (`X.ATTENDEE`) and without blanks around it, as a server may read it.
fn drop_people(c: &mut Comp) {
    c.props.retain(|p| {
        let name = p.name.trim();
        let bare = name.rsplit('.').next().unwrap_or(name).trim();
        !bare.eq_ignore_ascii_case("organizer") && !bare.eq_ignore_ascii_case("attendee")
    });
    for sub in &mut c.comps {
        drop_people(sub);
    }
}

/// Events (series, each with its changed occurrences) one .ics file may bring in.
pub const MAX_IMPORT: usize = 5000;
/// VEVENTs one .ics file may hold, changed occurrences included: ten for each event allowed.
const MAX_IMPORT_VEVENTS: usize = 10 * MAX_IMPORT;
/// The time zones copied into all the events of one .ics file together, in bytes: 13 KB for each of the most events
/// allowed, where a zone's whole history is a few KB.
const MAX_IMPORT_ZONES: usize = 64 * 1024 * 1024;

// ---- free and busy ----

/// A busy time: from, to (ms), and whether it is only maybe (FBTYPE=BUSY-TENTATIVE).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Busy {
    pub start: i64,
    pub end: i64,
    pub tentative: bool,
}

/// The busy times of a VFREEBUSY answer (RFC 5545 FREEBUSY: periods as start/end or start/duration, in UTC).
pub fn busy_times(ics: &str) -> R<Vec<Busy>> {
    let root = ical::parse(ics)?;
    let mut out = Vec::new();
    let utc = Zones::of(&Comp::new("vfreebusy"));
    let moment = |v: &str| -> R<i64> { Ok(Prop::new("dtstart", v.to_string()).time(&utc, "vfreebusy")?.to_ms()) };
    let fbs: Vec<&Comp> = if root.name == "vfreebusy" { vec![&root] } else { root.subs("vfreebusy").collect() };
    for fb in fbs {
        for p in fb.all("freebusy") {
            let kind = p.param("fbtype").unwrap_or_else(|| "BUSY".into()).to_uppercase();
            if kind == "FREE" {
                continue;
            }
            for period in p.value.split(',') {
                let Some((a, b)) = period.trim().split_once('/') else { continue };
                let Ok(start) = moment(a) else { continue };
                let end = if b.starts_with(['P', '+', '-']) {
                    match Duration::from_string(b) {
                        Ok(d) => start + d.to_seconds() * 1000,
                        Err(_) => continue,
                    }
                } else {
                    match moment(b) {
                        Ok(e) => e,
                        Err(_) => continue,
                    }
                };
                if end > start {
                    out.push(Busy { start, end, tentative: kind == "BUSY-TENTATIVE" });
                }
            }
        }
    }
    out.sort_by_key(|b| (b.start, b.end));
    Ok(out)
}

/// A free/busy request (RFC 6638 3.2.4.1: METHOD:REQUEST, a VFREEBUSY with the organizer and the people asked about)
/// for [from, to) (ms).
pub fn free_busy_request(uid: &str, organizer: &str, people: &[String], from: i64, to: i64) -> String {
    let mut root = Comp::new("vcalendar");
    root.update_text("prodid", PRODID);
    root.update_text("version", "2.0");
    root.update_raw("method", "REQUEST");
    let mut fb = Comp::new("vfreebusy");
    fb.update_text("uid", uid);
    fb.update_time("dtstamp", &Time::now_utc());
    fb.update_time("dtstart", &Time::from_ms(from, true));
    fb.update_time("dtend", &Time::from_ms(to, true));
    fb.props.push(Prop::new("organizer", mailto(organizer)));
    for p in people {
        fb.props.push(Prop::new("attendee", mailto(p)));
    }
    root.comps.push(fb);
    root.to_ics()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_times_as_before() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_765_533_600_250), "2025-12-12T10:00:00.250Z");
        assert_eq!(iso(253_402_300_799_999), "9999-12-31T23:59:59.999Z");
        // past 9999 (chrono wrote +10000-01-01…): none, as past chrono's years
        assert_eq!(iso(253_402_300_800_000), "");
    }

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
        let f = EventFields {
            title: Some("Lunch".into()),
            start: Some("2024-05-01T11:00:00.000Z".into()),
            end: Some("2024-05-01T12:00:00.000Z".into()),
            repeat: Some("daily".into()),
            ..Default::default()
        };
        let data = new_object("u1", &f).unwrap();
        assert!(data.contains("DTSTART:20240501T110000Z\r\n") && data.contains("RRULE:FREQ=DAILY\r\n"));
        // one occurrence moved on its own, one left out
        let one = EventFields {
            start: Some("2024-05-02T13:00:00.000Z".into()),
            end: Some("2024-05-02T14:00:00.000Z".into()),
            ..Default::default()
        };
        let data = update(&data, "2024-05-02T11:00:00Z", "occurrence", &one, None).unwrap();
        let data = remove_occurrence(&data, "2024-05-03T11:00:00Z").unwrap().unwrap();
        let from = js_date_parse("2024-05-01T00:00:00Z").unwrap();
        let ev = expand(&data, from, from + 4 * DAY_MS, &mut Budget::default()).unwrap();
        let starts: Vec<&str> = ev.iter().map(|e| e.start.as_str()).collect();
        assert_eq!(starts, ["2024-05-01T11:00:00.000Z", "2024-05-02T13:00:00.000Z", "2024-05-04T11:00:00.000Z"]);
        // the whole series moved an hour from one of its occurrences: the moved one moves along
        let all = EventFields {
            start: Some("2024-05-04T12:00:00.000Z".into()),
            end: Some("2024-05-04T13:00:00.000Z".into()),
            ..Default::default()
        };
        let data = update(&data, "2024-05-04T11:00:00Z", "series", &all, Some("2024-05-04T11:00:00.000Z")).unwrap();
        let ev = expand(&data, from, from + 4 * DAY_MS, &mut Budget::default()).unwrap();
        let starts: Vec<&str> = ev.iter().map(|e| e.start.as_str()).collect();
        assert_eq!(starts, ["2024-05-01T12:00:00.000Z", "2024-05-02T13:00:00.000Z", "2024-05-04T12:00:00.000Z"]);
        assert!(set_answer(&data, &["me@x".into()], "ACCEPTED").is_err());
    }

    fn local_starts(data: &str, from: &str, days: i64) -> Vec<(String, String)> {
        let from = js_date_parse(from).unwrap();
        expand(data, from, from + days * DAY_MS, &mut Budget::default())
            .unwrap()
            .into_iter()
            .map(|e| (e.start, e.time_zone))
            .collect()
    }

    #[test]
    fn time_zones() {
        // a weekly meeting at 09:00 in Stockholm (made in winter): 08:00 UTC in winter, 07:00 UTC in summer
        let f = EventFields {
            title: Some("Weekly".into()),
            start: Some("2026-03-19T08:00:00.000Z".into()),
            end: Some("2026-03-19T09:00:00.000Z".into()),
            repeat: Some("weekly".into()),
            time_zone: Some("Europe/Stockholm".into()),
            ..Default::default()
        };
        let data = new_object("tz", &f).unwrap();
        assert!(data.contains("BEGIN:VTIMEZONE\r\nTZID:Europe/Stockholm\r\n"), "{data}");
        assert!(
            data.contains("DTSTART;TZID=Europe/Stockholm:20260319T090000\r\n")
                && data.contains("DTEND;TZID=Europe/Stockholm:20260319T100000\r\n"),
            "{data}"
        );
        let z = |t: &str| (t.to_string(), "Europe/Stockholm".to_string());
        // over the change to summer time (29 March) and back (25 October)
        assert_eq!(
            local_starts(&data, "2026-03-18T00:00:00Z", 16),
            [z("2026-03-19T08:00:00.000Z"), z("2026-03-26T08:00:00.000Z"), z("2026-04-02T07:00:00.000Z")]
        );
        assert_eq!(
            local_starts(&data, "2026-10-14T00:00:00Z", 16),
            [z("2026-10-15T07:00:00.000Z"), z("2026-10-22T07:00:00.000Z"), z("2026-10-29T08:00:00.000Z")]
        );
        // years on, from the rules
        assert_eq!(local_starts(&data, "2031-06-30T00:00:00Z", 7), [z("2031-07-03T07:00:00.000Z")]);
        // moved: it keeps its zone; one occurrence moved on its own is written in it too
        let moved = EventFields {
            start: Some("2026-07-02T08:00:00.000Z".into()),
            end: Some("2026-07-02T09:00:00.000Z".into()),
            ..Default::default()
        };
        let data2 = update(&data, "2026-07-02T09:00:00", "occurrence", &moved, None).unwrap();
        assert!(data2.contains("DTSTART;TZID=Europe/Stockholm:20260702T100000\r\n"), "{data2}");
        let all = EventFields {
            start: Some("2026-07-09T08:00:00.000Z".into()),
            end: Some("2026-07-09T09:00:00.000Z".into()),
            ..Default::default()
        };
        let data3 = update(&data, "2026-07-09T09:00:00", "series", &all, Some("2026-07-09T07:00:00.000Z")).unwrap();
        assert!(
            data3.contains("DTSTART;TZID=Europe/Stockholm:20260319T100000\r\n")
                && data3.matches("BEGIN:VTIMEZONE").count() == 1,
            "{data3}"
        );
        // another zone asked for: the same moments, written in that zone (its VTIMEZONE added)
        let ny = EventFields {
            start: f.start.clone(),
            end: f.end.clone(),
            time_zone: Some("America/New_York".into()),
            ..Default::default()
        };
        let data4 = update(&data, "", "series", &ny, None).unwrap();
        assert!(
            data4.contains("DTSTART;TZID=America/New_York:20260319T040000\r\n")
                && data4.contains("TZID:America/New_York\r\n"),
            "{data4}"
        );
        // UTC, and a zone nobody knows: written in UTC as before
        for tz in ["UTC", "Mars/Olympus"] {
            let u = new_object("u", &EventFields { time_zone: Some(tz.into()), ..f.clone() }).unwrap();
            assert!(u.contains("DTSTART:20260319T080000Z\r\n") && !u.contains("VTIMEZONE"), "{u}");
        }
        // an all-day event has no zone
        let d = new_object(
            "d",
            &EventFields {
                all_day: Some(true),
                start: Some("2026-03-19".into()),
                end: Some("2026-03-20".into()),
                ..f.clone()
            },
        )
        .unwrap();
        assert!(d.contains("DTSTART;VALUE=DATE:20260319\r\n") && !d.contains("VTIMEZONE"), "{d}");
    }

    #[test]
    fn series_to_another_zone() {
        // weekly at 09:00 in Stockholm; 2 July moved to 10:00, 9 July left out
        let f = EventFields {
            title: Some("Weekly".into()),
            start: Some("2026-03-19T08:00:00.000Z".into()),
            end: Some("2026-03-19T09:00:00.000Z".into()),
            repeat: Some("weekly".into()),
            time_zone: Some("Europe/Stockholm".into()),
            ..Default::default()
        };
        let data = new_object("tz", &f).unwrap();
        let moved = EventFields {
            title: Some("Moved".into()),
            start: Some("2026-07-02T08:00:00.000Z".into()),
            end: Some("2026-07-02T09:00:00.000Z".into()),
            ..Default::default()
        };
        let data = update(&data, "2026-07-02T09:00:00", "occurrence", &moved, None).unwrap();
        let data = remove_occurrence(&data, "2026-07-09T09:00:00").unwrap().unwrap();
        let july = |d: &str| -> Vec<(String, String)> {
            let from = js_date_parse("2026-06-29T00:00:00Z").unwrap();
            expand(d, from, from + 21 * DAY_MS, &mut Budget::default())
                .unwrap()
                .into_iter()
                .map(|e| (e.title, e.start))
                .collect()
        };
        let s = |t: &str, at: &str| (t.to_string(), at.to_string());
        assert_eq!(july(&data), [s("Moved", "2026-07-02T08:00:00.000Z"), s("Weekly", "2026-07-16T07:00:00.000Z")]);
        // the series to 09:00 in New York, from the series itself and from one of its occurrences: the moved occurrence
        // stays moved, the one left out stays out
        let want = [s("Moved", "2026-07-02T08:00:00.000Z"), s("Weekly", "2026-07-16T13:00:00.000Z")];
        let ny = EventFields {
            start: Some("2026-03-19T13:00:00.000Z".into()),
            end: Some("2026-03-19T14:00:00.000Z".into()),
            time_zone: Some("America/New_York".into()),
            ..Default::default()
        };
        let a = update(&data, "", "series", &ny, None).unwrap();
        assert!(a.contains("DTSTART;TZID=America/New_York:20260319T090000\r\n"), "{a}");
        assert_eq!(july(&a), want, "{a}");
        let ny16 = EventFields {
            start: Some("2026-07-16T13:00:00.000Z".into()),
            end: Some("2026-07-16T14:00:00.000Z".into()),
            ..ny.clone()
        };
        let b = update(&data, "2026-07-16T09:00:00", "series", &ny16, Some("2026-07-16T07:00:00.000Z")).unwrap();
        assert!(b.contains("DTSTART;TZID=America/New_York:20260319T090000\r\n"), "{b}");
        assert_eq!(july(&b), want, "{b}");
        // and back, an hour later
        let back = EventFields {
            start: Some("2026-07-16T08:00:00.000Z".into()),
            end: Some("2026-07-16T09:00:00.000Z".into()),
            time_zone: Some("Europe/Stockholm".into()),
            ..Default::default()
        };
        let c = update(&b, "2026-07-16T13:00:00Z", "series", &back, Some("2026-07-16T13:00:00.000Z")).unwrap();
        assert_eq!(july(&c), [s("Moved", "2026-07-02T08:00:00.000Z"), s("Weekly", "2026-07-16T08:00:00.000Z")], "{c}");
        // 02:30 on the day New York's clocks skip it: left out still
        let early = new_object(
            "e",
            &EventFields {
                start: Some("2026-03-01T02:30:00.000Z".into()),
                end: Some("2026-03-01T03:00:00.000Z".into()),
                repeat: Some("daily".into()),
                time_zone: Some("UTC".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let early = remove_occurrence(&early, "2026-03-08T02:30:00Z").unwrap().unwrap();
        let there = EventFields {
            start: Some("2026-03-01T07:30:00.000Z".into()),
            end: Some("2026-03-01T08:00:00.000Z".into()),
            time_zone: Some("America/New_York".into()),
            ..Default::default()
        };
        let early = update(&early, "", "series", &there, None).unwrap();
        let from = js_date_parse("2026-03-07T00:00:00Z").unwrap();
        let days: Vec<String> = expand(&early, from, from + 3 * DAY_MS, &mut Budget::default())
            .unwrap()
            .into_iter()
            .map(|e| e.start)
            .collect();
        assert_eq!(days, ["2026-03-07T07:30:00.000Z", "2026-03-09T06:30:00.000Z"], "{early}");
    }

    fn person(email: &str, name: &str) -> Person {
        Person { email: email.into(), name: name.into() }
    }

    const INVITED: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:m1\r\nSEQUENCE:3\r\nDTSTAMP:20260101T000000Z\r\n\
        DTSTART:20260310T090000Z\r\nDTEND:20260310T100000Z\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\nSUMMARY:Möte\r\nORGANIZER;CN=Org:mailto:org@x.test\r\n\
        ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:me@y.test\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:other@z.test\r\nDESCRIPTION:private notes\r\n\
        BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT5M\r\nDESCRIPTION:x\r\nEND:VALARM\r\nEND:VEVENT\r\n\
        BEGIN:VEVENT\r\nUID:m1\r\nSEQUENCE:3\r\nRECURRENCE-ID:20260317T090000Z\r\nDTSTART:20260317T110000Z\r\nDTEND:20260317T120000Z\r\n\
        SUMMARY:Möte\r\nORGANIZER:mailto:org@x.test\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@y.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    /// The REPLY carries only your own line with your answer, per occurrence, and the organizer's SEQUENCE.
    #[test]
    fn your_answer_for_the_organizer() {
        let mine = vec!["Me@y.test".to_string()];
        let answered = set_answer(INVITED, &mine, "ACCEPTED").unwrap();
        let r = reply(&answered, &mine).unwrap().unwrap();
        assert_eq!(
            (r.organizer.as_str(), r.attendee.as_str(), r.answer.as_str()),
            ("org@x.test", "me@y.test", "ACCEPTED")
        );
        let root = ical::parse(&r.ics).unwrap();
        assert_eq!(root.first("method").unwrap().value, "REPLY");
        let evs: Vec<&Comp> = root.subs("vevent").collect();
        assert_eq!(evs.len(), 2);
        for e in &evs {
            let lines: Vec<&Prop> = e.all("attendee").collect();
            assert_eq!(lines.len(), 1, "{}", r.ics);
            assert_eq!(lines[0].param("partstat").as_deref(), Some("ACCEPTED"));
            assert!(lines[0].param("rsvp").is_none());
            assert_eq!(e.first("sequence").unwrap().value, "3");
            assert!(
                e.first("dtstamp").is_some()
                    && e.first("description").is_none()
                    && e.first("rrule").is_none()
                    && e.comps.is_empty()
            );
        }
        assert_eq!(evs[1].first("recurrence-id").unwrap().value, "20260317T090000Z");
        // nothing to send: your own event, or one you're not on
        assert!(reply(&answered, &["org@x.test".into()]).unwrap().is_none());
        assert!(reply(&answered, &["nobody@y.test".into()]).unwrap().is_none());
    }

    /// An answer from someone you invited goes on their line: the series' or the occurrence's, only from a reply that
    /// isn't older than the event, and never on someone else's event.
    #[test]
    fn answers_from_the_people_invited() {
        let org = vec!["org@x.test".to_string()];
        let answer = |rid: &str, seq: i64, who: &str, partstat: &str| {
            format!(
                "BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nBEGIN:VEVENT\r\nUID:m1\r\nSEQUENCE:{seq}\r\n{rid}ORGANIZER:mailto:org@x.test\r\nATTENDEE;PARTSTAT={partstat}:mailto:{who}\r\nDTSTAMP:20260102T000000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            )
        };
        let partstats = |data: &str| -> Vec<String> {
            let root = ical::parse(data).unwrap();
            root.subs("vevent")
                .map(|e| {
                    e.all("attendee").find(|p| p.value.contains("me@")).unwrap().param("partstat").unwrap_or_default()
                })
                .collect()
        };
        let out = apply_reply(INVITED, &answer("", 3, "me@y.test", "DECLINED"), &org, "me@y.test").unwrap().unwrap();
        assert_eq!(partstats(&out), ["DECLINED", "NEEDS-ACTION"]);
        let out = apply_reply(
            INVITED,
            &answer("RECURRENCE-ID:20260317T090000Z\r\n", 3, "me@y.test", "ACCEPTED"),
            &org,
            "me@y.test",
        )
        .unwrap()
        .unwrap();
        assert_eq!(partstats(&out), ["NEEDS-ACTION", "ACCEPTED"]);
        assert!(!out.contains("SEQUENCE:4"), "an answer doesn't change the event's version");
        // an older version's answer, an answer from someone else than its sender, someone not invited: nothing
        assert!(apply_reply(INVITED, &answer("", 2, "me@y.test", "DECLINED"), &org, "me@y.test").unwrap().is_none());
        assert!(apply_reply(INVITED, &answer("", 3, "me@y.test", "DECLINED"), &org, "other@z.test").unwrap().is_none());
        assert!(apply_reply(INVITED, &answer("", 3, "new@z.test", "ACCEPTED"), &org, "new@z.test").unwrap().is_none());
        // not your event
        assert!(
            apply_reply(INVITED, &answer("", 3, "me@y.test", "DECLINED"), &["me@y.test".into()], "me@y.test").is_err()
        );
    }

    #[test]
    fn people_invited() {
        let me = person("me@example.org", "Me Myself");
        let f = EventFields {
            start: Some("2026-05-01T09:00:00.000Z".into()),
            end: Some("2026-05-01T10:00:00.000Z".into()),
            attendees: Some(vec![person("ann@example.org", "Ann, A"), person("bo@example.org", "")]),
            organizer: Some(me.clone()),
            ..Default::default()
        };
        let data = new_object("p", &f).unwrap().replace("\r\n ", "");
        assert!(data.contains("ORGANIZER;CN=Me Myself:mailto:me@example.org\r\n"), "{data}");
        assert!(data.contains("ATTENDEE;CN=\"Ann, A\";CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:ann@example.org\r\n"), "{data}");
        let (org, list) = people(&data).unwrap();
        assert_eq!((org.as_str(), list.len()), ("me@example.org", 2));
        // Ann answered; Bo is taken off and Cy added: Ann keeps her answer
        let data = data.replace("PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:ann", "PARTSTAT=ACCEPTED:mailto:ann");
        let g = EventFields {
            attendees: Some(vec![person("ANN@example.org", ""), person("cy@example.org", "Cy")]),
            organizer: Some(me.clone()),
            ..Default::default()
        };
        let data = update(&data, "", "series", &g, None).unwrap().replace("\r\n ", "");
        assert!(
            data.contains("PARTSTAT=ACCEPTED:mailto:ann@example.org")
                && data.contains("mailto:cy@example.org")
                && !data.contains("bo@example.org"),
            "{data}"
        );
        // the list not sent: it stays
        let title = EventFields { title: Some("Renamed".into()), ..Default::default() };
        let data = update(&data, "", "series", &title, None).unwrap();
        assert_eq!(people(&data).unwrap().1.len(), 2);
        // an answer from one of them still finds their line
        assert!(
            set_answer(&data, &["cy@example.org".into()], "DECLINED")
                .unwrap()
                .replace("\r\n ", "")
                .contains("PARTSTAT=DECLINED:mailto:cy@example.org")
        );
        // as an invitation, and called off for one of them
        let req = request(&data).unwrap();
        assert!(req.contains("METHOD:REQUEST\r\n") && req.contains("SUMMARY:Renamed"), "{req}");
        // stamped as sent now (RFC 5546 DTSTAMP), not when the event was last saved
        let old = data.replace(&data[data.find("DTSTAMP:").unwrap()..][..24], "DTSTAMP:20200101T000000Z");
        let req = request(&old).unwrap();
        assert!(req.contains("DTSTAMP:") && !req.contains("DTSTAMP:20200101T000000Z"), "{req}");
        let can = cancel(&data, Some(&["cy@example.org".into()])).unwrap();
        assert!(
            can.contains("METHOD:CANCEL\r\n")
                && can.contains("STATUS:CANCELLED")
                && can.contains("mailto:cy@example.org")
                && !can.contains("mailto:ann@"),
            "{can}"
        );
        // nobody left: the organizer written here goes too
        let none = EventFields { attendees: Some(Vec::new()), organizer: Some(me), ..Default::default() };
        let data = update(&data, "", "series", &none, None).unwrap();
        assert!(!data.contains("ATTENDEE") && !data.contains("ORGANIZER"), "{data}");
    }

    #[test]
    fn reminders() {
        let f = EventFields {
            title: Some("Dentist".into()),
            start: Some("2026-05-01T09:00:00.000Z".into()),
            end: Some("2026-05-01T10:00:00.000Z".into()),
            reminder: Some(Some(15)),
            ..Default::default()
        };
        let data = new_object("r", &f).unwrap();
        assert!(
            data.contains("BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nDESCRIPTION:Dentist\r\nEND:VALARM\r\n"),
            "{data}"
        );
        let from = js_date_parse("2026-05-01T00:00:00Z").unwrap();
        let first = |d: &str| expand(d, from, from + DAY_MS, &mut Budget::default()).unwrap()[0].reminder;
        assert_eq!(first(&data), Some(15));
        // not sent: the alarms stay, also another app's
        let other = data.replace(
            "END:VEVENT",
            "BEGIN:VALARM\r\nACTION:EMAIL\r\nTRIGGER;RELATED=END:PT0S\r\nEND:VALARM\r\nEND:VEVENT",
        );
        let kept =
            update(&other, "", "series", &EventFields { title: Some("x".into()), ..Default::default() }, None).unwrap();
        assert_eq!(kept.matches("BEGIN:VALARM").count(), 2);
        // a day before; then none (the EMAIL alarm stays)
        let day = update(&other, "", "series", &EventFields { reminder: Some(Some(1440)), ..Default::default() }, None)
            .unwrap();
        assert!(
            day.contains("TRIGGER:-P1D") && !day.contains("TRIGGER:-PT15M") && day.contains("ACTION:EMAIL"),
            "{day}"
        );
        assert_eq!(first(&day), Some(1440));
        let none =
            update(&day, "", "series", &EventFields { reminder: Some(None), ..Default::default() }, None).unwrap();
        assert!(!none.contains("ACTION:DISPLAY") && none.contains("ACTION:EMAIL"));
        assert_eq!(first(&none), None);
        // from the end, and at a time of its own
        let end = data.replace("TRIGGER:-PT15M", "TRIGGER;RELATED=END:-PT30M");
        assert_eq!(first(&end), Some(-30));
        let at = data.replace("TRIGGER:-PT15M", "TRIGGER;VALUE=DATE-TIME:20260501T080000Z");
        assert_eq!(first(&at), Some(60));
        assert_eq!(trigger(0), "PT0S");
        assert_eq!(trigger(120), "-PT2H");
        assert_eq!(trigger(5), "-PT5M");
        // a changed occurrence keeps the series' reminder
        let series = new_object("s", &EventFields { repeat: Some("daily".into()), ..f.clone() }).unwrap();
        let one = EventFields { title: Some("Moved".into()), ..Default::default() };
        let series = update(&series, "2026-05-02T09:00:00Z", "occurrence", &one, None).unwrap();
        let ev = expand(&series, from, from + 3 * DAY_MS, &mut Budget::default()).unwrap();
        assert_eq!(
            ev.iter().map(|e| (e.title.as_str(), e.reminder)).collect::<Vec<_>>(),
            [("Dentist", Some(15)), ("Moved", Some(15)), ("Dentist", Some(15))]
        );
    }

    /// A weekly meeting from Exchange, as stored: the series with one occurrence already moved.
    const WEEKLY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTIMEZONE\r\nTZID:W. Europe Standard Time\r\nBEGIN:STANDARD\r\nDTSTART:16010101T030000\r\n\
        TZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\r\nEND:STANDARD\r\nBEGIN:DAYLIGHT\r\nDTSTART:16010101T020000\r\n\
        TZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:ex1\r\n\
        SEQUENCE:0\r\nSUMMARY:Weekly\r\nDTSTART;TZID=W. Europe Standard Time:20261207T100000\r\nDTEND;TZID=W. Europe Standard Time:20261207T110000\r\n\
        RRULE:FREQ=WEEKLY;COUNT=4\r\nORGANIZER:mailto:boss@example.org\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:me@x.org\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:ex1\r\n\
        RECURRENCE-ID;TZID=W. Europe Standard Time:20261214T100000\r\nSEQUENCE:1\r\nSUMMARY:Weekly (moved)\r\nDTSTART;TZID=W. Europe Standard Time:20261214T130000\r\n\
        DTEND;TZID=W. Europe Standard Time:20261214T140000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn weekly_view(data: &str) -> Vec<(String, String, String)> {
        let from = js_date_parse("2026-12-01T00:00:00Z").unwrap();
        expand(data, from, from + 40 * DAY_MS, &mut Budget::default())
            .unwrap()
            .into_iter()
            .map(|e| (e.title, e.start, e.status))
            .collect()
    }

    #[test]
    fn one_occurrence_from_an_invitation() {
        // "this occurrence changed" (RFC 5546 §3.2.2.4), its RECURRENCE-ID in UTC, as Exchange may write it
        let moved = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:ex1\r\nRECURRENCE-ID:20261221T090000Z\r\nSEQUENCE:2\r\nSUMMARY:Weekly (later)\r\n\
            DTSTART:20261221T150000Z\r\nDTEND:20261221T160000Z\r\nORGANIZER:mailto:boss@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let data = merge_occurrences(WEEKLY, moved, false, false).unwrap().unwrap();
        assert_eq!(
            weekly_view(&data),
            [
                ("Weekly".into(), "2026-12-07T09:00:00.000Z".into(), "".into()),
                ("Weekly (moved)".into(), "2026-12-14T12:00:00.000Z".into(), "".into()),
                ("Weekly (later)".into(), "2026-12-21T15:00:00.000Z".into(), "".into()),
                ("Weekly".into(), "2026-12-28T09:00:00.000Z".into(), "".into()),
            ]
        );
        // the same again, or older: nothing to do; the moved one changed again replaces its earlier change
        assert_eq!(merge_occurrences(&data, moved, false, false).unwrap(), None);
        let again = moved
            .replace("SEQUENCE:2", "SEQUENCE:3")
            .replace("T150000Z", "T160000Z")
            .replace("T160000Z\r\nORG", "T170000Z\r\nORG");
        let data = merge_occurrences(&data, &again, false, false).unwrap().unwrap();
        assert_eq!(data.matches("BEGIN:VEVENT").count(), 3);
        assert_eq!(weekly_view(&data)[2].1, "2026-12-21T16:00:00.000Z");
        // "this occurrence cancelled" (§3.2.5), with only its RECURRENCE-ID and its own time zone: it stays in its slot, an hour
        // long like the others, and shows as cancelled; the series stays
        let cancel = "BEGIN:VCALENDAR\r\nMETHOD:CANCEL\r\nBEGIN:VTIMEZONE\r\nTZID:Europe/Stockholm\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\n\
            TZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:ex1\r\n\
            RECURRENCE-ID;TZID=Europe/Stockholm:20261228T100000\r\nSEQUENCE:1\r\nORGANIZER:mailto:boss@example.org\r\nSTATUS:CANCELLED\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let stored =
            crate::invite::ics::to_calendar_object_at(cancel, &["me@x.org".into()], true, None, "20261201T000000Z");
        let data = merge_occurrences(&data, &stored, true, false).unwrap().unwrap();
        assert!(data.contains("TZID:Europe/Stockholm"), "{data}");
        let view = weekly_view(&data);
        assert_eq!(view.len(), 4);
        assert_eq!(view[3], ("Weekly".into(), "2026-12-28T09:00:00.000Z".into(), "CANCELLED".into()));
        let from = js_date_parse("2026-12-28T00:00:00Z").unwrap();
        assert_eq!(
            expand(&data, from, from + DAY_MS, &mut Budget::default()).unwrap()[0].end,
            "2026-12-28T10:00:00.000Z"
        );
        // a first change to an occurrence may have the series' SEQUENCE; an older one is not applied, unless added by hand
        assert!(merge_occurrences(WEEKLY, &stored.replace("SEQUENCE:1", "SEQUENCE:0"), true, false).unwrap().is_some());
        let newer_series = WEEKLY.replacen("SEQUENCE:0", "SEQUENCE:5", 1);
        assert_eq!(merge_occurrences(&newer_series, &stored, true, false).unwrap(), None);
        assert!(merge_occurrences(&newer_series, &stored, true, true).unwrap().is_some());
    }

    #[test]
    fn sequence_is_the_organizers() {
        let invited = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:s1\r\nSEQUENCE:3\r\nSUMMARY:Board\r\nDTSTART:20261201T090000Z\r\nDTEND:20261201T100000Z\r\n\
            RRULE:FREQ=DAILY;COUNT=3\r\nORGANIZER:mailto:boss@example.org\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:Me@X.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let mine = ["me@x.org".to_string()];
        let reminder = EventFields { reminder: Some(Some(10)), ..Default::default() };
        // an attendee's own reminder, on the series or one occurrence: SEQUENCE stays at the organizer's
        let a = update_by(invited, "", "series", &reminder, None, &mine).unwrap();
        assert!(a.contains("SEQUENCE:3\r\n") && a.contains("TRIGGER:-PT10M"), "{a}");
        let b = update_by(invited, "2026-12-02T09:00:00Z", "occurrence", &reminder, None, &mine).unwrap();
        assert_eq!((b.matches("SEQUENCE:3\r\n").count(), b.matches("SEQUENCE:").count()), (2, 2), "{b}");
        // the organizer's change goes up
        let own = invited
            .replace("mailto:boss@example.org", "mailto:me@x.org")
            .replace("mailto:Me@X.org", "mailto:ann@example.org");
        assert!(update_by(&own, "", "series", &reminder, None, &mine).unwrap().contains("SEQUENCE:4\r\n"));
        // an event of your own without people, and someone else's you are not on: as before
        let plain = new_object(
            "p",
            &EventFields {
                title: Some("x".into()),
                start: Some("2026-12-01T09:00:00.000Z".into()),
                end: Some("2026-12-01T10:00:00.000Z".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(update_by(&plain, "", "series", &reminder, None, &mine).unwrap().contains("SEQUENCE:1\r\n"));
        assert!(update(invited, "", "series", &reminder, None).unwrap().contains("SEQUENCE:4\r\n"));
    }

    fn calendar(events: &str) -> String {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{events}END:VCALENDAR\r\n")
    }

    /// The stored start and end must hold every occurrence, or the range query never loads the object for some.
    #[test]
    fn bounds_hold_early_rdates_and_every_rrule() {
        let ms = |s: &str| js_date_parse(s).unwrap();
        // an RDATE before DTSTART is the first occurrence
        let early = calendar(
            "BEGIN:VEVENT\r\nUID:x\r\nDTSTART:20260110T090000Z\r\nDTEND:20260110T100000Z\r\nRRULE:FREQ=WEEKLY;UNTIL=20260117T090000Z\r\nRDATE:20260102T090000Z\r\nEND:VEVENT\r\n",
        );
        assert_eq!(bounds(&early).unwrap(), (Some(ms("2026-01-02T09:00:00Z")), Some(ms("2026-01-17T10:00:00Z"))));
        let from = ms("2026-01-01T00:00:00Z");
        assert!(
            expand(&early, from, from + 5 * DAY_MS, &mut Budget::default())
                .unwrap()
                .iter()
                .any(|e| e.start == "2026-01-02T09:00:00.000Z")
        );
        // a second RRULE that never ends leaves the end open; one with a later UNTIL moves it
        let two = |second: &str| {
            calendar(&format!(
                "BEGIN:VEVENT\r\nUID:x\r\nDTSTART:20260105T090000Z\r\nDTEND:20260105T100000Z\r\nRRULE:FREQ=WEEKLY;UNTIL=20260119T090000Z\r\n{second}END:VEVENT\r\n"
            ))
        };
        assert_eq!(bounds(&two("RRULE:FREQ=DAILY\r\n")).unwrap(), (Some(ms("2026-01-05T09:00:00Z")), None));
        assert_eq!(
            bounds(&two("RRULE:FREQ=MONTHLY;UNTIL=20260605T090000Z\r\n")).unwrap(),
            (Some(ms("2026-01-05T09:00:00Z")), Some(ms("2026-06-05T10:00:00Z")))
        );
    }

    /// Two series in one object (as some servers keep them), the second with a changed occurrence at a time the first
    /// also has: the first keeps its own.
    #[test]
    fn a_changed_occurrence_belongs_to_its_own_series() {
        let data = calendar(
            "BEGIN:VEVENT\r\nUID:a\r\nSUMMARY:A\r\nDTSTART:20260105T090000Z\r\nDTEND:20260105T100000Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:b\r\nSUMMARY:B\r\nDTSTART:20260105T090000Z\r\nDTEND:20260105T100000Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:b\r\nRECURRENCE-ID:20260106T090000Z\r\nSUMMARY:B moved\r\nDTSTART:20260106T130000Z\r\nDTEND:20260106T140000Z\r\nEND:VEVENT\r\n",
        );
        let from = js_date_parse("2026-01-05T00:00:00Z").unwrap();
        let ev = expand(&data, from, from + 3 * DAY_MS, &mut Budget::default()).unwrap();
        let mut got: Vec<(String, String, String)> =
            ev.iter().map(|e| (e.uid.clone(), e.title.clone(), e.start.clone())).collect();
        got.sort();
        let want = [
            ("a", "A", "2026-01-05T09:00:00.000Z"),
            ("a", "A", "2026-01-06T09:00:00.000Z"),
            ("a", "A", "2026-01-07T09:00:00.000Z"),
            ("b", "B", "2026-01-05T09:00:00.000Z"),
            ("b", "B", "2026-01-07T09:00:00.000Z"),
            ("b", "B moved", "2026-01-06T13:00:00.000Z"),
        ];
        assert_eq!(got, want.map(|(u, t, s)| (u.to_string(), t.to_string(), s.to_string())));
        // changing the first series' occurrence starts from its own time, not the other series' moved one
        let f = EventFields { title: Some("A changed".into()), ..Default::default() };
        let changed = update(&data, "2026-01-06T09:00:00Z", "occurrence", &f, None).unwrap();
        let ev = expand(&changed, from, from + 3 * DAY_MS, &mut Budget::default()).unwrap();
        let a6 = ev.iter().find(|e| e.title == "A changed").unwrap();
        assert_eq!(
            (a6.uid.as_str(), a6.start.as_str(), a6.end.as_str()),
            ("a", "2026-01-06T09:00:00.000Z", "2026-01-06T10:00:00.000Z")
        );
    }

    /// A series named in a zone the object doesn't describe, from before the US moved its dates in 2007: an occurrence
    /// in March 2008 is in daylight time (the second Sunday of March), as the zone then was.
    #[test]
    fn a_zone_without_vtimezone_has_the_rules_of_each_occurrences_year() {
        let data = calendar(
            "BEGIN:VEVENT\r\nUID:x\r\nDTSTART;TZID=America/New_York:20050309T120000\r\nDURATION:PT1H\r\nRRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\n",
        );
        let at = |day: &str| {
            let from = js_date_parse(day).unwrap();
            expand(&data, from, from + DAY_MS, &mut Budget::default())
                .unwrap()
                .first()
                .map(|e| e.start.clone())
                .unwrap_or_default()
        };
        assert_eq!(at("2008-03-12"), "2008-03-12T16:00:00.000Z");
        assert_eq!(at("2006-03-15"), "2006-03-15T17:00:00.000Z");
        assert_eq!(at("2026-11-04"), "2026-11-04T17:00:00.000Z");
        assert_eq!(at("2026-10-28"), "2026-10-28T16:00:00.000Z");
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
        let Ok(path) = std::env::var("BREVDUVA_ICAL_CASES") else {
            // straight to stderr: the test harness keeps back what eprintln! writes in a test that passes
            let _ = std::io::Write::write_all(&mut std::io::stderr(), b"skipped: BREVDUVA_ICAL_CASES not set\n");
            return;
        };
        let cases: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (mut same, mut different) = (0, 0);
        for (i, c) in cases.iter().enumerate() {
            let (data, from, to) =
                (c["data"].as_str().unwrap(), c["from"].as_i64().unwrap(), c["to"].as_i64().unwrap());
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
                            println!(
                                "{} vs {} events, first different at {k}\nical.js: {}\nours:    {}",
                                a.len(),
                                b.len(),
                                a.get(k).map(|v| v.to_string()).unwrap_or_default(),
                                b.get(k).map(|v| v.to_string()).unwrap_or_default()
                            );
                        }
                        _ => println!(
                            "ical.js: {}\nours:    {}",
                            c["events"].to_string().chars().take(600).collect::<String>(),
                            ours.to_string().chars().take(600).collect::<String>()
                        ),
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
        s.split("\r\n")
            .filter(|l| !["DTSTAMP:", "LAST-MODIFIED:", "CREATED:", "PRODID:"].iter().any(|p| l.starts_with(p)))
            .collect::<Vec<_>>()
            .join("\r\n")
    }

    fn fields(f: &Value) -> EventFields {
        let s = |k: &str| f[k].as_str().map(str::to_string);
        EventFields {
            title: s("title"),
            start: s("start"),
            end: s("end"),
            all_day: f["allDay"].as_bool(),
            location: s("location"),
            description: s("description"),
            repeat: s("repeat"),
            ..Default::default()
        }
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
        let Ok(path) = std::env::var("BREVDUVA_ICAL_WRITES") else {
            // straight to stderr: the test harness keeps back what eprintln! writes in a test that passes
            let _ = std::io::Write::write_all(&mut std::io::stderr(), b"skipped: BREVDUVA_ICAL_WRITES not set\n");
            return;
        };
        let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (mut same, mut different) = (0, 0);
        for (i, c) in cases.iter().enumerate() {
            let data = c["data"].as_str().unwrap();
            let (op, rid, f) = (&c["op"], c["rid"].as_str().unwrap_or_default(), fields(&c["f"]));
            let text = |s: String| json!(norm(&s));
            let ours = match c["kind"].as_str().unwrap() {
                "new" => {
                    let g = EventFields {
                        start: op["ns"].as_str().map(str::to_string),
                        end: op["ne"].as_str().map(str::to_string),
                        all_day: op["nd"].as_bool(),
                        repeat: op["f"]["repeat"].as_str().map(str::to_string),
                        ..f
                    };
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
                println!(
                    "--- case {i} {} rid {rid:?} f {} occ {}\n{data}\nical.js: {}\nours:    {}",
                    c["kind"], c["f"], c["occ"], c["out"], ours
                );
            }
        }
        println!("{same} the same, {different} different");
        assert_eq!(different, 0);
    }
}

/// Repeat rules written from the custom repeat dialog, series cut in two, .ics files in and out, free/busy answers.
#[cfg(test)]
mod series {
    use super::*;

    fn starts(data: &str, from: &str, days: i64) -> Vec<String> {
        let from = js_date_parse(from).unwrap();
        expand(data, from, from + days * DAY_MS, &mut Budget::default()).unwrap().into_iter().map(|e| e.start).collect()
    }

    fn timed(start: &str, end: &str) -> EventFields {
        EventFields {
            title: Some("Planning".into()),
            start: Some(start.into()),
            end: Some(end.into()),
            ..Default::default()
        }
    }

    #[test]
    fn rules_of_your_own() {
        // every 2nd Tuesday of the month, 3 times
        let f = EventFields {
            rrule: Some("FREQ=MONTHLY;BYDAY=2TU;COUNT=3".into()),
            ..timed("2026-01-13T09:00:00.000Z", "2026-01-13T10:00:00.000Z")
        };
        let data = new_object("r1", &f).unwrap();
        assert!(data.contains("RRULE:FREQ=MONTHLY;COUNT=3;BYDAY=2TU\r\n"), "{data}");
        assert_eq!(
            starts(&data, "2026-01-01T00:00:00Z", 120),
            ["2026-01-13T09:00:00.000Z", "2026-02-10T09:00:00.000Z", "2026-03-10T09:00:00.000Z"]
        );
        let ev = expand(&data, 0, i64::MAX / 4, &mut Budget::default()).unwrap();
        assert_eq!((ev[0].repeat.as_str(), ev[0].rrule.as_str()), ("custom", "FREQ=MONTHLY;COUNT=3;BYDAY=2TU"));

        // the last weekday of the month, until a day: in Stockholm, so the day ends at 22:59:59 UTC in winter
        let f = EventFields {
            time_zone: Some("Europe/Stockholm".into()),
            rrule: Some("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1;UNTIL=20260331".into()),
            ..timed("2026-01-30T08:00:00.000Z", "2026-01-30T09:00:00.000Z")
        };
        let data = new_object("r2", &f).unwrap();
        assert!(
            data.contains("RRULE:FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1;UNTIL=20260331T215959Z\r\n"),
            "{data}"
        );
        assert_eq!(
            starts(&data, "2026-01-01T00:00:00Z", 150),
            ["2026-01-30T08:00:00.000Z", "2026-02-27T08:00:00.000Z", "2026-03-31T07:00:00.000Z"]
        );

        // all day: the end is a date
        let f = EventFields {
            all_day: Some(true),
            rrule: Some("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;UNTIL=20260131".into()),
            ..timed("2026-01-05", "2026-01-06")
        };
        let data = new_object("r3", &f).unwrap();
        assert!(data.contains("RRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;UNTIL=20260131\r\n"), "{data}");
        assert_eq!(starts(&data, "2026-01-01T00:00:00Z", 40), ["2026-01-05", "2026-01-07", "2026-01-19", "2026-01-21"]);

        // changed to a plain one again, and a rule left as it is ("custom")
        let plain =
            update(&data, "", "series", &EventFields { repeat: Some("daily".into()), ..Default::default() }, None)
                .unwrap();
        assert!(plain.contains("RRULE:FREQ=DAILY\r\n") && !plain.contains("BYDAY"));
        let kept = update(
            &data,
            "",
            "series",
            &EventFields { title: Some("x".into()), repeat: Some("custom".into()), ..Default::default() },
            None,
        )
        .unwrap();
        assert!(kept.contains("RRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;UNTIL=20260131\r\n"));

        for bad in [
            "FREQ=MINUTELY",
            "FREQ=DAILY;BYHOUR=9",
            "FREQ=DAILY;COUNT=3;UNTIL=20260101",
            "FREQ=DAILY;COUNT=20000",
            "FREQ=DAILY;UNTIL=20250101",
            "nonsense",
        ] {
            let f = EventFields {
                rrule: Some(bad.into()),
                ..timed("2026-01-05T09:00:00.000Z", "2026-01-05T10:00:00.000Z")
            };
            let e = new_object("x", &f).unwrap_err();
            assert_eq!(e.status, 400, "{bad}: {}", e.message);
        }
    }

    const WEEKLY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//x//EN\r\nBEGIN:VEVENT\r\nUID:w\r\nSUMMARY:Standup\r\nDTSTART:20260105T090000Z\r\nDTEND:20260105T091500Z\r\n\
        RRULE:FREQ=WEEKLY;COUNT=6\r\nEXDATE:20260112T090000Z,20260202T090000Z\r\nORGANIZER:mailto:me@example.org\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:ann@example.org\r\n\
        END:VEVENT\r\nBEGIN:VEVENT\r\nUID:w\r\nRECURRENCE-ID:20260119T090000Z\r\nSUMMARY:Early\r\nDTSTART:20260119T080000Z\r\nDTEND:20260119T081500Z\r\nEND:VEVENT\r\n\
        BEGIN:VEVENT\r\nUID:w\r\nRECURRENCE-ID:20260209T090000Z\r\nSUMMARY:Late\r\nDTSTART:20260209T100000Z\r\nDTEND:20260209T101500Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn this_and_following() {
        let all = starts(WEEKLY, "2026-01-01T00:00:00Z", 60);
        assert_eq!(
            all,
            [
                "2026-01-05T09:00:00.000Z",
                "2026-01-19T08:00:00.000Z",
                "2026-01-26T09:00:00.000Z",
                "2026-02-09T10:00:00.000Z"
            ]
        );
        let s = split(WEEKLY, "2026-01-26T09:00:00Z", "w2").unwrap();
        let before = s.before.unwrap();
        // the old series ends the second before; its own exception and EXDATE stay, the later ones go
        assert!(
            before.contains("RRULE:FREQ=WEEKLY;UNTIL=20260126T085959Z\r\n")
                && before.contains("EXDATE:20260112T090000Z\r\n"),
            "{before}"
        );
        assert!(before.contains("SUMMARY:Early") && !before.contains("SUMMARY:Late") && before.contains("SEQUENCE:1"));
        assert_eq!(
            starts(&before, "2026-01-01T00:00:00Z", 60),
            ["2026-01-05T09:00:00.000Z", "2026-01-19T08:00:00.000Z"]
        );
        // the new one: from that occurrence, with what was left of the count (6 made, 3 of them before)
        let after = &s.after;
        assert!(
            after.contains("UID:w2\r\n")
                && !after.contains("UID:w\r\n")
                && after.contains("RRULE:FREQ=WEEKLY;COUNT=3\r\n"),
            "{after}"
        );
        assert!(
            after.contains("DTSTART:20260126T090000Z\r\n")
                && after.contains("EXDATE:20260202T090000Z\r\n")
                && after.contains("SUMMARY:Late")
        );
        assert!(after.contains("ATTENDEE;PARTSTAT=ACCEPTED:mailto:ann@example.org"));
        assert_eq!(starts(after, "2026-01-01T00:00:00Z", 60), ["2026-01-26T09:00:00.000Z", "2026-02-09T10:00:00.000Z"]);
        // together, the same occurrences as before
        let mut both = starts(&before, "2026-01-01T00:00:00Z", 60);
        both.extend(starts(after, "2026-01-01T00:00:00Z", 60));
        assert_eq!(both, all);

        // changed from there on: the new series moves, the old one doesn't
        let moved = update(
            after,
            "2026-01-26T09:00:00Z",
            "series",
            &timed("2026-01-26T13:00:00.000Z", "2026-01-26T14:00:00.000Z"),
            Some("2026-01-26T09:00:00.000Z"),
        )
        .unwrap();
        assert_eq!(
            starts(&moved, "2026-01-01T00:00:00Z", 60),
            ["2026-01-26T13:00:00.000Z", "2026-02-09T10:00:00.000Z"]
        );

        // from its first occurrence: all of it follows
        let s = split(WEEKLY, "2026-01-05T09:00:00Z", "w3").unwrap();
        assert!(s.before.is_none() && s.after.contains("RRULE:FREQ=WEEKLY;COUNT=6\r\n"));
        assert_eq!(split(WEEKLY, "2026-01-06T09:00:00Z", "w4").unwrap_err().status, 404);
    }

    #[test]
    fn this_and_following_in_a_time_zone_and_all_day() {
        let f = EventFields {
            time_zone: Some("Europe/Stockholm".into()),
            repeat: Some("daily".into()),
            ..timed("2026-03-27T08:00:00.000Z", "2026-03-27T09:00:00.000Z")
        };
        let data = new_object("z", &f).unwrap();
        // 09:00 in Stockholm; summer time from the 29th
        let s = split(&data, "2026-03-30T09:00:00", "z2").unwrap();
        assert!(s.before.as_deref().unwrap().contains("RRULE:FREQ=DAILY;UNTIL=20260330T065959Z\r\n"), "{:?}", s.before);
        assert!(s.after.contains("DTSTART;TZID=Europe/Stockholm:20260330T090000\r\n"), "{}", s.after);
        assert_eq!(
            starts(s.before.as_deref().unwrap(), "2026-03-27T00:00:00Z", 6),
            ["2026-03-27T08:00:00.000Z", "2026-03-28T08:00:00.000Z", "2026-03-29T07:00:00.000Z"]
        );
        assert_eq!(
            starts(&s.after, "2026-03-27T00:00:00Z", 5),
            ["2026-03-30T07:00:00.000Z", "2026-03-31T07:00:00.000Z"]
        );

        let f = EventFields { all_day: Some(true), repeat: Some("weekly".into()), ..timed("2026-01-05", "2026-01-06") };
        let data = new_object("d", &f).unwrap();
        let s = split(&data, "2026-01-19", "d2").unwrap();
        assert!(s.before.as_deref().unwrap().contains("RRULE:FREQ=WEEKLY;UNTIL=20260118\r\n"));
        assert!(s.after.contains("DTSTART;VALUE=DATE:20260119\r\nDTEND;VALUE=DATE:20260120\r\n"), "{}", s.after);
    }

    #[test]
    fn files_in_and_out() {
        let a = new_object(
            "a",
            &EventFields {
                time_zone: Some("Europe/Stockholm".into()),
                ..timed("2026-01-05T09:00:00.000Z", "2026-01-05T10:00:00.000Z")
            },
        )
        .unwrap();
        let b = new_object(
            "b",
            &EventFields {
                time_zone: Some("Europe/Stockholm".into()),
                ..timed("2026-01-06T09:00:00.000Z", "2026-01-06T10:00:00.000Z")
            },
        )
        .unwrap();
        let file = merge(&[a, b, WEEKLY.into(), "not a calendar".into()], "Work");
        assert_eq!(file.matches("BEGIN:VTIMEZONE").count(), 1);
        assert_eq!(file.matches("BEGIN:VEVENT").count(), 5);
        assert!(file.contains("X-WR-CALNAME:Work\r\n"));
        // back in: one object per UID, each with the zone it names, without METHOD
        let mut n = 0;
        let invite = WEEKLY
            .replace("VERSION:2.0\r\n", "VERSION:2.0\r\nMETHOD:REQUEST\r\n")
            .replace("UID:w\r\nSUMMARY:Standup", "SUMMARY:Standup");
        let objs = import_objects(&file, || unreachable!()).unwrap();
        assert_eq!(objs.iter().map(|o| o.0.as_str()).collect::<Vec<_>>(), ["a", "b", "w"]);
        assert!(objs[0].1.contains("BEGIN:VTIMEZONE") && !objs[2].1.contains("BEGIN:VTIMEZONE"));
        assert_eq!(objs[2].1.matches("BEGIN:VEVENT").count(), 3);
        let objs = import_objects(&invite, || {
            n += 1;
            format!("new{n}")
        })
        .unwrap();
        assert_eq!(objs.iter().map(|o| o.0.as_str()).collect::<Vec<_>>(), ["new1", "w"]);
        assert!(!objs[0].1.contains("METHOD") && objs[0].1.contains("UID:new1"));
        assert_eq!(import_objects("hello", String::new).unwrap_err().status, 400);
    }

    /// An imported file names nobody to invite, so a server that sends invitations itself has no one to email.
    #[test]
    fn an_imported_event_invites_nobody() {
        let file = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:spam\r\nDTSTART:20261201T100000Z\r\nSUMMARY:Hi\r\n\
            ORGANIZER;CN=Me:mailto:me@x.org\r\nATTENDEE;RSVP=TRUE:mailto:a@victims.example\r\nX.ATTENDEE:mailto:b@victims.example\r\n\
            grp.Organizer:mailto:me@x.org\r\nBEGIN:VALARM\r\nACTION:EMAIL\r\nTRIGGER:-PT5M\r\nATTENDEE:mailto:c@victims.example\r\nEND:VALARM\r\n\
            END:VEVENT\r\nEND:VCALENDAR\r\n";
        let objs = import_objects(file, String::new).unwrap();
        let o = objs[0].1.to_lowercase();
        assert!(!o.contains("organizer") && !o.contains("attendee") && !o.contains("victims"), "{o}");
        assert!(o.contains("summary:hi") && o.contains("begin:valarm"), "{o}");
        // the file had no DTSTAMP: one is added, as servers that check require it
        assert!(o.contains("\r\ndtstamp:"), "{o}");
        let (org, people) = people(&objs[0].1).unwrap();
        assert!(org.is_empty() && people.is_empty());
    }

    #[test]
    fn free_busy_answers() {
        let fb = "BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nBEGIN:VFREEBUSY\r\nFREEBUSY:20261214T090000Z/20261214T100000Z,20261214T130000Z/PT30M\r\n\
            FREEBUSY;FBTYPE=BUSY-TENTATIVE:20261214T150000Z/20261214T160000Z\r\nFREEBUSY;FBTYPE=FREE:20261214T000000Z/20261215T000000Z\r\nEND:VFREEBUSY\r\nEND:VCALENDAR\r\n";
        let b = busy_times(fb).unwrap();
        let at = |s: &str| js_date_parse(s).unwrap();
        assert_eq!(
            b,
            [
                Busy { start: at("2026-12-14T09:00:00Z"), end: at("2026-12-14T10:00:00Z"), tentative: false },
                Busy { start: at("2026-12-14T13:00:00Z"), end: at("2026-12-14T13:30:00Z"), tentative: false },
                Busy { start: at("2026-12-14T15:00:00Z"), end: at("2026-12-14T16:00:00Z"), tentative: true },
            ]
        );
        // the same with the line endings XML leaves (\n)
        assert_eq!(busy_times(&fb.replace("\r\n", "\n")).unwrap().len(), 3);
        let req = free_busy_request(
            "q",
            "me@example.org",
            &["ann@example.org".into()],
            at("2026-12-14T00:00:00Z"),
            at("2026-12-15T00:00:00Z"),
        );
        assert!(
            req.contains("METHOD:REQUEST\r\n")
                && req.contains("DTSTART:20261214T000000Z\r\nDTEND:20261215T000000Z\r\n")
                && req.contains("ATTENDEE:mailto:ann@example.org\r\n"),
            "{req}"
        );
    }
}

/// What others' calendar data can make expanding and importing do: each attack from the security audit, which hung or
/// crashed before.
#[cfg(test)]
mod limit_tests {
    use super::*;
    use crate::limit_tests::quickly;

    fn object(lines: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:x\r\nSUMMARY:x\r\nDTSTART:20240101T090000Z\r\n{lines}END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    }

    /// Expands an object over 2025, on a 2 MB stack, in at most 20 s.
    fn expand_2025(data: String) -> R<Vec<Occurrence>> {
        quickly(20, move || {
            let (from, to) = (js_date_parse("2025-01-01").unwrap(), js_date_parse("2026-01-01").unwrap());
            let _ = bounds(&data);
            expand(&data, from, to, &mut Budget::default())
        })
    }

    /// An object with one event in the time zone X, described by `parts` copies of a STANDARD part with this rule.
    fn in_zone(parts: usize, start: &str, rule: &str, lines: &str) -> String {
        let part = format!(
            "BEGIN:STANDARD\r\nDTSTART:{start}\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nRRULE:{rule}\r\nEND:STANDARD\r\n"
        );
        object(lines).replace("DTSTART:20240101T090000Z", "DTSTART;TZID=X:20240101T090000").replace(
            "BEGIN:VEVENT",
            &format!("BEGIN:VTIMEZONE\r\nTZID:X\r\n{}END:VTIMEZONE\r\nBEGIN:VEVENT", part.repeat(parts)),
        )
    }
    const COSTLY: &str = "FREQ=MONTHLY;INTERVAL=48;BYDAY=5MO";
    const OCTOBER: &str = "FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10";

    #[test]
    fn one_object_has_one_work_limit_for_all_its_zones_and_rules() {
        quickly(60, || {
            let most = ical::limits::MAX_OBJECT_WORK;
            let work = |data: &str| {
                let root = ical::parse(data).unwrap();
                let z = Zones::of(&root);
                let r = bounds_in(&root, &z);
                (r.is_ok(), z.work().done())
            };
            // the work stops at the limit however many parts the zone has
            for parts in [5, 200] {
                let data = in_zone(parts, "20230201T000000", COSTLY, "");
                let (ok, done) = work(&data);
                assert!(!ok && done > most && done < most + most / 10, "{parts} parts: {done}");
                assert!(too_costly(&data));
                assert_eq!(bounds(&data).unwrap_err().status, 400);
                assert_eq!(crate::invite::ics::moments(&data), (None, None));
                assert!(expand(&data, 0, 1_800_000_000_000, &mut Budget::default()).unwrap().is_empty());
                assert!(split(&data, "2024-01-01T09:00:00", "y").is_err());
            }
            // and however many events with rules of their own there are (a Sunday 29 February comes every 28 years)
            let one = object("RRULE:FREQ=DAILY;BYMONTH=2;BYMONTHDAY=29;BYDAY=SU\r\n");
            assert!(!too_costly(&one));
            let ev = &one[one.find("BEGIN:VEVENT").unwrap()..one.find("END:VCALENDAR").unwrap()];
            assert!(too_costly(&one.replace(ev, &ev.repeat(200))));
            // a zone without any change is worked out once, not at every time read
            let none = in_zone(1, "20230201T000000", "FREQ=NONE", "RRULE:FREQ=DAILY;COUNT=300\r\n");
            assert!(!too_costly(&none));
        });
    }

    #[test]
    fn ordinary_long_series_and_old_time_zones_stay_well_within_the_limit() {
        // zones as Exchange writes them, from 1601, and twenty years of a daily event counted from its start
        let data = in_zone(2, "16010101T030000", OCTOBER, "DURATION:PT1H\r\nRRULE:FREQ=DAILY;COUNT=7300\r\n");
        assert!(!too_costly(&data));
        let (from, to) = (js_date_parse("2043-01-01").unwrap(), js_date_parse("2043-02-01").unwrap());
        let mut b = Budget::default();
        assert_eq!(quickly(20, move || expand(&data, from, to, &mut b)).unwrap().len(), 31);
    }

    #[test]
    fn costly_objects_do_not_hide_the_ordinary_ones_after_them() {
        quickly(60, || {
            // a request that has used up its work
            let mut b = Budget { work: 0, ..Budget::default() };
            let (from, to) = (js_date_parse("2025-01-01").unwrap(), js_date_parse("2025-01-08").unwrap());
            for _ in 0..20 {
                let data = in_zone(5, "20230201T000000", COSTLY, "RRULE:FREQ=DAILY\r\n");
                let root = ical::parse(&data).unwrap();
                let z = b.zones(&root);
                assert!(bounds_in(&root, &z).is_err() && z.work().done() < 2 * SMALL_WORK, "{}", z.work().done());
                assert!(expand(&data, from, to, &mut b).unwrap().is_empty());
            }
            let ordinary = in_zone(2, "16010101T030000", OCTOBER, "RRULE:FREQ=DAILY\r\n");
            assert_eq!(expand(&ordinary, from, to, &mut b).unwrap().len(), 7);
            assert!(bounds_by(&ordinary, &mut b).is_ok());
            // what an object takes is taken from the request's
            let mut b = Budget::default();
            let _ = bounds_by(&in_zone(5, "20230201T000000", COSTLY, ""), &mut b);
            assert!(b.work <= REQUEST_WORK - ical::limits::MAX_OBJECT_WORK);
        });
    }

    #[test]
    fn a_letter_across_byte_7_of_an_attendee_is_no_panic() {
        // the calendar view panicked on this event every time
        let ev = expand_2025(object("DTEND:20240101T100000Z\r\nRRULE:FREQ=DAILY\r\nORGANIZER:abcdef\u{e9}@x\r\nATTENDEE:abcdef\u{e9}@x\r\nATTENDEE:MAILTO:a@x\r\n")).unwrap();
        assert_eq!(ev.len(), 365);
        assert_eq!(strip_mailto("abcdef\u{e9}@x"), "abcdef\u{e9}@x");
        assert_eq!(strip_mailto("MailTo:a@x"), "a@x");
    }

    #[test]
    fn an_interval_that_wraps_the_fast_forward_takes_no_time() {
        // 86,400,000 x INTERVAL wrapped round to 1024, which moved the start by about 9e18 days
        let mut inv: u64 = 84_375; // the inverse of 84375 mod 2^64 (Newton's method), so 86,400,000 x I = 1024
        for _ in 0..6 {
            inv = inv.wrapping_mul(2u64.wrapping_sub(84_375u64.wrapping_mul(inv)));
        }
        let i = inv & ((1 << 54) - 1);
        assert_eq!(86_400_000u64.wrapping_mul(i), 1024);
        let r = expand_2025(object(&format!("DTEND:20240101T100000Z\r\nRRULE:FREQ=DAILY;INTERVAL={i}\r\n")));
        assert!(r.is_err(), "{r:?}");
        // the largest interval read still finds its (single) occurrence in the range
        let r = expand_2025(object(&format!(
            "DTEND:20240101T100000Z\r\nRRULE:FREQ=HOURLY;INTERVAL={}\r\n",
            ical::limits::MAX_INTERVAL
        )));
        assert_eq!(r.unwrap().len(), 1);
    }

    #[test]
    fn huge_rule_values_take_no_time() {
        // each of these made expanding the event spin for hours or years
        for rule in [
            "FREQ=DAILY;INTERVAL=99999999999999999",
            "FREQ=WEEKLY;INTERVAL=99999999999999999",
            "FREQ=SECONDLY;INTERVAL=99999999999999999",
            "FREQ=DAILY;BYHOUR=99999999999999999x",
            "FREQ=DAILY;BYHOUR=99999999999999999e-17",
            "FREQ=MONTHLY;BYMONTHDAY=-99999999999999999e-17",
            "FREQ=YEARLY;BYYEARDAY=99999999999999999x",
            "FREQ=MONTHLY;INTERVAL=48;BYDAY=5MO",
        ] {
            let data = object(&format!("DTEND:20240101T100000Z\r\nRRULE:{rule}\r\n")).replace("20240101T", "20250201T");
            let _ = expand_2025(data);
        }
    }

    #[test]
    fn a_huge_duration_takes_no_time() {
        for d in ["P99999999999999999D", "PT99999999999999999H", "-P99999999999999999W"] {
            assert!(expand_2025(object(&format!("DURATION:{d}\r\nRRULE:FREQ=DAILY\r\n"))).is_err(), "{d}");
        }
    }

    #[test]
    fn a_time_zone_that_changes_every_second_takes_no_time() {
        // an endless time zone, reached through the event's own VTIMEZONE
        let data = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTIMEZONE\r\nTZID:X\r\nBEGIN:STANDARD\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\n\
            DTSTART:19700101T000000\r\nRRULE:FREQ=SECONDLY\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:x\r\nSUMMARY:x\r\n\
            DTSTART;TZID=X:20250301T090000\r\nDTEND;TZID=X:20250301T100000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert_eq!(expand_2025(data.into()).unwrap().len(), 1);
    }

    #[test]
    fn many_series_with_many_changes_stay_within_the_budget() {
        // every series read every changed occurrence again (masters x exceptions)
        let mut data = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n");
        for i in 0..20_000 {
            data.push_str(&format!("BEGIN:VEVENT\r\nUID:s{i}\r\nDTSTART:20250101T090000Z\r\nDTEND:20250101T100000Z\r\nRRULE:FREQ=WEEKLY;COUNT=2\r\nEND:VEVENT\r\n"));
            data.push_str(&format!("BEGIN:VEVENT\r\nUID:o{i}\r\nRECURRENCE-ID:20250108T090000Z\r\nDTSTART:20250108T110000Z\r\nDTEND:20250108T120000Z\r\nEND:VEVENT\r\n"));
        }
        data.push_str("END:VCALENDAR\r\n");
        let t = Instant::now();
        let ev = expand_2025(data).unwrap();
        assert!(t.elapsed() < StdDuration::from_secs(6), "{:?}", t.elapsed());
        assert!(!ev.is_empty());
    }

    #[test]
    fn an_import_of_too_many_events_is_refused_before_the_work() {
        // 200,000 events were grouped by comparing each UID with every one before
        let mut ics = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n");
        for i in 0..200_000 {
            ics.push_str(&format!("BEGIN:VEVENT\r\nUID:u{i}\r\nDTSTART:20250101T090000Z\r\nEND:VEVENT\r\n"));
        }
        ics.push_str("END:VCALENDAR\r\n");
        let e = quickly(20, move || import_objects(&ics, String::new)).unwrap_err();
        assert_eq!(e.status, 400);
        // up to the limit they are imported, each with the zones it names
        let mut ics = String::from(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTIMEZONE\r\nTZID:A\r\nEND:VTIMEZONE\r\nBEGIN:VTIMEZONE\r\nTZID:B\r\nEND:VTIMEZONE\r\n",
        );
        for i in 0..MAX_IMPORT {
            ics.push_str(&format!(
                "BEGIN:VEVENT\r\nUID:u{i}\r\nDTSTART;TZID={}:20250101T090000\r\nEND:VEVENT\r\n",
                if i % 2 == 0 { "B" } else { "A" }
            ));
        }
        ics.push_str("END:VCALENDAR\r\n");
        let objs = quickly(20, move || import_objects(&ics, String::new)).unwrap();
        assert_eq!(objs.len(), MAX_IMPORT);
        assert!(objs[0].1.contains("TZID:B") && !objs[0].1.contains("TZID:A\r\n"));
    }

    /// Every imported event carries the zones it names, so what they come to together has a limit. A full calendar with
    /// zones that have a long history stays inside it.
    #[test]
    fn the_time_zones_copied_into_imported_events_have_a_limit_together() {
        let zone = |id: &str, rules: usize, comment: usize| {
            let mut z = format!("BEGIN:VTIMEZONE\r\nTZID:{id}\r\nCOMMENT:{}\r\n", "c".repeat(comment));
            for y in 0..rules {
                z.push_str(&format!("BEGIN:STANDARD\r\nDTSTART:{:04}1025T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nTZNAME:CET\r\nEND:STANDARD\r\n", 1970 + y));
            }
            z + "END:VTIMEZONE\r\n"
        };
        let file = |zones: &str| {
            let mut ics = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{zones}");
            for i in 0..MAX_IMPORT {
                ics.push_str(&format!("BEGIN:VEVENT\r\nUID:u{i}\r\nDTSTART;TZID=A:20250101T090000\r\nDTEND;TZID=B:20250101T100000\r\nEND:VEVENT\r\n"));
            }
            ics + "END:VCALENDAR\r\n"
        };
        let ordinary = file(&(zone("A", 40, 0) + &zone("B", 40, 0) + &zone("C", 40, 0)));
        let objs = import_objects(&ordinary, String::new).unwrap();
        assert_eq!(objs.len(), MAX_IMPORT);
        assert_eq!(objs[7].1.matches("BEGIN:VTIMEZONE").count(), 2);
        drop(objs);
        for large in [file(&(zone("A", 0, 100_000) + &zone("B", 0, 10))), file(&zone("A", 0, 0).repeat(1000))] {
            let e = import_objects(&large, String::new).unwrap_err();
            assert_eq!((e.status, e.message.contains("time zones")), (400, true), "{e}");
        }
        // so has anything else each event would carry
        let e = import_objects(&file(&format!("CALSCALE:{}\r\n", "x".repeat(100_000))), String::new).unwrap_err();
        assert_eq!(e.status, 400);
        // one event may name a zone that large
        let one = format!(
            "BEGIN:VCALENDAR\r\n{}BEGIN:VEVENT\r\nUID:u\r\nDTSTART;TZID=A:20250101T090000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            zone("A", 0, 100_000)
        );
        assert_eq!(import_objects(&one, String::new).unwrap().len(), 1);
    }
}

/// The repeat rule examples of RFC 5545 (section 3.8.5.3), with the dates the RFC lists.
#[cfg(test)]
mod rfc5545;
