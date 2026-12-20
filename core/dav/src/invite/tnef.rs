//! Meeting requests inside Outlook's winmail.dat (TNEF, application/ms-tnef: [MS-OXTNEF]), turned into iCalendar so they
//! can be added like any other invitation (NCMail's calendar/tnef.ts). Exchange and Outlook send these instead of a
//! text/calendar part when a message is sent in "rich text". Only what an invitation needs is read: the meeting's class
//! (request or cancellation), its times, subject, location, text, organizer and attendees, its identifier (as the UID
//! Exchange itself gives it in iCalendar, [MS-OXCICAL] 2.1.3.1.1.20.26, so a later update sent as iCalendar matches) and
//! its repeat pattern ([MS-OXOCAL] 2.2.1.44.1) with deleted occurrences. Changed single occurrences aren't read.

use std::collections::HashMap;

use super::vcal::escape_text;
use super::{Addr, js_iso, js_iso_stamp, utc_ms};

const SIGNATURE: u32 = 0x223e9f78;
const ATT_MESSAGE_CLASS: u32 = 0x00078008;
const ATT_SUBJECT: u32 = 0x00018004;
const ATT_BODY: u32 = 0x0002800c;
const ATT_MAPI_PROPS: u32 = 0x00069003;
const ATT_RECIP_TABLE: u32 = 0x00069004;
pub const PSETID_APPOINTMENT: &str = "00062002-0000-0000-c000-000000000046";
pub const PSETID_MEETING: &str = "6ed8da90-450b-101b-98da-00aa003f1305";
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(String),
    Num(f64),
    Bool(bool),
    Big(i64),
    /// ms since 1970; None when it's not a valid JS date
    Date(Option<i64>),
    Bytes(Vec<u8>),
    Null,
    List(Vec<Value>),
}

/// "0x0037" for tagged properties, "<guid>:0x820d" / "<guid>:name" for named ones.
pub type Props = HashMap<String, Value>;

#[derive(Debug)]
struct Truncated;

struct Reader<'a> {
    b: &'a [u8],
    o: usize,
}

type R<T> = Result<T, Truncated>;

impl<'a> Reader<'a> {
    fn need(&self, n: usize) -> R<()> {
        if self.o + n > self.b.len() { Err(Truncated) } else { Ok(()) }
    }
    fn u8(&mut self) -> R<u8> {
        self.need(1)?;
        self.o += 1;
        Ok(self.b[self.o - 1])
    }
    fn u16(&mut self) -> R<u16> {
        self.need(2)?;
        let v = u16::from_le_bytes([self.b[self.o], self.b[self.o + 1]]);
        self.o += 2;
        Ok(v)
    }
    fn u32(&mut self) -> R<u32> {
        self.need(4)?;
        let v = u32::from_le_bytes(self.b[self.o..self.o + 4].try_into().unwrap_or_default());
        self.o += 4;
        Ok(v)
    }
    fn bytes(&mut self, n: usize) -> R<&'a [u8]> {
        self.need(n)?;
        let v = &self.b[self.o..self.o + n];
        self.o += n;
        Ok(v)
    }
    fn pad(&mut self) {
        self.o += (4 - (self.o % 4)) % 4;
    }
}

pub fn guid_string(b: &[u8]) -> String {
    let hex = |x: &[u8]| x.iter().map(|c| format!("{c:02x}")).collect::<String>();
    format!(
        "{:08x}-{:04x}-{:04x}-{}-{}",
        u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        u16::from_le_bytes([b[4], b[5]]),
        u16::from_le_bytes([b[6], b[7]]),
        hex(&b[8..10]),
        hex(&b[10..16])
    )
}

const FILETIME_EPOCH_MS: i128 = 11_644_473_600_000;
const MAX_DATE_MS: i128 = 8_640_000_000_000_000;

fn from_filetime(lo: u32, hi: u32) -> Option<i64> {
    let ms = ((hi as i128) << 32 | lo as i128) / 10_000 - FILETIME_EPOCH_MS;
    (ms.abs() <= MAX_DATE_MS).then_some(ms as i64)
}

/// Bytes as text with the trailing NULs taken off.
fn cstr_latin1(b: &[u8]) -> String {
    b.iter().map(|c| *c as char).collect::<String>().trim_end_matches('\0').to_string()
}

fn cstr_utf16(b: &[u8]) -> String {
    let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    String::from_utf16_lossy(&units).trim_end_matches('\0').to_string()
}

fn read_value(r: &mut Reader, base: u16) -> Result<Value, &'static str> {
    let t = |_| "truncated TNEF";
    Ok(match base {
        0x0001 => {
            r.u32().map_err(t)?;
            Value::Null
        }
        0x0002 => {
            // an Int16, padded to 4
            r.need(2).map_err(t)?;
            let v = i16::from_le_bytes([r.b[r.o], r.b[r.o + 1]]);
            r.o += 4;
            Value::Num(v as f64)
        }
        0x0003 => Value::Num(r.u32().map_err(t)? as i32 as f64),
        0x0004 => Value::Num(f32::from_bits(r.u32().map_err(t)?) as f64),
        0x000a => Value::Num(r.u32().map_err(t)? as f64),
        0x000b => Value::Bool(r.u32().map_err(t)? & 0xffff != 0),
        0x0005 | 0x0007 => {
            let b = r.bytes(8).map_err(t)?;
            Value::Num(f64::from_le_bytes(b.try_into().unwrap_or_default()))
        }
        0x0006 | 0x0014 => {
            let b = r.bytes(8).map_err(t)?;
            Value::Big(i64::from_le_bytes(b.try_into().unwrap_or_default()))
        }
        0x0040 => {
            let (lo, hi) = (r.u32().map_err(t)?, r.u32().map_err(t)?);
            Value::Date(from_filetime(lo, hi))
        }
        0x0048 => Value::Bytes(r.bytes(16).map_err(t)?.to_vec()),
        _ => return Err("unknown TNEF property type"),
    })
}

