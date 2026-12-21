//! Dates and times, on jiff. Brevduva read and wrote dates with chrono until 1.6.3; the parsers here accept exactly
//! the strings chrono's did, with the same rules for leap seconds, offsets and loose digits, so what is stored or
//! exchanged reads the same as before. (chrono is still in the build for the IMAP parser's own types only:
//! core/mail/src/imap_dates.rs.)
//!
//! The one difference: jiff's moments run from -9999-01-02 to 9999-12-30 (UTC), chrono's from year -262143 to 262142.
//! Times in UTC are worked out here from the calendar instead, so they reach the end of 9999 (a certificate that never
//! expires says 9999-12-31T23:59:59Z); past that a moment counts as invalid, as one past chrono's did, and the callers
//! that fell back to 1970 still do.

pub use jiff::civil::{Date, DateTime};
pub use jiff::tz::TimeZone;
pub use jiff::{SignedDuration, Span, Timestamp, ZonedDateTime};

/// ms since 1970 as a moment; None past jiff's (chrono's `DateTime::from_timestamp_millis`).
pub fn moment(ms: i64) -> Option<Timestamp> {
    Timestamp::from_millisecond(ms).ok()
}

/// ms since 1970 as a moment, or 1970 itself where there is none (chrono's `from_timestamp_millis(ms).unwrap_or_default()`).
pub fn moment_or_epoch(ms: i64) -> Timestamp {
    moment(ms).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// Now, in ms since 1970.
pub fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

/// A moment in UTC (1970 where there is none).
pub fn utc(ms: i64) -> ZonedDateTime {
    moment_or_epoch(ms).to_zoned_datetime(TimeZone::UTC)
}

/// A moment in this computer's time zone (1970 where there is none).
pub fn local(ms: i64) -> ZonedDateTime {
    moment_or_epoch(ms).to_zoned_datetime(TimeZone::system())
}

/// Now in UTC.
pub fn utc_now() -> ZonedDateTime {
    Timestamp::now().to_zoned_datetime(TimeZone::UTC)
}

/// Now in this computer's time zone.
pub fn local_now() -> ZonedDateTime {
    Timestamp::now().to_zoned_datetime(TimeZone::system())
}

/// The wall-clock time 1970-01-01 00:00.
pub const EPOCH_WALL: DateTime = DateTime::constant(1970, 1, 1, 0, 0, 0, 0);

/// The UTC wall-clock time of ms since 1970, from the calendar: every millisecond from -9999-01-01 to the end of 9999
/// (past the moments jiff holds, which stop at 9999-12-30T22:00Z); None outside those years.
pub fn utc_datetime(ms: i64) -> Option<DateTime> {
    let (days, in_day) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (y, m, d) = civil_from_days(days);
    let (h, mi, s, milli) = (in_day / 3_600_000, in_day / 60_000 % 60, in_day / 1000 % 60, in_day % 1000);
    DateTime::new(i16::try_from(y).ok()?, m as i8, d as i8, h as i8, mi as i8, s as i8, milli as i32 * 1_000_000).ok()
}

/// A UTC wall-clock time in ms since 1970, from the calendar (so 9999-12-31T23:59:59 too).
pub fn utc_wall_ms(t: DateTime) -> i64 {
    let secs = days_since_epoch(t.date()) * 86_400
        + i64::from(t.hour()) * 3600
        + i64::from(t.minute()) * 60
        + i64::from(t.second());
    secs * 1000 + i64::from(t.subsec_nanosecond()) / 1_000_000
}

/// Whole days from one day to another (negative when `to` is earlier), as chrono's `(to - from).num_days()`.
pub fn days_between(from: Date, to: Date) -> i64 {
    days_since_epoch(to) - days_since_epoch(from)
}

/// A moment written in UTC with a strftime format (1970 where there is none; see [`utc_datetime`]). The specifiers
/// Brevduva uses (`%Y %y %m %d %e %H %M %S %.3f %a %A %b %-d`) write what chrono's did for years 0 to 9999. No zone
/// specifiers (`%z`): write the zone as text.
pub fn format_utc(ms: i64, format: &str) -> String {
    let t = utc_datetime(ms).unwrap_or(EPOCH_WALL);
    t.strftime(year_as_chrono(t.year(), format).as_ref() as &str).to_string()
}

/// A moment written in this computer's zone with a strftime format (1970 where there is none), as [`format_utc`].
pub fn format_local(ms: i64, format: &str) -> String {
    let t = local(ms);
    t.strftime(year_as_chrono(t.year(), format).as_ref() as &str).to_string()
}

/// chrono wrote a year before year 0 with a sign and four digits (-0893), jiff with four characters (-893).
fn year_as_chrono(year: i16, format: &str) -> std::borrow::Cow<'_, str> {
    if year < 0 { format.replace("%Y", "%05Y").into() } else { format.into() }
}

