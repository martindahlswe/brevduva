// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the MPL was not
// distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/ (and in LICENSES/MPL-2.0.txt).
// Derived from ical.js 2.2.1 (https://github.com/kewisch/ical.js), Portions Copyright (C) Philipp Kewisch and the
// ical.js contributors. Changes for Brevduva: Copyright 2026 Martin Dahl. The rest of this crate is Apache-2.0.

//! iCalendar (RFC 5545) as NCMail reads it with ical.js 2.2.1: the parser, the values the calendar needs (texts,
//! times, durations, repeat rules) and writing an object back. Times, time zones and repeat rules are ported from
//! ical.js line by line, its quirks included, so a calendar shows the same events here as in NCMail.
//!  - time zones come from the object's own VTIMEZONEs (UTC, Z and GMT are known by name). A TZID without one (which
//!    RFC 5545 doesn't allow, but some senders and servers do) is looked up in the time zone database: an IANA name, or
//!    a Windows one as Exchange writes it (tzdb::known_zone); only a name neither knows is floating time
//!  - a property not changed is written back as it was read

pub mod recur;
pub mod time;
pub mod tzdb;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

pub use recur::{Recur, RecurExpansion, Rules};
pub use time::{Duration, Time, Tz, Zone};

/// What calendar data from other people (an invitation, a shared calendar, an .ics file) can make this code do. A real
/// calendar is far inside every one of these; data past one is refused or cut short, one object at a time, so it can't
/// freeze or crash the app. One set of numbers for the whole engine: the parser, the repeat rules and the time zones.
pub mod limits {
    /// Components inside components. VCALENDAR > VEVENT > VALARM is 3 deep; deeper input is refused, so no tree is too
    /// deep for the code that walks it (dropping, writing and copying it recurse once per level).
    pub const MAX_DEPTH: usize = 32;
    /// The largest RRULE INTERVAL read (every 10,000 days is 27 years; the app itself writes at most 1000). A larger one
    /// makes the rule unreadable, and the event is shown as a single occurrence or not at all, as for any bad rule.
    pub const MAX_INTERVAL: i64 = 10_000;
    /// The most work (rounds of the loops inside) one step of a repeat rule may take: setting it up, or finding one next
    /// occurrence. A daily rule over 100 years takes about 36,500; a rule past this is given up on as one that never
    /// matches is.
    pub const MAX_RECUR_WORK: u64 = 1_000_000;
    /// The most work one calendar object may take in one go, over all its events, repeat rules and time zones together
    /// ([`super::Work`]). Twenty years of a daily event take under a million, a time zone with a rule from 1601 about 40,000.
    pub const MAX_OBJECT_WORK: u64 = 5_000_000;
    /// The most offset changes one VTIMEZONE is worked out to. A yearly summer/winter time rule from 1601 (as Outlook
    /// writes them) to 2100 is about 1000; past this the zone stops at what it has.
    pub const MAX_TZ_CHANGES: usize = 5_000;
    /// The longest DURATION read, in seconds: 100 years. A longer one is an error for that event.
    pub const MAX_DURATION_SECS: i64 = 100 * 366 * 86_400;
}

/// The work done on one calendar object, counted (not timed, so the same object always gets as far) in rounds of about
/// 20 ns: its [`Zones`], and every time zone and repeat rule read with them, count on the same one. Past
/// limits::MAX_OBJECT_WORK (or less, where many objects share a limit) reading a time or a next occurrence is an error.
/// An offset, which can't fail, is given as 0: whoever used one asks [`Zones::check`] before the result is used.
#[derive(Debug, Clone)]
pub struct Work {
    done: Rc<Cell<u64>>,
    most: u64,
}

impl Default for Work {
    fn default() -> Work {
        Work::up_to(limits::MAX_OBJECT_WORK)
    }
}

