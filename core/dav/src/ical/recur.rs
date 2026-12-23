// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the MPL was not
// distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/ (and in LICENSES/MPL-2.0.txt).
// Derived from ical.js 2.2.1 (https://github.com/kewisch/ical.js), Portions Copyright (C) Philipp Kewisch and the
// ical.js contributors. Changes for Brevduva: Copyright 2026 Martin Dahl. The rest of this crate is Apache-2.0.

//! ical.js's Recur, RecurIterator and RecurExpansion, line by line. Where ical.js gives other occurrences than RFC 5545
//! (and Nextcloud's own calendar), RFC 5545 is followed; the places say so.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::time::{DAYS_IN_YEAR_PASSED_MONTH, SUNDAY, Time, binsearch_insert, days_in_month, is_leap_year};
use super::{Comp, IcalError, R, Work, Zones, err, strict_int};

/// A value of a BYxxx part: a number, or (BYDAY) a day like `MO` or `-1FR`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Pv {
    N(i64),
    S(String),
}

impl Pv {
    fn num(&self) -> i64 {
        match self {
            Pv::N(n) => *n,
            Pv::S(_) => 0,
        }
    }
    fn text(&self) -> String {
        match self {
            Pv::N(n) => n.to_string(),
            Pv::S(s) => s.clone(),
        }
    }
}

type Parts = Vec<(String, Vec<Pv>)>;

fn part<'a>(p: &'a Parts, k: &str) -> Option<&'a Vec<Pv>> {
    p.iter().find(|(n, _)| n == k).map(|(_, v)| v)
}

fn set_part(p: &mut Parts, k: &str, v: Vec<Pv>) {
    match p.iter_mut().find(|(n, _)| n == k) {
        Some(x) => x.1 = v,
        None => p.push((k.into(), v)),
    }
}

#[derive(Debug, Clone)]
pub struct Recur {
    pub freq: Option<String>,
    /// 0: no COUNT (as ical.js reads it).
    pub count: i64,
    pub interval: i64,
    pub until: Option<Time>,
    pub wkst: i64,
    pub parts: Parts,
}

const DAYS: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];
const FREQS: [&str; 7] = ["SECONDLY", "MINUTELY", "HOURLY", "DAILY", "WEEKLY", "MONTHLY", "YEARLY"];

pub fn ical_day_to_numeric(day: &str, week_start: i64) -> i64 {
    let first = if week_start == 0 { SUNDAY } else { week_start };
    let n = DAYS.iter().position(|d| *d == day).map_or(0, |i| i as i64 + 1);
    ((n - first + 7) % 7) + 1
}

pub fn numeric_day_to_ical(num: i64, week_start: i64) -> String {
    let first = if week_start == 0 { SUNDAY } else { week_start };
    let mut dow = num + first - SUNDAY;
    if dow > 7 {
        dow -= 7;
    }
    DAYS.get((dow - 1) as usize).map_or_else(|| "undefined".into(), |d| d.to_string())
}

/// JS Number(s) for a part value: blanks around, a sign, digits (with a fraction or exponent).
fn js_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return Some(0.0);
    }
    if t.chars().any(|c| c.is_ascii_alphabetic() && c != 'e' && c != 'E') {
        return None;
    }
    t.parse::<f64>().ok()
}

fn valid_byday(v: &str) -> bool {
    let b = v.as_bytes();
    let mut i = 0;
    if matches!(b.first(), Some(b'+') | Some(b'-')) {
        i = 1;
    }
    let digits = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
    let num = &v[i..i + digits];
    let ok_num = match digits {
        0 => true,
        1 => num != "0",
        2 => {
            let n: i64 = num.parse().unwrap_or(0);
            (10..=53).contains(&n)
        }
        _ => false,
    };
    ok_num && DAYS.contains(&&v[i + digits..])
}

fn part_value(name: &str, v: &str) -> R<Pv> {
    let (min, max) = match name {
        "BYDAY" => {
            return if valid_byday(v) { Ok(Pv::S(v.into())) } else { err(format!("invalid BYDAY value \"{v}\"")) };
        }
        "BYSECOND" => (0, 60),
        "BYMINUTE" => (0, 59),
        "BYHOUR" => (0, 23),
        "BYMONTHDAY" => (-31, 31),
        "BYYEARDAY" => (-366, 366),
        "BYWEEKNO" => (-53, 53),
        "BYMONTH" => (1, 12),
        _ => (-366, 366),
    };
    if let Some(n) = js_number(v)
        && (n < min as f64 || n > max as f64)
    {
        return err(format!("{name}: invalid value \"{v}\""));
    }
    let n = strict_int(v.strip_prefix('+').unwrap_or(v))?;
    // the check above reads the value as JS does ("1e-17" is about 0, "99x" is not a number), the number kept is its
    // leading digits: that one must be in range too, or BYHOUR=99999999999999999x makes a time a hundred trillion
    // months long to put right
    if n < min || n > max {
        return err(format!("{name}: invalid value \"{v}\""));
    }
    Ok(Pv::N(n))
}

const PART_NAMES: [&str; 9] =
    ["BYSECOND", "BYMINUTE", "BYHOUR", "BYDAY", "BYMONTHDAY", "BYYEARDAY", "BYWEEKNO", "BYMONTH", "BYSETPOS"];

impl Recur {
    pub fn freq(freq: &str) -> Recur {
        Recur { freq: Some(freq.into()), count: 0, interval: 1, until: None, wkst: 2, parts: Vec::new() }
    }

    /// An RRULE value as ical.js reads it.
    pub fn from_ical(v: &str) -> R<Recur> {
        let mut r = Recur { freq: None, count: 0, interval: 1, until: None, wkst: 2, parts: Vec::new() };
        for item in v.split(';') {
            let mut kv = item.split('=');
            let name = kv.next().unwrap_or_default().to_uppercase();
            let value = kv.next();
            if PART_NAMES.contains(&name.as_str()) {
                let Some(value) = value else { return err("Cannot read properties of undefined (reading 'split')") };
                let (mut set, mut seen): (Vec<Pv>, HashSet<Pv>) = Default::default();
                for piece in value.split(',') {
                    let p = part_value(&name, piece)?;
                    if seen.insert(p.clone()) {
                        set.push(p);
                    }
                }
                set_part(&mut r.parts, &name, set);
                continue;
            }
            match name.as_str() {
                "FREQ" => match value {
                    Some(f) if FREQS.contains(&f) => r.freq = Some(f.into()),
                    _ => return err(format!("invalid frequency \"{}\"", value.unwrap_or("undefined"))),
                },
                "COUNT" => r.count = strict_int(value.unwrap_or_default())?,
                "INTERVAL" => {
                    r.interval = strict_int(value.unwrap_or_default())?.max(1);
                    if r.interval > super::limits::MAX_INTERVAL {
                        return err(format!("INTERVAL over {}", super::limits::MAX_INTERVAL));
                    }
                }
                "UNTIL" => {
                    let Some(u) = value else { return err("Cannot read properties of undefined (reading 'length')") };
                    let s =
                        if u.chars().count() > 10 { super::from_ical_date_time(u) } else { super::from_ical_date(u) };
                    r.until = Some(Time::from_string(&s)?);
                }
                "WKST" => match value {
                    Some(d) if DAYS.contains(&d) => r.wkst = ical_day_to_numeric(d, 0),
                    _ => return err(format!("invalid WKST value \"{}\"", value.unwrap_or("undefined"))),
                },
                _ => {}
            }
        }
        Ok(r)
    }

    pub fn part(&self, k: &str) -> Option<&Vec<Pv>> {
        part(&self.parts, k)
    }

    /// As written in a file (FREQ, COUNT, INTERVAL, the parts, UNTIL, WKST).
    pub fn to_ical(&self) -> String {
        let mut s = format!("FREQ={}", self.freq.as_deref().unwrap_or("null"));
        if self.count != 0 {
            s.push_str(&format!(";COUNT={}", self.count));
        }
        if self.interval > 1 {
            s.push_str(&format!(";INTERVAL={}", self.interval));
        }
        for (k, v) in &self.parts {
            s.push_str(&format!(";{k}={}", v.iter().map(Pv::text).collect::<Vec<_>>().join(",")));
        }
        if let Some(u) = &self.until {
            s.push_str(&format!(";UNTIL={}", u.clone().to_ical()));
        }
        if self.wkst != 2 {
            s.push_str(&format!(";WKST={}", numeric_day_to_ical(self.wkst, 0)));
        }
        s
    }
}

