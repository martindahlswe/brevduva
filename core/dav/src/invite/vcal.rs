//! vCalendar 1.0 (.vcs, text/x-vcalendar: what older Outlook, Lotus Notes and some phones still send) turned into
//! iCalendar (RFC 5545), so it can be read and stored like any other invitation (NCMail's calendar/vcal.ts). Only events are
//! kept; alarms are dropped. Times written with the file's TZ (and DAYLIGHT) offset become UTC. Repeat rules in the 1.0
//! syntax (D1, W1 MO TH, MD1 15, MP1 1+ MO, YM1 6, YD1) become RRULEs; one that can't be read leaves the first occurrence.
//! The mail's sender stands in as organizer when the file names none, as is usual for .vcs files.

use base64::Engine;
use mail_parser::decoders::charsets::Charset;
use sha2::{Digest, Sha256};

use super::ics::{index_of, slice};
use super::{Addr, js_iso_stamp, utc_ms};

const DAYS: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];

struct Line {
    name: String,
    params: Vec<(String, String)>,
    bare: Vec<String>,
    value: String,
}

impl Line {
    fn param(&self, k: &str) -> Option<&str> {
        self.params.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
}

fn is_qp_head(prev: &str) -> bool {
    let head = slice(prev, 0, Some(index_of(prev, ":") + 1)).to_ascii_uppercase();
    head.contains("ENCODING=QUOTED-PRINTABLE") || head.contains(";QUOTED-PRINTABLE;") || head.contains(";QUOTED-PRINTABLE:")
}

fn raw_lines(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    // each line with whether its head (up to the first ':') says quoted-printable: worked out once the line has a ':',
    // as the head can't change after that. Working it out again from the whole joined line at every continuation made
    // a mail of millions of short continuation lines take hours.
    let mut out: Vec<(String, Option<bool>)> = Vec::new();
    let head = |s: &str| if s.contains(':') { Some(is_qp_head(s)) } else { None };
    for l in text.split('\n') {
        if let Some((prev, qp)) = out.last_mut() {
            // quoted-printable soft line break: the value goes on at the start of the next line
            if *qp == Some(true) && prev.ends_with('=') {
                prev.pop();
                prev.push_str(l);
                continue;
            }
            if l.starts_with([' ', '\t']) {
                let added = &l[1..];
                prev.push_str(added);
                // only the text just added can bring the first ':' (looking through the whole joined line each time
                // was slow again for a long run of continuation lines without one)
                if qp.is_none() && added.contains(':') {
                    *qp = head(prev);
                }
                continue;
            }
        }
        if !l.trim().is_empty() {
            out.push((l.to_string(), head(l)));
        }
    }
    out.into_iter().map(|(l, _)| l).collect()
}

/// TextDecoder(label): an unknown label falls back to UTF-8.
fn decode(bytes: &[u8], charset: &str) -> String {
    let label = if charset.is_empty() { "utf-8" } else { charset };
    match Charset::from_label(label.as_bytes()) {
        Some(c) => c.decode(bytes).into_owned(),
        None => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn decode_qp(s: &str, charset: &str) -> String {
    let u: Vec<u16> = s.encode_utf16().collect();
    let hex = |x: u16| char::from_u32(x as u32).and_then(|c| c.to_digit(16));
    let mut bytes = Vec::with_capacity(u.len());
    let mut i = 0;
    while i < u.len() {
        if u[i] == b'=' as u16
            && let (Some(Some(a)), Some(Some(b))) = (u.get(i + 1).map(|x| hex(*x)), u.get(i + 2).map(|x| hex(*x)))
        {
            bytes.push((a * 16 + b) as u8);
            i += 3;
            continue;
        }
        bytes.push((u[i] & 0xff) as u8);
        i += 1;
    }
    decode(&bytes, charset)
}

/// Node's Buffer.from(s, "base64"): characters outside the alphabet skipped, the URL-safe ones taken too.
fn lenient_base64(s: &str) -> Vec<u8> {
    let mut clean: String = s
        .chars()
        .take_while(|c| *c != '=')
        .filter_map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '+' | '/' => Some(c),
            '-' => Some('+'),
            '_' => Some('/'),
            _ => None,
        })
        .collect();
    if clean.len() % 4 == 1 {
        clean.pop();
    }
    let lenient = base64::engine::GeneralPurpose::new(&base64::alphabet::STANDARD, base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true).with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent));
    lenient.decode(clean.as_bytes()).unwrap_or_default()
}