impl Work {
    pub(crate) fn up_to(most: u64) -> Work {
        Work { done: Rc::default(), most }
    }
    /// Counts `n` rounds; false once the object has used up what it may.
    pub(crate) fn spend(&self, n: u64) -> bool {
        self.done.set(self.done.get().saturating_add(n));
        !self.spent()
    }
    pub fn spent(&self) -> bool {
        self.done.get() > self.most
    }
    pub fn done(&self) -> u64 {
        self.done.get()
    }
    pub(crate) fn check(&self) -> R<()> {
        if self.spent() {
            return refuse(400, "This event's repeat rules and time zones take too long to work out.");
        }
        Ok(())
    }
}

/// Why an object could not be read or changed; `status` is what NCMail answers (500 for what ical.js throws).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IcalError {
    pub status: u16,
    pub message: String,
}

impl std::fmt::Display for IcalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for IcalError {}

pub type R<T> = Result<T, IcalError>;

pub fn err<T>(m: impl Into<String>) -> R<T> {
    Err(IcalError { status: 500, message: m.into() })
}

pub fn refuse<T>(status: u16, m: impl Into<String>) -> R<T> {
    Err(IcalError { status, message: m.into() })
}

/// One property: its name (lower case), its parameters (lower-case names, values as written) and its value as written.
#[derive(Debug, Clone, PartialEq)]
pub struct Prop {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Comp {
    pub name: String,
    pub props: Vec<Prop>,
    pub comps: Vec<Comp>,
}

/// JS parseInt(s, 10): leading blanks, a sign, then digits (at least one).
pub fn parse_int(s: &str) -> Option<i64> {
    let t = s.trim_start();
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let n: i64 = digits.chars().take(17).collect::<String>().parse().ok()?;
    Some(if neg { -n } else { n })
}

/// ical.js's strictParseInt.
pub fn strict_int(s: &str) -> R<i64> {
    parse_int(s).map_or_else(|| err(format!("Could not extract integer from \"{s}\"")), Ok)
}

/// A slice by character positions, as JS slice (clamped).
pub fn js_slice(s: &str, from: usize, to: usize) -> String {
    s.chars().skip(from).take(to.saturating_sub(from)).collect()
}

// ---- reading ----

/// The lines of an object with folded lines joined (ical.js's _eachLine).
fn lines(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(start) = input.find(|c| c != ' ' && c != '\t') else { return out };
    let mut line: Option<String> = None;
    for raw in input[start..].split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        match raw.chars().next() {
            Some(' ') | Some('\t') => {
                if let Some(l) = &mut line {
                    l.push_str(&raw[1..]);
                } else {
                    line = Some(raw[1..].to_string());
                }
            }
            _ => {
                if let Some(l) = line.take()
                    && !l.is_empty()
                {
                    out.push(l);
                }
                line = Some(raw.to_string());
            }
        }
    }
    if let Some(l) = line {
        let l = l.trim().to_string();
        if !l.is_empty() {
            out.push(l);
        }
    }
    out
}

/// The parameters from `s` (starting at a ';'), and where the value starts after the ':'.
fn params(line: &str, s: usize) -> R<(Vec<(String, String)>, usize)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = s;
    loop {
        // b[i] == ';'
        let name_start = i + 1;
        let Some(eq) = line[name_start..].find('=').map(|p| p + name_start) else {
            return err(format!("Invalid parameters in '{line}'"));
        };
        if let Some(colon) = line[name_start..eq].find(':') {
            let _ = colon;
            return err(format!("Invalid parameters in '{line}'"));
        }
        let name = line[name_start..eq].to_lowercase();
        if name.is_empty() {
            return err(format!("Empty parameter name in '{line}'"));
        }
        let mut j = eq + 1;
        let vstart = j;
        if b.get(j) == Some(&b'"') {
            // quoted, perhaps several quoted values joined by commas
            loop {
                let Some(close) = line[j + 1..].find('"').map(|p| p + j + 1) else {
                    return err(format!("invalid line (no matching double quote) \"{line}\""));
                };
                j = close + 1;
                if b.get(j) == Some(&b',') && b.get(j + 1) == Some(&b'"') {
                    j += 1;
                    continue;
                }
                break;
            }
            // anything up to the next ; or : belongs to it too
            while j < b.len() && b[j] != b';' && b[j] != b':' {
                j += 1;
            }
        } else {
            while j < b.len() && b[j] != b';' && b[j] != b':' {
                j += 1;
            }
        }
        out.push((name, line[vstart..j].to_string()));
        match b.get(j) {
            Some(b';') => i = j,
            Some(b':') => return Ok((out, j + 1)),
            _ => return err(format!("Missing parameter value in '{line}'")),
        }
    }
}