/// `[+-]?digit` and a day, found anywhere in the value (ical.js's regex, single digit only): (position, weekday).
pub fn rule_day_of_week(v: &str, week_start: i64) -> (i64, i64) {
    let b = v.as_bytes();
    let day_at = |i: usize| -> Option<&str> { v.get(i..i + 2).filter(|d| DAYS.contains(d)) };
    for i in 0..b.len() {
        if matches!(b[i], b'+' | b'-')
            && b.get(i + 1).is_some_and(u8::is_ascii_digit)
            && let Some(d) = day_at(i + 2)
        {
            let n = (b[i + 1] - b'0') as i64;
            return (if b[i] == b'-' { -n } else { n }, ical_day_to_numeric(d, week_start));
        }
        if b[i].is_ascii_digit()
            && let Some(d) = day_at(i + 1)
        {
            return ((b[i] - b'0') as i64, ical_day_to_numeric(d, week_start));
        }
        if let Some(d) = day_at(i) {
            return (0, ical_day_to_numeric(d, week_start));
        }
    }
    (0, 0)
}

const CONTRACT: i32 = 1;

fn expand_map(freq: &str) -> Option<[i32; 8]> {
    Some(match freq {
        "SECONDLY" => [1, 1, 1, 1, 1, 1, 1, 1],
        "MINUTELY" => [2, 1, 1, 1, 1, 1, 1, 1],
        "HOURLY" => [2, 2, 1, 1, 1, 1, 1, 1],
        "DAILY" => [2, 2, 2, 1, 1, 1, 1, 1],
        "WEEKLY" => [2, 2, 2, 2, 3, 3, 1, 1],
        "MONTHLY" => [2, 2, 2, 2, 2, 3, 3, 1],
        "YEARLY" => [2, 2, 2, 2, 2, 2, 2, 2],
        _ => return None,
    })
}

fn index_of(t: &str) -> usize {
    PART_NAMES.iter().position(|p| *p == t).unwrap_or(8)
}

/// The days of a month that BYMONTHDAY names (negative ones from the end), sorted.
fn normalize_by_month_day(year: i64, month: i64, rules: &[Pv]) -> Vec<i64> {
    let dim = days_in_month(month, year);
    let mut out: Vec<i64> = Vec::new();
    for r in rules {
        let mut rule = r.num();
        if rule.abs() > dim {
            continue;
        }
        if rule < 0 {
            rule = dim + (rule + 1);
        } else if rule == 0 {
            continue;
        }
        if !out.contains(&rule) {
            out.push(rule);
        }
    }
    out.sort();
    out
}

/// Time.fromDayOfYear: (year, month, day).
fn from_day_of_year(doy: i64, year: i64) -> (i64, i64, i64) {
    let (mut doy, mut year) = (doy, year);
    loop {
        let leap = if is_leap_year(year) { 1 } else { 0 };
        if doy < 1 {
            year -= 1;
            let leap = if is_leap_year(year) { 1 } else { 0 };
            doy += DAYS_IN_YEAR_PASSED_MONTH[leap][12];
            continue;
        }
        if doy > DAYS_IN_YEAR_PASSED_MONTH[leap][12] {
            doy -= DAYS_IN_YEAR_PASSED_MONTH[leap][12];
            year += 1;
            continue;
        }
        for month in (0..12).rev() {
            if doy > DAYS_IN_YEAR_PASSED_MONTH[leap][month] {
                return (year, month as i64 + 1, doy - DAYS_IN_YEAR_PASSED_MONTH[leap][month]);
            }
        }
        return (year, 1, doy);
    }
}

fn is_day_in_byday(by_day: Option<&Vec<Pv>>, tt: &mut Time) -> bool {
    let Some(days) = by_day else { return false };
    for d in days {
        let (pos, dow) = rule_day_of_week(&d.text(), 0);
        let this_dow = tt.day_of_week(0);
        if (pos == 0 && dow == this_dow) || tt.nth_week_day(dow, pos) == tt.day() {
            return true;
        }
    }
    false
}

enum Stop {
    /// The rule has no occurrences at all (the iterator is just done).
    Invalid,
    Fail(super::IcalError),
}

impl From<super::IcalError> for Stop {
    fn from(e: super::IcalError) -> Stop {
        Stop::Fail(e)
    }
}

pub struct RecurIterator {
    rule: Rc<Recur>,
    dtstart: Time,
    pub last: Time,
    by_data: Parts,
    days: Vec<i64>,
    days_index: i64,
    by_indices: HashMap<String, i64>,
    occurrence_number: i64,
    pub completed: bool,
    /// Loop rounds taken by the current step (init, or one next()), against limits::MAX_RECUR_WORK.
    work: u64,
    /// The work of the whole calendar object this rule is part of.
    object: Work,
    /// What one round costs, by how many values the rule has to compare with.
    round: u64,
}

impl RecurIterator {
    pub fn new(rule: Rc<Recur>, dtstart: Time) -> R<RecurIterator> {
        RecurIterator::counted(rule, dtstart, Work::default())
    }

    /// A rule of a calendar object, whose work counts with the rest of the object's.
    pub(crate) fn counted(rule: Rc<Recur>, dtstart: Time, object: Work) -> R<RecurIterator> {
        let values = rule.parts.iter().map(|(_, v)| v.len() as u64).sum::<u64>();
        object.spend(16 + values * 4);
        let mut it = RecurIterator {
            by_data: rule.parts.clone(),
            rule,
            last: dtstart.clone(),
            dtstart,
            days: Vec::new(),
            days_index: 0,
            by_indices: ["BYSECOND", "BYMINUTE", "BYHOUR", "BYDAY", "BYMONTH", "BYWEEKNO", "BYMONTHDAY"]
                .iter()
                .map(|k| (k.to_string(), 0))
                .collect(),
            occurrence_number: 0,
            completed: false,
            work: 0,
            object,
            round: 8 + values / 4,
        };
        match it.init() {
            Ok(()) if it.spent() => return Err(it.too_long("This repeat rule takes too long to work out.")),
            Ok(()) => {}
            Err(Stop::Invalid) => it.completed = true,
            Err(Stop::Fail(e)) => return Err(e),
        }
        Ok(it)
    }

    fn freq(&self) -> &str {
        self.rule.freq.as_deref().unwrap_or_default()
    }

    /// Counts `n` rounds of work in this step; false once the step has used up limits::MAX_RECUR_WORK.
    fn spend(&mut self, n: u64) -> bool {
        self.work = self.work.saturating_add(n);
        self.object.spend(n);
        !self.spent()
    }
    fn spent(&self) -> bool {
        self.work > super::limits::MAX_RECUR_WORK || self.object.spent()
    }
    /// Why it is given up on: the whole object took too long, or this rule did (`rule`).
    fn too_long(&self, rule: &str) -> IcalError {
        self.object.check().err().unwrap_or_else(|| IcalError { status: 500, message: rule.into() })
    }
    fn has_by_data(&self, k: &str) -> bool {
        self.rule.part(k).is_some()
    }
    fn bd(&self, k: &str) -> Option<&Vec<Pv>> {
        part(&self.by_data, k)
    }
    fn bd_num(&self, k: &str, i: i64) -> i64 {
        self.bd(k).and_then(|v| v.get(i as usize)).map_or(0, Pv::num)
    }
    fn bd_len(&self, k: &str) -> i64 {
        self.bd(k).map_or(0, |v| v.len() as i64)
    }
    fn index(&mut self, k: &str) -> &mut i64 {
        self.by_indices.entry(k.to_string()).or_insert(0)
    }
    fn rule_map(&self, t: &str) -> Option<i32> {
        expand_map(self.freq())?.get(index_of(t)).copied()
    }

    fn setup_defaults(&mut self, rule_type: &str, req: &str, deftime: i64) -> R<i64> {
        let Some(m) = self.rule_map(rule_type) else { return err("Cannot read properties of undefined") };
        if m != CONTRACT {
            if self.bd(rule_type).is_none() {
                set_part(&mut self.by_data, rule_type, vec![Pv::N(deftime)]);
            }
            if self.freq() != req {
                return Ok(self.bd_num(rule_type, 0));
            }
        }
        Ok(deftime)
    }

