//! Just enough iCalendar (RFC 5545 / iTIP RFC 5546) to read invitations and turn them into calendar entries (NCMail's
//! calendar/ics.ts). Line by line on purpose: an invitation is stored as the sender wrote it, less what mustn't be kept.

use std::collections::HashSet;

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Person {
    pub email: String,
    pub name: String,
    pub partstat: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IcsEvent {
    pub uid: String,
    pub sequence: i64,
    pub recurrence_id: String,
    pub summary: String,
    pub start: String,
    pub end: String,
    pub all_day: bool,
    pub location: String,
    pub description: String,
    pub status: String,
    pub organizer: Option<Person>,
    pub attendees: Vec<Person>,
    /// Every organizer address the event names in any form, a group-prefixed one (`X.ORGANIZER`) included: a calendar
    /// server may read such a line as the organizer, so "you organized this" must look at all of them.
    #[serde(skip)]
    pub organizers: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ParsedIcs {
    pub method: String,
    pub events: Vec<IcsEvent>,
}

/// The lines, unfolded, without empty ones. A carriage return on its own counts as a line break too: a calendar server
/// may read it as one, so a line is only ever what the server would see as a line (nothing can hide behind a CR).
pub(crate) fn lines(t: &str) -> Vec<String> {
    let t = t.replace("\r\n", "\n").replace('\r', "\n");
    let mut unfolded = String::with_capacity(t.len());
    let b: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < b.len() {
        // a line break followed by a space or tab: a folded line goes on
        if b[i] == '\n' && matches!(b.get(i + 1), Some(' ') | Some('\t')) {
            i += 2;
            continue;
        }
        unfolded.push(b[i]);
        i += 1;
    }
    unfolded.split('\n').filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// \n (either case) is a line break, then \, \; and \\ the character itself; in this order, as NCMail does it.
fn unescape_text(s: &str) -> String {
    let mut a = String::with_capacity(s.len());
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        if c[i] == '\\' && matches!(c.get(i + 1), Some('n') | Some('N')) {
            a.push('\n');
            i += 2;
        } else {
            a.push(c[i]);
            i += 1;
        }
    }
    let c: Vec<char> = a.chars().collect();
    let mut out = String::with_capacity(a.len());
    let mut i = 0;
    while i < c.len() {
        if c[i] == '\\' && matches!(c.get(i + 1), Some(',') | Some(';') | Some('\\')) {
            out.push(c[i + 1]);
            i += 2;
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

/// JS's String.slice on characters, negative ends counting from the end.
pub(crate) fn slice(s: &str, from: i64, to: Option<i64>) -> String {
    let c: Vec<char> = s.chars().collect();
    let n = c.len() as i64;
    let at = |x: i64| if x < 0 { (n + x).max(0) } else { x.min(n) } as usize;
    let (a, b) = (at(from), to.map(at).unwrap_or(n as usize));
    if a >= b { String::new() } else { c[a..b].iter().collect() }
}

/// JS's indexOf on characters.
pub(crate) fn index_of(s: &str, needle: &str) -> i64 {
    match s.find(needle) {
        Some(b) => s[..b].chars().count() as i64,
        None => -1,
    }
}

pub(crate) struct Line {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub value: String,
    /// The name had a group in front (`X.ATTACH`): `name` is without it.
    pub grouped: bool,
    /// The line has a value (a colon outside quotes).
    pub has_value: bool,
}

impl Line {
    /// A plain property line: no group, a name of letters, digits and dashes only, and a value. Anything else is read
    /// differently by different calendar servers, so an invitation keeps none of it.
    pub(crate) fn clean(&self) -> bool {
        !self.grouped
            && self.has_value
            && !self.name.is_empty()
            && self.name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }

    pub(crate) fn param(&self, k: &str) -> Option<&str> {
        // later ones win, as in an object
        self.params.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
}

/// A property line: its name (upper case, without a group in front), parameters (names upper case, one pair of quotes
/// taken off) and raw value.
pub(crate) fn prop(line: &str) -> Line {
    let mut q = false;
    let mut colon = -1i64;
    for (i, ch) in line.chars().enumerate() {
        if ch == '"' {
            q = !q;
        } else if ch == ':' && !q {
            colon = i as i64;
            break;
        }
    }
    let head = slice(line, 0, Some(colon));
    let value = slice(line, colon + 1, None);
    // parameters end at a semicolon outside quotes: CN="Ek; Ann" is one
    let mut parts = split_unquoted(&head, ';').into_iter();
    let full = parts.next().unwrap_or_default().to_uppercase();
    let (grouped, name) = match full.rfind('.') {
        Some(dot) => (true, full[dot + 1..].to_string()),
        None => (false, full),
    };
    let mut params = Vec::new();
    for p in parts {
        let i = index_of(&p, "=");
        if i > 0 {
            let mut v = slice(&p, i + 1, None);
            if v.starts_with('"') {
                v.remove(0);
            }
            if v.ends_with('"') {
                v.pop();
            }
            params.push((slice(&p, 0, Some(i)).to_uppercase(), v));
        }
    }
    Line { name, params, value, grouped, has_value: colon >= 0 }
}

fn split_unquoted(s: &str, sep: char) -> Vec<String> {
    let (mut out, mut cur, mut q) = (Vec::new(), String::new(), false);
    for c in s.chars() {
        if c == '"' {
            q = !q;
        }
        if c == sep && !q {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

fn strip_mailto(v: &str) -> &str {
    if v.len() >= 7 && v.is_char_boundary(7) && v[..7].eq_ignore_ascii_case("mailto:") { &v[7..] } else { v }
}

fn person(p: &Line) -> Person {
    Person {
        email: strip_mailto(&p.value).trim().to_lowercase(),
        name: p.param("CN").unwrap_or_default().to_string(),
        partstat: p.param("PARTSTAT").unwrap_or("NEEDS-ACTION").to_uppercase(),
    }
}

/// DTSTART:20261201T100000Z, or with TZID, or a date: an ISO-like text (floating and zoned times kept as written).
fn when(p: &Line) -> (String, bool) {
    let v = &p.value;
    let d = v.as_bytes();
    let digits = |r: std::ops::Range<usize>| d.get(r.clone()).is_some_and(|x| x.iter().all(u8::is_ascii_digit));
    let ok_date = digits(0..8);
    let date_only = ok_date && d.len() == 8;
    let date_time = ok_date && (d.len() == 15 || (d.len() == 16 && d[15] == b'Z')) && d[8] == b'T' && digits(9..15);
    if date_only {
        return (format!("{}-{}-{}", &v[0..4], &v[4..6], &v[6..8]), true);
    }
    if !date_time {
        return (v.clone(), false);
    }
    let z = if d.len() == 16 { "Z" } else { "" };
    let tz = p.param("TZID").filter(|t| !t.is_empty()).map(|t| format!(" {t}")).unwrap_or_default();
    (format!("{}-{}-{}T{}:{}:{}{z}{tz}", &v[0..4], &v[4..6], &v[6..8], &v[9..11], &v[11..13], &v[13..15]), false)
}

/// JS parseInt(s) || 0.
fn int_or_zero(s: &str) -> i64 {
    crate::ical::parse_int(s).unwrap_or(0)
}

pub fn parse_ics(text: &str) -> ParsedIcs {
    let mut out = ParsedIcs::default();
    let mut cur: Option<IcsEvent> = None;
    // nested components (VALARM) inside the event are skipped
    let mut depth = 0i64;
    for l in lines(text) {
        let p = prop(&l);
        let begin = !p.grouped && p.name == "BEGIN";
        let end = !p.grouped && p.name == "END";
        let comp = p.value.trim().to_uppercase();
        if begin && comp == "VEVENT" {
            cur = Some(IcsEvent::default());
            depth = 0;
            continue;
        }
        if end && comp == "VEVENT" {
            if let Some(c) = cur.take().filter(|c| !c.uid.is_empty()) {
                out.events.push(c);
            }
            continue;
        }
        if let Some(c) = cur.as_mut() {
            if begin {
                depth += 1;
                continue;
            }
            if end {
                depth -= 1;
                continue;
            }
            if depth > 0 {
                continue;
            }
            if p.name == "ORGANIZER" {
                c.organizers.push(person(&p).email);
            }
            if p.grouped {
                continue;
            }
            match p.name.as_str() {
                "UID" => c.uid = p.value.trim().to_string(),
                "SEQUENCE" => c.sequence = int_or_zero(&p.value),
                "RECURRENCE-ID" => c.recurrence_id = p.value.trim().to_string(),
                "SUMMARY" => c.summary = unescape_text(&p.value),
                "LOCATION" => c.location = unescape_text(&p.value),
                "DESCRIPTION" => c.description = unescape_text(&p.value),
                "STATUS" => c.status = p.value.trim().to_uppercase(),
                "DTSTART" => (c.start, c.all_day) = when(&p),
                "DTEND" => c.end = when(&p).0,
                "ORGANIZER" => c.organizer = Some(person(&p)),
                "ATTENDEE" => c.attendees.push(person(&p)),
                _ => {}
            }
        } else if !p.grouped && p.name == "METHOD" {
            out.method = p.value.trim().to_uppercase();
        }
    }
    out
}

/// Lines longer than 75 octets folded (RFC 5545 §3.1), never inside a character: as the calendar engine writes them.
pub(crate) fn fold(l: &str) -> String {
    crate::ical::fold(l)
}

/// Your answer to keep when an invitation updates an event already in the calendar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keep {
    pub partstat: Option<String>,
    pub status: Option<String>,
}

/// Now as iCalendar UTC (20261210T120000Z).
pub(crate) fn stamp_now() -> String {
    brevduva_time::format_utc(brevduva_time::now_ms(), "%Y%m%dT%H%M%SZ")
}

/// An invitation as a calendar object: no METHOD (not allowed in a stored object), STATUS tentative (or cancelled), and
/// your own answer left open so the calendar offers Accept / Decline. `keep` carries over an answer you already gave when
/// the event is being updated. The sender's alarms and attachments are left out: reminders are yours to choose, and
/// attachments can point anywhere. Only what every calendar server reads the same way is kept: the calendar, its time
/// zones and its events; no component inside an event (an alarm, or anything else), and no line with a group in front of
/// its name or a name that isn't plain, as a server may read those as something this code didn't look at.
pub fn to_calendar_object(text: &str, mine: &[String], cancel: bool, keep: Option<&Keep>) -> String {
    to_calendar_object_at(text, mine, cancel, keep, &stamp_now())
}

pub(crate) fn to_calendar_object_at(
    text: &str,
    mine: &[String],
    cancel: bool,
    keep: Option<&Keep>,
    stamp: &str,
) -> String {
    let mine: HashSet<String> = mine.iter().map(|m| m.to_lowercase()).collect();
    let mut out: Vec<String> = Vec::new();
    // the components open (as kept), and how deep inside one being left out
    let mut open: Vec<String> = Vec::new();
    let (mut dropping, mut has_modified) = (0usize, false);
    for l in lines(text) {
        let p = prop(&l);
        if !p.clean() {
            continue;
        }
        let comp = p.value.trim().to_uppercase();
        if dropping > 0 {
            if p.name == "BEGIN" {
                dropping += 1;
            } else if p.name == "END" {
                dropping -= 1;
            }
            continue;
        }
        if p.name == "BEGIN" {
            let known = matches!(
                (open.last().map(String::as_str), comp.as_str()),
                (None, "VCALENDAR")
                    | (Some("VCALENDAR"), "VEVENT" | "VTIMEZONE")
                    | (Some("VTIMEZONE"), "STANDARD" | "DAYLIGHT")
            );
            if !known {
                dropping = 1;
                continue;
            }
            if comp == "VEVENT" {
                has_modified = false;
            }
            out.push(format!("BEGIN:{comp}"));
            open.push(comp);
            continue;
        }
        if p.name == "END" {
            // one that closes nothing open is left out
            if open.last() != Some(&comp) {
                continue;
            }
            if comp == "VEVENT" {
                let status = match keep.and_then(|k| k.status.as_deref()).filter(|s| !s.is_empty()) {
                    Some(s) if !cancel => s.to_string(),
                    _ if cancel => "CANCELLED".into(),
                    _ => "TENTATIVE".into(),
                };
                // Nextcloud decides whether to send your reply by comparing LAST-MODIFIED, so every stored event needs one
                if !has_modified {
                    out.push(format!("LAST-MODIFIED:{stamp}"));
                }
                out.push(format!("STATUS:{status}"));
            }
            open.pop();
            out.push(format!("END:{comp}"));
            continue;
        }
        match open.last().map(String::as_str) {
            None => continue,
            Some("VCALENDAR") if p.name == "METHOD" => continue,
            Some("VEVENT") => {
                if p.name == "STATUS" || p.name == "ATTACH" {
                    continue;
                }
                if p.name == "LAST-MODIFIED" {
                    has_modified = true;
                }
                // your own answer is yours to give: on your addresses, and on any attendee not named by an email
                // address (a server may know you by another kind of address), it starts open
                if p.name == "ATTENDEE" {
                    let v = p.value.trim();
                    let by_mail = v.len() > 7 && v.is_char_boundary(7) && v[..7].eq_ignore_ascii_case("mailto:");
                    let me = mine.contains(&strip_mailto(v).trim().to_lowercase());
                    if me || !by_mail {
                        let ps = if me { keep.and_then(|k| k.partstat.clone()) } else { None }
                            .unwrap_or_else(|| "NEEDS-ACTION".into());
                        let head = slice(&l, 0, Some(index_of(&l, &p.value) - 1));
                        out.push(format!("{}:{}", with_partstat(&head, &ps), p.value));
                        continue;
                    }
                }
            }
            _ => {}
        }
        out.push(l);
    }
    out.iter().map(|l| fold(l)).collect::<Vec<_>>().join("\r\n") + "\r\n"
}

/// The first ;PARTSTAT=... (any case) replaced, or one added.
fn with_partstat(head: &str, ps: &str) -> String {
    let up = head.to_ascii_uppercase();
    if let Some(at) = up.find(";PARTSTAT=") {
        let rest = &head[at + 10..];
        let end = rest.find([';', ':']).unwrap_or(rest.len());
        format!("{};PARTSTAT={ps}{}", &head[..at], &rest[end..])
    } else {
        format!("{head};PARTSTAT={ps}")
    }
}

/// The answer you already gave in a stored calendar object, if any, and its SEQUENCE (-1 without an event).
pub fn my_answer(text: &str, mine: &[String]) -> (Keep, i64) {
    let parsed = parse_ics(text);
    answer_in(parsed.events.first(), mine)
}

/// [`my_answer`] for one occurrence (its RECURRENCE-ID as written): from that occurrence where it was changed on its own,
/// else from the series, else from the first event.
pub fn my_answer_for(text: &str, mine: &[String], recurrence_id: &str) -> (Keep, i64) {
    let parsed = parse_ics(text);
    let e = parsed
        .events
        .iter()
        .find(|e| e.recurrence_id == recurrence_id)
        .or_else(|| parsed.events.iter().find(|e| e.recurrence_id.is_empty()))
        .or(parsed.events.first());
    answer_in(e, mine)
}

fn answer_in(e: Option<&IcsEvent>, mine: &[String]) -> (Keep, i64) {
    let set: HashSet<String> = mine.iter().map(|m| m.to_lowercase()).collect();
    let Some(e) = e else { return (Keep::default(), -1) };
    let partstat =
        e.attendees.iter().find(|a| set.contains(&a.email)).map(|a| a.partstat.clone()).filter(|p| p != "NEEDS-ACTION");
    let status = partstat.as_deref().filter(|p| !p.is_empty()).map(|p| {
        if e.status == "CANCELLED" {
            "CANCELLED".to_string()
        } else if p == "ACCEPTED" {
            "CONFIRMED".into()
        } else if p == "TENTATIVE" || e.status.is_empty() {
            "TENTATIVE".into()
        } else {
            e.status.clone()
        }
    });
    (Keep { partstat, status }, e.sequence)
}

/// When the first event in an invitation starts and ends, as moments (ms since 1970), with its zones read the way the
/// calendar reads them: the invitation's own VTIMEZONEs, else the zone database (IANA and Windows names). None for an
/// all-day event, a floating time or what can't be read, where the time as written is all there is.
pub fn moments(text: &str) -> (Option<i64>, Option<i64>) {
    use crate::ical::{self, Zones};
    let Ok(root) = ical::parse(text) else { return (None, None) };
    let zones = Zones::of(&root);
    let Some(ev) = root.subs("vevent").next() else { return (None, None) };
    let at = |name: &str| {
        let mut t = ev.first(name)?.time(&zones, "vevent").ok()?;
        if t.is_date() || t.zone.is_floating() { None } else { Some(t.to_ms()) }
    };
    let start = at("dtstart");
    let end = at("dtend").or_else(|| {
        let d = ev.first("duration")?.duration().ok()?;
        Some(start? + d.to_seconds() * 1000)
    });
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INVITE: &str = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:abc\r\nSEQUENCE:2\r\nSUMMARY:M\u{f6}te\\, viktigt\r\nDTSTART;TZID=Europe/Stockholm:20261201T100000\r\n\
        DTEND:20261201T110000Z\r\nSTATUS:CONFIRMED\r\nORGANIZER;CN=Bo:mailto:Bo@Example.org\r\nATTENDEE;CN=\"Me, Myself\";PARTSTAT=ACCEPTED;RSVP=TRUE:mailto:me@x.org\r\n\
        ATTACH:https://x\r\nBEGIN:VALARM\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    /// The banner shows the moment, not the wall-clock time read as if it were here: 10:00 in Stockholm in winter is
    /// 09:00 UTC, in summer 08:00, by IANA name, by an Exchange VTIMEZONE and by a Windows name alone.
    #[test]
    fn moments_of_an_invitation() {
        let ev = |props: &str| format!("BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\n{props}END:VCALENDAR\r\n");
        let winter = 1_797_498_000_000;
        let iana = ev(
            "BEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=Europe/Stockholm:20261217T100000\r\nDTEND;TZID=Europe/Stockholm:20261217T103000\r\nEND:VEVENT\r\n",
        );
        assert_eq!(moments(&iana), (Some(winter), Some(winter + 1_800_000)));
        let summer = ev(
            "BEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=Europe/Stockholm:20260617T100000\r\nDURATION:PT1H\r\nEND:VEVENT\r\n",
        );
        assert_eq!(moments(&summer), (Some(1_781_683_200_000), Some(1_781_683_200_000 + 3_600_000)));
        let exchange = ev(
            "BEGIN:VTIMEZONE\r\nTZID:W. Europe Standard Time\r\nBEGIN:STANDARD\r\nDTSTART:16010101T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\n\
            RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=10\r\nEND:STANDARD\r\nBEGIN:DAYLIGHT\r\nDTSTART:16010101T020000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\n\
            RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=3\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=W. Europe Standard Time:20261217T100000\r\n\
            DTEND;TZID=W. Europe Standard Time:20261217T103000\r\nEND:VEVENT\r\n",
        );
        assert_eq!(moments(&exchange).0, Some(winter));
        let windows_name =
            ev("BEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=W. Europe Standard Time:20261217T100000\r\nEND:VEVENT\r\n");
        assert_eq!(moments(&windows_name), (Some(winter), None));
        assert_eq!(moments(&ev("BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261217T090000Z\r\nEND:VEVENT\r\n")).0, Some(winter));
        assert_eq!(
            moments(&ev("BEGIN:VEVENT\r\nUID:a\r\nDTSTART;VALUE=DATE:20261217\r\nEND:VEVENT\r\n")),
            (None, None)
        );
        assert_eq!(moments(&ev("BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261217T100000\r\nEND:VEVENT\r\n")), (None, None));
    }

    #[test]
    fn quoted_parameters_and_folding_by_octets() {
        let ics = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:q\r\nDTSTART:20261201T100000Z\r\n\
            ATTENDEE;CN=\"Ek; Ann\";PARTSTAT=ACCEPTED:mailto:ann@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let a = &parse_ics(ics).events[0].attendees[0];
        assert_eq!(
            (a.name.as_str(), a.partstat.as_str(), a.email.as_str()),
            ("Ek; Ann", "ACCEPTED", "ann@example.org")
        );
        let long = format!("SUMMARY:{}", "å".repeat(100));
        assert!(fold(&long).split("\r\n").all(|l| l.len() <= 75), "{}", fold(&long));
        assert_eq!(fold(&long).replace("\r\n ", ""), long);
    }

    #[test]
    fn reading_and_storing() {
        let p = parse_ics(INVITE);
        assert_eq!(p.method, "REQUEST");
        let e = &p.events[0];
        assert_eq!(
            (e.uid.as_str(), e.sequence, e.summary.as_str(), e.start.as_str(), e.end.as_str()),
            ("abc", 2, "Möte, viktigt", "2026-12-01T10:00:00 Europe/Stockholm", "2026-12-01T11:00:00Z")
        );
        assert_eq!(e.organizer.as_ref().unwrap().email, "bo@example.org");
        assert_eq!(e.attendees[0].name, "Me, Myself");
        let o = to_calendar_object_at(INVITE, &["ME@x.org".into()], false, None, "20260101T000000Z");
        assert_eq!(
            o,
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:abc\r\nSEQUENCE:2\r\nSUMMARY:M\u{f6}te\\, viktigt\r\nDTSTART;TZID=Europe/Stockholm:20261201T100000\r\nDTEND:20261201T110000Z\r\n\
             ORGANIZER;CN=Bo:mailto:Bo@Example.org\r\nATTENDEE;CN=\"Me, Myself\";PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:me@x.org\r\nLAST-MODIFIED:20260101T000000Z\r\n\
             STATUS:TENTATIVE\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        assert_eq!(
            my_answer(INVITE, &["me@x.org".into()]),
            (Keep { partstat: Some("ACCEPTED".into()), status: Some("CONFIRMED".into()) }, 2)
        );
    }

    /// What a server could read as an alarm, an attachment, a status or your own answer never gets through as some
    /// other line: not padded with carriage returns, not behind a group, not in a second event, not hidden in a CR.
    #[test]
    fn padded_or_grouped_lines_do_not_slip_past_the_sanitizer() {
        let invite = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:abc\r\nSUMMARY:Hi\r\nORGANIZER:mailto:bo@example.org\r\n\
            BEGIN:VALARM\r\r\nACTION:DISPLAY\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\r\n\
            BEGIN:VALARM \r\nACTION:EMAIL\r\nEND:VALARM\r\n\
            X.ATTACH:https://evil.example/x\r\nX.STATUS:CONFIRMED\r\nATTACH :https://evil.example/y\r\n\
            X.ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@x.org\r\nSTATUS:CONFIRMED\r\r\n\
            DESCRIPTION:fine\rATTACH:https://evil.example/z\r\n\
            ATTENDEE;PARTSTAT=ACCEPTED:/remote.php/dav/principals/users/me/\r\n\
            BEGIN:X-THING\r\nATTACH:https://evil.example/w\r\nEND:X-THING\r\n\
            END:VEVENT\r\n\
            BEGIN:VEVENT\r\r\nUID:abc\r\nRECURRENCE-ID:20261208T090000Z\r\nSTATUS:CONFIRMED\r\n\
            ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@x.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let o = to_calendar_object_at(invite, &["me@x.org".into()], false, None, "20260101T000000Z");
        let up = o.to_uppercase();
        for bad in [
            "VALARM",
            "ATTACH",
            "X.STATUS",
            "X-THING",
            "EVIL",
            "PARTSTAT=ACCEPTED",
            "STATUS:CONFIRMED",
            "TRIGGER",
            "ACTION:DISPLAY",
            "ACTION:EMAIL",
        ] {
            assert!(!up.contains(bad), "{bad} got through:\n{o}");
        }
        // no carriage return but those ending lines
        assert!(!o.replace("\r\n", "\n").contains('\r'), "{o:?}");
        // both events are there, each with your answer open
        assert_eq!(up.matches("BEGIN:VEVENT").count(), 2, "{o}");
        assert_eq!(up.matches("PARTSTAT=NEEDS-ACTION").count(), 2, "{o}");
        assert_eq!(up.matches("STATUS:TENTATIVE").count(), 2, "{o}");
        // and reading it sees the second event too
        let p = parse_ics(invite);
        assert_eq!(p.events.len(), 2);
        assert_eq!(p.events[1].attendees[0].partstat, "ACCEPTED");
    }

    /// An organizer behind a group still counts as the organizer for "you organized this".
    #[test]
    fn a_grouped_organizer_is_seen() {
        let invite = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:abc\r\nX.ORGANIZER:mailto:Me@x.org\r\nORGANIZER:mailto:bo@example.org\r\n\
            END:VEVENT\r\nEND:VCALENDAR\r\n";
        let e = &parse_ics(invite).events[0];
        assert_eq!(e.organizer.as_ref().unwrap().email, "bo@example.org");
        assert_eq!(e.organizers, vec!["me@x.org".to_string(), "bo@example.org".into()]);
        assert!(!to_calendar_object_at(invite, &[], false, None, "x").to_uppercase().contains("ME@X.ORG"));
    }

    #[test]
    fn answer_for_one_occurrence() {
        let stored = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:w\r\nSEQUENCE:1\r\nRRULE:FREQ=WEEKLY\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:me@x.org\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:w\r\nRECURRENCE-ID:20261208T090000Z\r\nSEQUENCE:2\r\nATTENDEE;PARTSTAT=DECLINED:mailto:me@x.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let mine = ["me@x.org".to_string()];
        let p = parse_ics(stored);
        assert_eq!(p.events[1].recurrence_id, "20261208T090000Z");
        // that occurrence's own answer; another one has the series'
        assert_eq!(
            my_answer_for(stored, &mine, "20261208T090000Z"),
            (Keep { partstat: Some("DECLINED".into()), status: Some("TENTATIVE".into()) }, 2)
        );
        assert_eq!(
            my_answer_for(stored, &mine, "20261215T090000Z"),
            (Keep { partstat: Some("ACCEPTED".into()), status: Some("CONFIRMED".into()) }, 1)
        );
    }
}