/// The UTC day of a moment; None outside the years -9999 to 9999.
pub fn utc_date(ms: i64) -> Option<Date> {
    utc_datetime(ms).map(|t| t.date())
}

/// `2026-12-20T09:30:00.000Z` (chrono's `to_rfc3339_opts(SecondsFormat::Millis, true)` in UTC; 1970 where there is
/// no moment).
pub fn iso_millis(ms: i64) -> String {
    format_utc(ms, "%Y-%m-%dT%H:%M:%S%.3fZ")
}

/// `Sat, 5 Dec 2026 10:00:00 +0100`, as chrono's `to_rfc2822` wrote it: the day without a leading zero, and an offset
/// of seconds (a zone's old local mean time) rounded to the minute.
pub fn rfc2822(t: &ZonedDateTime) -> String {
    let off = t.offset().seconds();
    let minutes = (off.abs() + 30) / 60;
    let sign = if off < 0 { '-' } else { '+' };
    format!("{} {sign}{:02}{:02}", t.strftime("%a, %-d %b %Y %H:%M:%S"), minutes / 60, minutes % 60)
}

/// An RFC 3339 time (`2026-12-20T09:30:00.250+01:00`) in ms since 1970, read exactly as chrono's
/// `DateTime::parse_from_rfc3339` read it: four-digit year, `T`, `t` or a space between date and time, any number of
/// fraction digits (past nine ignored), `Z`, `z` or `±hh:mm` up to 23:59 (`-00:00` is UTC), and a leap second
/// (`:60`) as the first moment of the next minute.
pub fn rfc3339_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let digit = |i: usize| b[i].is_ascii_digit().then(|| i64::from(b[i] - b'0'));
    let two = |i: usize| Some(digit(i)? * 10 + digit(i + 1)?);
    let year = two(0)? * 100 + two(2)?;
    if b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (month, day) = (two(5)?, two(8)?);
    let (hour, minute, second) = (two(11)?, two(14)?, two(17)?);
    let date = Date::new(year as i16, month as i8, day as i8).ok()?;
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut rest = &s[19..];
    let mut nanos = 0;
    if let Some(frac) = rest.strip_prefix('.') {
        let (n, tail) = fraction(frac)?;
        nanos = n;
        rest = tail;
    }
    let offset = rfc3339_offset(rest)?;
    let (second, leap) = if second == 60 { (59, 1000) } else { (second, 0) };
    let wall = days_since_epoch(date) * 86_400 + hour * 3600 + minute * 60 + second;
    Some((wall - offset) * 1000 + nanos / 1_000_000 + leap)
}

/// [`rfc3339_ms`] for a time written in UTC (ending in `Z`) only.
pub fn rfc3339_utc_ms(s: &str) -> Option<i64> {
    rfc3339_ms(s).filter(|_| s.ends_with('Z'))
}

/// A day written `YYYY-MM-DD`, read as chrono's `NaiveDate::parse_from_str(s, "%Y-%m-%d")` did: spaces before each
/// number, one- or two-digit months and days (`2026-3-1`), and a year of up to four digits, or more with a sign.
pub fn ymd(s: &str) -> Option<Date> {
    let mut s = s;
    let (y, mo, d) = (year(&mut s)?, number(&mut s, Some(b'-'), 2)?, number(&mut s, Some(b'-'), 2)?);
    s.is_empty().then_some(())?;
    civil_date(y, mo, d)
}