    fn sort_byday_rules(&mut self) {
        let wkst = self.rule.wkst;
        let Some((_, rules)) = self.by_data.iter_mut().find(|(n, _)| n == "BYDAY") else { return };
        let mut days: Vec<i64> = rules.iter().map(|r| rule_day_of_week(&r.text(), wkst).1).collect();
        self.object.spend((rules.len() * rules.len()) as u64 / 16);
        for i in 0..rules.len() {
            for j in 0..i {
                if days[j] > days[i] {
                    days.swap(i, j);
                    rules.swap(i, j);
                }
            }
        }
    }

    fn init(&mut self) -> Result<(), Stop> {
        self.last = self.dtstart.clone();
        if self.bd("BYDAY").is_some() {
            self.sort_byday_rules();
        }
        let has = |k: &str| self.bd(k).is_some();
        if has("BYYEARDAY") && (has("BYMONTH") || has("BYWEEKNO") || has("BYMONTHDAY")) {
            return Err(Stop::Fail(super::IcalError { status: 500, message: "Invalid BYYEARDAY rule".into() }));
        }
        if has("BYWEEKNO") && has("BYMONTHDAY") {
            return Err(err::<()>("BYWEEKNO does not fit to BYMONTHDAY").unwrap_err().into());
        }
        if self.freq() == "MONTHLY" && (has("BYYEARDAY") || has("BYWEEKNO")) {
            return Err(err::<()>("For MONTHLY recurrences neither BYYEARDAY nor BYWEEKNO may appear")
                .unwrap_err()
                .into());
        }
        if self.freq() == "WEEKLY" && (has("BYYEARDAY") || has("BYMONTHDAY")) {
            return Err(err::<()>("For WEEKLY recurrences neither BYMONTHDAY nor BYYEARDAY may appear")
                .unwrap_err()
                .into());
        }
        if self.freq() != "YEARLY" && has("BYYEARDAY") {
            return Err(err::<()>("BYYEARDAY may only appear in YEARLY rules").unwrap_err().into());
        }
        let v = self.dtstart.second();
        let v = self.setup_defaults("BYSECOND", "SECONDLY", v)?;
        self.last.set_second(v);
        let v = self.dtstart.minute();
        let v = self.setup_defaults("BYMINUTE", "MINUTELY", v)?;
        self.last.set_minute(v);
        let v = self.dtstart.hour();
        let v = self.setup_defaults("BYHOUR", "HOURLY", v)?;
        self.last.set_hour(v);
        let v = self.dtstart.day();
        let v = self.setup_defaults("BYMONTHDAY", "DAILY", v)?;
        self.last.set_day(v);
        let v = self.dtstart.month();
        let v = self.setup_defaults("BYMONTH", "MONTHLY", v)?;
        self.last.set_month(v);

        if self.freq() == "WEEKLY" {
            if let Some(first) = self.bd("BYDAY").and_then(|d| d.first()).map(Pv::text) {
                let wkst = self.rule.wkst;
                let (_, dow) = rule_day_of_week(&first, wkst);
                let wkdy = dow - self.last.day_of_week(wkst);
                if (self.last.day_of_week(wkst) < dow && wkdy >= 0) || wkdy < 0 {
                    let d = self.last.day();
                    self.last.set_day(d + wkdy);
                }
            } else {
                let name = numeric_day_to_ical(self.dtstart.day_of_week(0), 0);
                set_part(&mut self.by_data, "BYDAY", vec![Pv::S(name)]);
            }
        }

        if self.freq() == "YEARLY" {
            let until_year = self.rule.until.clone().map_or(20000, |mut u| u.year());
            while self.last.year() <= until_year {
                if !self.spend(1) {
                    return Err(self.too_long("This repeat rule takes too long to work out.").into());
                }
                let y = self.last.year();
                self.expand_year_days(y);
                if !self.days.is_empty() {
                    break;
                }
                self.increment_year(self.rule.interval);
            }
            if self.days.is_empty() {
                return Err(Stop::Invalid);
            }
            if !self.next_by_year_day() && !self.next_year() && !self.next_year() && !self.next_year() {
                return Err(Stop::Invalid);
            }
        }

        if self.freq() == "MONTHLY" {
            if self.has_by_data("BYDAY") {
                let mut temp_last: Option<Time> = None;
                let mut init_last = self.last.clone();
                let mut dim = days_in_month(self.last.month(), self.last.year());
                let bydays: Vec<String> =
                    self.bd("BYDAY").map(|v| v.iter().map(Pv::text).collect()).unwrap_or_default();
                for bydow in bydays {
                    self.last = init_last.clone();
                    let (pos, dow) = rule_day_of_week(&bydow, 0);
                    let mut dom = self.last.nth_week_day(dow, pos);
                    if !(-6 < pos && pos < 6) {
                        return Err(err::<()>("Malformed values in BYDAY part").unwrap_err().into());
                    }
                    if dom > dim || dom <= 0 {
                        if let Some(t) = &temp_last
                            && t.clone().month() == init_last.month()
                        {
                            continue;
                        }
                        while dom > dim || dom <= 0 {
                            // ical.js would go on for ever on, say, the fifth Monday of every fourth February
                            if !self.spend(1) {
                                return Err(self.too_long("This repeat rule takes too long to work out.").into());
                            }
                            self.increment_month();
                            dim = days_in_month(self.last.month(), self.last.year());
                            dom = self.last.nth_week_day(dow, pos);
                        }
                    }
                    self.last.set_day(dom);
                    if temp_last.is_none() || temp_last.as_ref().is_some_and(|t| self.last.compare(t) < 0) {
                        temp_last = Some(self.last.clone());
                    }
                }
                if let Some(t) = temp_last {
                    self.last = t;
                }
                if self.has_by_data("BYMONTHDAY") {
                    self.by_day_and_month_day(true)?;
                }
                let d = self.last.day();
                if d > dim || d == 0 {
                    return Err(err::<()>("Malformed values in BYDAY part").unwrap_err().into());
                }
            } else if self.has_by_data("BYMONTHDAY") {
                self.last.set_day(1);
                let (y, m, d) = (self.last.year(), self.last.month(), self.last.day());
                let rules = self.rule.part("BYMONTHDAY").cloned().unwrap_or_default();
                let normalized: Vec<i64> =
                    normalize_by_month_day(y, m, &rules).into_iter().filter(|x| *x >= d).collect();
                if let Some(first) = normalized.first() {
                    self.last.set_day(*first);
                    set_part(&mut self.by_data, "BYMONTHDAY", normalized.into_iter().map(Pv::N).collect());
                } else if !self.next_month()? && !self.next_month()? && !self.next_month()? {
                    return Err(Stop::Invalid);
                }
            }
        }
        Ok(())
    }

    /// The next occurrence (its start), or None when the rule has no more (ical.js's name; it can fail, so it isn't an
    /// Iterator).
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> R<Option<Time>> {
        self.next_again(false)
    }

    fn next_again(&mut self, again: bool) -> R<Option<Time>> {
        let before = self.last.clone();
        let until = self.rule.until.clone();
        if (self.rule.count != 0 && self.occurrence_number >= self.rule.count)
            || until.as_ref().is_some_and(|u| self.last.compare(u) > 0)
        {
            self.completed = true;
        }
        if self.completed {
            return Ok(None);
        }
        if self.occurrence_number == 0 && self.last.compare(&self.dtstart.clone()) >= 0 {
            self.occurrence_number += 1;
            return Ok(Some(self.last.clone()));
        }
        let mut invalid_count = 0;
        let mut steps: u64 = 0;
        self.work = 0;
        loop {
            self.object.spend(self.round);
            let mut valid = true;
            match self.freq() {
                "SECONDLY" => {
                    self.next_second();
                }
                "MINUTELY" => {
                    self.next_minute();
                }
                "HOURLY" => {
                    self.next_hour();
                }
                "DAILY" => {
                    self.next_day();
                }
                "WEEKLY" => {
                    self.next_week();
                }
                "MONTHLY" => {
                    valid = self.next_month()?;
                    if valid {
                        invalid_count = 0;
                    } else {
                        invalid_count += 1;
                        if invalid_count == 336 {
                            self.completed = true;
                            return Ok(None);
                        }
                    }
                }
                "YEARLY" => {
                    valid = self.next_year();
                    if valid {
                        invalid_count = 0;
                    } else {
                        invalid_count += 1;
                        if invalid_count == 28 {
                            self.completed = true;
                            return Ok(None);
                        }
                    }
                }
                _ => return Ok(None),
            }
            let dtstart = self.dtstart.clone();
            if self.check_contracting_rules() && self.last.compare(&dtstart) >= 0 && valid {
                break;
            }
            // ical.js would go on for ever here; a rule that never matches is given up on instead
            steps += 1;
            if steps > 200_000 || !self.spend(1) {
                return Err(self.too_long("This repeat rule finds no next occurrence."));
            }
        }
        if self.spent() {
            return Err(self.too_long("This repeat rule finds no next occurrence."));
        }
        if self.last.compare(&before.clone()) == 0 {
            if again {
                return err("Same occurrence found twice, protecting you from death by recursion");
            }
            self.next_again(true)?;
        }
        if until.as_ref().is_some_and(|u| self.last.compare(u) > 0) {
            self.completed = true;
            Ok(None)
        } else {
            self.occurrence_number += 1;
            Ok(Some(self.last.clone()))
        }
    }