fn variable(base: u16) -> bool {
    matches!(base, 0x001e | 0x001f | 0x0102 | 0x000d)
}

fn as_variable(base: u16, d: &[u8]) -> Value {
    match base {
        0x001f => Value::Str(cstr_utf16(d)),
        0x001e => Value::Str(cstr_latin1(d)),
        _ => Value::Bytes(d.to_vec()),
    }
}

fn read_props(rd: &mut Reader) -> Result<Props, &'static str> {
    let t = |_| "truncated TNEF";
    let mut props = Props::new();
    let count = rd.u32().map_err(t)?;
    for _ in 0..count {
        let (ty, id) = (rd.u16().map_err(t)?, rd.u16().map_err(t)?);
        let mut key = format!("0x{id:04x}");
        if id >= 0x8000 {
            let guid = guid_string(rd.bytes(16).map_err(t)?);
            let kind = rd.u32().map_err(t)?;
            if kind == 0 {
                key = format!("{guid}:0x{:04x}", rd.u32().map_err(t)?);
            } else {
                let n = rd.u32().map_err(t)? as usize;
                key = format!("{guid}:{}", cstr_utf16(rd.bytes(n).map_err(t)?));
                rd.pad();
            }
        }
        let (multi, base) = (ty & 0x1000 != 0, ty & 0x0fff);
        let value = if multi {
            let n = rd.u32().map_err(t)?;
            let mut list = Vec::new();
            for _ in 0..n {
                if variable(base) {
                    let len = rd.u32().map_err(t)? as usize;
                    let d = rd.bytes(len).map_err(t)?;
                    rd.pad();
                    list.push(as_variable(base, d));
                } else {
                    list.push(read_value(rd, base)?);
                }
            }
            Value::List(list)
        } else if variable(base) {
            rd.u32().map_err(t)?;
            let len = rd.u32().map_err(t)? as usize;
            let d = rd.bytes(len).map_err(t)?;
            rd.pad();
            as_variable(base, d)
        } else {
            read_value(rd, base)?
        };
        props.insert(key, value);
    }
    Ok(props)
}

pub struct Tnef {
    pub message_class: String,
    pub subject: String,
    pub body: String,
    pub props: Props,
    pub recipients: Vec<Props>,
}

/// The message-level attributes of a TNEF stream; Ok(None) when it isn't one.
pub fn read_tnef(buf: &[u8]) -> Result<Option<Tnef>, &'static str> {
    if buf.len() < 6 || u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) != SIGNATURE {
        return Ok(None);
    }
    let t = |_| "truncated TNEF";
    let mut r = Reader { b: buf, o: 6 };
    let mut out = Tnef {
        message_class: String::new(),
        subject: String::new(),
        body: String::new(),
        props: Props::new(),
        recipients: Vec::new(),
    };
    while r.o + 11 <= buf.len() {
        let (level, id, len) = (r.u8().map_err(t)?, r.u32().map_err(t)?, r.u32().map_err(t)? as usize);
        let data = r.bytes(len).map_err(t)?;
        r.u16().map_err(t)?; // checksum
        if level != 1 {
            continue; // attachments: not needed
        }
        match id {
            ATT_MESSAGE_CLASS => out.message_class = cstr_latin1(data),
            ATT_SUBJECT => out.subject = cstr_latin1(data),
            ATT_BODY => out.body = cstr_latin1(data),
            ATT_MAPI_PROPS => out.props.extend(read_props(&mut Reader { b: data, o: 0 })?),
            ATT_RECIP_TABLE => {
                let mut tr = Reader { b: data, o: 0 };
                let rows = tr.u32().map_err(t)?;
                for _ in 0..rows {
                    out.recipients.push(read_props(&mut tr)?);
                }
            }
            _ => {}
        }
    }
    Ok(Some(out))
}

// ---- the meeting ----

fn str_of(v: Option<&Value>) -> String {
    match v {
        Some(Value::Str(s)) => s.clone(),
        _ => String::new(),
    }
}

fn date_of(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::Date(d)) => *d,
        _ => None,
    }
}

fn ap(id: u32) -> String {
    format!("{PSETID_APPOINTMENT}:0x{id:04x}")
}

fn mt(id: u32) -> String {
    format!("{PSETID_MEETING}:0x{id:04x}")
}

/// 20261210 (UTC).
fn day(ms: i64) -> Option<String> {
    Some(js_iso(ms)?.get(0..10)?.replace('-', ""))
}

fn cn(s: &str) -> String {
    if s.is_empty() {
        String::new()
    } else if s.contains([';', ':', ',', '"']) {
        format!(";CN=\"{}\"", s.replace('"', "'"))
    } else {
        format!(";CN={s}")
    }
}

/// [MS-OXCICAL]: the UID of a meeting from its (clean) global object id.
pub fn uid_from_goid(goid: &[u8]) -> String {
    let mut clean = goid.to_vec();
    if clean.len() >= 20 {
        clean[16..20].fill(0); // the instance date: zero for the whole series
    }
    if clean.len() >= 52 && &clean[40..52] == b"vCal-Uid\x01\x00\x00\x00" {
        return cstr_latin1(&clean[52..]);
    }
    clean.iter().map(|b| format!("{b:02X}")).collect()
}

const MINUTES_EPOCH: i64 = -11_644_473_600_000;