/// An iCalendar UTC time (`20261214T090000Z`, as in ACKNOWLEDGED) in ms since 1970, read as chrono's
/// `NaiveDateTime::parse_from_str(s, "%Y%m%dT%H%M%SZ")` did.
pub fn ical_utc_ms(s: &str) -> Option<i64> {
    let mut s = s;
    let y = year(&mut s)?;
    let (mo, d) = (number(&mut s, None, 2)?, number(&mut s, None, 2)?);
    s = s.strip_prefix('T')?;
    let (h, mi, sec) = (number(&mut s, None, 2)?, number(&mut s, None, 2)?, number(&mut s, None, 2)?);
    s = s.strip_prefix('Z')?;
    s.is_empty().then_some(())?;
    let date = civil_date(y, mo, d)?;
    let (sec, leap) = clock(h, mi, sec)?;
    Some((days_since_epoch(date) * 86_400 + h * 3600 + mi * 60 + sec) * 1000 + leap)
}

/// A wall-clock time without a zone (`2026-12-08T10:00:00`, `…T10:00:00.5`) in this computer's zone, in ms since 1970,
/// read as JavaScript's `Date.parse` reads it (see [`local_moment`] for the hours the clocks skip or repeat).
pub fn local_iso_ms(s: &str) -> Option<i64> {
    local_iso_ms_in(s, &TimeZone::system())
}

fn local_iso_ms_in(s: &str, tz: &TimeZone) -> Option<i64> {
    let mut s = s;
    let y = year(&mut s)?;
    let (mo, d) = (number(&mut s, Some(b'-'), 2)?, number(&mut s, Some(b'-'), 2)?);
    s = s.strip_prefix('T')?;
    let (h, mi, sec) = (number(&mut s, None, 2)?, number(&mut s, Some(b':'), 2)?, number(&mut s, Some(b':'), 2)?);
    let mut nanos = 0;
    if let Some(frac) = s.strip_prefix('.') {
        (nanos, s) = fraction(frac)?;
    }
    s.is_empty().then_some(())?;
    let date = civil_date(y, mo, d)?;
    let (sec, leap) = clock(h, mi, sec)?;
    let t = moment_in(date.at(h as i8, mi as i8, sec as i8, 0), tz)?;
    Some(t.as_millisecond() + leap + nanos / 1_000_000)
}

/// A wall-clock time in this computer's zone as a moment, the way JavaScript's `Date` reads one: in an hour the
/// clocks repeat, the first of the two moments (still in summer time); in an hour the clocks skip, the time read with
/// the offset from before, so 02:30 when 02:00 becomes 03:00 is 03:30. (jiff's "compatible", as in RFC 5545 and
/// Temporal.)
pub fn local_moment(dt: DateTime) -> Option<Timestamp> {
    moment_in(dt, &TimeZone::system())
}

fn moment_in(dt: DateTime, tz: &TimeZone) -> Option<Timestamp> {
    tz.to_ambiguous_timestamp(dt).compatible().ok()
}

/// (year, month, day) of a day counted from 1970-01-01 (Howard Hinnant's civil_from_days), for any year.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Days from 1970-01-01 to a day.
fn days_since_epoch(d: Date) -> i64 {
    // Howard Hinnant's days_from_civil, as in core/dav's ical/time.rs
    let (y, m) = (i64::from(d.year()), i64::from(d.month()));
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d.day()) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_date(y: i64, mo: i64, d: i64) -> Option<Date> {
    Date::new(i16::try_from(y).ok()?, i8::try_from(mo).ok()?, i8::try_from(d).ok()?).ok()
}

/// chrono's checks on a parsed clock time, and its leap second: `:60` is second 59 and one second more.
fn clock(h: i64, mi: i64, sec: i64) -> Option<(i64, i64)> {
    if h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    Some(if sec == 60 { (59, 1000) } else { (sec, 0) })
}

/// Fraction digits after a `.` as nanoseconds (at least one digit; past nine read and ignored), and what follows.
fn fraction(s: &str) -> Option<(i64, &str)> {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    if n == 0 {
        return None;
    }
    let used = &s[..n.min(9)];
    let nanos = used.parse::<i64>().ok()? * 10_i64.pow(9 - used.len() as u32);
    Some((nanos, &s[n..]))
}