    fn next_generic(
        &mut self,
        rule_type: &str,
        interval: &str,
        attr: &str,
        following: &str,
        previous: Option<fn(&mut Self) -> i64>,
    ) -> i64 {
        let has = self.bd(rule_type).is_some();
        let this_freq = self.freq() == interval;
        let mut end_of_data = 0;
        if let Some(p) = previous
            && p(self) == 0
        {
            return end_of_data;
        }
        if has {
            let len = self.bd_len(rule_type);
            let i = self.index(rule_type);
            *i += 1;
            if *i == len {
                *i = 0;
                end_of_data = 1;
            }
            let i = *i;
            let v = self.bd_num(rule_type, i);
            self.last.set(attr, v);
        } else if this_freq {
            self.increment(attr, self.rule.interval);
        }
        if has && end_of_data == 1 && this_freq {
            self.increment(following, 1);
        }
        end_of_data
    }

    fn next_second(&mut self) -> i64 {
        self.next_generic("BYSECOND", "SECONDLY", "second", "minute", None)
    }
    fn next_minute(&mut self) -> i64 {
        self.next_generic("BYMINUTE", "MINUTELY", "minute", "hour", Some(Self::next_second))
    }
    fn next_hour(&mut self) -> i64 {
        self.next_generic("BYHOUR", "HOURLY", "hour", "monthday", Some(Self::next_minute))
    }

    fn increment(&mut self, attr: &str, inc: i64) {
        match attr {
            "second" => self.increment_generic(inc, "second", 60, "minute"),
            "minute" => self.increment_generic(inc, "minute", 60, "hour"),
            "hour" => self.increment_generic(inc, "hour", 24, "monthday"),
            _ => self.increment_monthday(inc),
        }
    }

    fn increment_generic(&mut self, inc: i64, attr: &str, factor: i64, next: &str) {
        let v = self.last.get(attr) + inc;
        self.last.set(attr, v);
        let nextunit = self.last.get(attr) / factor;
        let v = self.last.get(attr) % factor;
        self.last.set(attr, v);
        if nextunit != 0 {
            self.increment(next, nextunit);
        }
    }

    fn next_day(&mut self) -> i64 {
        let this_freq = self.freq() == "DAILY";
        if self.next_hour() == 0 {
            return 0;
        }
        self.increment_monthday(if this_freq { self.rule.interval } else { 1 });
        0
    }

    fn next_week(&mut self) -> i64 {
        let mut end_of_data = 0;
        if self.next_weekday_by_week() == 0 {
            return end_of_data;
        }
        if self.has_by_data("BYWEEKNO") {
            let len = self.bd_len("BYWEEKNO");
            let i = self.index("BYWEEKNO");
            *i += 1;
            if *i == len {
                *i = 0;
                end_of_data = 1;
            }
            let i = *i;
            self.last.set_month(1);
            self.last.set_day(1);
            let week_no = self.bd_num("BYWEEKNO", i);
            let d = self.last.day();
            self.last.set_day(d + 7 * week_no);
            if end_of_data == 1 {
                self.increment_year(1);
            }
        } else {
            self.increment_monthday(7 * self.rule.interval);
        }
        end_of_data
    }

    fn by_day_and_month_day(&mut self, is_init: bool) -> R<bool> {
        let by_day: Vec<String> = self.bd("BYDAY").map(|v| v.iter().map(Pv::text).collect()).unwrap_or_default();
        let mut date_idx: usize = 0;
        let mut by_month_day: Vec<i64> = Vec::new();
        let mut dim = 0;
        let mut last_day = self.last.day();
        let mut valid = false;

        fn init_month(
            s: &mut RecurIterator,
            by_month_day: &mut Vec<i64>,
            dim: &mut i64,
            date_idx: &mut usize,
            last_day: i64,
            is_init: bool,
        ) {
            *dim = days_in_month(s.last.month(), s.last.year());
            let rules = s.bd("BYMONTHDAY").cloned().unwrap_or_default();
            *by_month_day = normalize_by_month_day(s.last.year(), s.last.month(), &rules);
            let len = by_month_day.len() as i64;
            while let Some(&v) = by_month_day.get(*date_idx) {
                if v <= last_day && !(is_init && v == last_day) && (*date_idx as i64) < len - 1 {
                    *date_idx += 1;
                } else {
                    break;
                }
            }
        }

        init_month(self, &mut by_month_day, &mut dim, &mut date_idx, last_day, is_init);
        if is_init {
            last_day -= 1;
        }
        let mut months_counter = 48;
        while !valid && months_counter > 0 {
            months_counter -= 1;
            let date = last_day + 1;
            let next_month = |s: &mut RecurIterator,
                              by_month_day: &mut Vec<i64>,
                              dim: &mut i64,
                              date_idx: &mut usize,
                              last_day: &mut i64| {
                *last_day = 0;
                s.increment_month();
                *date_idx = 0;
                init_month(s, by_month_day, dim, date_idx, *last_day, is_init);
            };
            self.object.spend(8 + 4 * by_day.len() as u64);
            if date > dim {
                next_month(self, &mut by_month_day, &mut dim, &mut date_idx, &mut last_day);
                continue;
            }
            let next = by_month_day.get(date_idx).copied();
            date_idx += 1;
            match next {
                Some(n) if n >= date => last_day = n,
                _ => {
                    next_month(self, &mut by_month_day, &mut dim, &mut date_idx, &mut last_day);
                    continue;
                }
            }
            for d in &by_day {
                let (pos, dow) = rule_day_of_week(d, 0);
                self.last.set_day(last_day);
                if self.last.is_nth_week_day(dow, pos) {
                    valid = true;
                    break;
                }
            }
            if !valid && date_idx == by_month_day.len() {
                next_month(self, &mut by_month_day, &mut dim, &mut date_idx, &mut last_day);
                continue;
            }
        }
        if months_counter <= 0 {
            return err("Malformed values in BYDAY combined with BYMONTHDAY parts");
        }
        Ok(valid)
    }

    fn next_month(&mut self) -> R<bool> {
        let mut data_valid = true;
        if self.next_hour() == 0 {
            return Ok(data_valid);
        }
        if self.has_by_data("BYDAY") && self.has_by_data("BYMONTHDAY") {
            data_valid = self.by_day_and_month_day(false)?;
        } else if self.has_by_data("BYDAY") {
            let by_day = self.bd("BYDAY").cloned();
            let dim = days_in_month(self.last.month(), self.last.year());
            // a day of the month against every BYDAY value
            let each = 4 + 4 * by_day.as_ref().map_or(0, |d| d.len() as u64);
            let (mut setpos, mut setpos_total) = (0i64, 0i64);
            let has_setpos = self.has_by_data("BYSETPOS");
            if has_setpos {
                let last_day = self.last.day();
                self.object.spend(each * dim as u64);
                for day in 1..=dim {
                    self.last.set_day(day);
                    if is_day_in_byday(by_day.as_ref(), &mut self.last) {
                        setpos_total += 1;
                        if day <= last_day {
                            setpos += 1;
                        }
                    }
                }
                self.last.set_day(last_day);
            }
            data_valid = false;
            let mut day = self.last.day() + 1;
            while day <= dim {
                self.object.spend(each);
                self.last.set_day(day);
                if is_day_in_byday(by_day.as_ref(), &mut self.last) {
                    let ok = !has_setpos || {
                        setpos += 1;
                        self.check_set_position(setpos) || self.check_set_position(setpos - setpos_total - 1)
                    };
                    if ok {
                        data_valid = true;
                        break;
                    }
                }
                day += 1;
            }
            if day > dim {
                self.last.set_day(1);
                self.increment_month();
                if is_day_in_byday(by_day.as_ref(), &mut self.last) {
                    if !has_setpos || self.check_set_position(1) {
                        data_valid = true;
                    }
                } else {
                    data_valid = false;
                }
            }
        } else if self.has_by_data("BYMONTHDAY") {
            *self.index("BYMONTHDAY") += 1;
            if *self.index("BYMONTHDAY") >= self.bd_len("BYMONTHDAY") {
                *self.index("BYMONTHDAY") = 0;
                self.increment_month();
                if *self.index("BYMONTHDAY") >= self.bd_len("BYMONTHDAY") {
                    return Ok(false);
                }
            }
            let dim = days_in_month(self.last.month(), self.last.year());
            let i = *self.index("BYMONTHDAY");
            let mut day = self.bd_num("BYMONTHDAY", i);
            if day < 0 {
                day = dim + day + 1;
            }
            if day > dim {
                self.last.set_day(1);
                let by_day = self.bd("BYDAY").cloned();
                data_valid = is_day_in_byday(by_day.as_ref(), &mut self.last);
            } else {
                self.last.set_day(day);
            }
        } else {
            self.increment_month();
            let dim = days_in_month(self.last.month(), self.last.year());
            let first = self.bd_num("BYMONTHDAY", 0);
            if first > dim {
                data_valid = false;
            } else {
                self.last.set_day(first);
            }
        }
        Ok(data_valid)
    }