fn parse_line(l: &str) -> Option<Line> {
    let colon = index_of(l, ":");
    if colon < 1 {
        return None;
    }
    let head = slice(l, 0, Some(colon));
    let mut parts = head.split(';');
    let name = parts.next().unwrap_or_default().to_uppercase();
    let (mut params, mut bare) = (Vec::new(), Vec::new());
    for p in parts {
        let i = index_of(p, "=");
        if i > 0 {
            params.push((slice(p, 0, Some(i)).to_uppercase(), slice(p, i + 1, None)));
        } else if !p.is_empty() {
            bare.push(p.to_uppercase());
        }
    }
    let mut line = Line { name, params, bare, value: slice(l, colon + 1, None) };
    let enc = line
        .param("ENCODING")
        .map(str::to_string)
        .or_else(|| line.bare.iter().find(|b| *b == "QUOTED-PRINTABLE" || *b == "BASE64").cloned())
        .unwrap_or_default()
        .to_uppercase();
    let charset = line.param("CHARSET").unwrap_or_default().to_string();
    if enc == "QUOTED-PRINTABLE" {
        line.value = decode_qp(&line.value, &charset);
    } else if enc == "BASE64" {
        let label = if charset.is_empty() { "utf-8".to_string() } else { charset };
        // an unknown charset: left as it is
        if let Some(c) = Charset::from_label(label.as_bytes()) {
            line.value = c.decode(&lenient_base64(&line.value)).into_owned();
        }
    }
    Some(line)
}

/// "+01:00", "-0500", "+1": minutes east of UTC (/^([+-])(\d{1,2})(?::?(\d{2}))?$/, two hour digits tried first).
fn offset_minutes(v: &str) -> Option<i64> {
    let t = v.trim();
    let sign = match t.as_bytes().first() {
        Some(b'+') => 1,
        Some(b'-') => -1,
        _ => return None,
    };
    let rest = &t[1..];
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    for hl in [2, 1] {
        let (Some(h), Some(tail)) = (rest.get(..hl), rest.get(hl..)) else { continue };
        if !digits(h) {
            continue;
        }
        let m = match tail.strip_prefix(':').unwrap_or(tail) {
            _ if tail.is_empty() => Some(0),
            m if m.len() == 2 && digits(m) => m.parse().ok(),
            _ => None,
        };
        if let (Ok(h), Some(m)) = (h.parse::<i64>(), m) {
            return Some(sign * (h * 60 + m));
        }
    }
    None
}

#[derive(Clone, Default)]
struct Zone {
    std: Option<i64>,
    dst: Vec<(i64, i64, i64)>, // offset, from, to (ms)
}

struct DateValue {
    value: String,
    date: bool,
}