fn from_minutes(m: u32) -> i64 {
    MINUTES_EPOCH + m as i64 * 60_000
}

const DAYS: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];

/// Math.round
fn js_round(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

/// (year, month 0-11, day, hours, minutes, seconds) of a moment, in UTC.
fn utc_parts(ms: i64) -> (i64, i64, i64, i64, i64, i64) {
    let d = brevduva_time::utc_datetime(ms).unwrap_or(brevduva_time::EPOCH_WALL);
    let i = |v: i8| i64::from(v);
    (i64::from(d.year()), i(d.month()) - 1, i(d.day()), i(d.hour()), i(d.minute()), i(d.second()))
}

/// The repeat pattern ([MS-OXOCAL] 2.2.1.44.1 RecurrencePattern) as an RRULE and the deleted occurrences as EXDATEs. The
/// pattern's dates are local midnights in the organizer's time zone; `start` (UTC) says how far that is from the UTC date.
pub fn recurrence(blob: &[u8], start: i64, all_day: bool) -> Option<(String, Vec<String>)> {
    let mut r = Reader { b: blob, o: 0 };
    let mut read = || -> R<_> {
        r.u16()?;
        r.u16()?; // reader and writer version
        let (freq, ty) = (r.u16()?, r.u16()?);
        r.u16()?; // calendar type
        r.u32()?; // first date-time
        let period = r.u32()?;
        r.u32()?; // sliding flag
        let (mut mask, mut nth, mut month_day) = (0u32, 0u32, 0u32);
        match ty {
            1 => mask = r.u32()?,
            2 | 4 | 0xa | 0xc => month_day = r.u32()?,
            3 | 0xb => {
                mask = r.u32()?;
                nth = r.u32()?;
            }
            _ => {}
        }
        let (end_type, count) = (r.u32()?, r.u32()?);
        r.u32()?; // first day of week
        let mut deleted = Vec::new();
        for _ in 0..r.u32()? {
            deleted.push(r.u32()?);
        }
        for _ in 0..r.u32()? {
            r.u32()?; // modified occurrences: their changes aren't read
        }
        let (start_date, end_date) = (r.u32()?, r.u32()?);
        Ok((freq, ty, period, mask, nth, month_day, end_type, count, deleted, start_date, end_date))
    };
    let (freq, ty, period, mask, nth, month_day, end_type, count, deleted, start_date, end_date) = read().ok()?;
    let (y, mo, d, h, mi, s) = utc_parts(start);
    // how many days the UTC date of the first occurrence is from the local date the pattern counts in (-1, 0 or 1)
    let shift = if all_day {
        0
    } else {
        js_round((utc_ms(y, mo, d, 0, 0, 0) - from_minutes(start_date)) as f64 / DAY_MS as f64)
    };
    // an index outside the week is undefined in JS, which a join writes as nothing
    let days = |m: u32| -> Vec<String> {
        (0i64..7)
            .filter(|i| m & (1u32 << *i) != 0)
            .map(|i| {
                let k = (i + shift + 7) % 7; // JS remainder: negative stays negative
                if (0..7).contains(&k) { DAYS[k as usize].to_string() } else { String::new() }
            })
            .collect()
    };
    let mut parts: Vec<String> = Vec::new();
    let yearly = freq == 0x200d;
    let interval = |p: u32| if yearly { js_round(p as f64 / 12.0) } else { p as i64 };
    if freq == 0x200a && ty == 0 {
        parts.push("FREQ=DAILY".into());
        if period > 1440 {
            parts.push(format!("INTERVAL={}", js_round(period as f64 / 1440.0)));
        }
    } else if freq == 0x200a && ty == 1 {
        parts.push("FREQ=WEEKLY".into());
        parts.push(format!("BYDAY={}", days(if mask == 0 { 0x3e } else { mask }).join(","))); // every weekday
    } else if freq == 0x200b && ty == 1 {
        parts.push("FREQ=WEEKLY".into());
        if period > 1 {
            parts.push(format!("INTERVAL={period}"));
        }
        parts.push(format!("BYDAY={}", days(mask).join(",")));
    } else if (freq == 0x200c || yearly) && (ty == 2 || ty == 4) {
        parts.push(format!("FREQ={}", if yearly { "YEARLY" } else { "MONTHLY" }));
        if interval(period) > 1 {
            parts.push(format!("INTERVAL={}", interval(period)));
        }
        if shift == 0 {
            parts.push(format!("BYMONTHDAY={}", if ty == 4 || month_day == 31 { -1 } else { month_day as i64 }));
        }
    } else if (freq == 0x200c || yearly) && ty == 3 {
        parts.push(format!("FREQ={}", if yearly { "YEARLY" } else { "MONTHLY" }));
        if interval(period) > 1 {
            parts.push(format!("INTERVAL={}", interval(period)));
        }
        if yearly {
            parts.push(format!("BYMONTH={}", mo + 1));
        }
        let n = if nth == 5 { -1 } else { nth as i64 };
        parts.push(format!("BYDAY={}", days(mask).iter().map(|d| format!("{n}{d}")).collect::<Vec<_>>().join(",")));
    } else {
        return None;
    }
    if end_type == 0x2022 && count > 0 {
        parts.push(format!("COUNT={count}"));
    } else if end_type == 0x2021 && end_date < 0x5ae980df {
        parts.push(format!(
            "UNTIL={}",
            if all_day { day(from_minutes(end_date))? } else { js_iso_stamp(from_minutes(end_date) + DAY_MS - 1000)? }
        ));
    }
    let time_of_day = if all_day { 0 } else { h * 3_600_000 + mi * 60_000 + s * 1000 };
    let mut exdates = Vec::new();
    for m in deleted {
        let at = from_minutes(m) + shift * DAY_MS + time_of_day;
        exdates.push(if all_day { day(at)? } else { js_iso_stamp(at)? });
    }
    Some((parts.join(";"), exdates))
}

/// The mail around a TNEF stream: its sender and recipients, used when the stream doesn't name them.
#[derive(Debug, Clone, Default)]
pub struct MailPeople {
    pub from: Option<Addr>,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
}

/// A meeting request or cancellation in a TNEF stream, as iCalendar; "" when the stream holds none. An error when the
/// stream can't be read.
pub fn tnef_to_ics(buf: &[u8], mail: &MailPeople) -> Result<String, &'static str> {
    tnef_to_ics_at(buf, mail, brevduva_time::now_ms())
}

