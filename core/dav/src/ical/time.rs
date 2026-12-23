// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the MPL was not
// distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/ (and in LICENSES/MPL-2.0.txt).
// Derived from ical.js 2.2.1 (https://github.com/kewisch/ical.js), Portions Copyright (C) Philipp Kewisch and the
// ical.js contributors. Changes for Brevduva: Copyright 2026 Martin Dahl. The rest of this crate is Apache-2.0.

//! ical.js's Time, Timezone and Duration. A time keeps its fields as set and is put right (normalised) the next time one
//! is read, exactly as ical.js does: the repeat rules depend on that order, so every read here goes through the getters.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use brevduva_time::{self as bt, EPOCH_WALL, TimeZone};

use super::{Comp, R, err, js_slice, strict_int};

pub const SUNDAY: i64 = 1;
pub const THURSDAY: i64 = 5;
pub const DEFAULT_WEEK_START: i64 = 2;

pub fn is_leap_year(y: i64) -> bool {
    if y <= 1752 { y % 4 == 0 } else { (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 }
}

pub fn days_in_month(m: i64, y: i64) -> i64 {
    const D: [i64; 13] = [0, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=12).contains(&m) {
        return 30;
    }
    D[m as usize] + if m == 2 && is_leap_year(y) { 1 } else { 0 }
}

pub const DAYS_IN_YEAR_PASSED_MONTH: [[i64; 13]; 2] = [
    [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334, 365],
    [0, 31, 60, 91, 121, 152, 182, 213, 244, 274, 305, 335, 366],
];

fn leap_index(y: i64) -> usize {
    if is_leap_year(y) { 1 } else { 0 }
}

/// Days since 1970-01-01 of a (proleptic Gregorian) date, as Date.UTC counts them.
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The fields of a time, possibly not normalised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Raw {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub is_date: bool,
}

/// ical.js's Time.adjust on the fields themselves.
pub fn adjust(t: &mut Raw, days: i64, hours: i64, minutes: i64, seconds: i64) {
    let mut days_overflow = 0;
    if !t.is_date {
        let second = t.second + seconds;
        t.second = second % 60;
        let mut minutes_overflow = second / 60;
        if t.second < 0 {
            t.second += 60;
            minutes_overflow -= 1;
        }
        let minute = t.minute + minutes + minutes_overflow;
        t.minute = minute % 60;
        let mut hours_overflow = minute / 60;
        if t.minute < 0 {
            t.minute += 60;
            hours_overflow -= 1;
        }
        let hour = t.hour + hours + hours_overflow;
        t.hour = hour % 24;
        days_overflow = hour / 24;
        if t.hour < 0 {
            t.hour += 24;
            days_overflow -= 1;
        }
    }
    let years_overflow = if t.month > 12 {
        (t.month - 1) / 12
    } else if t.month < 1 {
        t.month / 12 - 1
    } else {
        0
    };
    t.year += years_overflow;
    t.month -= 12 * years_overflow;
    let mut day = t.day.saturating_add(days).saturating_add(days_overflow);
    // Month by month, as ical.js does, but whole cycles of years at once when the day count is that large: 400 years
    // are always 146,097 days in the Gregorian calendar (after 1752 here), 4 years 1461 in the Julian one (up to 1752).
    // So a day count of any size is put right at once instead of in a hundred trillion rounds.
    if day > 0 {
        loop {
            if day > 146_097 && t.year > 1752 {
                let q = (day - 1) / 146_097;
                t.year += 400 * q;
                day -= 146_097 * q;
            } else if day > 1461 && t.year + 4 <= 1752 {
                let q = ((day - 1) / 1461).min((1752 - t.year) / 4);
                t.year += 4 * q;
                day -= 1461 * q;
            }
            let dim = days_in_month(t.month, t.year);
            if day <= dim {
                break;
            }
            t.month += 1;
            if t.month > 12 {
                t.year += 1;
                t.month = 1;
            }
            day -= dim;
        }
    } else {
        while day <= 0 {
            if day <= -146_097 && t.year - 400 > 1752 {
                let q = (-day / 146_097).min((t.year - 1753) / 400);
                t.year -= 400 * q;
                day += 146_097 * q;
            } else if day <= -1461 && t.year <= 1752 {
                let q = -day / 1461;
                t.year -= 4 * q;
                day += 1461 * q;
            }
            if day > 0 {
                break;
            }
            if t.month == 1 {
                t.year -= 1;
                t.month = 12;
            } else {
                t.month -= 1;
            }
            day += days_in_month(t.month, t.year);
        }
    }
    t.day = day;
}

#[derive(Clone)]
pub enum Zone {
    Utc,
    /// No zone: read in this computer's zone when a moment is needed.
    Floating,
    Tz(Rc<Tz>),
}

impl Zone {
    pub fn tzid(&self) -> &str {
        match self {
            Zone::Utc => "UTC",
            Zone::Floating => "floating",
            Zone::Tz(z) => &z.tzid,
        }
    }

    pub fn is_utc(&self) -> bool {
        matches!(self, Zone::Utc)
    }

    /// Floating time (events.ts's floating(): no zone, the local one, or one called "floating").
    pub fn is_floating(&self) -> bool {
        matches!(self, Zone::Floating) || self.tzid() == "floating"
    }

    /// The zone's offset from UTC at this time, in seconds.
    pub fn offset_for(&self, t: &mut Time) -> i64 {
        match self {
            Zone::Utc | Zone::Floating => 0,
            Zone::Tz(z) => {
                t.norm();
                z.utc_offset(&t.t)
            }
        }
    }
}

impl std::fmt::Debug for Zone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.tzid())
    }
}