/// A line's parameters: name and value.
pub(crate) type Params = Vec<(String, String)>;

/// One content line (unfolded) in its parts: the name as written, the parameters (names lower case, values as written)
/// and the value. The one reader of such a line: what an invitation is checked for is what the calendar shows of it.
pub(crate) fn split_line(line: &str) -> R<(&str, Params, &str)> {
    let value_pos = line.find(':');
    match line.find(';').filter(|p| value_pos.is_none_or(|v| *p < v)) {
        Some(p) => {
            let (ps, at) = params(line, p)?;
            Ok((&line[..p], ps, &line[at..]))
        }
        None => match value_pos {
            Some(v) => Ok((&line[..v], Vec::new(), &line[v + 1..])),
            None => err(format!("invalid line (no token \";\" or \":\") \"{line}\"")),
        },
    }
}

/// Reads an object. ical.js answers what a file with more (or fewer) than one outer component holds unpredictably; that
/// is an error here.
pub fn parse(input: &str) -> R<Comp> {
    let mut stack: Vec<Comp> = Vec::new();
    let mut roots: Vec<Comp> = Vec::new();
    for line in lines(input) {
        let (name, params, value) = split_line(&line)?;
        let name = name.to_lowercase();
        if params.is_empty() {
            if name == "begin" {
                if stack.len() >= limits::MAX_DEPTH {
                    return err(format!("components nested more than {} deep", limits::MAX_DEPTH));
                }
                stack.push(Comp { name: value.to_lowercase(), props: Vec::new(), comps: Vec::new() });
                continue;
            }
            if name == "end" {
                let Some(done) = stack.pop() else {
                    return err("invalid ical body. component ended but did not begin");
                };
                match stack.last_mut() {
                    Some(parent) => parent.comps.push(done),
                    None => roots.push(done),
                }
                continue;
            }
        }
        let prop = Prop { name, params, value: value.to_string() };
        match stack.last_mut() {
            Some(c) => c.props.push(prop),
            None => return err("a property outside any component"),
        }
    }
    if !stack.is_empty() {
        return err("invalid ical body. component began but did not end");
    }
    if roots.len() != 1 {
        return err("not one calendar object");
    }
    Ok(roots.remove(0))
}

/// The value types of the iCalendar properties (ical.js's design), for the ones that matter here.
fn default_type(name: &str) -> &'static str {
    match name {
        "dtstart" | "dtend" | "due" | "recurrence-id" | "exdate" | "rdate" | "completed" | "created" | "dtstamp"
        | "last-modified" => "date-time",
        "duration" => "duration",
        "rrule" | "exrule" => "recur",
        "tzoffsetfrom" | "tzoffsetto" => "utc-offset",
        "sequence" | "priority" | "percent-complete" | "repeat" => "integer",
        "attendee" | "organizer" => "cal-address",
        "attach" | "tzurl" | "url" | "source" => "uri",
        "action" | "calscale" | "class" | "comment" | "contact" | "description" | "location" | "method" | "prodid"
        | "related-to" | "status" | "summary" | "transp" | "tzid" | "tzname" | "uid" | "version" | "categories"
        | "resources" | "name" | "refresh-interval" => "text",
        _ => "unknown",
    }
}