/// A 1.0 date-time as an iCalendar value: UTC when it is UTC or the file gives an offset, otherwise floating; dates stay
/// dates.
fn date_value(v: &str, zone: &Zone) -> Option<DateValue> {
    let t = v.trim();
    let b = t.as_bytes();
    let digits = |r: std::ops::Range<usize>| b.get(r).is_some_and(|x| x.iter().all(u8::is_ascii_digit));
    if !digits(0..8) {
        return None;
    }
    let date = &t[0..8];
    if b.len() == 8 {
        return Some(DateValue { value: date.into(), date: true });
    }
    if b[8] != b'T' || !digits(9..13) {
        return None;
    }
    let rest = &t[13..];
    let (secs, z) = match rest {
        "" => ("00", false),
        "Z" => ("00", true),
        r if r.len() == 2 && digits(13..15) => (r, false),
        r if r.len() == 3 && digits(13..15) && r.ends_with('Z') => (&r[..2], true),
        _ => return None,
    };
    let local = format!("{date}T{}{secs}", &t[9..13]);
    if z {
        return Some(DateValue { value: format!("{local}Z"), date: false });
    }
    if zone.std.is_none() && zone.dst.is_empty() {
        return Some(DateValue { value: local, date: false });
    }
    let n = |r: std::ops::Range<usize>| t[r].parse::<i64>().unwrap_or(0);
    let as_utc = utc_ms(n(0..4), n(4..6) - 1, n(6..8), n(9..11), n(11..13), secs.parse().unwrap_or(0));
    let off = zone.dst.iter().find(|d| as_utc - d.0 * 60_000 >= d.1 && as_utc - d.0 * 60_000 < d.2).map(|d| d.0).unwrap_or(zone.std.unwrap_or(0));
    Some(DateValue { value: js_iso_stamp(as_utc - off * 60_000)?, date: false })
}

pub(crate) fn escape_text(s: &str) -> String {
    s.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace("\r\n", "\\n").replace('\n', "\\n")
}

pub(crate) fn quote_param(s: &str) -> String {
    if s.contains([';', ':', ',', '"']) { format!("\"{}\"", s.replace('"', "'")) } else { s.to_string() }
}

/// "Jane Doe <jane@example.org>", "MAILTO:jane@example.org", "jane@example.org".
fn address(v: &str, cn: Option<&str>) -> Option<Addr> {
    let angle = (|| {
        let lt = v.find('<')?;
        let after = v[lt + 1..].trim_end();
        let inner = after.strip_suffix('>')?;
        if inner.is_empty() || inner.contains('>') {
            return None;
        }
        let mut name = v[..lt].trim_start();
        name = name.strip_prefix('"').unwrap_or(name);
        let mut name = name.trim_end();
        name = name.strip_suffix('"').unwrap_or(name);
        if name.contains(['"', '<']) {
            return None;
        }
        Some((name.to_string(), inner.to_string()))
    })();
    let raw = angle.as_ref().map(|a| a.1.as_str()).unwrap_or(v);
    let email = if raw.len() >= 7 && raw.is_char_boundary(7) && raw[..7].eq_ignore_ascii_case("mailto:") { &raw[7..] } else { raw }.trim().to_string();
    let parts: Vec<&str> = email.split('@').collect();
    if parts.len() != 2 || parts.iter().any(|p| p.is_empty() || p.chars().any(char::is_whitespace)) {
        return None;
    }
    let name = cn.map(str::to_string).or(angle.map(|a| a.0)).unwrap_or_default().trim().to_string();
    Some(Addr { email, name })
}

fn partstat(s: &str) -> Option<&'static str> {
    Some(match s {
        "NEEDS ACTION" | "SENT" => "NEEDS-ACTION",
        "ACCEPTED" | "CONFIRMED" => "ACCEPTED",
        "DECLINED" => "DECLINED",
        "TENTATIVE" => "TENTATIVE",
        "DELEGATED" => "DELEGATED",
        "COMPLETED" => "COMPLETED",
        _ => return None,
    })
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