#[derive(Debug, Clone)]
pub struct Time {
    t: Raw,
    pending: bool,
    pub zone: Zone,
}

fn pad2(n: i64) -> String {
    format!("{n:02}")
}

impl Time {
    /// `new ICAL.Time()`: year 0, January 1st, floating.
    pub fn blank() -> Time {
        Time { t: Raw { year: 0, month: 1, day: 1, ..Raw::default() }, pending: false, zone: Zone::Floating }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        year: i64,
        month: i64,
        day: i64,
        hour: i64,
        minute: i64,
        second: i64,
        is_date: bool,
        zone: Zone,
    ) -> Time {
        let mut t = Time { t: Raw { year, month, day, hour, minute, second, is_date }, pending: true, zone };
        if is_date {
            t.t.hour = 0;
            t.t.minute = 0;
            t.t.second = 0;
        }
        t
    }

    pub fn date(year: i64, month: i64, day: i64) -> Time {
        Time::new(year, month, day, 0, 0, 0, true, Zone::Floating)
    }

    /// `2024-01-02` → a date.
    pub fn from_date_string(v: &str) -> R<Time> {
        Ok(Time::date(
            strict_int(&js_slice(v, 0, 4))?,
            strict_int(&js_slice(v, 5, 7))?,
            strict_int(&js_slice(v, 8, 10))?,
        ))
    }

    /// Time.fromString without a property (UNTIL): a `Z` makes it UTC, otherwise it is floating.
    pub fn from_string(v: &str) -> R<Time> {
        if v.chars().count() <= 10 {
            return Time::from_date_string(v);
        }
        if v.chars().count() < 19 {
            return err(format!("invalid date-time value: \"{v}\""));
        }
        let n = |a, b| strict_int(&js_slice(v, a, b));
        let zone = if v.ends_with('Z') { Zone::Utc } else { Zone::Floating };
        Ok(Time::new(n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?, false, zone))
    }

    /// A moment (ms since 1970) as a time in UTC, or (`utc` false) in this computer's zone, floating.
    pub fn from_ms(ms: i64, utc: bool) -> Time {
        // 1970-01-01 00:00 (as a wall-clock time, in either case) where the moment is past what can be read
        let dt = if utc {
            bt::utc_datetime(ms)
        } else {
            bt::moment(ms).map(|t| t.to_zoned_datetime(TimeZone::system()).datetime())
        }
        .unwrap_or(EPOCH_WALL);
        let (y, mo, d, h, mi, s) = (dt.year(), dt.month(), dt.day(), dt.hour(), dt.minute(), dt.second());
        let mut t = Time::blank();
        t.zone = if utc { Zone::Utc } else { Zone::Floating };
        t.set_year(y as i64);
        t.set_month(mo as i64);
        t.set_day(d as i64);
        t.set_hour(h as i64);
        t.set_minute(mi as i64);
        t.set_second(s as i64);
        t
    }

    pub fn now_utc() -> Time {
        Time::from_ms(bt::now_ms(), true)
    }

    pub(crate) fn norm(&mut self) {
        if self.pending {
            if self.t.is_date {
                self.t.hour = 0;
                self.t.minute = 0;
                self.t.second = 0;
            }
            adjust(&mut self.t, 0, 0, 0, 0);
            self.pending = false;
        }
    }

    pub fn year(&mut self) -> i64 {
        self.norm();
        self.t.year
    }
    pub fn month(&mut self) -> i64 {
        self.norm();
        self.t.month
    }
    pub fn day(&mut self) -> i64 {
        self.norm();
        self.t.day
    }
    pub fn hour(&mut self) -> i64 {
        self.norm();
        self.t.hour
    }
    pub fn minute(&mut self) -> i64 {
        self.norm();
        self.t.minute
    }
    pub fn second(&mut self) -> i64 {
        self.norm();
        self.t.second
    }
    pub fn is_date(&mut self) -> bool {
        self.norm();
        self.t.is_date
    }

    pub fn set_year(&mut self, v: i64) {
        self.t.year = v;
        self.pending = true;
    }
    pub fn set_month(&mut self, v: i64) {
        self.t.month = v;
        self.pending = true;
    }
    pub fn set_day(&mut self, v: i64) {
        self.t.day = v;
        self.pending = true;
    }
    pub fn set_hour(&mut self, v: i64) {
        self.t.hour = v;
        self.pending = true;
    }
    pub fn set_minute(&mut self, v: i64) {
        self.t.minute = v;
        self.pending = true;
    }
    pub fn set_second(&mut self, v: i64) {
        self.t.second = v;
        self.pending = true;
    }
    pub fn set_is_date(&mut self, v: bool) {
        if v && !self.t.is_date {
            adjust(&mut self.t, 0, 0, 0, 0);
        }
        self.t.is_date = v;
        self.pending = true;
    }

    /// Fields by name, for the repeat rules (second, minute, hour, day, month, year).
    pub fn get(&mut self, f: &str) -> i64 {
        match f {
            "second" => self.second(),
            "minute" => self.minute(),
            "hour" => self.hour(),
            "day" | "monthday" => self.day(),
            "month" => self.month(),
            _ => self.year(),
        }
    }
    pub fn set(&mut self, f: &str, v: i64) {
        match f {
            "second" => self.set_second(v),
            "minute" => self.set_minute(v),
            "hour" => self.set_hour(v),
            "day" | "monthday" => self.set_day(v),
            "month" => self.set_month(v),
            _ => self.set_year(v),
        }
    }

    /// Adds to the fields as they are (Time.adjust), not normalising first.
    pub fn adjust(&mut self, days: i64, hours: i64, minutes: i64, seconds: i64) {
        adjust(&mut self.t, days, hours, minutes, seconds);
    }