/// `Z`, `z` or `±hh:mm` (hours to 23, minutes to 59; U+2212 also a minus) and nothing after, in seconds east of UTC.
fn rfc3339_offset(s: &str) -> Option<i64> {
    if s == "Z" || s == "z" {
        return Some(0);
    }
    let (sign, rest) = match s.strip_prefix('+') {
        Some(r) => (1, r),
        None => (-1, s.strip_prefix('-').or_else(|| s.strip_prefix('\u{2212}'))?),
    };
    let b = rest.as_bytes();
    if b.len() != 5 || b[2] != b':' || !b.iter().enumerate().all(|(i, c)| i == 2 || c.is_ascii_digit()) {
        return None;
    }
    let (h, m) =
        (i64::from(b[0] - b'0') * 10 + i64::from(b[1] - b'0'), i64::from(b[3] - b'0') * 10 + i64::from(b[4] - b'0'));
    if h > 23 || m > 59 {
        return None;
    }
    Some(sign * (h * 3600 + m * 60))
}

/// A number as chrono's parser read one: after a literal separator (when given), spaces skipped, then one to `width`
/// digits.
fn number(s: &mut &str, sep: Option<u8>, width: usize) -> Option<i64> {
    if let Some(sep) = sep {
        *s = s.strip_prefix(sep as char)?;
    }
    *s = s.trim_start();
    digits(s, width)
}

/// chrono's `%Y`: spaces skipped, then up to four digits, or any number of digits after a `+` or `-`.
fn year(s: &mut &str) -> Option<i64> {
    *s = s.trim_start();
    if let Some(r) = s.strip_prefix('-') {
        *s = r;
        return digits(s, usize::MAX).map(|v| -v);
    }
    if let Some(r) = s.strip_prefix('+') {
        *s = r;
        return digits(s, usize::MAX);
    }
    digits(s, 4)
}

fn digits(s: &mut &str, width: usize) -> Option<i64> {
    let n = s.bytes().take(width).take_while(u8::is_ascii_digit).count();
    if n == 0 {
        return None;
    }
    let v = s[..n].bytes().try_fold(0_i64, |v, c| v.checked_mul(10)?.checked_add(i64::from(c - b'0')))?;
    *s = &s[n..];
    Some(v)
}

#[cfg(test)]
mod tests {
    //! The expected values are what chrono 0.4.45 gave for the same input (worked out with it before it was removed).
    use super::*;

    const STOCKHOLM: &str = "Europe/Stockholm";

    fn tz() -> TimeZone {
        TimeZone::get(STOCKHOLM).unwrap()
    }

    #[test]
    fn moments_and_the_1970_fallback() {
        assert_eq!(moment(0), Some(Timestamp::UNIX_EPOCH));
        assert_eq!(moment(1_766_224_200_123).unwrap().as_millisecond(), 1_766_224_200_123);
        assert_eq!(iso_millis(1_766_224_200_123), "2025-12-20T09:50:00.123Z");
        assert_eq!(iso_millis(-1), "1969-12-31T23:59:59.999Z");
        // jiff's last moment is 9999-12-30T22:00:00.999Z (so that it is in year 9999 in every zone), but UTC times go
        // on to the end of the year from the calendar; past it (chrono went on to 262142) it is 1970, as invalid was
        assert_eq!(moment(253_402_207_201_000), None);
        assert_eq!(iso_millis(253_402_207_201_000), "9999-12-30T22:00:01.000Z");
        assert_eq!(iso_millis(253_402_300_799_999), "9999-12-31T23:59:59.999Z");
        assert_eq!(format_utc(253_402_300_799_000, "%b %e %H:%M:%S %Y GMT"), "Dec 31 23:59:59 9999 GMT");
        assert_eq!(utc_date(253_402_300_799_999), Date::new(9999, 12, 31).ok());
        assert_eq!(utc_datetime(253_402_300_800_000), None);
        assert_eq!(iso_millis(253_402_300_800_000), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_millis(-377_705_116_800_000), "-9999-01-01T00:00:00.000Z");
        assert_eq!(iso_millis(-377_705_116_800_001), "1970-01-01T00:00:00.000Z");
        for ms in [0, -1, 1, 86_399_999, 86_400_000, -86_400_001, 951_782_400_000, 253_402_300_799_999] {
            assert_eq!(utc_wall_ms(utc_datetime(ms).unwrap()), ms);
        }
        assert_eq!(utc_wall_ms(DateTime::constant(9999, 12, 31, 23, 59, 59, 0)), 253_402_300_799_000);
        assert_eq!(moment(-377_705_023_201_000).map(|t| t.as_millisecond()), Some(-377_705_023_201_000));
        assert_eq!(moment(-377_705_023_201_001), None);
        assert_eq!(iso_millis(i64::MIN), "1970-01-01T00:00:00.000Z");
        assert_eq!(utc_date(-86_400_000), Date::new(1969, 12, 31).ok());
        assert_eq!(utc_date(i64::MAX), None);
        assert_eq!(format_utc(0, "%Y-%m-%dT%H:%M:%S%.3fZ"), "1970-01-01T00:00:00.000Z");
        // year 0 and the first years: four digits, as chrono; before year 0 a sign and four digits
        assert_eq!(format_utc(-62_167_219_200_000, "%Y-%m-%d"), "0000-01-01");
        assert_eq!(format_utc(-61_851_600_000_000, "%Y-%m-%d"), "0010-01-01");
        assert_eq!(format_utc(-90_323_700_034_545, "%Y-%m-%d (%A)"), "-0893-10-04 (Friday)");
        assert_eq!(format_utc(-66_448_425_816_752, "%Y%m%dT%H%M%SZ"), "-01360501T235623Z");
        assert_eq!(format_utc(-62_167_219_200_001, "%Y-%m-%d"), "-0001-12-31");
        assert_eq!(format_utc(-377_705_116_800_000, "%Y-%m-%d"), "-9999-01-01");
        assert_eq!(format_utc(-62_167_219_200_001, "%-d %b %Y"), "31 Dec -0001");
    }

