//! VTIMEZONEs for the events written here, from the IANA time zone database (jiff: the system's copy, on Windows one
//! built in). RFC 5545 wants every TZID an object uses described in it, and other apps (and Zones::of) read the zone
//! from there, not from a database of their own.
//!  - a zone that changes twice a year by a fixed rule (most of them) gets a STANDARD and a DAYLIGHT part with a yearly
//!    RRULE: the rules in force in the event's year, from 1970 on, as Apple Calendar, Thunderbird and Outlook write them
//!  - a zone whose changes follow no such rule gets each change, from the year before the event to 25 years after
//!  - a zone without changes gets one STANDARD part

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::{Offset, TimeZone};

use super::time::days_in_month;
use super::{Comp, Prop};

/// Years after the event's that a zone without a yearly rule is written out for.
const SPAN: i16 = 25;

/// One change of a zone's offset.
struct Change {
    at: Timestamp,
    before: Offset,
    after: Offset,
    name: String,
}

/// The zone the database knows by this name.
pub fn zone(tzid: &str) -> Option<TimeZone> {
    if tzid.is_empty() || tzid.len() > 100 {
        return None;
    }
    TimeZone::get(tzid).ok()
}

/// UTC under one of its names: written with Z, no VTIMEZONE needed.
pub fn is_utc(tzid: &str) -> bool {
    matches!(tzid.to_ascii_uppercase().as_str(), "UTC" | "Z" | "GMT" | "ETC/UTC" | "ETC/GMT" | "ETC/UCT" | "UCT" | "ETC/ZULU" | "ZULU" | "ETC/UNIVERSAL" | "UNIVERSAL")
}

fn year_start(year: i16) -> Option<Timestamp> {
    Date::new(year, 1, 1).ok()?.to_zoned(TimeZone::UTC).ok().map(|z| z.timestamp())
}

fn changes(tz: &TimeZone, from: i16, to: i16) -> Vec<Change> {
    let (Some(start), Some(end)) = (year_start(from), year_start(to)) else { return Vec::new() };
    tz.following(start)
        .take_while(|t| t.timestamp() < end)
        .take(1000)
        .map(|t| {
            let at = t.timestamp();
            let before = tz.to_offset(at.checked_sub(jiff::SignedDuration::from_secs(1)).unwrap_or(at));
            Change { at, before, after: t.offset(), name: t.abbreviation().to_string() }
        })
        .filter(|c| c.before != c.after)
        .collect()
}

/// +HHMM (+HHMMSS when there are seconds).
fn offset_text(o: Offset) -> String {
    let s = o.seconds();
    let (sign, a) = (if s < 0 { '-' } else { '+' }, s.unsigned_abs());
    if a % 60 == 0 { format!("{sign}{:02}{:02}", a / 3600, a / 60 % 60) } else { format!("{sign}{:02}{:02}{:02}", a / 3600, a / 60 % 60, a % 60) }
}

const DAYS: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];

/// The day of the month of the `nth` (-1: last) `weekday` (0 Sunday) of a month.
fn nth_day(year: i16, month: i8, nth: i8, weekday: i8) -> i8 {
    let first = Date::new(year, month, 1).map(|d| d.weekday().to_sunday_zero_offset()).unwrap_or(0);
    let dim = days_in_month(month as i64, year as i64) as i8;
    let first_match = 1 + (weekday - first).rem_euclid(7);
    if nth > 0 {
        first_match + 7 * (nth - 1)
    } else {
        let mut d = first_match;
        while d + 7 <= dim {
            d += 7;
        }
        d
    }
}

/// A yearly rule for a change: month, nth (or -1, last) weekday, at a wall-clock time (in the offset before it).
#[derive(Clone, Copy, PartialEq, Debug)]
struct Rule {
    month: i8,
    nth: i8,
    weekday: i8,
    hour: i8,
    minute: i8,
    second: i8,
}

impl Rule {
    fn matches(&self, c: &Change) -> bool {
        let t = c.before.to_datetime(c.at);
        t.month() == self.month && t.day() == nth_day(t.year(), self.month, self.nth, self.weekday) && (t.hour(), t.minute(), t.second()) == (self.hour, self.minute, self.second)
    }
}

/// The rule each change of the list at `k`, `k + 2`, ... follows, if there is one.
fn rule_for(list: &[Change], k: usize) -> Option<Rule> {
    let c = &list[k];
    let t = c.before.to_datetime(c.at);
    let (day, dim) = (t.day(), days_in_month(t.month() as i64, t.year() as i64) as i8);
    let mut tries = Vec::new();
    if day + 7 > dim {
        tries.push(-1);
    }
    if day <= 28 {
        tries.push((day - 1) / 7 + 1);
    }
    let weekday = t.weekday().to_sunday_zero_offset();
    tries.into_iter().map(|nth| Rule { month: t.month(), nth, weekday, hour: t.hour(), minute: t.minute(), second: t.second() }).find(|r| {
        list.iter().skip(k).step_by(2).all(|x| r.matches(x) && x.before == c.before && x.after == c.after)
    })
}

/// DTSTART of a STANDARD or DAYLIGHT part: a floating local time.
fn local(year: i16, month: i8, day: i8, h: i8, m: i8, s: i8) -> String {
    format!("{year:04}{month:02}{day:02}T{h:02}{m:02}{s:02}")
}