    /// The fields after normalising.
    pub fn fields(&mut self) -> Raw {
        self.norm();
        self.t
    }

    pub fn day_of_week(&mut self, week_start: i64) -> i64 {
        let first = if week_start == 0 { SUNDAY } else { week_start };
        let (year, month, day) = (self.year(), self.month(), self.day());
        let q = day;
        let m = month + if month < 3 { 12 } else { 0 };
        let y = year - if month < 3 { 1 } else { 0 };
        let mut h = q + y + ((m + 1) * 26) / 10 + y / 4;
        h += (y / 100) * 6 + y / 400;
        ((h + 7 - first) % 7) + 1
    }

    pub fn day_of_year(&mut self) -> i64 {
        let (year, month, day) = (self.year(), self.month(), self.day());
        DAYS_IN_YEAR_PASSED_MONTH[leap_index(year)][(month - 1).clamp(0, 12) as usize] + day
    }

    pub fn start_doy_week(&mut self, first_dow: i64) -> i64 {
        let first = if first_dow == 0 { SUNDAY } else { first_dow };
        let mut delta = self.day_of_week(0) - first;
        if delta < 0 {
            delta += 7;
        }
        self.day_of_year() - delta
    }

    pub fn nth_week_day(&mut self, dow: i64, pos: i64) -> i64 {
        let dim = days_in_month(self.month(), self.year());
        let mut pos = pos;
        let mut start = 0;
        let mut other = self.clone();
        let mut weekday;
        if pos >= 0 {
            other.set_day(1);
            if pos != 0 {
                pos -= 1;
            }
            start = other.day();
            let start_dow = other.day_of_week(0);
            let mut offset = dow - start_dow;
            if offset < 0 {
                offset += 7;
            }
            start += offset;
            start -= dow;
            weekday = dow;
        } else {
            other.set_day(dim);
            let end_dow = other.day_of_week(0);
            pos += 1;
            weekday = end_dow - dow;
            if weekday < 0 {
                weekday += 7;
            }
            weekday = dim - weekday;
        }
        weekday += pos * 7;
        start + weekday
    }

    pub fn is_nth_week_day(&mut self, dow: i64, pos: i64) -> bool {
        let d = self.day_of_week(0);
        if pos == 0 && d == dow {
            return true;
        }
        self.nth_week_day(dow, pos) == self.day()
    }

    pub fn week_one_starts(year: i64, week_start: i64) -> Time {
        let mut t = Time::date(year, 1, 1);
        let dow = t.day_of_week(0);
        let wkst = if week_start == 0 { DEFAULT_WEEK_START } else { week_start };
        if dow > THURSDAY {
            let d = t.day();
            t.set_day(d + 7);
        }
        if wkst > THURSDAY {
            let d = t.day();
            t.set_day(d - 7);
        }
        let d = t.day();
        t.set_day(d - (dow - wkst));
        t
    }

    pub fn week_number(&mut self, week_start: i64) -> i64 {
        let mut dt = self.clone();
        dt.set_is_date(true);
        let mut isoyear = self.year();
        let mut week1;
        if dt.month() == 12 && dt.day() > 25 {
            week1 = Time::week_one_starts(isoyear + 1, week_start);
            if dt.compare(&week1) < 0 {
                week1 = Time::week_one_starts(isoyear, week_start);
            } else {
                isoyear += 1;
            }
        } else {
            week1 = Time::week_one_starts(isoyear, week_start);
            if dt.compare(&week1) < 0 {
                isoyear -= 1;
                week1 = Time::week_one_starts(isoyear, week_start);
            }
        }
        let _ = isoyear;
        let days_between = dt.subtract_date(&week1) as f64 / 86400.0;
        (days_between / 7.0).trunc() as i64 + 1
    }

    pub fn add_duration(&mut self, d: &Duration) {
        let mult = if d.neg { -1 } else { 1 };
        let second = self.second() + mult * d.seconds;
        let minute = self.minute() + mult * d.minutes;
        let hour = self.hour() + mult * d.hours;
        let day = self.day() + mult * d.days + mult * 7 * d.weeks;
        self.set_second(second);
        self.set_minute(minute);
        self.set_hour(hour);
        self.set_day(day);
    }

    pub fn utc_offset(&mut self) -> i64 {
        let z = self.zone.clone();
        z.offset_for(self)
    }

    /// Seconds since 1970 (a floating time counts as UTC here, as in ical.js).
    pub fn unix(&mut self) -> i64 {
        let offset = self.utc_offset();
        let t = self.fields();
        days_from_civil(t.year, t.month, t.day) * 86400 + t.hour * 3600 + t.minute * 60 + t.second - offset
    }

    pub fn compare(&mut self, other: &Time) -> i32 {
        let a = self.unix();
        let b = other.clone().unix();
        (a > b) as i32 - (b > a) as i32
    }

    /// The difference in wall-clock time, in seconds.
    pub fn subtract_date(&mut self, other: &Time) -> i64 {
        let mut o = other.clone();
        (self.unix() + self.utc_offset()) - (o.unix() + o.utc_offset())
    }

    pub fn subtract_date_tz(&mut self, other: &Time) -> i64 {
        self.unix() - other.clone().unix()
    }

    pub fn convert_to_zone(&self, zone: &Zone) -> Time {
        let mut copy = self.clone();
        if !copy.is_date() && self.zone.tzid() != zone.tzid() {
            convert_time(&mut copy, &self.zone, zone);
        }
        copy.zone = zone.clone();
        copy
    }