    fn next_weekday_by_week(&mut self) -> i64 {
        let mut end_of_data = 0;
        if self.next_hour() == 0 {
            return end_of_data;
        }
        if !self.has_by_data("BYDAY") {
            return 1;
        }
        loop {
            self.object.spend(4);
            let mut tt = Time::blank();
            let len = self.bd_len("BYDAY");
            let i = self.index("BYDAY");
            *i += 1;
            if *i == len {
                *i = 0;
                end_of_data = 1;
            }
            let i = *i;
            let coded = self.bd("BYDAY").and_then(|v| v.get(i as usize)).map(Pv::text).unwrap_or_default();
            let mut dow = rule_day_of_week(&coded, 0).1;
            dow -= self.rule.wkst;
            if dow < 0 {
                dow += 7;
            }
            tt.set_year(self.last.year());
            tt.set_month(self.last.month());
            tt.set_day(self.last.day());
            let start_of_week = tt.start_doy_week(self.rule.wkst);
            if dow + start_of_week < 1 && end_of_data == 0 {
                continue;
            }
            let (y, m, d) = from_day_of_year(start_of_week + dow, self.last.year());
            self.last.set_year(y);
            self.last.set_month(m);
            self.last.set_day(d);
            return end_of_data;
        }
    }

    fn next_year(&mut self) -> bool {
        if self.next_hour() == 0 {
            return false;
        }
        let advance = self.days.is_empty() || {
            self.days_index += 1;
            self.days_index == self.days.len() as i64
        };
        if advance {
            self.days_index = 0;
            self.increment_year(self.rule.interval);
            if self.has_by_data("BYMONTHDAY") {
                let rules = self.rule.part("BYMONTHDAY").cloned().unwrap_or_default();
                let v = normalize_by_month_day(self.last.year(), self.last.month(), &rules);
                set_part(&mut self.by_data, "BYMONTHDAY", v.into_iter().map(Pv::N).collect());
            }
            let y = self.last.year();
            self.expand_year_days(y);
            if self.days.is_empty() {
                return false;
            }
        }
        self.next_by_year_day()
    }

    fn next_by_year_day(&mut self) -> bool {
        let mut doy = self.days.get(self.days_index as usize).copied().unwrap_or(0);
        let mut year = self.last.year();
        if doy.abs() == 366 && !is_leap_year(self.last.year()) {
            return false;
        }
        if doy < 1 {
            doy += 1;
            year += 1;
        }
        let (_, m, d) = from_day_of_year(doy, year);
        self.last.set_day(d);
        self.last.set_month(m);
        true
    }

    fn increment_monthday(&mut self, inc: i64) {
        for _ in 0..inc {
            // a day at a time, as ical.js does: counted, and next_again gives up once the step has done too much
            if !self.spend(1) {
                return;
            }
            let dim = days_in_month(self.last.month(), self.last.year());
            let d = self.last.day() + 1;
            self.last.set_day(d);
            if self.last.day() > dim {
                let d = self.last.day() - dim;
                self.last.set_day(d);
                self.increment_month();
            }
        }
    }

    fn increment_month(&mut self) {
        self.object.spend(4 + self.bd_len("BYMONTHDAY") as u64);
        self.last.set_day(1);
        if self.has_by_data("BYMONTH") {
            let len = self.bd_len("BYMONTH");
            *self.index("BYMONTH") += 1;
            if *self.index("BYMONTH") == len {
                *self.index("BYMONTH") = 0;
                self.increment_year(1);
            }
            let i = *self.index("BYMONTH");
            let m = self.bd_num("BYMONTH", i);
            self.last.set_month(m);
        } else {
            let m = self.last.month() + if self.freq() == "MONTHLY" { self.rule.interval } else { 1 };
            self.last.set_month(m);
            let m = self.last.month() - 1;
            self.last.set_month(m);
            let years = self.last.month() / 12;
            let m = self.last.month() % 12;
            self.last.set_month(m);
            let m = self.last.month() + 1;
            self.last.set_month(m);
            if years != 0 {
                self.increment_year(years);
            }
        }
        if self.has_by_data("BYMONTHDAY") {
            let rules = self.rule.part("BYMONTHDAY").cloned().unwrap_or_default();
            let v = normalize_by_month_day(self.last.year(), self.last.month(), &rules);
            set_part(&mut self.by_data, "BYMONTHDAY", v.into_iter().map(Pv::N).collect());
        }
    }

    fn increment_year(&mut self, inc: i64) {
        self.last.set_day(1);
        let y = self.last.year() + inc;
        self.last.set_year(y);
    }

    /// What finding a year's days costs, by the values it goes through: every day a BYDAY value gives (up to 53, or
    /// with BYSETPOS every day of the months) is compared with the other parts' values.
    fn year_cost(&self) -> u64 {
        let n = |k: &str| self.rule.part(k).map_or(0, |v| v.len() as u64);
        let (months, setpos) = (n("BYMONTH"), n("BYSETPOS"));
        let per_day = if setpos > 0 { months * 31 * 4 } else { months.max(4) * 4 };
        16 + months * 8
            + n("BYMONTHDAY") * months.max(1)
            + n("BYYEARDAY")
            + n("BYWEEKNO")
            + n("BYDAY") * (per_day + 4 * (n("BYMONTHDAY") + n("BYWEEKNO")))
            + months * 31 * setpos / 8
    }