/// `\\`, `\;`, `\,` and `\n` (or `\N`) as the characters they stand for.
pub fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.peek() {
                Some('\\') | Some(';') | Some(',') => out.push(it.next().unwrap_or_default()),
                Some('n') | Some('N') => {
                    it.next();
                    out.push('\n');
                }
                _ => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A text value as iCalendar writes it. A line break of any kind (LF, CRLF or a CR on its own) becomes `\n`: a bare CR
/// left in the value could be read as the end of the line by a server, and what followed it as a property of its own.
pub fn escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {
                if it.peek() == Some(&'\n') {
                    it.next();
                }
                out.push_str("\\n");
            }
            c => out.push(c),
        }
    }
    out
}

/// Splits at commas that aren't escaped.
fn split_unescaped(v: &str, delim: char) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut last, mut prev_backslash) = (0, false);
    for (i, c) in v.char_indices() {
        if c == delim && !prev_backslash {
            out.push(&v[last..i]);
            last = i + c.len_utf8();
        }
        prev_backslash = c == '\\' && !prev_backslash;
    }
    out.push(&v[last..]);
    out
}

impl Prop {
    pub fn new(name: &str, value: impl Into<String>) -> Prop {
        Prop { name: name.into(), params: Vec::new(), value: value.into() }
    }

    /// A parameter's value (quotes taken off, RFC 6868 escapes undone).
    pub fn param(&self, name: &str) -> Option<String> {
        self.params.iter().find(|(n, _)| n == name).map(|p| Prop::param_text(&p.1))
    }

    /// A parameter's value as text, from how it is written.
    pub(crate) fn param_text(raw: &str) -> String {
        let v = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(raw);
        // one pass from the left, so the "^^" in "^^n" is a caret and the n stays a letter
        let mut out = String::with_capacity(v.len());
        let mut it = v.chars().peekable();
        while let Some(c) = it.next() {
            let decoded = match (c, it.peek()) {
                ('^', Some('^')) => Some('^'),
                ('^', Some('n')) => Some('\n'),
                ('^', Some('\'')) => Some('"'),
                _ => None,
            };
            match decoded {
                Some(d) => {
                    it.next();
                    out.push(d);
                }
                None => out.push(c),
            }
        }
        out
    }

    /// Sets a parameter in its place, or adds it; any further one of the same name goes, so nobody reads another value.
    pub fn set_param(&mut self, name: &str, value: &str) {
        let v = value.replace('^', "^^").replace('\n', "^n").replace('"', "^'");
        let v = if v.contains([',', ':', ';']) { format!("\"{v}\"") } else { v };
        let at = self.params.iter().position(|(n, _)| n == name);
        self.remove_param(name);
        self.params.insert(at.unwrap_or(self.params.len()), (name.into(), v));
    }

    pub fn remove_param(&mut self, name: &str) {
        self.params.retain(|(n, _)| n != name);
    }

    /// The value type, as ical.js decides it.
    pub fn vtype(&self) -> String {
        if self.name == "rdate" && !self.value.is_empty() {
            return if self.value.contains('/') {
                "period"
            } else if self.value.contains('T') {
                "date-time"
            } else {
                "date"
            }
            .into();
        }
        match self.param("value") {
            Some(v) => v.to_lowercase(),
            None => default_type(&self.name).into(),
        }
    }

    /// The (first) value as text: TEXT values unescaped, others as written.
    pub fn text(&self) -> String {
        if self.vtype() == "text" {
            let first = if matches!(self.name.as_str(), "categories" | "resources") {
                split_unescaped(&self.value, ',')[0]
            } else {
                &self.value
            };
            unescape(first)
        } else {
            self.value.clone()
        }
    }

    /// The times of a DATE or DATE-TIME property (several for EXDATE and RDATE). `parent` is the component it's in.
    pub fn times(&self, zones: &Zones, parent: &str) -> R<Vec<Time>> {
        let ty = self.vtype();
        let pieces = if matches!(self.name.as_str(), "exdate" | "rdate") {
            split_unescaped(&self.value, ',')
        } else {
            vec![self.value.as_str()]
        };
        pieces.into_iter().map(|p| self.time_of(p, &ty, zones, parent)).collect()
    }