    /// `2024-01-02` or `2024-01-02T03:04:05`, with `Z` in UTC.
    #[allow(clippy::inherent_to_string_shadow_display, clippy::inherent_to_string)]
    pub fn to_string(&mut self) -> String {
        let t = self.fields();
        let mut r = format!("{}-{}-{}", t.year, pad2(t.month), pad2(t.day));
        if !t.is_date {
            r.push_str(&format!("T{}:{}:{}", pad2(t.hour), pad2(t.minute), pad2(t.second)));
            if self.zone.is_utc() {
                r.push('Z');
            }
        }
        r
    }

    /// As written in a file: `20240102` or `20240102T030405(Z)`.
    pub fn to_ical(&mut self) -> String {
        let t = self.fields();
        let mut r = format!("{:04}{}{}", t.year, pad2(t.month), pad2(t.day));
        if !t.is_date {
            r.push_str(&format!("T{}{}{}", pad2(t.hour), pad2(t.minute), pad2(t.second)));
            if self.zone.is_utc() {
                r.push('Z');
            }
        }
        r
    }

    /// The moment (ms since 1970) as JS's toJSDate gives it: a floating time in this computer's zone.
    pub fn to_ms(&mut self) -> i64 {
        if matches!(self.zone, Zone::Floating) {
            let t = self.fields();
            local_ms(
                t.year,
                t.month,
                t.day,
                if t.is_date { 0 } else { t.hour },
                if t.is_date { 0 } else { t.minute },
                if t.is_date { 0 } else { t.second },
            )
        } else {
            self.unix() * 1000
        }
    }
}

/// A wall-clock time in this computer's zone as ms since 1970, as `new Date(y, m, d, h, mi, s)` reads it: the earlier of
/// two (clocks going back), or with the offset from before a gap (clocks going forward).
pub fn local_ms(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
    local_ms_in(&TimeZone::system(), y, mo, d, h, mi, s)
}

/// [`local_ms`] in a given zone. Outside the moments jiff can hold (years past ±9999) it is worked out with the zone's
/// offset at the nearest end of that range; a day that is no day at all (30 February) is read as UTC, and a clock time
/// that is none (25:00) as 1970-01-01 00:00, as it always has been.
fn local_ms_in(tz: &TimeZone, y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
    let utc = |y, mo, d, h, mi, s| (days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + s) * 1000;
    // a real day of the proleptic Gregorian calendar in the years chrono read (it repeats every 400 years)
    let real_day = (-262_143..=262_142).contains(&y)
        && bt::Date::new(2000 + y.rem_euclid(400) as i16, mo.clamp(0, 13) as i8, d.clamp(0, 32) as i8).is_ok();
    if !real_day {
        return utc(y, mo, d, h, mi, s);
    }
    let clock = (0..24).contains(&h) && (0..60).contains(&mi) && (0..60).contains(&s);
    let (y, mo, d, h, mi, s) = if clock { (y, mo, d, h, mi, s) } else { (1970, 1, 1, 0, 0, 0) };
    let wall = bt::Date::new(y as i16, mo as i8, d as i8).ok().filter(|_| (-9999..=9999).contains(&y));
    if let Some(t) =
        wall.and_then(|day| tz.to_ambiguous_timestamp(day.at(h as i8, mi as i8, s as i8, 0)).compatible().ok())
    {
        return t.as_millisecond();
    }
    let edge = if y < 0 { bt::Timestamp::MIN } else { bt::Timestamp::MAX };
    utc(y, mo, d, h, mi, s) - i64::from(tz.to_offset(edge).seconds()) * 1000
}

/// Timezone.convert_time.
fn convert_time(tt: &mut Time, from: &Zone, to: &Zone) {
    if tt.is_date() || from.tzid() == to.tzid() || matches!(from, Zone::Floating) || matches!(to, Zone::Floating) {
        tt.zone = to.clone();
        return;
    }
    let off = from.offset_for(tt);
    tt.adjust(0, 0, 0, -off);
    // the offset of the moment itself: read as a wall-clock time, a UTC time near a clock change got the wrong one
    let off = match to {
        Zone::Tz(z) => {
            tt.norm();
            z.utc_offset_of_utc(&tt.t).unwrap_or_else(|| z.utc_offset(&tt.t))
        }
        _ => to.offset_for(tt),
    };
    tt.adjust(0, 0, 0, off);
}

// ---- durations ----

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Duration {
    pub weeks: i64,
    pub days: i64,
    pub hours: i64,
    pub minutes: i64,
    pub seconds: i64,
    pub neg: bool,
}

impl Duration {
    pub fn from_seconds(s: i64) -> Duration {
        let mut secs = s.abs();
        let mut d = Duration { neg: s < 0, days: secs / 86400, ..Duration::default() };
        if d.days % 7 == 0 {
            d.weeks = d.days / 7;
            d.days = 0;
        }
        secs -= (d.days + 7 * d.weeks) * 86400;
        d.hours = secs / 3600;
        secs -= d.hours * 3600;
        d.minutes = secs / 60;
        secs -= d.minutes * 60;
        d.seconds = secs;
        d
    }

    pub fn to_seconds(&self) -> i64 {
        // saturating: a duration is at most limits::MAX_DURATION_SECS when read, but one made in code could be anything
        let s = self
            .seconds
            .saturating_add(self.minutes.saturating_mul(60))
            .saturating_add(self.hours.saturating_mul(3600))
            .saturating_add(self.days.saturating_mul(86400))
            .saturating_add(self.weeks.saturating_mul(7 * 86400));
        if self.neg { -s } else { s }
    }

