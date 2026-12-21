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

/// Windows time zone names (as Exchange and Outlook write them in TZID) and the IANA zone each stands for: the
/// Unicode CLDR windowsZones table, its "001" (main) territory. Where the database has renamed a zone the new name is
/// tried first, then the old one.
const WINDOWS_ZONES: &[(&str, &str)] = &[
    ("Dateline Standard Time", "Etc/GMT+12"),
    ("UTC-11", "Etc/GMT+11"),
    ("Aleutian Standard Time", "America/Adak"),
    ("Hawaiian Standard Time", "Pacific/Honolulu"),
    ("Marquesas Standard Time", "Pacific/Marquesas"),
    ("Alaskan Standard Time", "America/Anchorage"),
    ("UTC-09", "Etc/GMT+9"),
    ("Pacific Standard Time (Mexico)", "America/Tijuana"),
    ("UTC-08", "Etc/GMT+8"),
    ("Pacific Standard Time", "America/Los_Angeles"),
    ("US Mountain Standard Time", "America/Phoenix"),
    ("Mountain Standard Time (Mexico)", "America/Mazatlan"),
    ("Mountain Standard Time", "America/Denver"),
    ("Yukon Standard Time", "America/Whitehorse"),
    ("Central America Standard Time", "America/Guatemala"),
    ("Central Standard Time", "America/Chicago"),
    ("Easter Island Standard Time", "Pacific/Easter"),
    ("Central Standard Time (Mexico)", "America/Mexico_City"),
    ("Mexico Standard Time", "America/Mexico_City"),
    ("Mexico Standard Time 2", "America/Chihuahua"),
    ("Canada Central Standard Time", "America/Regina"),
    ("SA Pacific Standard Time", "America/Bogota"),
    ("Eastern Standard Time (Mexico)", "America/Cancun"),
    ("Eastern Standard Time", "America/New_York"),
    ("Haiti Standard Time", "America/Port-au-Prince"),
    ("Cuba Standard Time", "America/Havana"),
    ("US Eastern Standard Time", "America/Indiana/Indianapolis America/Indianapolis"),
    ("Turks And Caicos Standard Time", "America/Grand_Turk"),
    ("Paraguay Standard Time", "America/Asuncion"),
    ("Atlantic Standard Time", "America/Halifax"),
    ("Venezuela Standard Time", "America/Caracas"),
    ("Central Brazilian Standard Time", "America/Cuiaba"),
    ("SA Western Standard Time", "America/La_Paz"),
    ("Pacific SA Standard Time", "America/Santiago"),
    ("Newfoundland Standard Time", "America/St_Johns"),
    ("Tocantins Standard Time", "America/Araguaina"),
    ("E. South America Standard Time", "America/Sao_Paulo"),
    ("SA Eastern Standard Time", "America/Cayenne"),
    ("Argentina Standard Time", "America/Argentina/Buenos_Aires America/Buenos_Aires"),
    ("Greenland Standard Time", "America/Nuuk America/Godthab"),
    ("Montevideo Standard Time", "America/Montevideo"),
    ("Magallanes Standard Time", "America/Punta_Arenas"),
    ("Saint Pierre Standard Time", "America/Miquelon"),
    ("Bahia Standard Time", "America/Bahia"),
    ("UTC-02", "Etc/GMT+2"),
    ("Mid-Atlantic Standard Time", "Etc/GMT+2"),
    ("Azores Standard Time", "Atlantic/Azores"),
    ("Cape Verde Standard Time", "Atlantic/Cape_Verde"),
    ("GMT Standard Time", "Europe/London"),
    ("Greenwich Standard Time", "Atlantic/Reykjavik"),
    ("Sao Tome Standard Time", "Africa/Sao_Tome"),
    ("Morocco Standard Time", "Africa/Casablanca"),
    ("W. Europe Standard Time", "Europe/Berlin"),
    ("Central Europe Standard Time", "Europe/Budapest"),
    ("Romance Standard Time", "Europe/Paris"),
    ("Central European Standard Time", "Europe/Warsaw"),
    ("W. Central Africa Standard Time", "Africa/Lagos"),
    ("Jordan Standard Time", "Asia/Amman"),
    ("GTB Standard Time", "Europe/Bucharest"),
    ("Middle East Standard Time", "Asia/Beirut"),
    ("Egypt Standard Time", "Africa/Cairo"),
    ("E. Europe Standard Time", "Europe/Chisinau"),
    ("Syria Standard Time", "Asia/Damascus"),
    ("West Bank Standard Time", "Asia/Hebron"),
    ("South Africa Standard Time", "Africa/Johannesburg"),
    ("FLE Standard Time", "Europe/Kyiv Europe/Kiev"),
    ("Israel Standard Time", "Asia/Jerusalem"),
    ("South Sudan Standard Time", "Africa/Juba"),
    ("Kaliningrad Standard Time", "Europe/Kaliningrad"),
    ("Sudan Standard Time", "Africa/Khartoum"),
    ("Libya Standard Time", "Africa/Tripoli"),
    ("Namibia Standard Time", "Africa/Windhoek"),
    ("Arabic Standard Time", "Asia/Baghdad"),
    ("Turkey Standard Time", "Europe/Istanbul"),
    ("Arab Standard Time", "Asia/Riyadh"),
    ("Belarus Standard Time", "Europe/Minsk"),
    ("Russian Standard Time", "Europe/Moscow"),
    ("E. Africa Standard Time", "Africa/Nairobi"),
    ("Volgograd Standard Time", "Europe/Volgograd"),
    ("Iran Standard Time", "Asia/Tehran"),
    ("Arabian Standard Time", "Asia/Dubai"),
    ("Astrakhan Standard Time", "Europe/Astrakhan"),
    ("Azerbaijan Standard Time", "Asia/Baku"),
    ("Russia Time Zone 3", "Europe/Samara"),
    ("Mauritius Standard Time", "Indian/Mauritius"),
    ("Saratov Standard Time", "Europe/Saratov"),
    ("Georgian Standard Time", "Asia/Tbilisi"),
    ("Caucasus Standard Time", "Asia/Yerevan"),
    ("Armenian Standard Time", "Asia/Yerevan"),
    ("Afghanistan Standard Time", "Asia/Kabul"),
    ("West Asia Standard Time", "Asia/Tashkent"),
    ("Qyzylorda Standard Time", "Asia/Qyzylorda"),
    ("Ekaterinburg Standard Time", "Asia/Yekaterinburg"),
    ("Pakistan Standard Time", "Asia/Karachi"),
    ("India Standard Time", "Asia/Kolkata Asia/Calcutta"),
    ("Sri Lanka Standard Time", "Asia/Colombo"),
    ("Nepal Standard Time", "Asia/Kathmandu Asia/Katmandu"),
    ("Central Asia Standard Time", "Asia/Bishkek"),
    ("Bangladesh Standard Time", "Asia/Dhaka"),
    ("Omsk Standard Time", "Asia/Omsk"),
    ("Myanmar Standard Time", "Asia/Yangon Asia/Rangoon"),
    ("SE Asia Standard Time", "Asia/Bangkok"),
    ("Altai Standard Time", "Asia/Barnaul"),
    ("W. Mongolia Standard Time", "Asia/Hovd"),
    ("North Asia Standard Time", "Asia/Krasnoyarsk"),
    ("N. Central Asia Standard Time", "Asia/Novosibirsk"),
    ("Tomsk Standard Time", "Asia/Tomsk"),
    ("China Standard Time", "Asia/Shanghai"),
    ("North Asia East Standard Time", "Asia/Irkutsk"),
    ("Singapore Standard Time", "Asia/Singapore"),
    ("W. Australia Standard Time", "Australia/Perth"),
    ("Taipei Standard Time", "Asia/Taipei"),
    ("Ulaanbaatar Standard Time", "Asia/Ulaanbaatar"),
    ("Aus Central W. Standard Time", "Australia/Eucla"),
    ("Transbaikal Standard Time", "Asia/Chita"),
    ("Tokyo Standard Time", "Asia/Tokyo"),
    ("North Korea Standard Time", "Asia/Pyongyang"),
    ("Korea Standard Time", "Asia/Seoul"),
    ("Yakutsk Standard Time", "Asia/Yakutsk"),
    ("Cen. Australia Standard Time", "Australia/Adelaide"),
    ("AUS Central Standard Time", "Australia/Darwin"),
    ("E. Australia Standard Time", "Australia/Brisbane"),
    ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("West Pacific Standard Time", "Pacific/Port_Moresby"),
    ("Tasmania Standard Time", "Australia/Hobart"),
    ("Vladivostok Standard Time", "Asia/Vladivostok"),
    ("Lord Howe Standard Time", "Australia/Lord_Howe"),
    ("Bougainville Standard Time", "Pacific/Bougainville"),
    ("Russia Time Zone 10", "Asia/Srednekolymsk"),
    ("Magadan Standard Time", "Asia/Magadan"),
    ("Norfolk Standard Time", "Pacific/Norfolk"),
    ("Sakhalin Standard Time", "Asia/Sakhalin"),
    ("Central Pacific Standard Time", "Pacific/Guadalcanal"),
    ("Russia Time Zone 11", "Asia/Kamchatka"),
    ("Kamchatka Standard Time", "Asia/Kamchatka"),
    ("New Zealand Standard Time", "Pacific/Auckland"),
    ("UTC+12", "Etc/GMT-12"),
    ("Fiji Standard Time", "Pacific/Fiji"),
    ("Chatham Islands Standard Time", "Pacific/Chatham"),
    ("UTC+13", "Etc/GMT-13"),
    ("Tonga Standard Time", "Pacific/Tongatapu"),
    ("Samoa Standard Time", "Pacific/Apia"),
    ("Line Islands Standard Time", "Pacific/Kiritimati"),
];