    pub fn time(&self, zones: &Zones, parent: &str) -> R<Time> {
        let ty = self.vtype();
        let first = if matches!(self.name.as_str(), "exdate" | "rdate") {
            split_unescaped(&self.value, ',')[0]
        } else {
            self.value.as_str()
        };
        self.time_of(first, &ty, zones, parent)
    }

    fn time_of(&self, v: &str, ty: &str, zones: &Zones, parent: &str) -> R<Time> {
        zones.work.spend(8);
        zones.work.check()?;
        let s = match ty {
            "date" => from_ical_date(v),
            "date-time" => from_ical_date_time(v),
            // the start of a period (the calendar only needs when it begins)
            "period" => from_ical_date_time(v.split('/').next().unwrap_or_default()),
            _ => return err(format!("{} is not a time", self.name)),
        };
        if s.chars().count() > 10 { self.date_time(&s, zones, parent) } else { Time::from_date_string(&s) }
    }

    /// ical.js's Time.fromDateTimeString with this property: its zone from TZID (and the object's VTIMEZONEs).
    fn date_time(&self, s: &str, zones: &Zones, parent: &str) -> R<Time> {
        if s.chars().count() < 19 {
            return err(format!("invalid date-time value: \"{s}\""));
        }
        let zone = if s.ends_with('Z') {
            Zone::Utc
        } else if parent == "standard" || parent == "daylight" {
            Zone::Floating
        } else {
            match self.param("tzid") {
                None => Zone::Floating,
                Some(id) => match zones.by_id(&id)? {
                    Some(z) => Zone::Tz(z),
                    None => match id.as_str() {
                        "Z" | "UTC" | "GMT" => Zone::Utc,
                        _ => match zones.in_database(&id, s.get(0..4).and_then(|y| y.parse().ok()).unwrap_or(2026)) {
                            Some(z) => Zone::Tz(z),
                            None => Zone::Floating,
                        },
                    },
                },
            }
        };
        let n = |a, b| strict_int(&js_slice(s, a, b));
        Ok(Time::new(n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?, false, zone))
    }

    pub fn recur(&self) -> R<Recur> {
        Recur::from_ical(&self.value)
    }

    pub fn duration(&self) -> R<Duration> {
        Duration::from_string(&self.value)
    }

    /// A UTC offset in seconds (+HHMM), as ical.js reads it (seconds left out).
    pub fn utc_offset(&self) -> R<i64> {
        let v = &self.value;
        let factor = if v.starts_with('+') { 1 } else { -1 };
        Ok(factor * (strict_int(&js_slice(v, 1, 3))? * 3600 + strict_int(&js_slice(v, 3, 5))? * 60))
    }

    /// Sets a time value, with VALUE=DATE for a date where the property's values are DATE-TIME by default.
    pub fn set_time(&mut self, t: &Time) {
        self.set_times(std::slice::from_ref(t));
    }

    pub fn set_times(&mut self, ts: &[Time]) {
        self.remove_param("value");
        let date = ts.first().is_some_and(|t| t.clone().is_date());
        if date && default_type(&self.name) != "date" {
            self.params.push(("value".into(), "DATE".into()));
        }
        self.value = ts.iter().map(|t| t.clone().to_ical()).collect::<Vec<_>>().join(",");
    }

    pub(crate) fn line(&self) -> String {
        fold(&self.unfolded())
    }

    pub(crate) fn unfolded(&self) -> String {
        let mut l = self.name.to_uppercase();
        for (n, v) in &self.params {
            l.push(';');
            l.push_str(&n.to_uppercase());
            l.push('=');
            l.push_str(v);
        }
        l.push(':');
        l.push_str(&self.value);
        l
    }
}

/// `20240102` → `2024-01-02` (a longer value is a date-time, as ical.js reads it when not strict).
fn from_ical_date(v: &str) -> String {
    if v.chars().count() >= 15 {
        from_ical_date_time(v)
    } else {
        format!("{}-{}-{}", js_slice(v, 0, 4), js_slice(v, 4, 6), js_slice(v, 6, 8))
    }
}