pub(crate) fn tnef_to_ics_at(buf: &[u8], mail: &MailPeople, now: i64) -> Result<String, &'static str> {
    let Some(t) = read_tnef(buf)? else { return Ok(String::new()) };
    let p = &t.props;
    let cls = {
        let c = str_of(p.get("0x001a"));
        if c.is_empty() { t.message_class.clone() } else { c }
    }
    .to_lowercase();
    let method = if cls.starts_with("ipm.schedule.meeting.request") || cls == "ipm.microsoft schedule.mtgreq" {
        "REQUEST"
    } else if cls.starts_with("ipm.schedule.meeting.canceled") || cls == "ipm.microsoft schedule.mtgcncl" {
        "CANCEL"
    } else {
        return Ok(String::new());
    };
    let start = date_of(p.get(&ap(0x820d))).or_else(|| date_of(p.get("0x0060")));
    let end = date_of(p.get(&ap(0x820e))).or_else(|| date_of(p.get("0x0061")));
    // `??`: only a missing or null value falls through to the second
    let goid = match p.get(&mt(0x0023)) {
        None | Some(Value::Null) => p.get(&mt(0x0003)),
        v => v,
    };
    let (Some(start), Some(end), Some(Value::Bytes(goid))) = (start, end, goid) else { return Ok(String::new()) };
    let all_day = p.get(&ap(0x8215)) == Some(&Value::Bool(true));
    let sequence = match p.get(&ap(0x8201)) {
        Some(Value::Num(n)) => js_number(*n),
        _ => "0".into(),
    };
    let first = |xs: &[String]| xs.iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
    let summary = first(&[str_of(p.get("0x0070")), str_of(p.get("0x0037")), t.subject.clone()]);
    let location = str_of(p.get(&ap(0x8208)));
    let body = first(&[str_of(p.get("0x1000")), t.body.clone()]);
    let from = mail.from.as_ref();
    let smtp_org =
        if str_of(p.get("0x0064")).to_uppercase() == "SMTP" { str_of(p.get("0x0065")) } else { String::new() };
    let org_email = first(&[
        str_of(p.get("0x5d02")),
        smtp_org,
        str_of(p.get("0x5d01")),
        from.map(|f| f.email.clone()).unwrap_or_default(),
    ]);
    let from_name = if from.is_some_and(|f| f.email == org_email) {
        from.map(|f| f.name.clone()).unwrap_or_default()
    } else {
        String::new()
    };
    let org_name = first(&[str_of(p.get("0x0042")), str_of(p.get("0x0c1a")), from_name]);
    let mut attendees: Vec<(Addr, bool)> = t
        .recipients
        .iter()
        .map(|r| {
            let smtp =
                if str_of(r.get("0x3002")).to_uppercase() == "SMTP" { str_of(r.get("0x3003")) } else { String::new() };
            let email = first(&[str_of(r.get("0x39fe")), smtp]);
            (Addr { email, name: str_of(r.get("0x3001")) }, r.get("0x0c15") == Some(&Value::Num(2.0)))
        })
        .filter(|(a, _)| a.email.contains('@'))
        .collect();
    if attendees.is_empty() {
        attendees =
            mail.to.iter().map(|a| (a.clone(), false)).chain(mail.cc.iter().map(|a| (a.clone(), true))).collect();
    }
    attendees.retain(|(a, _)| a.email.to_lowercase() != org_email.to_lowercase());
    let rule = match (p.get(&ap(0x8223)), p.get(&ap(0x8216))) {
        (Some(Value::Bool(true)), Some(Value::Bytes(rec))) => recurrence(rec, start, all_day),
        _ => None,
    };
    let bad = "invalid time value";
    let mut ev = vec![
        "BEGIN:VEVENT".to_string(),
        format!("UID:{}", uid_from_goid(goid)),
        format!("SEQUENCE:{sequence}"),
        format!("DTSTAMP:{}", js_iso_stamp(now).ok_or(bad)?),
    ];
    if all_day {
        // an all-day meeting starts at local midnight: the nearest midnight in UTC is that day
        let mid = |ms: i64| js_round(ms as f64 / DAY_MS as f64) * DAY_MS;
        ev.push(format!("DTSTART;VALUE=DATE:{}", day(mid(start)).ok_or(bad)?));
        ev.push(format!("DTEND;VALUE=DATE:{}", day(mid(end)).ok_or(bad)?));
    } else {
        ev.push(format!("DTSTART:{}", js_iso_stamp(start).ok_or(bad)?));
        ev.push(format!("DTEND:{}", js_iso_stamp(end).ok_or(bad)?));
    }
    if let Some((rrule, exdates)) = &rule {
        if !rrule.is_empty() {
            ev.push(format!("RRULE:{rrule}"));
        }
        if !exdates.is_empty() {
            ev.push(format!("{}:{}", if all_day { "EXDATE;VALUE=DATE" } else { "EXDATE" }, exdates.join(",")));
        }
    }
    ev.push(format!("SUMMARY:{}", escape_text(&summary)));
    if !location.is_empty() {
        ev.push(format!("LOCATION:{}", escape_text(&location)));
    }
    if !body.trim().is_empty() {
        ev.push(format!("DESCRIPTION:{}", escape_text(body.trim())));
    }
    if !org_email.is_empty() {
        ev.push(format!("ORGANIZER{}:mailto:{org_email}", cn(&org_name)));
    }
    for (a, optional) in &attendees {
        ev.push(format!(
            "ATTENDEE{};ROLE={};PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:{}",
            cn(&a.name),
            if *optional { "OPT-PARTICIPANT" } else { "REQ-PARTICIPANT" },
            a.email
        ));
    }
    if method == "CANCEL" {
        ev.push("STATUS:CANCELLED".into());
    }
    ev.push("END:VEVENT".into());
    let mut out = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".into(),
        "PRODID:-//Brevduva//TNEF//EN".into(),
        format!("METHOD:{method}"),
    ];
    out.extend(ev);
    out.push("END:VCALENDAR".into());
    out.push(String::new());
    Ok(out.join("\r\n"))
}