    fn expand_year_days(&mut self, year: i64) {
        let mut t = Time::blank();
        self.days = Vec::new();
        self.object.spend(self.year_cost());
        let wkst = self.rule.wkst;
        let mut parts: Vec<&str> = ["BYDAY", "BYWEEKNO", "BYMONTHDAY", "BYMONTH", "BYYEARDAY"]
            .into_iter()
            .filter(|p| self.rule.part(p).is_some())
            .collect();
        let has = |parts: &Vec<&str>, k: &str| parts.contains(&k);
        if has(&parts, "BYMONTH") && has(&parts, "BYWEEKNO") {
            let mut valid = true;
            let mut valid_weeks: HashMap<i64, bool> = HashMap::new();
            t.set_year(year);
            t.set_is_date(true);
            let months = self.bd("BYMONTH").cloned().unwrap_or_default();
            let mut month_idx: i64 = 0;
            while (month_idx as usize) < months.len() {
                let month = months[month_idx as usize].num();
                t.set_month(month);
                t.set_day(1);
                let first_week = t.week_number(wkst);
                t.set_day(days_in_month(month, year));
                let last_week = t.week_number(wkst);
                month_idx = first_week;
                while month_idx < last_week {
                    valid_weeks.insert(month_idx, true);
                    month_idx += 1;
                }
                month_idx += 1;
            }
            let weeks = self.bd("BYWEEKNO").cloned().unwrap_or_default();
            let mut week_idx = 0;
            while week_idx < weeks.len() && valid {
                let weekno = weeks[week_idx].num();
                if weekno < 52 {
                    valid &= valid_weeks.get(&(week_idx as i64)).copied().unwrap_or(false);
                } else {
                    valid = false;
                }
                week_idx += 1;
            }
            if valid {
                parts.retain(|p| *p != "BYMONTH");
            } else {
                parts.retain(|p| *p != "BYWEEKNO");
            }
        }
        let count = parts.len();
        let nums = |s: &Self, k: &str| s.bd(k).map(|v| v.iter().map(Pv::num).collect::<Vec<_>>()).unwrap_or_default();
        if count == 0 {
            let mut t1 = self.dtstart.clone();
            let y = self.last.year();
            // a series from February 29th has no day in other years (RFC 5545 skips dates that don't exist; ical.js
            // moved it to March 1st)
            if t1.month() == 2 && t1.day() == 29 && !is_leap_year(y) {
                return;
            }
            t1.set_year(y);
            self.days.push(t1.day_of_year());
        } else if count == 1 && has(&parts, "BYMONTH") {
            for month in nums(self, "BYMONTH") {
                let mut t2 = self.dtstart.clone();
                t2.set_year(year);
                t2.set_month(month);
                t2.set_is_date(true);
                self.days.push(t2.day_of_year());
            }
        } else if count == 1 && has(&parts, "BYMONTHDAY") {
            for monthday in nums(self, "BYMONTHDAY") {
                let mut t3 = self.dtstart.clone();
                let mut md = monthday;
                if md < 0 {
                    let dim = days_in_month(t3.month(), year);
                    md = md + dim + 1;
                }
                t3.set_day(md);
                t3.set_year(year);
                t3.set_is_date(true);
                self.days.push(t3.day_of_year());
            }
        } else if count == 2 && has(&parts, "BYMONTHDAY") && has(&parts, "BYMONTH") {
            for month in nums(self, "BYMONTH") {
                let dim = days_in_month(month, year);
                for monthday in nums(self, "BYMONTHDAY") {
                    let md = if monthday < 0 { monthday + dim + 1 } else { monthday };
                    t.set_day(md);
                    t.set_month(month);
                    t.set_year(year);
                    t.set_is_date(true);
                    self.days.push(t.day_of_year());
                }
            }
        } else if (count == 1 && has(&parts, "BYWEEKNO"))
            || (count == 2 && has(&parts, "BYWEEKNO") && has(&parts, "BYMONTHDAY"))
        {
            // nothing (as in ical.js)
        } else if count == 1 && has(&parts, "BYDAY") {
            let d = self.expand_by_day(year);
            self.days.extend(d);
        } else if count == 2 && has(&parts, "BYDAY") && has(&parts, "BYMONTH") {
            let by_day = self.bd("BYDAY").cloned();
            for month in nums(self, "BYMONTH") {
                let dim = days_in_month(month, year);
                t.set_year(year);
                t.set_month(month);
                t.set_day(1);
                t.set_is_date(true);
                let first_dow = t.day_of_week(0);
                let doy_offset = t.day_of_year() - 1;
                t.set_day(dim);
                let last_dow = t.day_of_week(0);
                if self.has_by_data("BYSETPOS") {
                    let mut by_month_day = Vec::new();
                    for day in 1..=dim {
                        t.set_day(day);
                        if is_day_in_byday(by_day.as_ref(), &mut t) {
                            by_month_day.push(day);
                        }
                    }
                    let n = by_month_day.len() as i64;
                    for (i, d) in by_month_day.iter().enumerate() {
                        let i = i as i64;
                        if self.check_set_position(i + 1) || self.check_set_position(i - n) {
                            self.days.push(doy_offset + d);
                        }
                    }
                } else {
                    for coded in by_day.iter().flatten() {
                        let (pos, dow) = rule_day_of_week(&coded.text(), 0);
                        let first_matching = ((dow + 7 - first_dow) % 7) + 1;
                        let last_matching = dim - ((last_dow + 7 - dow) % 7);
                        if pos == 0 {
                            let mut day = first_matching;
                            while day <= dim {
                                self.days.push(doy_offset + day);
                                day += 7;
                            }
                        } else if pos > 0 {
                            let md = first_matching + (pos - 1) * 7;
                            if md <= dim {
                                self.days.push(doy_offset + md);
                            }
                        } else {
                            let md = last_matching + (pos + 1) * 7;
                            if md > 0 {
                                self.days.push(doy_offset + md);
                            }
                        }
                    }
                }
            }
            self.days.sort();
        } else if count == 2 && has(&parts, "BYDAY") && has(&parts, "BYMONTHDAY") {
            let monthdays = nums(self, "BYMONTHDAY");
            for day in self.expand_by_day(year) {
                let (_, _, d) = from_day_of_year(day, year);
                if monthdays.contains(&d) {
                    self.days.push(day);
                }
            }
        } else if count == 3 && has(&parts, "BYDAY") && has(&parts, "BYMONTHDAY") && has(&parts, "BYMONTH") {
            let (monthdays, months) = (nums(self, "BYMONTHDAY"), nums(self, "BYMONTH"));
            for day in self.expand_by_day(year) {
                let (_, m, d) = from_day_of_year(day, year);
                if months.contains(&m) && monthdays.contains(&d) {
                    self.days.push(day);
                }
            }
        } else if count == 2 && has(&parts, "BYDAY") && has(&parts, "BYWEEKNO") {
            let weeks = nums(self, "BYWEEKNO");
            for day in self.expand_by_day(year) {
                let (y, m, d) = from_day_of_year(day, year);
                let weekno = Time::date(y, m, d).week_number(wkst);
                // ical.js tests indexOf(...) as a truth: not found, or found anywhere but first
                if weeks.iter().position(|w| *w == weekno) != Some(0) {
                    self.days.push(day);
                }
            }
        } else if count == 3 && has(&parts, "BYDAY") && has(&parts, "BYWEEKNO") && has(&parts, "BYMONTHDAY") {
            // nothing
        } else if count == 1 && has(&parts, "BYYEARDAY") {
            let d = nums(self, "BYYEARDAY");
            self.days.extend(d);
        } else if count == 2 && has(&parts, "BYYEARDAY") && has(&parts, "BYDAY") {
            let diy = if is_leap_year(year) { 366 } else { 365 };
            let expanded: std::collections::HashSet<i64> = self.expand_by_day(year).into_iter().collect();
            for doy in nums(self, "BYYEARDAY") {
                let doy = if doy < 0 { doy + diy + 1 } else { doy };
                if expanded.contains(&doy) {
                    self.days.push(doy);
                }
            }
        } else {
            self.days = Vec::new();
        }
        let diy = if is_leap_year(year) { 366 } else { 365 };
        self.days.sort_by_key(|d| if *d < 0 { d + diy + 1 } else { *d });
    }

    fn expand_by_day(&mut self, year: i64) -> Vec<i64> {
        let mut list = Vec::new();
        let mut tmp = self.last.clone();
        tmp.set_year(year);
        tmp.set_month(1);
        tmp.set_day(1);
        tmp.set_is_date(true);
        let start_dow = tmp.day_of_week(0);
        tmp.set_month(12);
        tmp.set_day(31);
        tmp.set_is_date(true);
        let end_dow = tmp.day_of_week(0);
        let end_year_day = tmp.day_of_year();
        for day in self.bd("BYDAY").cloned().unwrap_or_default() {
            let (pos, dow) = rule_day_of_week(&day.text(), 0);
            if pos == 0 {
                let mut doy = ((dow + 7 - start_dow) % 7) + 1;
                while doy <= end_year_day {
                    list.push(doy);
                    doy += 7;
                }
            } else if pos > 0 {
                let first = if dow >= start_dow { dow - start_dow + 1 } else { dow - start_dow + 8 };
                list.push(first + (pos - 1) * 7);
            } else {
                let pos = -pos;
                let last = if dow <= end_dow { end_year_day - end_dow + dow } else { end_year_day - end_dow + dow - 7 };
                list.push(last - (pos - 1) * 7);
            }
        }
        list
    }

    fn check_set_position(&self, pos: i64) -> bool {
        self.has_by_data("BYSETPOS") && self.bd("BYSETPOS").is_some_and(|v| v.contains(&Pv::N(pos)))
    }

    fn check_contract_restriction(&self, t: &str, v: Pv) -> bool {
        match self.bd(t) {
            Some(vals) if self.rule_map(t) == Some(CONTRACT) => vals.contains(&v),
            _ => true,
        }
    }