/// `20240102T030405Z` → `2024-01-02T03:04:05Z`.
fn from_ical_date_time(v: &str) -> String {
    if v.chars().count() == 8 {
        return from_ical_date(v);
    }
    let mut r = format!(
        "{}-{}-{}T{}:{}:{}",
        js_slice(v, 0, 4),
        js_slice(v, 4, 6),
        js_slice(v, 6, 8),
        js_slice(v, 9, 11),
        js_slice(v, 11, 13),
        js_slice(v, 13, 15)
    );
    if v.chars().nth(15) == Some('Z') {
        r.push('Z');
    }
    r
}

/// Lines longer than 75 bytes go on in lines starting with a space (never inside a character).
pub(crate) fn fold(line: &str) -> String {
    if line.len() <= 75 {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len() + line.len() / 70 * 3);
    let mut n = 0;
    for c in line.chars() {
        if n + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            n = 1;
        }
        out.push(c);
        n += c.len_utf8();
    }
    out
}

impl Comp {
    pub fn new(name: &str) -> Comp {
        Comp { name: name.into(), props: Vec::new(), comps: Vec::new() }
    }

    pub fn first(&self, name: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.name == name)
    }

    pub fn first_mut(&mut self, name: &str) -> Option<&mut Prop> {
        self.props.iter_mut().find(|p| p.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Prop> + 'a {
        self.props.iter().filter(move |p| p.name == name)
    }

    pub fn has(&self, name: &str) -> bool {
        self.first(name).is_some()
    }

    /// The first property's value as text ("" when there is none).
    pub fn text(&self, name: &str) -> String {
        self.first(name).map(Prop::text).unwrap_or_default()
    }

    pub fn remove_all(&mut self, name: &str) {
        self.props.retain(|p| p.name != name);
    }

    /// ical.js's updatePropertyWithValue for a text: the first such property gets it (its parameters kept), or a new one.
    pub fn update_text(&mut self, name: &str, value: &str) {
        self.update_raw(name, &escape(value));
    }

    pub fn update_raw(&mut self, name: &str, value: &str) {
        match self.first_mut(name) {
            Some(p) => p.value = value.into(),
            None => self.props.push(Prop::new(name, value)),
        }
    }

    pub fn update_time(&mut self, name: &str, t: &Time) {
        match self.first_mut(name) {
            Some(p) => p.set_time(t),
            None => self.add_time(name, t),
        }
    }

    pub fn add_time(&mut self, name: &str, t: &Time) {
        let mut p = Prop::new(name, "");
        p.set_time(t);
        self.props.push(p);
    }

    pub fn subs<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Comp> + 'a {
        self.comps.iter().filter(move |c| c.name == name)
    }

    /// The object as text: every line ends in CRLF, the last one too (RFC 5545 §3.1; ical.js leaves the last one off).
    pub fn to_ics(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out.push_str("\r\n");
        out
    }

    fn write(&self, out: &mut String) {
        let name = self.name.to_uppercase();
        out.push_str("BEGIN:");
        out.push_str(&name);
        out.push_str("\r\n");
        for p in &self.props {
            out.push_str(&p.line());
            out.push_str("\r\n");
        }
        for c in &self.comps {
            c.write(out);
            out.push_str("\r\n");
        }
        out.push_str("END:");
        out.push_str(&name);
    }
}

/// The time zones of one object: its VTIMEZONEs, each read once (when a time names it).
pub struct Zones {
    root_is_calendar: bool,
    vtimezones: Vec<Comp>,
    cache: RefCell<HashMap<String, Option<Rc<Tz>>>>,
    /// What everything read with these zones counts on.
    pub(crate) work: Work,
}

impl Zones {
    pub fn of(root: &Comp) -> Zones {
        Zones::counted(root, Work::default())
    }