/// A number as JS writes it in a template.
fn js_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e21 { format!("{}", n as i64) } else { format!("{n}") }
}

/// TNEF streams written here, byte by byte as [MS-OXTNEF] lays them out, so each test shows what a winmail.dat holds:
/// a meeting request as Outlook sends it, and broken ones that must give an error (or nothing), never a panic.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::invite::ics::parse_ics;

    #[test]
    fn utc_parts_of_a_moment() {
        assert_eq!(utc_parts(1_765_533_600_000), (2025, 11, 12, 10, 0, 0));
        assert_eq!(utc_parts(-1), (1969, 11, 31, 23, 59, 59));
        assert_eq!(utc_parts(253_402_300_799_000), (9999, 11, 31, 23, 59, 59));
        assert_eq!(utc_parts(i64::MAX), (1970, 0, 1, 0, 0, 0));
    }

    /// 10 December 2026, 12:00 UTC: the DTSTAMP.
    const NOW: i64 = 1_796_904_000_000;
    const PT_LONG: u16 = 0x0003;
    const PT_BOOLEAN: u16 = 0x000b;
    const PT_STRING8: u16 = 0x001e;
    const PT_UNICODE: u16 = 0x001f;
    const PT_SYSTIME: u16 = 0x0040;
    const PT_BINARY: u16 = 0x0102;

    fn guid_bytes(g: &str) -> Vec<u8> {
        let h: String = g.chars().filter(|c| *c != '-').collect();
        let b: Vec<u8> = (0..16).map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).unwrap()).collect();
        // the first three fields are little-endian
        [&[b[3], b[2], b[1], b[0], b[5], b[4], b[7], b[6]][..], &b[8..]].concat()
    }

    fn ms_to_filetime(ms: i64) -> u64 {
        ((ms as i128 + FILETIME_EPOCH_MS) * 10_000) as u64
    }

    fn minutes(ms: i64) -> u32 {
        ((ms - MINUTES_EPOCH) / 60_000) as u32
    }

    /// One MAPI property: its tag (and for a named one its property set and id), then its value.
    #[derive(Clone)]
    enum V {
        Long(i32),
        Bool(bool),
        Str8(&'static str),
        Unicode(String),
        Time(i64),
        Binary(Vec<u8>),
    }

    #[derive(Default, Clone)]
    struct Props(Vec<(Option<&'static str>, u16, V)>);

    impl Props {
        fn tag(mut self, id: u16, v: V) -> Props {
            self.0.push((None, id, v));
            self
        }
        fn named(mut self, set: &'static str, id: u16, v: V) -> Props {
            self.0.push((Some(set), id, v));
            self
        }
        fn bytes(&self) -> Vec<u8> {
            let mut b = (self.0.len() as u32).to_le_bytes().to_vec();
            for (set, id, v) in &self.0 {
                let ty = match v {
                    V::Long(_) => PT_LONG,
                    V::Bool(_) => PT_BOOLEAN,
                    V::Str8(_) => PT_STRING8,
                    V::Unicode(_) => PT_UNICODE,
                    V::Time(_) => PT_SYSTIME,
                    V::Binary(_) => PT_BINARY,
                };
                b.extend(ty.to_le_bytes());
                match set {
                    // a named property: any id from 0x8000 on, then its set and its number in the set
                    Some(g) => {
                        b.extend(0x8000u16.to_le_bytes());
                        b.extend(guid_bytes(g));
                        b.extend(0u32.to_le_bytes());
                        b.extend((*id as u32).to_le_bytes());
                    }
                    None => b.extend(id.to_le_bytes()),
                }
                let var = |b: &mut Vec<u8>, d: &[u8]| {
                    b.extend(1u32.to_le_bytes());
                    b.extend((d.len() as u32).to_le_bytes());
                    b.extend(d);
                    b.resize(b.len().div_ceil(4) * 4, 0);
                };
                match v {
                    V::Long(n) => b.extend(n.to_le_bytes()),
                    V::Bool(x) => b.extend((*x as u32).to_le_bytes()),
                    V::Str8(s) => var(&mut b, format!("{s}\0").as_bytes()),
                    V::Unicode(s) => {
                        var(&mut b, &format!("{s}\0").encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>())
                    }
                    V::Time(ms) => b.extend(ms_to_filetime(*ms).to_le_bytes()),
                    V::Binary(d) => var(&mut b, d),
                }
            }
            b
        }
    }

    /// A TNEF stream: the signature, a key, then attributes (level, id, length, data, checksum).
    fn stream(attrs: &[(u8, u32, Vec<u8>)]) -> Vec<u8> {
        let mut b = SIGNATURE.to_le_bytes().to_vec();
        b.extend(0x1234u16.to_le_bytes());
        for (level, id, data) in attrs {
            b.push(*level);
            b.extend(id.to_le_bytes());
            b.extend((data.len() as u32).to_le_bytes());
            b.extend(data);
            b.extend((data.iter().map(|x| *x as u32).sum::<u32>() as u16).to_le_bytes());
        }
        b
    }

    fn recipients(rows: &[Props]) -> Vec<u8> {
        let mut b = (rows.len() as u32).to_le_bytes().to_vec();
        for r in rows {
            b.extend(r.bytes());
        }
        b
    }

    fn person(name: &str, email: &str, kind: i32) -> Props {
        Props::default()
            .tag(0x3001, V::Unicode(name.into()))
            .tag(0x39fe, V::Unicode(email.into()))
            .tag(0x0c15, V::Long(kind))
    }

    /// A global object id as Outlook writes it for a meeting that came from iCalendar: its UID after "vCal-Uid".
    fn vcal_goid(uid: &str) -> Vec<u8> {
        let mut g =
            vec![0x04, 0x00, 0x00, 0x00, 0x82, 0x00, 0xe0, 0x00, 0x74, 0xc5, 0xb7, 0x10, 0x1a, 0x82, 0xe0, 0x08];
        g.extend([0u8; 4]); // the instance date
        g.extend([0u8; 16]); // creation time, reserved
        let data = [&b"vCal-Uid\x01\x00\x00\x00"[..], uid.as_bytes(), b"\0"].concat();
        g.extend((data.len() as u32).to_le_bytes());
        g.extend(data);
        g
    }

    /// [MS-OXOCAL] RecurrencePattern: weekly (every `period` weeks) on the days in `mask`, ending after `count`, with
    /// these occurrences deleted (local midnights in minutes).
    fn weekly_pattern(period: u32, mask: u32, count: u32, deleted: &[u32], start: u32) -> Vec<u8> {
        let mut b = Vec::new();
        for v in [0x3004u16, 0x3004, 0x200b, 0x0001, 0] {
            b.extend(v.to_le_bytes());
        }
        for v in [0u32, period, 0, mask, 0x2022, count, 1, deleted.len() as u32] {
            b.extend(v.to_le_bytes());
        }
        for d in deleted {
            b.extend(d.to_le_bytes());
        }
        for v in [0u32, start, 0x5ae980df] {
            b.extend(v.to_le_bytes());
        }
        b
    }

    fn ms(s: &str) -> i64 {
        brevduva_time::rfc3339_ms(s).unwrap()
    }

    /// A weekly meeting request as Outlook sends it in "rich text": class, times, subject, place, text, organizer,
    /// two people (one optional), a sequence, and a repeat pattern with one occurrence deleted.
    fn meeting_request() -> Vec<u8> {
        let (start, monday) = (ms("2026-12-14T09:00:00Z"), ms("2026-12-14T00:00:00Z"));
        let props = Props::default()
            .tag(0x001a, V::Str8("IPM.Schedule.Meeting.Request"))
            .tag(0x0037, V::Unicode("Weekly sync; planning".into()))
            .tag(0x1000, V::Unicode("Agenda:\r\n1. Status\r\n".into()))
            .tag(0x0042, V::Unicode("Ann Berg".into()))
            .tag(0x0064, V::Str8("SMTP"))
            .tag(0x0065, V::Str8("ann@example.test"))
            .named(PSETID_APPOINTMENT, 0x820d, V::Time(start))
            .named(PSETID_APPOINTMENT, 0x820e, V::Time(start + 3_600_000))
            .named(PSETID_APPOINTMENT, 0x8208, V::Unicode("Room 4, floor 2".into()))
            .named(PSETID_APPOINTMENT, 0x8201, V::Long(2))
            .named(PSETID_APPOINTMENT, 0x8215, V::Bool(false))
            .named(PSETID_APPOINTMENT, 0x8223, V::Bool(true))
            .named(
                PSETID_APPOINTMENT,
                0x8216,
                V::Binary(weekly_pattern(1, 0b0000_1010, 6, &[minutes(monday + 2 * DAY_MS)], minutes(monday))),
            )
            .named(PSETID_MEETING, 0x0003, V::Binary(vcal_goid("meeting-42@example.test")));
        let people = recipients(&[
            person("Ann Berg", "ann@example.test", 1),
            person("Bo Ek", "bo@example.test", 1),
            person("Cy, intern", "cy@example.test", 2),
        ]);
        stream(&[
            (1, ATT_SUBJECT, b"Weekly sync\0".to_vec()),
            (1, ATT_MAPI_PROPS, props.bytes()),
            (1, ATT_RECIP_TABLE, people),
            (2, 0x0006800f, vec![1, 2, 3]),
        ])
    }

    #[test]
    fn a_meeting_request_in_winmail_dat_becomes_an_icalendar_request() {
        let out = tnef_to_ics_at(&meeting_request(), &MailPeople::default(), NOW).unwrap();
        assert_eq!(
            out.split("\r\n").collect::<Vec<_>>(),
            [
                "BEGIN:VCALENDAR",
                "VERSION:2.0",
                "PRODID:-//Brevduva//TNEF//EN",
                "METHOD:REQUEST",
                "BEGIN:VEVENT",
                "UID:meeting-42@example.test",
                "SEQUENCE:2",
                "DTSTAMP:20261210T120000Z",
                "DTSTART:20261214T090000Z",
                "DTEND:20261214T100000Z",
                "RRULE:FREQ=WEEKLY;BYDAY=MO,WE;COUNT=6",
                "EXDATE:20261216T090000Z",
                "SUMMARY:Weekly sync\\; planning",
                "LOCATION:Room 4\\, floor 2",
                "DESCRIPTION:Agenda:\\n1. Status",
                "ORGANIZER;CN=Ann Berg:mailto:ann@example.test",
                "ATTENDEE;CN=Bo Ek;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:bo@example.test",
                "ATTENDEE;CN=\"Cy, intern\";ROLE=OPT-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:cy@example.test",
                "END:VEVENT",
                "END:VCALENDAR",
                "",
            ]
        );
        let p = parse_ics(&out);
        assert_eq!(
            (p.method.as_str(), p.events[0].uid.as_str(), p.events[0].attendees.len()),
            ("REQUEST", "meeting-42@example.test", 2)
        );
        let t = read_tnef(&meeting_request()).unwrap().unwrap();
        assert_eq!((t.subject.as_str(), t.recipients.len()), ("Weekly sync", 3));
    }

    /// An all-day meeting cancelled, with the class only in the attribute and nobody named in the stream: the people
    /// come from the mail, and the days from the nearest UTC midnights (the organizer is an hour east of UTC).
    #[test]
    fn a_cancelled_all_day_meeting_takes_its_people_from_the_mail() {
        let goid: Vec<u8> = (0u8..24).collect();
        let props = Props::default()
            .named(PSETID_APPOINTMENT, 0x820d, V::Time(ms("2026-12-23T23:00:00Z")))
            .named(PSETID_APPOINTMENT, 0x820e, V::Time(ms("2026-12-24T23:00:00Z")))
            .named(PSETID_APPOINTMENT, 0x8215, V::Bool(true))
            .named(PSETID_MEETING, 0x0023, V::Binary(goid));
        let buf = stream(&[
            (1, ATT_MESSAGE_CLASS, b"IPM.Schedule.Meeting.Canceled\0".to_vec()),
            (1, ATT_SUBJECT, b"Julbord\0".to_vec()),
            (1, ATT_MAPI_PROPS, props.bytes()),
        ]);
        let a = |e: &str, n: &str| Addr { email: e.into(), name: n.into() };
        let mail = MailPeople {
            from: Some(a("dana@example.test", "Dana Lind")),
            to: vec![a("me@example.test", ""), a("dana@example.test", "Dana Lind")],
            cc: vec![a("eva@example.test", "Eva")],
        };
        let out = tnef_to_ics_at(&buf, &mail, NOW).unwrap();
        let l: Vec<&str> = out.split("\r\n").collect();
        assert_eq!(l[3], "METHOD:CANCEL");
        // the instance date (bytes 16 to 19) is zeroed for the whole series
        assert_eq!(l[5], "UID:000102030405060708090A0B0C0D0E0F0000000014151617");
        for want in [
            "SEQUENCE:0",
            "DTSTART;VALUE=DATE:20261224",
            "DTEND;VALUE=DATE:20261225",
            "SUMMARY:Julbord",
            "ORGANIZER;CN=Dana Lind:mailto:dana@example.test",
            "ATTENDEE;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:me@example.test",
            "ATTENDEE;CN=Eva;ROLE=OPT-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:eva@example.test",
            "STATUS:CANCELLED",
        ] {
            assert!(l.contains(&want), "{want} in\n{out}");
        }
        assert!(!out.contains("ATTENDEE;CN=Dana"), "the organizer is not among the people invited");
    }

    /// A winmail.dat without a meeting (an ordinary rich-text mail), or without the meeting's times or id, or not TNEF
    /// at all: no invitation, and no error.
    #[test]
    fn a_stream_without_a_meeting_gives_nothing() {
        let note = stream(&[(1, ATT_MESSAGE_CLASS, b"IPM.Note\0".to_vec()), (1, ATT_BODY, b"Hello\0".to_vec())]);
        assert_eq!(tnef_to_ics_at(&note, &MailPeople::default(), NOW), Ok(String::new()));
        let t = read_tnef(&note).unwrap().unwrap();
        assert_eq!((t.message_class.as_str(), t.body.as_str()), ("IPM.Note", "Hello"));
        let no_times = Props::default().tag(0x001a, V::Str8("IPM.Microsoft Schedule.MtgReq")).named(
            PSETID_MEETING,
            0x0003,
            V::Binary(vec![1; 20]),
        );
        assert_eq!(
            tnef_to_ics_at(&stream(&[(1, ATT_MAPI_PROPS, no_times.bytes())]), &MailPeople::default(), NOW),
            Ok(String::new())
        );
        for not_tnef in [&b""[..], b"\x78\x9f\x3e", b"PK\x03\x04 a zip file", b"\x00\x00\x00\x00\x00\x00\x00\x00"] {
            assert_eq!(tnef_to_ics_at(not_tnef, &MailPeople::default(), NOW), Ok(String::new()));
        }
    }

    /// Cut off anywhere, a stream gives an error or (cut between attributes) what it holds so far; never a panic.
    #[test]
    fn a_truncated_winmail_dat_is_an_error_not_a_panic() {
        let full = meeting_request();
        let mut errors = 0;
        for n in 0..full.len() {
            if tnef_to_ics_at(&full[..n], &MailPeople::default(), NOW).is_err() {
                errors += 1;
            }
        }
        assert!(errors > full.len() / 2, "{errors} of {}", full.len());
        // cut inside the properties: the length says more than is there
        assert_eq!(tnef_to_ics_at(&full[..60], &MailPeople::default(), NOW), Err("truncated TNEF"));
    }

    /// Bytes changed at random (the same each run) and lengths and counts made huge: an error or a result, never a
    /// panic, and soon.
    #[test]
    fn a_garbled_winmail_dat_is_an_error_not_a_panic() {
        let full = meeting_request();
        let mut seed = 0x2545_f491_u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..2000 {
            let mut b = full.clone();
            for _ in 0..1 + next() % 8 {
                let i = 6 + next() as usize % (b.len() - 6);
                b[i] = next() as u8;
            }
            let _ = tnef_to_ics_at(&b, &MailPeople::default(), NOW);
        }
        // a property count of four billion, a length past the end, a property type no one knows
        let huge_count = stream(&[(1, ATT_MAPI_PROPS, u32::MAX.to_le_bytes().to_vec())]);
        assert_eq!(tnef_to_ics_at(&huge_count, &MailPeople::default(), NOW), Err("truncated TNEF"));
        let mut past_end = stream(&[(1, ATT_SUBJECT, b"x\0".to_vec())]);
        past_end[11..15].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(tnef_to_ics_at(&past_end, &MailPeople::default(), NOW).is_err());
        let unknown = [&1u32.to_le_bytes()[..], &0x0abcu16.to_le_bytes(), &0x0001u16.to_le_bytes(), &[0; 8]].concat();
        assert_eq!(
            tnef_to_ics_at(&stream(&[(1, ATT_MAPI_PROPS, unknown)]), &MailPeople::default(), NOW),
            Err("unknown TNEF property type")
        );
        let rows = stream(&[(1, ATT_RECIP_TABLE, [&2u32.to_le_bytes()[..], &Props::default().bytes()].concat())]);
        assert_eq!(tnef_to_ics_at(&rows, &MailPeople::default(), NOW), Err("truncated TNEF"));
    }

    /// The other repeat patterns Outlook writes ([MS-OXOCAL] 2.2.1.44.1), and patterns cut short.
    #[test]
    fn repeat_patterns() {
        let start = ms("2026-12-14T09:00:00Z");
        let midnight = minutes(ms("2026-12-14T00:00:00Z"));
        let pattern = |freq: u16, ty: u16, period: u32, specific: &[u32], end_type: u32, count: u32, end: u32| {
            let mut b = Vec::new();
            for v in [0x3004u16, 0x3004, freq, ty, 0] {
                b.extend(v.to_le_bytes());
            }
            for v in [0u32, period, 0].iter().chain(specific).chain(&[end_type, count, 1, 0, 0, midnight, end]) {
                b.extend(v.to_le_bytes());
            }
            b
        };
        let never = (0x2023, 0, 0x5ae980df);
        let rule = |freq, ty, period, specific: &[u32], (e, c, d): (u32, u32, u32)| {
            recurrence(&pattern(freq, ty, period, specific, e, c, d), start, false).map(|r| r.0)
        };
        assert_eq!(rule(0x200a, 0, 2 * 1440, &[], never).as_deref(), Some("FREQ=DAILY;INTERVAL=2"));
        assert_eq!(
            rule(0x200a, 1, 0, &[0], never).as_deref(),
            Some("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR"),
            "every weekday"
        );
        assert_eq!(rule(0x200b, 1, 2, &[0b0100_0001], never).as_deref(), Some("FREQ=WEEKLY;INTERVAL=2;BYDAY=SU,SA"));
        assert_eq!(rule(0x200c, 2, 1, &[14], never).as_deref(), Some("FREQ=MONTHLY;BYMONTHDAY=14"));
        assert_eq!(rule(0x200c, 2, 3, &[31], never).as_deref(), Some("FREQ=MONTHLY;INTERVAL=3;BYMONTHDAY=-1"));
        assert_eq!(
            rule(0x200c, 3, 1, &[0b0010_0000, 5], never).as_deref(),
            Some("FREQ=MONTHLY;BYDAY=-1FR"),
            "the last Friday"
        );
        assert_eq!(rule(0x200d, 3, 12, &[0b0000_0010, 2], never).as_deref(), Some("FREQ=YEARLY;BYMONTH=12;BYDAY=2MO"));
        assert_eq!(rule(0x200d, 2, 24, &[14], never).as_deref(), Some("FREQ=YEARLY;INTERVAL=2;BYMONTHDAY=14"));
        // ending on a date: the end of that day, in UTC
        let until = (0x2021, 0, minutes(ms("2027-01-31T00:00:00Z")));
        assert_eq!(rule(0x200a, 0, 1440, &[], until).as_deref(), Some("FREQ=DAILY;UNTIL=20270131T235959Z"));
        assert_eq!(
            recurrence(&pattern(0x200a, 0, 1440, &[], until.0, until.1, until.2), start, true).map(|r| r.0).as_deref(),
            Some("FREQ=DAILY;UNTIL=20270131")
        );
        // a kind of pattern not read, and patterns cut short
        assert_eq!(rule(0x2000, 0, 1, &[], never), None);
        let full = pattern(0x200b, 1, 1, &[2], 0x2022, 3, 0);
        for n in 0..full.len() {
            assert_eq!(recurrence(&full[..n], start, false), None, "cut at {n}");
        }
        assert!(recurrence(&full, start, false).is_some());
    }

    /// The identifiers Exchange gives meetings, as their UID.
    #[test]
    fn uids_from_global_object_ids() {
        assert_eq!(uid_from_goid(&vcal_goid("abc@example.test")), "abc@example.test");
        assert_eq!(uid_from_goid(&[0xab, 0x01]), "AB01");
        assert_eq!(guid_string(&guid_bytes(PSETID_MEETING)), PSETID_MEETING);
    }
}