    pub fn from_string(v: &str) -> R<Duration> {
        let mut d = Duration::default();
        let mut rest = v;
        let mut chunks = 0;
        while let Some(pos) = rest.find(['P', 'D', 'W', 'H', 'M', 'T', 'S']) {
            let letter = rest.as_bytes()[pos];
            let number = &rest[..pos];
            rest = &rest[pos + 1..];
            let field = match letter {
                b'P' => {
                    d.neg = number == "-";
                    chunks += 1;
                    continue;
                }
                b'T' => continue,
                b'D' => &mut d.days,
                b'W' => &mut d.weeks,
                b'H' => &mut d.hours,
                b'M' => &mut d.minutes,
                _ => &mut d.seconds,
            };
            if number.is_empty() {
                return err(format!("invalid duration value: Missing number before \"{}\"", letter as char));
            }
            *field = super::parse_int(number)
                .map_or_else(|| err(format!("invalid duration value: Invalid number \"{number}\"")), Ok)?;
            chunks += 1;
        }
        if chunks < 2 {
            return err(format!("invalid duration value: Not enough duration components in \"{v}\""));
        }
        // P99999999999999999D is read, but a time that far off takes for ever to put right and its seconds don't fit
        if [d.seconds, d.minutes, d.hours, d.days, d.weeks]
            .iter()
            .any(|n| n.unsigned_abs() > super::limits::MAX_DURATION_SECS as u64)
            || (Duration { neg: false, ..d }).to_seconds() > super::limits::MAX_DURATION_SECS
        {
            return err(format!("invalid duration value: longer than 100 years \"{v}\""));
        }
        Ok(d)
    }
}

// ---- time zones ----

#[derive(Debug, Clone, Copy)]
struct Change {
    r: Raw,
    utc_offset: i64,
    prev_utc_offset: i64,
    is_daylight: bool,
}

fn cmp_change(a: &Raw, b: &Raw) -> i32 {
    let ka = (a.year, a.month, a.day, a.hour, a.minute, a.second);
    let kb = (b.year, b.month, b.day, b.hour, b.minute, b.second);
    match ka.cmp(&kb) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// ical.js's binsearchInsert.
pub fn binsearch_insert<T, S>(list: &[T], seek: &S, mut cmp: impl FnMut(&S, &T) -> i32) -> usize {
    if list.is_empty() {
        return 0;
    }
    let (mut low, mut high) = (0i64, list.len() as i64 - 1);
    let (mut mid, mut c) = (0i64, 0);
    while low <= high {
        mid = low + (high - low) / 2;
        c = cmp(seek, &list[mid as usize]);
        if c < 0 {
            high = mid - 1;
        } else if c > 0 {
            low = mid + 1;
        } else {
            break;
        }
    }
    if c > 0 { mid as usize + 1 } else { mid as usize }
}

/// A VTIMEZONE: when its offset changes, worked out as far as needed.
pub struct Tz {
    pub tzid: String,
    comp: Comp,
    changes: RefCell<Vec<Change>>,
    /// The last year the changes are worked out for; None before they are.
    expanded_until: Cell<Option<i64>>,
    work: super::Work,
}

impl std::fmt::Debug for Tz {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.tzid)
    }
}

const EXTRA_COVERAGE: i64 = 5;

impl Tz {
    pub fn new(tzid: &str, comp: Comp) -> Tz {
        Tz::counted(tzid, comp, super::Work::default())
    }

    /// A zone of a calendar object, whose work counts with the rest of the object's.
    pub(crate) fn counted(tzid: &str, comp: Comp, work: super::Work) -> Tz {
        Tz { tzid: tzid.into(), comp, changes: RefCell::default(), expanded_until: Cell::new(None), work }
    }

    fn ensure_coverage(&self, year: i64) {
        let min = i64::from(bt::local_now().year());
        let end = year.max(min) + EXTRA_COVERAGE;
        // (a zone without any change is one worked out too)
        if self.expanded_until.get().is_none_or(|y| y < year) && !self.work.spent() {
            let mut changes = self.changes.borrow_mut();
            // worked out again from the start: without this each later year asked for added every change once more
            changes.clear();
            for c in &self.comp.comps {
                expand_component(c, end, &mut changes, &self.work);
            }
            if changes.len() >= super::limits::MAX_TZ_CHANGES {
                eprintln!(
                    "brevduva: time zone {} has more than {} offset changes; only those are used",
                    self.tzid,
                    super::limits::MAX_TZ_CHANGES
                );
            }
            self.work.spend(changes.len() as u64);
            changes.sort_by(|a, b| cmp_change(&a.r, &b.r).cmp(&0));
            self.expanded_until.set(Some(end));
        }
    }

    /// The offset from UTC (seconds) at a wall-clock time in this zone.
    pub fn utc_offset(&self, tt: &Raw) -> i64 {
        self.ensure_coverage(tt.year);
        let changes = self.changes.borrow();
        if changes.is_empty() || !self.work.spend(4) {
            return 0;
        }
        let tt = Raw { is_date: false, ..*tt };
        let mut n = binsearch_insert(&changes, &tt, |a, b| cmp_change(a, &b.r));
        if n >= changes.len() {
            n = changes.len() - 1;
        }
        let mut n = n as i64;
        let mut use_ = -1i64;
        let mut step = 1;
        loop {
            self.work.spend(1);
            let mut ch = changes[n as usize];
            let by = if ch.utc_offset < ch.prev_utc_offset { ch.utc_offset } else { ch.prev_utc_offset };
            adjust(&mut ch.r, 0, 0, 0, by);
            if cmp_change(&tt, &ch.r) >= 0 {
                use_ = n;
            } else {
                step = -1;
            }
            if step == -1 && use_ != -1 {
                break;
            }
            n += step;
            if n < 0 {
                return 0;
            }
            if n >= changes.len() as i64 {
                break;
            }
        }
        let mut zone_change = changes[use_ as usize];
        // a time the clocks skip (02:30 when they go from 02:00 to 03:00) is read with the offset from before the
        // change, so it lands an hour later (03:30), as RFC 5545 3.3.5 says; ical.js used the new offset (01:30)
        if zone_change.utc_offset > zone_change.prev_utc_offset {
            let mut tmp = zone_change;
            adjust(&mut tmp.r, 0, 0, 0, tmp.utc_offset);
            if cmp_change(&tt, &tmp.r) < 0 {
                return zone_change.prev_utc_offset;
            }
        }
        if zone_change.utc_offset - zone_change.prev_utc_offset < 0 && use_ > 0 {
            let mut tmp = zone_change;
            adjust(&mut tmp.r, 0, 0, 0, tmp.prev_utc_offset);
            if cmp_change(&tt, &tmp.r) < 0 {
                let prev = changes[use_ as usize - 1];
                if zone_change.is_daylight && !prev.is_daylight {
                    zone_change = prev;
                }
            }
        }
        zone_change.utc_offset
    }