/// The database's name for a TZID an object uses without describing it (no VTIMEZONE, against RFC 5545 §3.2.19, as
/// some senders and servers do): an IANA name as it is, a Windows name (Exchange, Outlook) through [`WINDOWS_ZONES`],
/// or an IANA name behind a prefix of the kind older Thunderbird and other apps write
/// (`/mozilla.org/20050126_1/Europe/Berlin`). None for anything else.
pub fn known_zone(tzid: &str) -> Option<String> {
    let id = tzid.trim().trim_matches('"').trim();
    if id.is_empty() || id.len() > 100 || is_utc(id) {
        return None;
    }
    let first_known = |names: &str| names.split(' ').find(|n| zone(n).is_some()).map(str::to_string);
    if let Some((_, names)) = WINDOWS_ZONES.iter().find(|(w, _)| w.eq_ignore_ascii_case(id)) {
        return first_known(names);
    }
    // an IANA name: a bare one ("EST5EDT") is only taken with a slash, so a word like "Local" is no zone by accident
    if id.contains('/') && !id.starts_with('/') && zone(id).is_some() {
        return Some(id.to_string());
    }
    // a prefix in front: the last two (or three, America/Argentina/...) parts
    let parts: Vec<&str> = id.split('/').filter(|p| !p.is_empty()).collect();
    [3, 2]
        .into_iter()
        .filter(|n| parts.len() >= *n)
        .map(|n| parts[parts.len() - n..].join("/"))
        .find(|tail| zone(tail).is_some())
}