/// A 1.0 repeat rule as an RRULE value, or None when it can't be read. `until` converts the end date.
pub fn rrule1(rule: &str, until: impl Fn(&str) -> Option<String>) -> Option<String> {
    let up = rule.trim().to_uppercase();
    let mut t: Vec<&str> = up.split(char::is_whitespace).filter(|x| !x.is_empty()).collect();
    if t.is_empty() {
        t.push("");
    }
    let head = t.remove(0);
    let kind_len = if head.starts_with("MP") || head.starts_with("MD") || head.starts_with("YM") || head.starts_with("YD") {
        2
    } else if head.starts_with('D') || head.starts_with('W') {
        1
    } else {
        return None;
    };
    let (kind, n) = head.split_at(kind_len);
    if !all_digits(n) {
        return None;
    }
    let freq = match kind {
        "D" => "DAILY",
        "W" => "WEEKLY",
        "MP" | "MD" => "MONTHLY",
        _ => "YEARLY",
    };
    let mut parts = vec![format!("FREQ={freq}")];
    if n != "1" {
        parts.push(format!("INTERVAL={}", n.parse::<u64>().ok()?));
    }
    let mut end = None;
    if let Some(last) = t.last().copied() {
        if last.len() > 1 && last.starts_with('#') && all_digits(&last[1..]) {
            t.pop();
            if last != "#0" {
                end = Some(format!("COUNT={}", last[1..].parse::<u64>().ok()?));
            }
        } else if is_until(last) {
            t.pop();
            end = Some(format!("UNTIL={}", until(last)?));
        }
    }
    let mods: Vec<&str> = t.iter().map(|x| x.strip_suffix('$').unwrap_or(x)).filter(|x| !x.is_empty()).collect();
    match kind {
        "W" if !mods.is_empty() => {
            if !mods.iter().all(|d| DAYS.contains(d)) {
                return None;
            }
            parts.push(format!("BYDAY={}", mods.join(",")));
        }
        "MD" if !mods.is_empty() => {
            let mut days = Vec::new();
            for d in &mods {
                let num = d.trim_end_matches(['+', '-']);
                let ok = all_digits(num) && d.len() - num.len() <= 1;
                days.push(if *d == "LD" {
                    "-1".to_string()
                } else if ok {
                    let v = num.parse::<u64>().ok()?;
                    if d.ends_with('-') { format!("-{v}") } else { v.to_string() }
                } else {
                    return None;
                });
            }
            parts.push(format!("BYMONTHDAY={}", days.join(",")));
        }
        "MP" if !mods.is_empty() => {
            // "1+ MO WE" (first Monday and Wednesday), "1- FR" (last Friday): an occurrence number, then its days
            let mut by = Vec::new();
            let mut n = String::new();
            for x in &mods {
                let xb = x.as_bytes();
                if !xb.is_empty() && xb[0].is_ascii_digit() && (xb.len() == 1 || (xb.len() == 2 && matches!(xb[1], b'+' | b'-'))) {
                    n = if x.ends_with('-') { format!("-{}", &x[..1]) } else { x[..1].to_string() };
                } else if DAYS.contains(x) && !n.is_empty() {
                    by.push(format!("{n}{x}"));
                } else {
                    return None;
                }
            }
            if by.is_empty() {
                return None;
            }
            parts.push(format!("BYDAY={}", by.join(",")));
        }
        "YM" if !mods.is_empty() => {
            if !mods.iter().all(|x| all_digits(x) && matches!(x.parse::<u8>(), Ok(1..=12)) && !x.starts_with('0')) {
                return None;
            }
            parts.push(format!("BYMONTH={}", mods.join(",")));
        }
        "YD" if !mods.is_empty() => {
            if !mods.iter().all(|x| (1..=3).contains(&x.len()) && all_digits(x)) {
                return None;
            }
            parts.push(format!("BYYEARDAY={}", mods.join(",")));
        }
        _ if !mods.is_empty() => return None,
        _ => {}
    }
    if let Some(e) = end {
        parts.push(e);
    }
    Some(parts.join(";"))
}

/// /^\d{8}(T\d{4,6}Z?)?$/
fn is_until(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 8 || !b[..8].iter().all(u8::is_ascii_digit) {
        return false;
    }
    if b.len() == 8 {
        return true;
    }
    if b[8] != b'T' {
        return false;
    }
    let rest = &b[9..];
    let rest = rest.strip_suffix(b"Z").unwrap_or(rest);
    (4..=6).contains(&rest.len()) && rest.iter().all(u8::is_ascii_digit)
}

/// A vCalendar 1.0 file: VERSION:1.0 on a line of its own, and BEGIN:VCALENDAR.
pub fn is_vcalendar1(text: &str) -> bool {
    let version = text.split('\n').any(|l| {
        let u = l.to_ascii_uppercase();
        u.starts_with("VERSION:1.0") && u[11..].chars().all(char::is_whitespace)
    });
    version && text.to_ascii_uppercase().contains("BEGIN:VCALENDAR")
}