    #[test]
    fn formats_write_what_chrono_wrote() {
        let t = 1_765_533_600_000; // Fri 12 Dec 2025 10:00 UTC
        assert_eq!(format_utc(t, "%a, %d %b %Y %H:%M:%S +0000"), "Fri, 12 Dec 2025 10:00:00 +0000");
        assert_eq!(format_utc(t, "%a, %d %b %Y %H:%M:%S GMT"), "Fri, 12 Dec 2025 10:00:00 GMT");
        assert_eq!(format_utc(t, "%Y%m%dT%H%M%SZ"), "20251212T100000Z");
        assert_eq!(format_utc(t, "%d %b %Y"), "12 Dec 2025");
        assert_eq!(format_utc(t, "%Y-%m-%d (%A)"), "2025-12-12 (Friday)");
        assert_eq!(format_utc(1_765_533_600_250, "%Y%m%dT%H%M%S%3fZ"), "20251212T100000250Z");
        assert_eq!(format_utc(t, "%b %e %H:%M:%S %Y GMT"), "Dec 12 10:00:00 2025 GMT");
        assert_eq!(format_utc(1_251_763_200_000, "%b %e %H:%M:%S %Y GMT"), "Sep  1 00:00:00 2009 GMT");
        assert_eq!(format_utc(t, "%y%m%d%H%M%SZ"), "251212100000Z");
        assert_eq!(format_utc(4_102_444_800_000, "%y%m%d%H%M%SZ"), "000101000000Z");
        let early = 1_764_928_800_000; // Fri 5 Dec 2025 10:00 UTC
        assert_eq!(format_utc(early, "%a %-d %b"), "Fri 5 Dec");
        assert_eq!(format_utc(early, "%-d %b %Y at %H:%M"), "5 Dec 2025 at 10:00");
        // %.3f: always three digits, cut off (not rounded), as chrono
        assert_eq!(format_utc(999, "%S%.3f"), "00.999");
        assert_eq!(utc(1_999).strftime("%S%.3f").to_string(), "01.999");
    }