/// UTC under one of its names: written with Z, no VTIMEZONE needed.
pub fn is_utc(tzid: &str) -> bool {
    matches!(
        tzid.to_ascii_uppercase().as_str(),
        "UTC"
            | "Z"
            | "GMT"
            | "ETC/UTC"
            | "ETC/GMT"
            | "ETC/UCT"
            | "UCT"
            | "ETC/ZULU"
            | "ZULU"
            | "ETC/UNIVERSAL"
            | "UNIVERSAL"
    )
}

fn year_start(year: i16) -> Option<Timestamp> {
    Date::new(year, 1, 1).ok()?.to_zoned_datetime(TimeZone::UTC).ok().map(|z| z.timestamp())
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
    if a % 60 == 0 {
        format!("{sign}{:02}{:02}", a / 3600, a / 60 % 60)
    } else {
        format!("{sign}{:02}{:02}{:02}", a / 3600, a / 60 % 60, a % 60)
    }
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
        t.month() == self.month
            && t.day() == nth_day(t.year(), self.month, self.nth, self.weekday)
            && (t.hour(), t.minute(), t.second()) == (self.hour, self.minute, self.second)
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
    tries
        .into_iter()
        .map(|nth| Rule { month: t.month(), nth, weekday, hour: t.hour(), minute: t.minute(), second: t.second() })
        .find(|r| list.iter().skip(k).step_by(2).all(|x| r.matches(x) && x.before == c.before && x.after == c.after))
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
            let mut p = part(
                c.after.seconds() > c.before.seconds(),
                c.before,
                c.after,
                &c.name,
                local(1970, r.month, nth_day(1970, r.month, r.nth, r.weekday), r.hour, r.minute, r.second),
            );
            p.props.push(Prop::new(
                "rrule",
                format!("FREQ=YEARLY;BYMONTH={};BYDAY={}{}", r.month, r.nth, DAYS[r.weekday as usize]),
            ));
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
        out.comps.push(part(
            c.after.seconds() > c.before.seconds(),
            c.before,
            c.after,
            &c.name,
            local(t.year(), t.month(), t.day(), t.hour(), t.minute(), t.second()),
        ));
    }
    Some(out)
}