pub fn from_vcalendar(text: &str, fallback_organizer: Option<&Addr>) -> String {
    from_vcalendar_at(text, fallback_organizer, chrono::Utc::now().timestamp_millis())
}

fn organizer_line(a: &Addr) -> String {
    format!("ORGANIZER{}:mailto:{}", if a.name.is_empty() { String::new() } else { format!(";CN={}", quote_param(&a.name)) }, a.email)
}

pub(crate) fn from_vcalendar_at(text: &str, fallback_organizer: Option<&Addr>, now: i64) -> String {
    let mut zone = Zone::default();
    let lines: Vec<Line> = raw_lines(text).iter().filter_map(|l| parse_line(l)).collect();
    // the offsets apply to the whole file: read them first
    for l in &lines {
        if l.name == "TZ" {
            zone.std = offset_minutes(&l.value);
        }
        if l.name == "DAYLIGHT" {
            let p: Vec<&str> = l.value.split(';').collect();
            let (on, off, from, to) = (p.first().copied().unwrap_or(""), p.get(1).copied().unwrap_or(""), p.get(2).copied().unwrap_or(""), p.get(3).copied().unwrap_or(""));
            let o = offset_minutes(off);
            let base = Zone { std: zone.std, dst: Vec::new() };
            let ms = |v: Option<DateValue>| -> Option<i64> {
                let v = v?.value;
                let b = v.as_bytes();
                if b.len() != 16 || b[8] != b'T' || b[15] != b'Z' || !b[..8].iter().chain(&b[9..15]).all(u8::is_ascii_digit) {
                    return None;
                }
                let n = |r: std::ops::Range<usize>| v[r].parse::<i64>().unwrap_or(0);
                Some(utc_ms(n(0..4), n(4..6) - 1, n(6..8), n(9..11), n(11..13), n(13..15)))
            };
            if let (true, Some(o), Some(f), Some(e)) = (on.eq_ignore_ascii_case("TRUE"), o, ms(date_value(from, &base)), ms(date_value(to, &base))) {
                zone.dst.push((o, f, e));
            }
        }
    }
    let at = |v: &str| date_value(v, &zone);
    let mut out = vec!["BEGIN:VCALENDAR".to_string(), "VERSION:2.0".into(), "PRODID:-//Brevduva//vCalendar 1.0//EN".into()];
    let mut events: Vec<Vec<String>> = Vec::new();
    let mut ev: Option<Vec<String>> = None;
    let (mut depth, mut organizer, mut has_uid, mut has_stamp, mut attendees) = (0i64, false, false, false, 0);
    let mut key = String::new();
    for l in &lines {
        if l.name == "BEGIN" && l.value.eq_ignore_ascii_case("VEVENT") && ev.is_none() {
            ev = Some(Vec::new());
            (depth, organizer, has_uid, has_stamp) = (0, false, false, false);
            key.clear();
            continue;
        }
        let Some(e) = ev.as_mut() else { continue };
        if l.name == "BEGIN" {
            depth += 1;
            continue;
        }
        if l.name == "END" {
            if depth > 0 {
                depth -= 1;
                continue;
            }
            if !l.value.eq_ignore_ascii_case("VEVENT") {
                continue;
            }
            if !has_uid {
                let h = Sha256::digest(key.as_bytes());
                let hex: String = h.iter().map(|b| format!("{b:02x}")).collect();
                e.insert(0, format!("UID:vcal-{}", &hex[..32]));
            }
            if !has_stamp {
                e.push(format!("DTSTAMP:{}", js_iso_stamp(now).unwrap_or_default()));
            }
            if !organizer && let Some(f) = fallback_organizer {
                e.push(organizer_line(f));
            }
            events.push(ev.take().unwrap_or_default());
            continue;
        }
        if depth > 0 {
            continue;
        }
        let v = &l.value;
        match l.name.as_str() {
            "UID" => {
                if !v.trim().is_empty() {
                    e.push(format!("UID:{}", v.trim()));
                    has_uid = true;
                }
            }
            "DTSTART" | "DTEND" | "DUE" | "RECURRENCE-ID" => {
                let Some(d) = at(v) else { continue };
                if l.name == "DTSTART" || l.name == "DTEND" {
                    key.push_str(&format!("{}={};", l.name, d.value));
                }
                e.push(if d.date { format!("{};VALUE=DATE:{}", l.name, d.value) } else { format!("{}:{}", l.name, d.value) });
            }
            "DCREATED" | "LAST-MODIFIED" | "DTSTAMP" => {
                let Some(d) = at(v).filter(|d| !d.date) else { continue };
                // these are always UTC in iCalendar
                let utc = if d.value.ends_with('Z') { d.value } else { format!("{}Z", d.value) };
                e.push(format!("{}:{utc}", if l.name == "DCREATED" { "CREATED" } else { &l.name }));
                if l.name == "DTSTAMP" {
                    has_stamp = true;
                }
            }
            "SUMMARY" | "DESCRIPTION" | "LOCATION" | "URL" | "CLASS" => {
                if l.name == "SUMMARY" {
                    key.push_str(&format!("SUMMARY={v};"));
                }
                e.push(format!("{}:{}", l.name, if l.name == "URL" || l.name == "CLASS" { v.trim().to_string() } else { escape_text(v) }));
            }
            "CATEGORIES" => e.push(format!("CATEGORIES:{}", v.split(';').map(|c| escape_text(c.trim())).filter(|c| !c.is_empty()).collect::<Vec<_>>().join(","))),
            "PRIORITY" | "SEQUENCE" => {
                if all_digits(v.trim()) {
                    e.push(format!("{}:{}", l.name, v.trim()));
                }
            }
            "TRANSP" => e.push(format!("TRANSP:{}", if v.trim() == "0" || v.trim().eq_ignore_ascii_case("OPAQUE") { "OPAQUE" } else { "TRANSPARENT" })),
            "STATUS" => {
                let s = v.trim().to_uppercase();
                if ["TENTATIVE", "CONFIRMED", "CANCELLED"].contains(&s.as_str()) {
                    e.push(format!("STATUS:{s}"));
                }
            }
            "RRULE" => {
                let r = rrule1(v, |u| at(u).map(|d| if d.date || d.value.ends_with('Z') { d.value } else { format!("{}Z", d.value) }));
                if let Some(r) = r {
                    e.push(format!("RRULE:{r}"));
                }
            }
            "EXDATE" => {
                let ds: Vec<DateValue> = v.split([';', ',']).filter_map(at).collect();
                if let Some(first) = ds.first() {
                    let list = ds.iter().map(|d| d.value.as_str()).collect::<Vec<_>>().join(",");
                    e.push(if first.date { format!("EXDATE;VALUE=DATE:{list}") } else { format!("EXDATE:{list}") });
                }
            }
            "ORGANIZER" => {
                if let Some(a) = address(v, l.param("CN"))
                    && !organizer
                {
                    e.push(organizer_line(&a));
                    organizer = true;
                    key.push_str(&format!("ORG={};", a.email));
                }
            }
            "ATTENDEE" => {
                let Some(a) = address(v, l.param("CN")) else { continue };
                let role = l
                    .param("ROLE")
                    .map(str::to_string)
                    .or_else(|| l.bare.iter().find(|b| ["ATTENDEE", "OWNER", "ORGANIZER", "DELEGATE"].contains(&b.as_str())).cloned())
                    .unwrap_or_else(|| "ATTENDEE".into())
                    .to_uppercase();
                if role == "OWNER" || role == "ORGANIZER" {
                    if !organizer {
                        e.push(organizer_line(&a));
                        organizer = true;
                        key.push_str(&format!("ORG={};", a.email));
                    }
                    continue;
                }
                let status = l
                    .param("STATUS")
                    .map(str::to_string)
                    .or_else(|| l.bare.iter().find(|b| partstat(b).is_some() || *b == "NEEDS").cloned())
                    .unwrap_or_else(|| "NEEDS ACTION".into())
                    .to_uppercase();
                let expect = l.param("EXPECT").unwrap_or_default().to_uppercase();
                let rsvp = l.param("RSVP").unwrap_or_default().to_uppercase();
                let mut ps = Vec::new();
                if !a.name.is_empty() {
                    ps.push(format!("CN={}", quote_param(&a.name)));
                }
                ps.push(format!("ROLE={}", if expect == "FYI" { "NON-PARTICIPANT" } else if expect == "REQUEST" { "OPT-PARTICIPANT" } else { "REQ-PARTICIPANT" }));
                ps.push(format!("PARTSTAT={}", partstat(&status).unwrap_or("NEEDS-ACTION")));
                if !rsvp.is_empty() {
                    ps.push(format!("RSVP={}", if rsvp == "YES" || rsvp == "TRUE" { "TRUE" } else { "FALSE" }));
                }
                e.push(format!("ATTENDEE;{}:mailto:{}", ps.join(";"), a.email));
                attendees += 1;
            }
            // alarms, 1.0-only properties and vendor extensions are left out
            _ => {}
        }
    }
    if events.is_empty() {
        return String::new();
    }
    // with someone to answer to and people invited it's an invitation; otherwise an event to add as it is
    let invitation = attendees > 0 && events.iter().any(|e| e.iter().any(|x| x.starts_with("ORGANIZER")));
    out.push(format!("METHOD:{}", if invitation { "REQUEST" } else { "PUBLISH" }));
    for e in events {
        out.push("BEGIN:VEVENT".into());
        out.extend(e);
        out.push("END:VEVENT".into());
    }
    out.push("END:VCALENDAR".into());
    out.join("\r\n") + "\r\n"
}