    #[test]
    fn rfc2822_has_no_leading_zero_in_the_day() {
        let t = moment(1_764_928_800_000).unwrap();
        assert_eq!(rfc2822(&t.to_zoned_datetime(TimeZone::UTC)), "Fri, 5 Dec 2025 10:00:00 +0000");
        assert_eq!(rfc2822(&t.to_zoned_datetime(tz())), "Fri, 5 Dec 2025 11:00:00 +0100");
        let t = moment(1_765_533_600_000).unwrap().to_zoned_datetime(TimeZone::fixed(jiff::tz::offset(-5)));
        assert_eq!(rfc2822(&t), "Fri, 12 Dec 2025 05:00:00 -0500");
        // offsets in whole seconds (old local mean times: Berlin +00:53:28, Tehran +03:25:44,
        // New York -04:56:02) are rounded to the minute; fixed zones, since each computer's tz data
        // has these old times differently
        let old = moment(-23_969_954_632_291).unwrap();
        let at = |secs| {
            let zone = TimeZone::fixed(jiff::tz::Offset::from_seconds(secs).unwrap());
            rfc2822(&old.to_zoned_datetime(zone))
        };
        assert_eq!(at(3208), "Fri, 4 Jun 1210 00:09:35 +0053");
        assert_eq!(at(12344), "Fri, 4 Jun 1210 02:41:51 +0326");
        assert_eq!(at(-17762), "Thu, 3 Jun 1210 18:20:05 -0456");
        assert_eq!(at(-17790), "Thu, 3 Jun 1210 18:19:37 -0457");
    }

    #[test]
    fn rfc3339_reads_what_chrono_read() {
        let base = 1_765_533_600_000; // 2025-12-12T10:00:00Z
        for (s, want) in [
            ("2025-12-12T10:00:00Z", Some(base)),
            ("2025-12-12t10:00:00z", Some(base)),
            ("2025-12-12 10:00:00Z", Some(base)),
            ("2025-12-12T11:00:00+01:00", Some(base)),
            ("2025-12-12T05:30:00-04:30", Some(base)),
            ("2025-12-12T10:00:00-00:00", Some(base)),
            ("2025-12-12T10:00:00\u{2212}00:00", Some(base)),
            ("2025-12-12T10:00:00.5Z", Some(base + 500)),
            ("2025-12-12T10:00:00.123Z", Some(base + 123)),
            ("2025-12-12T10:00:00.1239Z", Some(base + 123)),
            ("2025-12-12T10:00:00.123456789999Z", Some(base + 123)),
            ("2025-12-12T10:00:00.Z", None),
            // a leap second is the next minute's first second, any minute
            ("2025-12-31T23:59:60Z", Some(1_767_225_600_000)),
            ("2025-12-31T23:59:60.5Z", Some(1_767_225_600_500)),
            ("2025-12-12T09:59:60Z", Some(base)),
            ("2025-12-12T10:00:61Z", None),
            ("2025-12-12T24:00:00Z", None),
            ("2025-12-12T10:60:00Z", None),
            ("2025-02-29T10:00:00Z", None),
            ("2024-02-29T00:00:00Z", Some(1_709_164_800_000)),
            ("2025-13-01T10:00:00Z", None),
            ("0000-01-01T00:00:00Z", Some(-62_167_219_200_000)),
            ("0000-01-01T00:00:00+01:00", Some(-62_167_222_800_000)),
            ("9999-12-31T23:59:59.999Z", Some(253_402_300_799_999)),
            ("1969-12-31T23:59:59.999Z", Some(-1)),
            // offsets: up to 23:59, minutes required, a colon required
            ("2025-12-12T10:00:00+23:59", Some(base - 86_340_000)),
            ("2025-12-12T10:00:00+24:00", None),
            ("2025-12-12T10:00:00+01:60", None),
            ("2025-12-12T10:00:00+0100", None),
            ("2025-12-12T10:00:00+01", None),
            ("2025-12-12T10:00:00", None),
            ("2025-12-12T10:00:00ZZ", None),
            ("2025-12-12T10:00:00Z ", None),
            ("2025-12-12T10:00:00UTC", None),
            // what jiff's own parser takes but chrono did not
            ("2025-12-12T10:00Z", None),
            ("20251212T100000Z", None),
            ("2025-12-12T10:00:00Z[Europe/Stockholm]", None),
            ("2025-12-12T10:00:00,5Z", None),
            ("+002025-12-12T10:00:00Z", None),
            (" 2025-12-12T10:00:00Z", None),
            ("2025-12-12", None),
            ("", None),
            ("2025-12-12T10:00:00\u{e9}", None),
        ] {
            assert_eq!(rfc3339_ms(s), want, "{s:?}");
        }
        assert_eq!(rfc3339_utc_ms("2025-12-12T10:00:00Z"), Some(base));
        assert_eq!(rfc3339_utc_ms("2025-12-12T10:00:00z"), None);
        assert_eq!(rfc3339_utc_ms("2025-12-12T11:00:00+01:00"), None);
    }