/// A year by which every zone has settled on the rules it keeps: the database lists no change of rules after it.
const SETTLED: i16 = 2040;

/// A VTIMEZONE for reading times in `tzid` from `year` on, when an object names the zone without describing it: like
/// [`vtimezone`], but when the zone's rules change after `year` (the US moved its dates in 2007), each change is
/// written out until the rules in force today take over, so a series from 2005 is read with the right offsets in 2026.
pub fn history(tzid: &str, year: i64) -> Option<Comp> {
    let tz = zone(tzid)?;
    let y = year.clamp(1971, 9000) as i16;
    if y >= SETTLED || is_utc(tzid) {
        return vtimezone(tzid, year);
    }
    // the rules in force from SETTLED on, and the first year from which every year follows them
    let last = changes(&tz, SETTLED, SETTLED + 6);
    let rules = if last.len() == 12 { rule_for(&last, 0).zip(rule_for(&last, 1)) } else { None };
    let follows = |from: i16| {
        let list = changes(&tz, from, from + 1);
        match rules {
            Some((a, b)) => {
                list.len() == 2
                    && list
                        .iter()
                        .zip([(a, &last[0]), (b, &last[1])])
                        .all(|(c, (r, l))| r.matches(c) && c.before == l.before && c.after == l.after)
            }
            None => last.is_empty() && list.is_empty(),
        }
    };
    if last.len() != 12 && !last.is_empty() {
        return vtimezone(tzid, year);
    }
    let mut start = SETTLED;
    while start > y && follows(start - 1) {
        start -= 1;
    }
    if start == y {
        return vtimezone(tzid, year);
    }
    let list = changes(&tz, y - 1, start);
    let mut out = Comp::new("vtimezone");
    out.props.push(Prop::new("tzid", super::escape(tzid)));
    let first = list.first().map_or_else(|| tz.to_offset(year_start(y).unwrap_or_default()), |c| c.before);
    out.comps.push(part(false, first, first, "", local(1970, 1, 1, 0, 0, 0)));
    for c in &list {
        let t = c.before.to_datetime(c.at);
        out.comps.push(part(
            c.after.seconds() > c.before.seconds(),
            c.before,
            c.after,
            &c.name,
            local(t.year(), t.month(), t.day(), t.hour(), t.minute(), t.second()),
        ));
    }
    // then today's rules, from the year they took over
    if let Some((a, b)) = rules {
        for (r, c) in [(a, &last[0]), (b, &last[1])] {
            let mut p = part(
                c.after.seconds() > c.before.seconds(),
                c.before,
                c.after,
                &c.name,
                local(start, r.month, nth_day(start, r.month, r.nth, r.weekday), r.hour, r.minute, r.second),
            );
            p.props.push(Prop::new(
                "rrule",
                format!("FREQ=YEARLY;BYMONTH={};BYDAY={}{}", r.month, r.nth, DAYS[r.weekday as usize]),
            ));
            out.comps.push(p);
        }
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
        assert!(
            ny.contains("RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU")
                && ny.contains("RRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU"),
            "{ny}"
        );
        // offsets as the database has them, read back the way events are
        for (tzid, y, m, d, h, want) in [
            ("Europe/Stockholm", 2027, 3, 28, 1, 3600),
            ("Europe/Stockholm", 2027, 3, 28, 4, 7200),
            ("America/New_York", 2026, 7, 1, 12, -14400),
            ("Australia/Sydney", 2026, 1, 10, 12, 39600),
            ("Australia/Sydney", 2026, 7, 10, 12, 36000),
        ] {
            let tz = read(tzid, 2026);
            assert_eq!(Time::new(y, m, d, h, 0, 0, false, Zone::Tz(tz)).utc_offset(), want, "{tzid} {y}-{m}-{d} {h}h");
        }
    }

    /// Every Windows name leads to a zone the database knows.
    #[test]
    fn windows_names() {
        for (w, _) in WINDOWS_ZONES {
            assert!(known_zone(w).is_some(), "{w}");
        }
        assert_eq!(known_zone("W. Europe Standard Time").as_deref(), Some("Europe/Berlin"));
        assert_eq!(
            known_zone("/citadel.org/20190914_1/America/Argentina/Buenos_Aires").as_deref(),
            Some("America/Argentina/Buenos_Aires")
        );
        assert_eq!(known_zone("UTC"), None);
        assert_eq!(known_zone("(UTC+01:00) Amsterdam, Berlin"), None);
    }

    #[test]
    fn other_zones() {
        // no changes
        let t = vtimezone("Asia/Tokyo", 2026).unwrap().to_ics();
        assert!(t.contains("TZOFFSETFROM:+0900\r\nTZOFFSETTO:+0900\r\n") && !t.contains("RRULE"), "{t}");
        assert_eq!(Time::new(2030, 5, 1, 9, 0, 0, false, Zone::Tz(read("Asia/Tokyo", 2026))).utc_offset(), 32400);
        assert!(vtimezone("UTC", 2026).is_none() && vtimezone("Not/AZone", 2026).is_none());
        // whatever the zone, what is read back is what the database says, for years on
        for tzid in [
            "Europe/Dublin",
            "America/Santiago",
            "Asia/Tehran",
            "Africa/Casablanca",
            "Asia/Jerusalem",
            "Pacific/Auckland",
            "America/Sao_Paulo",
        ] {
            let Some(tz) = zone(tzid) else { continue };
            let ours = read(tzid, 2026);
            for (m, d) in [(1, 15), (4, 15), (7, 15), (10, 15), (12, 31)] {
                for y in [2026, 2028] {
                    let want = Date::new(y, m, d)
                        .unwrap()
                        .at(12, 0, 0, 0)
                        .to_zoned_datetime(tz.clone())
                        .unwrap()
                        .offset()
                        .seconds() as i64;
                    assert_eq!(
                        Time::new(y as i64, m as i64, d as i64, 12, 0, 0, false, Zone::Tz(ours.clone())).utc_offset(),
                        want,
                        "{tzid} {y}-{m}-{d}"
                    );
                }
            }
        }
    }

    /// A zone named from 2005 on, read in later years: each year with the rules then in force (the US moved its dates
    /// in 2007, and a zone left DST behind in between).
    #[test]
    fn rules_that_changed_after_the_events_year() {
        let at = |tzid: &str, from: i64, y: i64, m: i64, d: i64| {
            let c = history(tzid, from).unwrap();
            let text = format!("BEGIN:VCALENDAR\r\n{}\r\nEND:VCALENDAR", c.to_ics());
            let tz = Rc::new(Tz::new(tzid, parse(&text).unwrap().comps[0].clone()));
            Time::new(y, m, d, 12, 0, 0, false, Zone::Tz(tz)).utc_offset()
        };
        // 2008-03-12: daylight time under the 2007 rules (second Sunday of March), standard time before them
        assert_eq!(at("America/New_York", 2005, 2008, 3, 12), -14400);
        assert_eq!(at("America/New_York", 2005, 2006, 3, 15), -18000);
        assert_eq!(at("America/New_York", 2005, 2005, 4, 15), -14400);
        assert_eq!(at("America/New_York", 2005, 2026, 11, 3), -18000);
        assert_eq!(at("America/New_York", 2005, 2026, 10, 30), -14400);
        // a zone in the database whose DST ended (Turkey, 2016), and one whose rules have held since 1996
        for (tzid, from) in [
            ("Europe/Istanbul", 2010),
            ("America/Sao_Paulo", 2015),
            ("Europe/Stockholm", 2005),
            ("America/New_York", 2026),
        ] {
            let Some(tz) = zone(tzid) else { continue };
            for y in [from, from + 3, from + 10, 2030] {
                for (m, d) in [(1, 15), (3, 20), (4, 15), (7, 15), (10, 30), (11, 3)] {
                    let want = Date::new(y as i16, m, d)
                        .unwrap()
                        .at(12, 0, 0, 0)
                        .to_zoned_datetime(tz.clone())
                        .unwrap()
                        .offset()
                        .seconds() as i64;
                    assert_eq!(at(tzid, from, y, m as i64, d as i64), want, "{tzid} from {from}: {y}-{m}-{d}");
                }
            }
        }
        // the zone of a year whose rules are today's is written as it always was
        assert_eq!(
            history("Europe/Stockholm", 2026).unwrap().to_ics(),
            vtimezone("Europe/Stockholm", 2026).unwrap().to_ics()
        );
    }
}