    fn check_contracting_rules(&mut self) -> bool {
        let dow = self.last.day_of_week(0);
        let week_no = self.last.week_number(self.rule.wkst);
        let doy = self.last.day_of_year();
        let f = self.last.fields();
        self.check_contract_restriction("BYSECOND", Pv::N(f.second))
            && self.check_contract_restriction("BYMINUTE", Pv::N(f.minute))
            && self.check_contract_restriction("BYHOUR", Pv::N(f.hour))
            && self.check_contract_restriction("BYDAY", Pv::S(numeric_day_to_ical(dow, 0)))
            && self.check_contract_restriction("BYWEEKNO", Pv::N(week_no))
            && self.check_contract_restriction("BYMONTHDAY", Pv::N(f.day))
            && self.check_contract_restriction("BYMONTH", Pv::N(f.month))
            && self.check_contract_restriction("BYYEARDAY", Pv::N(doy))
    }
}

/// Whose reading of a repeating event to follow where they differ.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rules {
    /// RFC 5545: every RRULE counts. For calendars that don't come from a Nextcloud connection.
    #[default]
    Standard,
    /// As Nextcloud's server (sabre/vobject) reads it, for calendars on a Nextcloud connection: as the standard, except
    /// that only an event's first RRULE counts, so the dates shown are the ones the server's reminders and searches use.
    NextcloudServer,
}

impl Rules {
    /// The rules for a calendar: Nextcloud's server's when it is on a Nextcloud connection, the standard's otherwise.
    pub fn for_calendar(on_nextcloud: bool) -> Rules {
        if on_nextcloud { Rules::NextcloudServer } else { Rules::Standard }
    }
}

/// The occurrences of a component: its RRULEs and RDATEs merged, EXDATEs left out (ical.js's RecurExpansion).
pub struct RecurExpansion {
    last: Time,
    rule_iterators: Vec<Rc<RefCell<RecurIterator>>>,
    rule_dates: Vec<Time>,
    rule_date_inc: usize,
    rule_date: Option<Time>,
    ex_dates: Vec<Time>,
    ex_date_inc: usize,
    ex_date: Option<Time>,
    /// The occurrence given last: the same moment from two rules (or a rule and an RDATE) is one occurrence.
    given: Option<Time>,
    pub complete: bool,
    object: Work,
}

fn compare_special(a: &mut Time, b: &Time) -> i32 {
    if !a.is_date() && b.clone().is_date() {
        let f = a.fields();
        return Time::date(f.year, f.month, f.day).compare(b);
    }
    a.compare(b)
}

fn extract_dates(c: &Comp, name: &str, zones: &Zones) -> R<Vec<Time>> {
    let mut out: Vec<Time> = Vec::new();
    for p in c.all(name) {
        out.extend(p.times(zones, &c.name)?);
    }
    // of the same moment the last one written comes first
    out.reverse();
    out.sort_by_cached_key(|t| t.clone().unix());
    zones.check()?;
    Ok(out)
}

impl RecurExpansion {
    pub fn new(c: &Comp, zones: &Zones, dtstart: &Time) -> R<RecurExpansion> {
        RecurExpansion::with_rules(c, zones, dtstart, Rules::Standard)
    }

    pub fn with_rules(c: &Comp, zones: &Zones, dtstart: &Time, rules: Rules) -> R<RecurExpansion> {
        let mut x = RecurExpansion {
            last: dtstart.clone(),
            rule_iterators: Vec::new(),
            rule_dates: Vec::new(),
            rule_date_inc: 0,
            rule_date: None,
            ex_dates: Vec::new(),
            ex_date_inc: 0,
            ex_date: None,
            given: None,
            complete: false,
            object: zones.work.clone(),
        };
        if !c.has("rdate") && !c.has("rrule") && !c.has("recurrence-id") {
            x.rule_date = Some(x.last.clone());
            x.complete = true;
            return Ok(x);
        }
        if c.has("rdate") {
            x.rule_dates = extract_dates(c, "rdate", zones)?;
            // DTSTART is always the first occurrence (RFC 5545 3.8.5.2); with a rule the rule gives it, without one it
            // joins the RDATEs (ical.js left it out)
            if !c.has("rrule") {
                let i = binsearch_insert(&x.rule_dates, dtstart, |a, b| a.clone().compare(b));
                x.rule_dates.insert(i, dtstart.clone());
            }
            if let Some(first) = x.rule_dates.first()
                && first.clone().compare(dtstart) < 0
            {
                x.rule_date_inc = 0;
                x.last = first.clone();
            } else {
                x.rule_date_inc = binsearch_insert(&x.rule_dates, &x.last, |a, b| a.clone().compare(b));
            }
            x.rule_date = x.rule_dates.get(x.rule_date_inc).cloned();
        }
        // Nextcloud's server reads only the first RRULE (sabre/vobject's EventIterator)
        let counted = if rules == Rules::NextcloudServer { 1 } else { usize::MAX };
        for p in c.all("rrule").take(counted) {
            let rule = p.recur()?;
            let mut it = RecurIterator::counted(Rc::new(rule), dtstart.clone(), zones.work.clone())?;
            it.next()?;
            x.rule_iterators.push(Rc::new(RefCell::new(it)));
        }
        if c.has("exdate") {
            x.ex_dates = extract_dates(c, "exdate", zones)?;
            x.ex_date_inc = binsearch_insert(&x.ex_dates, &x.last, |a, b| compare_special(&mut a.clone(), b));
            x.ex_date = x.ex_dates.get(x.ex_date_inc).cloned();
        }
        Ok(x)
    }