    /// The zones of an object, with what it may take.
    pub(crate) fn counted(root: &Comp, work: Work) -> Zones {
        Zones {
            root_is_calendar: root.name == "vcalendar",
            vtimezones: root.subs("vtimezone").cloned().collect(),
            cache: RefCell::default(),
            work,
        }
    }

    /// An error when the object took more work than it may: what was worked out with these zones is not to be used.
    pub fn check(&self) -> R<()> {
        self.work.check()
    }

    /// Whether it took more work than it may, and how much it took.
    pub fn work(&self) -> &Work {
        &self.work
    }

    pub(crate) fn by_id(&self, tzid: &str) -> R<Option<Rc<Tz>>> {
        if !self.root_is_calendar {
            return Ok(None);
        }
        if let Some(z) = self.cache.borrow().get(tzid) {
            return Ok(z.clone());
        }
        let mut found = None;
        for z in &self.vtimezones {
            self.work.spend(2);
            self.work.check()?;
            let Some(id) = z.first("tzid") else {
                return err("Cannot read properties of null (reading 'getFirstValue')");
            };
            if id.text() == tzid {
                found = Some(Rc::new(Tz::counted(tzid, z.clone(), self.work.clone())));
                break;
            }
        }
        self.cache.borrow_mut().insert(tzid.to_string(), found.clone());
        Ok(found)
    }