#[cfg(test)]
mod tests {
    use crate::limit_tests::quickly;

    #[test]
    fn millions_of_continuation_lines_are_read_in_linear_time() {
        // each continuation line made the whole joined line be read again, so this took hours
        let mut text = String::from("BEGIN:VCALENDAR\r\nVERSION:1.0\r\nBEGIN:VEVENT\r\nDESCRIPTION;ENCODING=QUOTED-PRINTABLE:a=\r\n");
        for _ in 0..300_000 {
            text.push_str("x=\r\n");
        }
        text.push_str("x\r\nDESCRIPTION:b\r\n");
        for _ in 0..300_000 {
            text.push_str(" y\r\n");
        }
        text.push_str("DTSTART:20240101T100000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
        let lines = quickly(20, move || super::raw_lines(&text));
        assert_eq!(lines[3].len(), "DESCRIPTION;ENCODING=QUOTED-PRINTABLE:a".len() + 300_001);
        assert_eq!(lines[4].len(), "DESCRIPTION:b".len() + 300_000);
    }

    #[test]
    fn a_long_name_split_over_many_lines_is_read_in_linear_time() {
        // a line whose name and parameters run on over continuation lines before any ':' (looking for the ':' in the
        // whole joined line at each continuation took minutes)
        let mut text = String::from("BEGIN:VCALENDAR\r\nVERSION:1.0\r\nBEGIN:VEVENT\r\nX-LONG\r\n");
        for _ in 0..300_000 {
            text.push_str(" ;y\r\n");
        }
        text.push_str(" :z\r\nSUMMARY:s\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
        let lines = quickly(20, move || super::raw_lines(&text));
        assert_eq!(lines[3].len(), "X-LONG".len() + 2 * 300_000 + 2);
        assert_eq!(lines[4], "SUMMARY:s");
    }

    #[test]
    fn soft_breaks_only_in_quoted_printable_values() {
        let lines = super::raw_lines("A;ENCODING=QUOTED-PRINTABLE:x=\r\ny\r\nB:z=\r\nw\r\nC\r\n :QUOTED-PRINTABLE;=\r\nD\r\n");
        assert_eq!(lines, ["A;ENCODING=QUOTED-PRINTABLE:xy", "B:z=", "w", "C:QUOTED-PRINTABLE;=", "D"]);
    }
}