    /// The iterator whose next occurrence comes first; finished ones are dropped.
    fn next_recurrence_iter(&mut self) -> Option<Rc<RefCell<RecurIterator>>> {
        let mut len = self.rule_iterators.len();
        if len == 0 {
            return None;
        }
        let mut chosen: Option<Rc<RefCell<RecurIterator>>> = None;
        let mut i = 0;
        while i < len {
            self.object.spend(4);
            let it = self.rule_iterators[i].clone();
            if it.borrow().completed {
                // the finished one itself (ical.js removed the one before it, which was still going)
                self.rule_iterators.remove(i);
                len -= 1;
                continue;
            }
            let t = it.borrow().last.clone();
            let take = match &chosen {
                None => true,
                Some(c) => c.borrow_mut().last.compare(&t) > 0,
            };
            if take {
                chosen = Some(it);
            }
            i += 1;
        }
        chosen
    }

    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> R<Option<Time>> {
        let mut tries = 0;
        loop {
            tries += 1;
            if tries > 501 {
                return err("max tries have occurred, rule may be impossible to fulfill.");
            }
            let mut next = self.rule_date.clone();
            let mut from_rule = next.is_some();
            let iter = self.next_recurrence_iter();
            if next.is_none() && iter.is_none() {
                self.complete = true;
                return Ok(None);
            }
            if let Some(it) = &iter {
                let take = match &mut next {
                    None => true,
                    Some(n) => {
                        let l = it.borrow().last.clone();
                        n.compare(&l) > 0
                    }
                };
                if take {
                    let mut it = it.borrow_mut();
                    next = Some(it.last.clone());
                    from_rule = false;
                    it.next()?;
                }
            }
            if from_rule {
                self.rule_date_inc += 1;
                self.rule_date = self.rule_dates.get(self.rule_date_inc).cloned();
            }
            let Some(next) = next else { continue };
            self.last = next;
            if let Some(ex) = self.ex_date.clone() {
                let c = compare_special(&mut self.last, &ex);
                if c > 0 {
                    self.ex_date_inc += 1;
                    self.ex_date = self.ex_dates.get(self.ex_date_inc).cloned();
                }
                if c == 0 {
                    self.ex_date_inc += 1;
                    self.ex_date = self.ex_dates.get(self.ex_date_inc).cloned();
                    continue;
                }
            }
            if self.given.as_mut().is_some_and(|g| g.compare(&self.last) == 0) {
                continue;
            }
            self.given = Some(self.last.clone());
            return Ok(Some(self.last.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ical::limits;
    use crate::limit_tests::quickly;

    /// The first `n` occurrences of an event with these lines, as the calendar view's ids write them.
    fn occurrences(lines: &str, n: usize) -> Vec<String> {
        occurrences_by(Rules::Standard, lines, n)
    }

    /// The same, read by `rules`.
    fn occurrences_by(rules: Rules, lines: &str, n: usize) -> Vec<String> {
        let src = format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:x\r\n{lines}END:VEVENT\r\nEND:VCALENDAR\r\n");
        let root = super::super::parse(&src).unwrap();
        let z = Zones::of(&root);
        let ev = &root.comps[0];
        let start = ev.first("dtstart").unwrap().time(&z, &ev.name).unwrap();
        let mut x = RecurExpansion::with_rules(ev, &z, &start, rules).unwrap();
        (0..n).map_while(|_| x.next().unwrap()).map(|mut t| t.to_string()).collect()
    }

    #[test]
    fn dtstart_is_an_occurrence_when_only_rdates_repeat_it() {
        assert_eq!(
            occurrences("DTSTART:20260110T090000Z\r\nRDATE:20260120T090000Z\r\n", 10),
            ["2026-01-10T09:00:00Z", "2026-01-20T09:00:00Z"]
        );
        // an RDATE on DTSTART is the same occurrence, and one before it still comes first
        assert_eq!(
            occurrences("DTSTART:20260110T090000Z\r\nRDATE:20260105T090000Z,20260110T090000Z\r\n", 10),
            ["2026-01-05T09:00:00Z", "2026-01-10T09:00:00Z"]
        );
        // EXDATE can still leave it out
        assert_eq!(
            occurrences("DTSTART:20260110T090000Z\r\nRDATE:20260120T090000Z\r\nEXDATE:20260110T090000Z\r\n", 10),
            ["2026-01-20T09:00:00Z"]
        );
    }

    #[test]
    fn dates_a_year_or_month_does_not_have_are_skipped() {
        assert_eq!(
            occurrences("DTSTART;VALUE=DATE:20240229\r\nRRULE:FREQ=YEARLY;COUNT=3\r\n", 10),
            ["2024-02-29", "2028-02-29", "2032-02-29"]
        );
        assert_eq!(
            occurrences("DTSTART;VALUE=DATE:20260131\r\nRRULE:FREQ=MONTHLY;COUNT=4\r\n", 10),
            ["2026-01-31", "2026-03-31", "2026-05-31", "2026-07-31"]
        );
    }

    #[test]
    fn several_rules_go_on_when_one_ends_and_share_occurrences() {
        // Monday 5 January 2026: weekly on Mondays, and daily twice
        assert_eq!(
            occurrences("DTSTART:20260105T090000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=MO\r\nRRULE:FREQ=DAILY;COUNT=2\r\n", 5),
            [
                "2026-01-05T09:00:00Z",
                "2026-01-06T09:00:00Z",
                "2026-01-12T09:00:00Z",
                "2026-01-19T09:00:00Z",
                "2026-01-26T09:00:00Z"
            ]
        );
        // the same order the other way round
        assert_eq!(
            occurrences("DTSTART:20260105T090000Z\r\nRRULE:FREQ=DAILY;COUNT=2\r\nRRULE:FREQ=WEEKLY;BYDAY=MO\r\n", 4),
            ["2026-01-05T09:00:00Z", "2026-01-06T09:00:00Z", "2026-01-12T09:00:00Z", "2026-01-19T09:00:00Z"]
        );
    }

    #[test]
    fn on_a_nextcloud_connection_the_servers_reading_is_followed() {
        let two_rules = "DTSTART:20260105T090000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=MO\r\nRRULE:FREQ=DAILY;COUNT=2\r\n";
        let other_way = "DTSTART:20260105T090000Z\r\nRRULE:FREQ=DAILY;COUNT=2\r\nRRULE:FREQ=WEEKLY;BYDAY=MO\r\n";
        // (rules, event, what the standard gives, what Nextcloud's server gives)
        let cases: [(&str, &str, &[&str], &[&str]); 5] = [
            (
                "two RRULEs: the server counts only the first",
                two_rules,
                &["2026-01-05T09:00:00Z", "2026-01-06T09:00:00Z", "2026-01-12T09:00:00Z", "2026-01-19T09:00:00Z"],
                &["2026-01-05T09:00:00Z", "2026-01-12T09:00:00Z", "2026-01-19T09:00:00Z", "2026-01-26T09:00:00Z"],
            ),
            (
                "two RRULEs the other way round",
                other_way,
                &["2026-01-05T09:00:00Z", "2026-01-06T09:00:00Z", "2026-01-12T09:00:00Z", "2026-01-19T09:00:00Z"],
                &["2026-01-05T09:00:00Z", "2026-01-06T09:00:00Z"],
            ),
            (
                "yearly from 29 February: leap years only, for both",
                "DTSTART;VALUE=DATE:20240229\r\nRRULE:FREQ=YEARLY;COUNT=3\r\n",
                &["2024-02-29", "2028-02-29", "2032-02-29"],
                &["2024-02-29", "2028-02-29", "2032-02-29"],
            ),
            (
                "RDATE alone: DTSTART is an occurrence, for both",
                "DTSTART:20260110T090000Z\r\nRDATE:20260120T090000Z\r\n",
                &["2026-01-10T09:00:00Z", "2026-01-20T09:00:00Z"],
                &["2026-01-10T09:00:00Z", "2026-01-20T09:00:00Z"],
            ),
            (
                // the server reads only the RDATEs here and drops the rule; the user chose to show every occurrence
                "a rule and an RDATE: every occurrence and the extra date, for both (unlike the server)",
                "DTSTART:20260105T090000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=MO;COUNT=3\r\nRDATE:20260107T090000Z\r\n",
                &["2026-01-05T09:00:00Z", "2026-01-07T09:00:00Z", "2026-01-12T09:00:00Z", "2026-01-19T09:00:00Z"],
                &["2026-01-05T09:00:00Z", "2026-01-07T09:00:00Z", "2026-01-12T09:00:00Z", "2026-01-19T09:00:00Z"],
            ),
        ];
        for (what, lines, standard, server) in cases {
            assert_eq!(occurrences_by(Rules::Standard, lines, 4), standard, "standard: {what}");
            assert_eq!(occurrences_by(Rules::NextcloudServer, lines, 4), server, "Nextcloud: {what}");
        }
        assert_eq!(Rules::for_calendar(true), Rules::NextcloudServer);
        assert_eq!(Rules::for_calendar(false), Rules::Standard);
    }

    #[test]
    fn rule_values_out_of_range_are_refused() {
        // a trailing letter skipped the range check; so did an exponent ("1e-17" is about 1),
        // and the leading digits, 1e17, were kept
        for v in [
            "FREQ=DAILY;BYHOUR=99999999999999999x",
            "FREQ=DAILY;BYHOUR=99999999999999999e-17",
            "FREQ=MONTHLY;BYMONTHDAY=-99999999999999999e-17",
            "FREQ=YEARLY;BYYEARDAY=99999999999999999x",
            "FREQ=YEARLY;BYSETPOS=99999999999999999e-17",
        ] {
            assert!(Recur::from_ical(v).is_err(), "{v}");
        }
        // INTERVAL had no upper bound
        assert!(Recur::from_ical("FREQ=DAILY;INTERVAL=99999999999999999").is_err());
        assert!(Recur::from_ical(&format!("FREQ=DAILY;INTERVAL={}", limits::MAX_INTERVAL + 1)).is_err());
        assert_eq!(
            Recur::from_ical(&format!("FREQ=DAILY;INTERVAL={}", limits::MAX_INTERVAL)).unwrap().interval,
            limits::MAX_INTERVAL
        );
        assert_eq!(
            Recur::from_ical("FREQ=DAILY;BYHOUR=+7,23").unwrap().part("BYHOUR"),
            Some(&vec![Pv::N(7), Pv::N(23)])
        );
    }

    #[test]
    fn a_rule_that_never_finds_its_first_day_gives_up() {
        // the fifth Monday of every fourth February never comes, and setting the rule up looped for ever
        let r = quickly(20, || {
            let rule = Rc::new(Recur::from_ical("FREQ=MONTHLY;INTERVAL=48;BYDAY=5MO").unwrap());
            RecurIterator::new(rule, Time::new(2025, 2, 1, 9, 0, 0, false, super::super::Zone::Utc))
                .map(|it| it.completed)
        });
        assert!(r.is_err() || r == Ok(true), "{r:?}");
    }

    #[test]
    fn the_largest_interval_takes_no_time() {
        let n = quickly(20, || {
            let rule = Rc::new(Recur::from_ical(&format!("FREQ=WEEKLY;INTERVAL={}", limits::MAX_INTERVAL)).unwrap());
            let mut it =
                RecurIterator::new(rule, Time::new(2025, 2, 1, 9, 0, 0, false, super::super::Zone::Utc)).unwrap();
            (0..10).filter_map(|_| it.next().ok().flatten()).count()
        });
        assert!(n >= 1);
    }
}