    /// The offset from UTC (seconds) at a moment given in UTC, which is never in a gap or twice in an overlap; None
    /// before the zone's first change.
    pub fn utc_offset_of_utc(&self, u: &Raw) -> Option<i64> {
        self.ensure_coverage(u.year);
        self.work.spend(4);
        let changes = self.changes.borrow();
        let u = Raw { is_date: false, ..*u };
        let n = changes.partition_point(|c| cmp_change(&c.r, &u) <= 0);
        n.checked_sub(1).map(|i| changes[i].utc_offset)
    }
}

/// The changes of one STANDARD or DAYLIGHT part up to `year` (what can't be read is left out).
fn expand_component(c: &Comp, year: i64, changes: &mut Vec<Change>, work: &super::Work) {
    if !work.spend(16 + c.props.len() as u64 / 4) {
        return;
    }
    let (Some(start), Some(to), Some(from)) = (c.first("dtstart"), c.first("tzoffsetto"), c.first("tzoffsetfrom"))
    else {
        return;
    };
    let none =
        super::Zones { root_is_calendar: false, vtimezones: Vec::new(), cache: RefCell::default(), work: work.clone() };
    let (Ok(mut dtstart), Ok(to), Ok(from)) = (start.time(&none, &c.name), to.utc_offset(), from.utc_offset()) else {
        return;
    };
    let base = |r: Raw| Change { r, utc_offset: to, prev_utc_offset: from, is_daylight: c.name == "daylight" };
    if !c.has("rrule") && !c.has("rdate") {
        let s = dtstart.fields();
        let mut ch = base(Raw { is_date: false, ..s });
        adjust(&mut ch.r, 0, 0, 0, -from);
        changes.push(ch);
        return;
    }
    for p in c.all("rdate") {
        if changes.len() >= super::limits::MAX_TZ_CHANGES || !work.spend(p.value.len() as u64 / 64) {
            return;
        }
        let Ok(mut t) = p.time(&none, &c.name) else { continue };
        let f = t.fields();
        let s = dtstart.fields();
        let mut ch =
            base(Raw { year: f.year, month: f.month, day: f.day, hour: 0, minute: 0, second: 0, is_date: false });
        if f.is_date {
            ch.r.hour = s.hour;
            ch.r.minute = s.minute;
            ch.r.second = s.second;
            if !dtstart.zone.is_utc() {
                adjust(&mut ch.r, 0, 0, 0, -from);
            }
        } else {
            ch.r.hour = f.hour;
            ch.r.minute = f.minute;
            ch.r.second = f.second;
            if !t.zone.is_utc() {
                adjust(&mut ch.r, 0, 0, 0, -from);
            }
        }
        changes.push(ch);
    }
    let Some(Ok(mut rule)) = c.first("rrule").map(|p| p.recur()) else { return };
    if let Some(u) = &mut rule.until
        && u.zone.is_utc()
    {
        u.adjust(0, 0, 0, from);
        u.zone = Zone::Floating;
    }
    let Ok(mut it) = super::recur::RecurIterator::counted(Rc::new(rule), dtstart, work.clone()) else { return };
    while let Ok(Some(mut occ)) = it.next() {
        if changes.len() >= super::limits::MAX_TZ_CHANGES {
            return;
        }
        let f = occ.fields();
        if f.year > year {
            break;
        }
        let mut ch = base(f);
        adjust(&mut ch.r, 0, 0, 0, -from);
        changes.push(ch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// local_ms as it was with chrono, in a zone with summer time (values chrono gave).
    #[test]
    fn local_ms_reads_wall_clock_times_as_before() {
        let z = TimeZone::get("Europe/Stockholm").unwrap();
        let l = |y, mo, d, h, mi, s| local_ms_in(&z, y, mo, d, h, mi, s);
        assert_eq!(l(2025, 12, 12, 11, 0, 0), 1_765_533_600_000);
        // a time the clocks skip: with the offset from before (02:30 is 03:30 summer time); a repeated one: the earlier
        assert_eq!(l(2026, 3, 29, 2, 30, 0), 1_774_747_800_000);
        assert_eq!(l(2026, 10, 25, 2, 30, 0), 1_792_888_200_000);
        assert_eq!(l(2026, 10, 25, 3, 0, 0), 1_792_893_600_000);
        // no such day: read as UTC; no such clock time: 1970-01-01 00:00 here
        assert_eq!(l(2026, 2, 30, 10, 0, 0), 1_772_445_600_000);
        assert_eq!(l(2026, 13, 1, 0, 0, 0), 1_798_761_600_000);
        assert_eq!(l(2026, 3, 1, 25, 0, 0), -3_600_000);
        assert_eq!(l(2026, 3, 1, -1, 0, 0), -3_600_000);
        assert_eq!(l(2026, 3, 1, 10, 0, 60), -3_600_000);
        // past the moments jiff holds: the zone's offset at the end of them, which is what chrono's rules gave
        assert_eq!(l(9999, 12, 31, 23, 0, 0), 253_402_293_600_000);
        assert_eq!(l(12000, 1, 1, 0, 0, 0), 316_516_201_200_000);
        // long ago the zone's offset is its local mean time, which the tz data on each computer has
        // differently (Stockholm's own or Berlin's), so those are read in a fixed +01:00 zone
        let fixed = TimeZone::fixed(jiff::tz::offset(1));
        assert_eq!(local_ms_in(&fixed, -12000, 1, 1, 0, 0, 0), -440_850_646_800_000);
        assert_eq!(local_ms_in(&fixed, 0, 1, 1, 0, 0, 0), -62_167_222_800_000);
        assert_eq!(local_ms_in(&fixed, 1, 1, 1, 0, 0, 0), -62_135_600_400_000);
        assert_eq!(l(262_142, 12, 31, 0, 0, 0), 8_210_266_786_800_000);
        assert_eq!(l(262_143, 1, 1, 0, 0, 0), 8_210_266_876_800_000);
    }

    #[test]
    fn utc_times_from_ms_reach_the_end_of_9999() {
        assert_eq!(Time::from_ms(1_765_533_600_250, true).to_string(), "2025-12-12T10:00:00Z");
        assert_eq!(Time::from_ms(253_402_300_799_000, true).to_string(), "9999-12-31T23:59:59Z");
        assert_eq!(Time::from_ms(253_402_300_800_000, true).to_string(), "1970-01-01T00:00:00Z");
        assert_eq!(Time::from_ms(i64::MIN, false).to_string(), "1970-01-01T00:00:00");
    }

    /// adjust as ical.js has it: a month at a time.
    fn adjust_month_by_month(t: &mut Raw, days: i64) {
        let mut day = t.day + days;
        if day > 0 {
            while day > days_in_month(t.month, t.year) {
                day -= days_in_month(t.month, t.year);
                t.month += 1;
                if t.month > 12 {
                    t.year += 1;
                    t.month = 1;
                }
            }
        } else {
            while day <= 0 {
                if t.month == 1 {
                    t.year -= 1;
                    t.month = 12;
                } else {
                    t.month -= 1;
                }
                day += days_in_month(t.month, t.year);
            }
        }
        t.day = day;
    }

    #[test]
    fn whole_cycles_of_years_give_the_same_dates() {
        // the shortcut in adjust must land where the month-by-month walk does, over the Julian/Gregorian change too
        let mut seed: u64 = 1;
        let mut rnd = |n: i64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) % n as u64) as i64
        };
        for _ in 0..3000 {
            let start =
                Raw { year: 1000 + rnd(1600), month: 1 + rnd(12), day: 1 + rnd(28), is_date: true, ..Raw::default() };
            let days = rnd(2_000_000) - 1_000_000;
            let (mut a, mut b) = (start, start);
            adjust(&mut a, days, 0, 0, 0);
            adjust_month_by_month(&mut b, days);
            assert_eq!((a.year, a.month, a.day), (b.year, b.month, b.day), "{start:?} + {days}");
        }
    }

    #[test]
    fn huge_durations_are_refused_and_huge_day_counts_take_no_time() {
        // DURATION:P99999999999999999D made putting a time right take about 3e15 rounds
        for v in [
            "P99999999999999999D",
            "PT99999999999999999H",
            "P99999999999999999W",
            "-PT99999999999999999S",
            "P36600DT99999999H",
        ] {
            assert!(Duration::from_string(v).is_err(), "{v}");
        }
        assert_eq!(Duration::from_string("P100W").unwrap().to_seconds(), 100 * 7 * 86400);
        assert_eq!(Duration { days: i64::MAX, ..Duration::default() }.to_seconds(), i64::MAX);
        let s = crate::limit_tests::quickly(5, || {
            let mut t = Time::new(2024, 1, 1, 0, 0, 0, false, Zone::Utc);
            t.adjust(99_999_999_999_999_999, 0, 0, 0);
            t.adjust(-99_999_999_999_999_999, 0, 0, 0);
            t.to_string()
        });
        assert_eq!(s, "2024-01-01T00:00:00Z");
    }

    #[test]
    fn a_time_zone_with_endless_offset_changes_is_cut_short() {
        // a part changing every second since 1970 made about 1.9e9 changes when a time was converted
        let src = "BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:X\r\nBEGIN:DAYLIGHT\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nDTSTART:19700101T000000\r\n\
            RRULE:FREQ=SECONDLY\r\nEND:DAYLIGHT\r\nBEGIN:STANDARD\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nDTSTART:19700101T000000\r\n\
            RRULE:FREQ=SECONDLY;INTERVAL=2\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nEND:VCALENDAR";
        let n = crate::limit_tests::quickly(20, move || {
            let root = super::super::parse(src).unwrap();
            let tz = Rc::new(Tz::new("X", root.comps[0].clone()));
            Time::new(2024, 7, 1, 12, 0, 0, false, Zone::Tz(tz.clone())).utc_offset();
            Time::new(2030, 7, 1, 12, 0, 0, false, Zone::Tz(tz.clone())).utc_offset();
            tz.changes.borrow().len()
        });
        assert!(n <= super::super::limits::MAX_TZ_CHANGES, "{n}");
    }

    #[test]
    fn times() {
        // normalising when read: February 30th is March 1st (2024 is a leap year)
        let mut t = Time::new(2024, 2, 30, 25, 0, 0, false, Zone::Utc);
        assert_eq!(t.to_string(), "2024-03-02T01:00:00Z");
        let mut d = Time::date(2024, 1, 1);
        assert_eq!(d.day_of_week(0), 2); // a Monday
        assert_eq!(d.week_number(2), 1);
        assert_eq!(Duration::from_string("PT1H30M").unwrap().to_seconds(), 5400);
        assert_eq!(Duration::from_string("-P1W").unwrap().to_seconds(), -604_800);
        assert!(Duration::from_string("P").is_err());
        assert_eq!(Duration::from_seconds(90000), Duration { days: 1, hours: 1, ..Duration::default() });
    }

    #[test]
    fn zones() {
        let src = "BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:Europe/Stockholm\r\nBEGIN:DAYLIGHT\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nDTSTART:19700329T020000\r\n\
            RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nEND:DAYLIGHT\r\nBEGIN:STANDARD\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nDTSTART:19701025T030000\r\n\
            RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nEND:VCALENDAR";
        let root = super::super::parse(src).unwrap();
        let tz = Rc::new(Tz::new("Europe/Stockholm", root.comps[0].clone()));
        let mut summer = Time::new(2024, 7, 1, 12, 0, 0, false, Zone::Tz(tz.clone()));
        assert_eq!(summer.utc_offset(), 7200);
        assert_eq!(summer.to_ms(), 1_719_828_000_000);
        let mut winter = Time::new(2024, 1, 1, 12, 0, 0, false, Zone::Tz(tz.clone()));
        assert_eq!(winter.utc_offset(), 3600);
        // the last Sunday of March 2024 is the 31st: from 03:00 it's summer time
        assert_eq!(Time::new(2024, 3, 31, 1, 0, 0, false, Zone::Tz(tz.clone())).utc_offset(), 3600);
        assert_eq!(Time::new(2024, 3, 31, 4, 0, 0, false, Zone::Tz(tz.clone())).utc_offset(), 7200);
        let mut u = summer.convert_to_zone(&Zone::Utc);
        assert_eq!(u.to_string(), "2024-07-01T10:00:00Z");
    }

    const STOCKHOLM: &str = "BEGIN:VTIMEZONE\r\nTZID:Europe/Stockholm\r\nBEGIN:DAYLIGHT\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nDTSTART:19700329T020000\r\n\
            RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nEND:DAYLIGHT\r\nBEGIN:STANDARD\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nDTSTART:19701025T030000\r\n\
            RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";

    fn stockholm() -> Rc<Tz> {
        let root = super::super::parse(&format!("BEGIN:VCALENDAR\r\n{STOCKHOLM}END:VCALENDAR")).unwrap();
        Rc::new(Tz::new("Europe/Stockholm", root.comps[0].clone()))
    }

    #[test]
    fn a_time_the_clocks_skip_moves_forward() {
        // 29 March 2026 the clocks go from 02:00 to 03:00: 02:30 is read with winter time, so it is 03:30 summer time
        let z = Zone::Tz(stockholm());
        let gap = Time::new(2026, 3, 29, 2, 30, 0, false, z.clone());
        assert_eq!(gap.convert_to_zone(&Zone::Utc).to_string(), "2026-03-29T01:30:00Z");
        assert_eq!(gap.convert_to_zone(&Zone::Utc).convert_to_zone(&z).to_string(), "2026-03-29T03:30:00");
        // the hours around it are as before
        assert_eq!(
            Time::new(2026, 3, 29, 1, 59, 0, false, z.clone()).convert_to_zone(&Zone::Utc).to_string(),
            "2026-03-29T00:59:00Z"
        );
        assert_eq!(
            Time::new(2026, 3, 29, 3, 0, 0, false, z.clone()).convert_to_zone(&Zone::Utc).to_string(),
            "2026-03-29T01:00:00Z"
        );
        // a daily series at 02:30
        let src = format!(
            "BEGIN:VCALENDAR\r\n{STOCKHOLM}BEGIN:VEVENT\r\nUID:x\r\nDTSTART;TZID=Europe/Stockholm:20260328T023000\r\nRRULE:FREQ=DAILY;COUNT=3\r\nEND:VEVENT\r\nEND:VCALENDAR"
        );
        let root = super::super::parse(&src).unwrap();
        let zones = super::super::Zones::of(&root);
        let ev = &root.comps[1];
        let start = ev.first("dtstart").unwrap().time(&zones, &ev.name).unwrap();
        // the same for calendars on a Nextcloud connection: its server moves such a time forward too
        for rules in [super::super::Rules::Standard, super::super::Rules::NextcloudServer] {
            let mut x = super::super::RecurExpansion::with_rules(ev, &zones, &start, rules).unwrap();
            let utc: Vec<String> =
                std::iter::from_fn(|| x.next().unwrap()).map(|t| t.convert_to_zone(&Zone::Utc).to_string()).collect();
            assert_eq!(utc, ["2026-03-28T01:30:00Z", "2026-03-29T01:30:00Z", "2026-03-30T00:30:00Z"], "{rules:?}");
        }
    }

    #[test]
    fn utc_times_near_a_clock_change_get_the_offset_of_their_moment() {
        let z = Zone::Tz(stockholm());
        let local = |s: &str| Time::from_string(s).unwrap().convert_to_zone(&z).to_string();
        assert_eq!(local("2026-03-29T00:59:00Z"), "2026-03-29T01:59:00");
        assert_eq!(local("2026-03-29T01:00:00Z"), "2026-03-29T03:00:00");
        assert_eq!(local("2026-03-29T02:30:00Z"), "2026-03-29T04:30:00");
        assert_eq!(local("2026-10-25T00:30:00Z"), "2026-10-25T02:30:00");
        assert_eq!(local("2026-10-25T01:30:00Z"), "2026-10-25T02:30:00");
    }
}