    #[test]
    fn ymd_reads_what_chrono_read() {
        let d = |y, m, d| Date::new(y, m, d).ok();
        for (s, want) in [
            ("2026-03-01", d(2026, 3, 1)),
            ("2026-3-1", d(2026, 3, 1)),
            (" 2026- 3- 1", d(2026, 3, 1)),
            ("26-03-01", d(26, 3, 1)),
            ("+2026-03-01", d(2026, 3, 1)),
            ("-0001-03-01", d(-1, 3, 1)),
            ("2026-02-29", None),
            ("2024-02-29", d(2024, 2, 29)),
            ("2026-00-10", None),
            ("2026-13-10", None),
            ("2026-03-001", None),
            ("02026-03-01", None),
            ("2026-03-01 ", None),
            ("2026-03-01T00:00", None),
            ("2026/03/01", None),
            ("2026-03-", None),
            ("", None),
            // past jiff's years (chrono read these): none now
            ("+12026-03-01", None),
        ] {
            assert_eq!(ymd(s), want, "{s:?}");
        }
    }

    #[test]
    fn ical_utc_reads_what_chrono_read() {
        assert_eq!(ical_utc_ms("20251212T100000Z"), Some(1_765_533_600_000));
        assert_eq!(ical_utc_ms("20251231T235960Z"), Some(1_767_225_600_000));
        assert_eq!(ical_utc_ms("20251212T100000"), None);
        assert_eq!(ical_utc_ms("20251212T100000z"), None);
        assert_eq!(ical_utc_ms("20251212 100000Z"), None);
        assert_eq!(ical_utc_ms("20251232T100000Z"), None);
        assert_eq!(ical_utc_ms("20251212T240000Z"), None);
        assert_eq!(ical_utc_ms("2025-12-12T10:00:00Z"), None);
    }

    #[test]
    fn local_iso_in_a_zone_with_summer_time() {
        let z = tz();
        assert_eq!(local_iso_ms_in("2025-12-12T11:00:00", &z), Some(1_765_533_600_000));
        assert_eq!(local_iso_ms_in("2025-12-12T11:00:00.25", &z), Some(1_765_533_600_250));
        assert_eq!(local_iso_ms_in("2025-12-12T11:00:00.", &z), None);
        assert_eq!(local_iso_ms_in("2025-12-12T11:00", &z), None);
        assert_eq!(local_iso_ms_in("2025-12-12T11:00:00Z", &z), None);
        assert_eq!(local_iso_ms_in("2025-12-12T11:00:60", &z), Some(1_765_533_660_000));
        // the values below are what JavaScript's Date.parse gives in each zone (checked with Node)
        // the clocks skip 02:00–03:00 on 29 March 2026: a time in the gap is read with the winter offset, so it lands
        // an hour later on the clock
        assert_eq!(local_iso_ms_in("2026-03-29T01:59:59", &z), Some(1_774_745_999_000));
        assert_eq!(local_iso_ms_in("2026-03-29T02:00:00", &z), Some(1_774_746_000_000));
        assert_eq!(local_iso_ms_in("2026-03-29T02:00:00.5", &z), Some(1_774_746_000_500));
        assert_eq!(local_iso_ms_in("2026-03-29T02:00:01", &z), Some(1_774_746_001_000));
        assert_eq!(local_iso_ms_in("2026-03-29T02:30:00", &z), Some(1_774_747_800_000));
        assert_eq!(local_iso_ms_in("2026-03-29T03:00:00", &z), Some(1_774_746_000_000));
        // 02:00–03:00 is repeated on 25 October 2026: the first of the two, still in summer time (+02:00)
        assert_eq!(local_iso_ms_in("2026-10-25T01:59:59", &z), Some(1_792_886_399_000));
        assert_eq!(local_iso_ms_in("2026-10-25T02:00:00", &z), Some(1_792_886_400_000));
        assert_eq!(local_iso_ms_in("2026-10-25T02:30:00", &z), Some(1_792_888_200_000));
        assert_eq!(local_iso_ms_in("2026-10-25T03:00:00", &z), Some(1_792_893_600_000));
        // in the southern hemisphere, and in a zone that moves by half an hour (Lord Howe: +10:30 / +11:00)
        let syd = TimeZone::get("Australia/Sydney").unwrap();
        assert_eq!(local_iso_ms_in("2026-04-05T02:30:00", &syd), Some(1_775_316_600_000));
        assert_eq!(local_iso_ms_in("2026-10-04T02:30:00", &syd), Some(1_791_045_000_000));
        let lh = TimeZone::get("Australia/Lord_Howe").unwrap();
        assert_eq!(local_iso_ms_in("2026-04-05T01:45:00", &lh), Some(1_775_313_900_000));
        assert_eq!(local_iso_ms_in("2026-10-04T02:00:00", &lh), Some(1_791_041_400_000));
        assert_eq!(local_iso_ms_in("2026-10-04T02:15:00", &lh), Some(1_791_042_300_000));
    }