fn part(daylight: bool, from: Offset, to: Offset, name: &str, start: String) -> Comp {
    let mut c = Comp::new(if daylight { "daylight" } else { "standard" });
    c.props.push(Prop::new("tzoffsetfrom", offset_text(from)));
    c.props.push(Prop::new("tzoffsetto", offset_text(to)));
    if !name.is_empty() && !name.starts_with(['+', '-']) {
        c.props.push(Prop::new("tzname", super::escape(name)));
    }
    c.props.push(Prop::new("dtstart", start));
    c
}

/// A VTIMEZONE for `tzid` as the zone is in `year`; None for a zone the database doesn't know (or UTC, which needs none).
pub fn vtimezone(tzid: &str, year: i64) -> Option<Comp> {
    if is_utc(tzid) {
        return None;
    }
    let tz = zone(tzid)?;
    let year = year.clamp(1971, 9000) as i16;
    let mut out = Comp::new("vtimezone");
    out.props.push(Prop::new("tzid", super::escape(tzid)));
    // the rules of the event's year, checked over the next few years
    let list = changes(&tz, year, year + 6);
    if list.is_empty() {
        let at = year_start(year)?;
        let info = tz.to_offset_info(at);
        out.comps.push(part(false, info.offset(), info.offset(), info.abbreviation(), local(1970, 1, 1, 0, 0, 0)));
        return Some(out);
    }
    if list.len() == 12
        && let (Some(a), Some(b)) = (rule_for(&list, 0), rule_for(&list, 1))
    {
        for (r, c) in [(a, &list[0]), (b, &list[1])] {
            let mut p = part(c.after.seconds() > c.before.seconds(), c.before, c.after, &c.name, local(1970, r.month, nth_day(1970, r.month, r.nth, r.weekday), r.hour, r.minute, r.second));
            p.props.push(Prop::new("rrule", format!("FREQ=YEARLY;BYMONTH={};BYDAY={}{}", r.month, r.nth, DAYS[r.weekday as usize])));
            out.comps.push(p);
        }
        return Some(out);
    }
    // no yearly rule: the offset before the first change since 1970, then every change over the years the event needs
    let list = changes(&tz, year - 1, year.saturating_add(SPAN));
    let first = &list[0];
    out.comps.push(part(false, first.before, first.before, "", local(1970, 1, 1, 0, 0, 0)));
    for c in &list {
        let t = c.before.to_datetime(c.at);
        out.comps.push(part(c.after.seconds() > c.before.seconds(), c.before, c.after, &c.name, local(t.year(), t.month(), t.day(), t.hour(), t.minute(), t.second())));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ical::{Time, Tz, Zone, parse};
    use std::rc::Rc;

    fn read(tzid: &str, year: i64) -> Rc<Tz> {
        let c = vtimezone(tzid, year).unwrap();
        let text = format!("BEGIN:VCALENDAR\r\n{}\r\nEND:VCALENDAR", c.to_ics());
        let root = parse(&text).unwrap();
        Rc::new(Tz::new(tzid, root.comps[0].clone()))
    }

    #[test]
    fn yearly_rules() {
        let c = vtimezone("Europe/Stockholm", 2026).unwrap().to_ics();
        assert!(c.contains("BEGIN:DAYLIGHT\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nTZNAME:CEST\r\nDTSTART:19700329T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\n"), "{c}");
        assert!(c.contains("TZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nTZNAME:CET\r\nDTSTART:19701025T030000\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\n"), "{c}");
        let ny = vtimezone("America/New_York", 2026).unwrap().to_ics();
        assert!(ny.contains("RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU") && ny.contains("RRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU"), "{ny}");
        // offsets as the database has them, read back the way events are
        for (tzid, y, m, d, h, want) in [("Europe/Stockholm", 2027, 3, 28, 1, 3600), ("Europe/Stockholm", 2027, 3, 28, 4, 7200), ("America/New_York", 2026, 7, 1, 12, -14400), ("Australia/Sydney", 2026, 1, 10, 12, 39600), ("Australia/Sydney", 2026, 7, 10, 12, 36000)] {
            let tz = read(tzid, 2026);
            assert_eq!(Time::new(y, m, d, h, 0, 0, false, Zone::Tz(tz)).utc_offset(), want, "{tzid} {y}-{m}-{d} {h}h");
        }
    }

    #[test]
    fn other_zones() {
        // no changes
        let t = vtimezone("Asia/Tokyo", 2026).unwrap().to_ics();
        assert!(t.contains("TZOFFSETFROM:+0900\r\nTZOFFSETTO:+0900\r\n") && !t.contains("RRULE"), "{t}");
        assert_eq!(Time::new(2030, 5, 1, 9, 0, 0, false, Zone::Tz(read("Asia/Tokyo", 2026))).utc_offset(), 32400);
        assert!(vtimezone("UTC", 2026).is_none() && vtimezone("Not/AZone", 2026).is_none());
        // whatever the zone, what is read back is what the database says, for years on
        for tzid in ["Europe/Dublin", "America/Santiago", "Asia/Tehran", "Africa/Casablanca", "Asia/Jerusalem", "Pacific/Auckland", "America/Sao_Paulo"] {
            let Some(tz) = zone(tzid) else { continue };
            let ours = read(tzid, 2026);
            for (m, d) in [(1, 15), (4, 15), (7, 15), (10, 15), (12, 31)] {
                for y in [2026, 2028] {
                    let want = Date::new(y, m, d).unwrap().at(12, 0, 0, 0).to_zoned(tz.clone()).unwrap().offset().seconds() as i64;
                    assert_eq!(Time::new(y as i64, m as i64, d as i64, 12, 0, 0, false, Zone::Tz(ours.clone())).utc_offset(), want, "{tzid} {y}-{m}-{d}");
                }
            }
        }
    }
}