    /// A TZID the object doesn't describe, from the time zone database ([`tzdb::known_zone`]), with the rules in force
    /// from `year` (the time being read) on, as they change over the years ([`tzdb::history`]). None for a name it
    /// doesn't know.
    pub(crate) fn in_database(&self, tzid: &str, year: i64) -> Option<Rc<Tz>> {
        if !self.root_is_calendar {
            return None;
        }
        let key = format!("\0{year}\0{tzid}");
        if let Some(z) = self.cache.borrow().get(&key) {
            return z.clone();
        }
        if !self.work.spend(500) {
            return None;
        }
        let found = tzdb::known_zone(tzid)
            .and_then(|name| tzdb::history(&name, year))
            .map(|c| Rc::new(Tz::counted(tzid, c, self.work.clone())));
        let mut cache = self.cache.borrow_mut();
        // a few hundred years and names at most per object, so a file can't fill memory with them
        if cache.len() < 1000 {
            cache.insert(key, found.clone());
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A TZID without its VTIMEZONE: an IANA name, a Windows one (Exchange) or a prefixed one is found in the time zone
    /// database; only an unknown name is floating time. The object's own VTIMEZONE still wins.
    #[test]
    fn zones_the_object_does_not_describe() {
        let offset = |tzid: &str, value: &str, extra: &str| {
            let text = format!(
                "BEGIN:VCALENDAR\r\n{extra}BEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=\"{tzid}\":{value}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            );
            let root = parse(&text).unwrap();
            let z = Zones::of(&root);
            let mut t = root
                .comps
                .iter()
                .find(|c| c.name == "vevent")
                .unwrap()
                .first("dtstart")
                .unwrap()
                .time(&z, "vevent")
                .unwrap();
            (t.utc_offset(), matches!(t.zone, Zone::Floating))
        };
        assert_eq!(offset("W. Europe Standard Time", "20260701T100000", ""), (7200, false));
        assert_eq!(offset("w. europe standard time", "20260115T100000", ""), (3600, false));
        assert_eq!(offset("Eastern Standard Time", "20260701T100000", ""), (-14400, false));
        assert_eq!(offset("America/New_York", "20260115T100000", ""), (-18000, false));
        assert_eq!(offset("/mozilla.org/20050126_1/Europe/Stockholm", "20260701T100000", ""), (7200, false));
        assert_eq!(offset("India Standard Time", "20260701T100000", ""), (19800, false));
        assert!(offset("Somewhere Else", "20260701T100000", "").1);
        assert!(offset("Local", "20260701T100000", "").1);
        // the object's own description of the zone is the one used
        let own = "BEGIN:VTIMEZONE\r\nTZID:America/New_York\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0300\r\nTZOFFSETTO:+0300\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";
        assert_eq!(offset("America/New_York", "20260115T100000", own), (10800, false));
    }

    /// RFC 6868: "^^" is a caret, so "^^n" is a caret and an n, not a caret and a line break.
    #[test]
    fn parameter_escapes_are_undone_in_one_pass() {
        let cn = |raw: &str| {
            let mut p = Prop::new("attendee", "mailto:a@b.test");
            p.params.push(("cn".into(), raw.into()));
            p.param("cn").unwrap()
        };
        assert_eq!(cn("a^^nb"), "a^nb");
        assert_eq!(cn("a^^'b"), "a^'b");
        assert_eq!(cn("\"a^nb ^'q^' ^^\""), "a\nb \"q\" ^");
        assert_eq!(cn("a^b^"), "a^b^");
        for v in ["a^nb", "x^^'\ny\"", "^"] {
            let mut p = Prop::new("attendee", "");
            p.set_param("cn", v);
            assert_eq!(p.param("cn").unwrap(), v);
        }
    }

    #[test]
    fn components_nested_too_deep_are_refused() {
        // 100,000 levels (1.4 MB) made a tree whose drop overflowed the stack and aborted the app
        let n = 100_000;
        let text = format!("{}{}", "BEGIN:X\r\n".repeat(n), "END:X\r\n".repeat(n));
        let e = crate::limit_tests::quickly(20, move || parse(&text).map(|_| ())).unwrap_err();
        assert!(e.message.contains("nested"), "{e:?}");
        let ok = format!("{}{}", "BEGIN:X\r\n".repeat(limits::MAX_DEPTH), "END:X\r\n".repeat(limits::MAX_DEPTH));
        assert!(parse(&ok).is_ok());
    }

    /// A carriage return in a text (a mail's subject made into a task) never ends the line it is written on.
    #[test]
    fn a_bare_carriage_return_does_not_survive_escaping() {
        assert_eq!(escape("a\rATTENDEE:mailto:x@y.z"), "a\\nATTENDEE:mailto:x@y.z");
        assert_eq!(escape("one\r\ntwo\nthree"), "one\\ntwo\\nthree");
        let mut c = Comp::new("vtodo");
        c.update_text("description", "Subject: hi\rBEGIN:VALARM");
        assert!(!c.to_ics().replace("\r\n", "").contains('\r'));
        assert_eq!(c.text("description"), "Subject: hi\nBEGIN:VALARM");
    }

    #[test]
    fn reading_and_writing() {
        let src = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a\r\nSUMMARY:Lunch\\, then a walk\\nok\r\nATTENDEE;CN=\"Bo, Ek\";PARTSTAT=NEEDS-ACTION:mailto:bo@x\r\n \
            .test\r\nDTSTART;TZID=Europe/Stockholm:20240102T100000\r\nEXDATE:20240103T090000Z,20240104T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let c = parse(src).unwrap();
        let ev = c.subs("vevent").next().unwrap();
        assert_eq!(ev.text("summary"), "Lunch, then a walk\nok");
        let a = ev.first("attendee").unwrap();
        assert_eq!(a.param("cn").as_deref(), Some("Bo, Ek"));
        assert_eq!(a.value, "mailto:bo@x.test");
        let z = Zones::of(&c);
        let mut t = ev.first("dtstart").unwrap().time(&z, "vevent").unwrap();
        assert_eq!(t.to_string(), "2024-01-02T10:00:00");
        // no VTIMEZONE for it: the zone comes from the time zone database
        assert!(matches!(t.zone, Zone::Tz(_)) && t.utc_offset() == 3600);
        let ex = ev.first("exdate").unwrap().times(&z, "vevent").unwrap();
        assert_eq!(ex.len(), 2);
        assert_eq!(ex[1].clone().to_string(), "2024-01-04T09:00:00Z");
        assert!(c.to_ics().contains("SUMMARY:Lunch\\, then a walk\\nok\r\n"));
        assert!(parse("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nEND:VEVENT\r\n").is_err());
    }
}