    /// The first of two moments in a repeated hour, and a skipped time moved on by the size of the gap, as a moment.
    #[test]
    fn repeated_and_skipped_hours_read_as_javascript_does() {
        let z = tz();
        let at =
            |y, mo, d, h, mi| moment_in(Date::new(y, mo, d).unwrap().at(h, mi, 0, 0), &z).unwrap().as_millisecond();
        // repeated: 02:30 summer time comes an hour before 02:30 winter time
        assert_eq!(at(2026, 10, 25, 2, 30), 1_792_888_200_000);
        assert_eq!(at(2026, 10, 25, 3, 0) - at(2026, 10, 25, 2, 30), 90 * 60_000);
        // skipped: 02:30 is 03:30, half an hour after 03:00
        assert_eq!(at(2026, 3, 29, 2, 30) - at(2026, 3, 29, 3, 0), 30 * 60_000);
    }

    #[test]
    fn local_times_use_the_computers_zone() {
        // whatever the zone of the computer the tests run on: the same moment, and the zone's own offset
        let t = local(1_765_533_600_000);
        assert_eq!(t.timestamp().as_millisecond(), 1_765_533_600_000);
        assert_eq!(t.offset(), TimeZone::system().to_offset(t.timestamp()));
        assert_eq!(local_moment(t.datetime()).map(|x| x.as_millisecond()), Some(1_765_533_600_000));
        assert!((now_ms() - local_now().timestamp().as_millisecond()).abs() < 60_000);
        assert!((now_ms() - utc_now().timestamp().as_millisecond()).abs() < 60_000);
    }

    #[test]
    fn months_back_end_on_the_last_day_of_a_shorter_month() {
        // as chrono's `date - Months::new(n)` (the sync window's first day)
        let d = |y, m, d| Date::new(y, m, d).unwrap();
        let back = |day: Date, n: i64| day.saturating_sub(Span::new().months(n));
        assert_eq!(back(d(2026, 3, 31), 1), d(2026, 2, 28));
        assert_eq!(back(d(2024, 3, 31), 1), d(2024, 2, 29));
        assert_eq!(back(d(2026, 12, 20), 12), d(2025, 12, 20));
        assert_eq!(back(d(2026, 1, 15), 3), d(2025, 10, 15));
    }

    #[test]
    fn days_between_days() {
        let d = |y, m, d| Date::new(y, m, d).unwrap();
        assert_eq!(days_between(d(2026, 12, 20), d(2026, 12, 21)), 1);
        assert_eq!(days_between(d(2026, 12, 21), d(2026, 12, 20)), -1);
        assert_eq!(days_between(d(2026, 12, 31), d(2027, 1, 1)), 1);
        assert_eq!(days_between(d(2024, 2, 28), d(2024, 3, 1)), 2);
        assert_eq!(days_between(d(2026, 3, 29), d(2026, 3, 29)), 0);
    }

    #[test]
    fn days_since_epoch_matches_jiff() {
        for (y, m, d) in
            [(1970, 1, 1), (1969, 12, 31), (2000, 2, 29), (0, 1, 1), (-1, 3, 1), (9999, 12, 30), (1600, 3, 1)]
        {
            let date = Date::new(y, m, d).unwrap();
            let want = date.at(0, 0, 0, 0).to_zoned_datetime(TimeZone::UTC).unwrap().timestamp().as_second() / 86_400;
            assert_eq!(days_since_epoch(date), want, "{date}");
        }
    }
}
