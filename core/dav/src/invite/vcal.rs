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
    head.contains("ENCODING=QUOTED-PRINTABLE")
        || head.contains(";QUOTED-PRINTABLE;")
        || head.contains(";QUOTED-PRINTABLE:")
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
    let lenient = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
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
    let off = zone
        .dst
        .iter()
        .find(|d| as_utc - d.0 * 60_000 >= d.1 && as_utc - d.0 * 60_000 < d.2)
        .map(|d| d.0)
        .unwrap_or(zone.std.unwrap_or(0));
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
    let email = if raw.len() >= 7 && raw.is_char_boundary(7) && raw[..7].eq_ignore_ascii_case("mailto:") {
        &raw[7..]
    } else {
        raw
    }
    .trim()
    .to_string();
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
    let kind_len =
        if head.starts_with("MP") || head.starts_with("MD") || head.starts_with("YM") || head.starts_with("YD") {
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
                if !xb.is_empty()
                    && xb[0].is_ascii_digit()
                    && (xb.len() == 1 || (xb.len() == 2 && matches!(xb[1], b'+' | b'-')))
                {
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
    format!(
        "ORGANIZER{}:mailto:{}",
        if a.name.is_empty() { String::new() } else { format!(";CN={}", quote_param(&a.name)) },
        a.email
    )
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
            let (on, off, from, to) = (
                p.first().copied().unwrap_or(""),
                p.get(1).copied().unwrap_or(""),
                p.get(2).copied().unwrap_or(""),
                p.get(3).copied().unwrap_or(""),
            );
            let o = offset_minutes(off);
            let base = Zone { std: zone.std, dst: Vec::new() };
            let ms = |v: Option<DateValue>| -> Option<i64> {
                let v = v?.value;
                let b = v.as_bytes();
                if b.len() != 16
                    || b[8] != b'T'
                    || b[15] != b'Z'
                    || !b[..8].iter().chain(&b[9..15]).all(u8::is_ascii_digit)
                {
                    return None;
                }
                let n = |r: std::ops::Range<usize>| v[r].parse::<i64>().unwrap_or(0);
                Some(utc_ms(n(0..4), n(4..6) - 1, n(6..8), n(9..11), n(11..13), n(13..15)))
            };
            if let (true, Some(o), Some(f), Some(e)) =
                (on.eq_ignore_ascii_case("TRUE"), o, ms(date_value(from, &base)), ms(date_value(to, &base)))
            {
                zone.dst.push((o, f, e));
            }
        }
    }
    let at = |v: &str| date_value(v, &zone);
    let mut out =
        vec!["BEGIN:VCALENDAR".to_string(), "VERSION:2.0".into(), "PRODID:-//Brevduva//vCalendar 1.0//EN".into()];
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
                e.push(if d.date {
                    format!("{};VALUE=DATE:{}", l.name, d.value)
                } else {
                    format!("{}:{}", l.name, d.value)
                });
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
                e.push(format!(
                    "{}:{}",
                    l.name,
                    if l.name == "URL" || l.name == "CLASS" { v.trim().to_string() } else { escape_text(v) }
                ));
            }
            "CATEGORIES" => e.push(format!(
                "CATEGORIES:{}",
                v.split(';').map(|c| escape_text(c.trim())).filter(|c| !c.is_empty()).collect::<Vec<_>>().join(",")
            )),
            "PRIORITY" | "SEQUENCE" => {
                if all_digits(v.trim()) {
                    e.push(format!("{}:{}", l.name, v.trim()));
                }
            }
            "TRANSP" => e.push(format!(
                "TRANSP:{}",
                if v.trim() == "0" || v.trim().eq_ignore_ascii_case("OPAQUE") { "OPAQUE" } else { "TRANSPARENT" }
            )),
            "STATUS" => {
                let s = v.trim().to_uppercase();
                if ["TENTATIVE", "CONFIRMED", "CANCELLED"].contains(&s.as_str()) {
                    e.push(format!("STATUS:{s}"));
                }
            }
            "RRULE" => {
                let r = rrule1(v, |u| {
                    at(u).map(|d| if d.date || d.value.ends_with('Z') { d.value } else { format!("{}Z", d.value) })
                });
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
                    .or_else(|| {
                        l.bare
                            .iter()
                            .find(|b| ["ATTENDEE", "OWNER", "ORGANIZER", "DELEGATE"].contains(&b.as_str()))
                            .cloned()
                    })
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
                ps.push(format!(
                    "ROLE={}",
                    if expect == "FYI" {
                        "NON-PARTICIPANT"
                    } else if expect == "REQUEST" {
                        "OPT-PARTICIPANT"
                    } else {
                        "REQ-PARTICIPANT"
                    }
                ));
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
    use super::*;
    use crate::invite::ics::parse_ics;
    use crate::limit_tests::quickly;

    /// 10 December 2026, 12:00 UTC: the DTSTAMP written when a file has none.
    const NOW: i64 = 1_796_904_000_000;

    fn lines(ics: &str) -> Vec<&str> {
        ics.split("\r\n").filter(|l| !l.is_empty()).collect()
    }

    /// What Outlook 2003 saves as a .vcs: UTC times, quoted-printable text in Windows-1252, no organizer or attendees.
    /// Without people invited it is an event to add as it is (PUBLISH), and the mail's sender stands in as organizer.
    #[test]
    fn an_outlook_vcs_file_becomes_an_event_to_add() {
        let vcs = "BEGIN:VCALENDAR\r\nPRODID:-//Microsoft Corporation//Outlook 11.0 MIMEDIR//EN\r\nVERSION:1.0\r\nBEGIN:VEVENT\r\n\
            DTSTART:20261210T090000Z\r\nDTEND:20261210T100000Z\r\nLOCATION;ENCODING=QUOTED-PRINTABLE:Room 4, floor 2\r\n\
            UID:040000008200E00074C5B7101A82E00800000000\r\n\
            DESCRIPTION;CHARSET=Windows-1252;ENCODING=QUOTED-PRINTABLE:Agenda:=0D=0A1. Budget=\r\n for 2027=0D=0A2. Caf=E9\r\n\
            SUMMARY;CHARSET=Windows-1252;ENCODING=QUOTED-PRINTABLE:Planning; Q1=\r\n review\r\nPRIORITY:3\r\n\
            BEGIN:VALARM\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nAALARM:20261210T084500Z;;0;\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert!(is_vcalendar1(vcs));
        let from = Addr { email: "dana@example.test".into(), name: "Dana Lind".into() };
        let out = from_vcalendar_at(vcs, Some(&from), NOW);
        assert_eq!(
            lines(&out),
            [
                "BEGIN:VCALENDAR",
                "VERSION:2.0",
                "PRODID:-//Brevduva//vCalendar 1.0//EN",
                "METHOD:PUBLISH",
                "BEGIN:VEVENT",
                "DTSTART:20261210T090000Z",
                "DTEND:20261210T100000Z",
                "LOCATION:Room 4\\, floor 2",
                "UID:040000008200E00074C5B7101A82E00800000000",
                "DESCRIPTION:Agenda:\\n1. Budget for 2027\\n2. Café",
                "SUMMARY:Planning\\; Q1 review",
                "PRIORITY:3",
                "DTSTAMP:20261210T120000Z",
                "ORGANIZER;CN=Dana Lind:mailto:dana@example.test",
                "END:VEVENT",
                "END:VCALENDAR",
            ]
        );
        // and it reads as any other invitation
        let p = parse_ics(&out);
        assert_eq!((p.method.as_str(), p.events.len()), ("PUBLISH", 1));
        assert_eq!(p.events[0].summary, "Planning; Q1 review");
        assert_eq!(p.events[0].description, "Agenda:\n1. Budget for 2027\n2. Café");
    }

    /// What Lotus Notes sends: local times with the file's TZ and DAYLIGHT offsets, the organizer as an attendee with
    /// ROLE=OWNER, people with STATUS and EXPECT, a 1.0 repeat rule and base64 text. With people invited and someone to
    /// answer to, it is an invitation (REQUEST).
    #[test]
    fn a_lotus_notes_invitation_becomes_a_request_in_utc() {
        let vcs = "BEGIN:VCALENDAR\nVERSION:1.0\nPRODID:-//Lotus Development Corporation//NONSGML Notes 8.5//EN\n\
            TZ:+01:00\nDAYLIGHT:TRUE;+02:00;20260329T020000;20261025T030000;CEST;CET\nBEGIN:VEVENT\n\
            DTSTART:20261008T100000\nDTEND:20261008T110000\n\
            SUMMARY;ENCODING=BASE64;CHARSET=UTF-8:U3R5cmVsc2Vtw7Z0ZQ==\n\
            ATTENDEE;ROLE=OWNER;STATUS=CONFIRMED:Ann Berg <ann@example.test>\n\
            ATTENDEE;ROLE=ATTENDEE;STATUS=NEEDS ACTION;RSVP=YES;EXPECT=REQUIRE:Bo Ek <MAILTO:bo@example.test>\n\
            ATTENDEE;EXPECT=FYI;STATUS=ACCEPTED;CN=Cy, the intern:cy@example.test\n\
            ATTENDEE;TENTATIVE;EXPECT=REQUEST:dag@example.test\n\
            ATTENDEE:not an address\n\
            RRULE:W1 MO TH #10\nEXDATE:20261012T100000;20261105T100000\n\
            CATEGORIES:Business; Meeting\nCLASS:PUBLIC\nTRANSP:0\nSTATUS:tentative\nSEQUENCE:2\nDCREATED:20261001T080000\n\
            END:VEVENT\nEND:VCALENDAR\n";
        assert!(is_vcalendar1(vcs));
        // the sender isn't used: the file names its organizer
        let out = from_vcalendar_at(vcs, Some(&Addr { email: "relay@example.test".into(), name: String::new() }), NOW);
        let l = lines(&out);
        assert_eq!(l[3], "METHOD:REQUEST");
        // October is summer time (+02:00), November is not (+01:00)
        assert!(l.contains(&"DTSTART:20261008T080000Z") && l.contains(&"DTEND:20261008T090000Z"), "{out}");
        assert!(l.contains(&"EXDATE:20261012T080000Z,20261105T090000Z"), "{out}");
        assert!(l.contains(&"SUMMARY:Styrelsemöte"), "{out}");
        assert!(l.contains(&"ORGANIZER;CN=Ann Berg:mailto:ann@example.test"), "{out}");
        assert!(
            l.contains(
                &"ATTENDEE;CN=Bo Ek;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:bo@example.test"
            ),
            "{out}"
        );
        assert!(
            l.contains(&"ATTENDEE;CN=\"Cy, the intern\";ROLE=NON-PARTICIPANT;PARTSTAT=ACCEPTED:mailto:cy@example.test"),
            "{out}"
        );
        assert!(l.contains(&"ATTENDEE;ROLE=OPT-PARTICIPANT;PARTSTAT=TENTATIVE:mailto:dag@example.test"), "{out}");
        assert!(!out.contains("relay@example.test") && !out.contains("not an address"), "{out}");
        assert!(l.contains(&"RRULE:FREQ=WEEKLY;BYDAY=MO,TH;COUNT=10"), "{out}");
        assert!(
            l.contains(&"CATEGORIES:Business,Meeting") && l.contains(&"CLASS:PUBLIC") && l.contains(&"TRANSP:OPAQUE"),
            "{out}"
        );
        assert!(
            l.contains(&"STATUS:TENTATIVE") && l.contains(&"SEQUENCE:2") && l.contains(&"CREATED:20261001T060000Z"),
            "{out}"
        );
        // no UID in the file: one made from what the event is, the same each time
        let uid = l.iter().find(|x| x.starts_with("UID:vcal-")).expect("a UID");
        assert_eq!(uid.len(), "UID:vcal-".len() + 32);
        assert!(from_vcalendar_at(vcs, None, NOW).contains(uid));
        let p = parse_ics(&out);
        assert_eq!(p.events[0].attendees.len(), 3);
        assert_eq!(p.events[0].organizer.as_ref().map(|o| o.email.as_str()), Some("ann@example.test"));
    }

    /// All-day events (dates only), times already in UTC with seconds, and several events in one file; alarms and
    /// to-dos are left out.
    #[test]
    fn dates_seconds_and_several_events() {
        let vcs = "BEGIN:VCALENDAR\r\nVERSION:1.0\r\nBEGIN:VTODO\r\nSUMMARY:not an event\r\nEND:VTODO\r\n\
            BEGIN:VEVENT\r\nUID:a@example.test\r\nDTSTART:20261224\r\nDTEND:20261226\r\nSUMMARY:Holiday\r\nEXDATE:20261225\r\nRRULE:YM1 12 #0\r\n\
            TRANSP:1\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:b@example.test\r\nDTSTART:20261201T083015Z\r\nDTEND:2026-12-01\r\nSUMMARY:Second\r\n\
            RRULE:D2 20261231T235959Z\r\nPRIORITY:high\r\nSTATUS:maybe\r\nURL: https://example.test/x \r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let out = from_vcalendar_at(vcs, None, NOW);
        let l = lines(&out);
        assert_eq!(l.iter().filter(|x| **x == "BEGIN:VEVENT").count(), 2);
        assert!(!out.contains("not an event"));
        assert!(l.contains(&"DTSTART;VALUE=DATE:20261224") && l.contains(&"DTEND;VALUE=DATE:20261226"), "{out}");
        assert!(
            l.contains(&"EXDATE;VALUE=DATE:20261225")
                && l.contains(&"RRULE:FREQ=YEARLY;BYMONTH=12")
                && l.contains(&"TRANSP:TRANSPARENT"),
            "{out}"
        );
        assert!(
            l.contains(&"DTSTART:20261201T083015Z")
                && l.contains(&"RRULE:FREQ=DAILY;INTERVAL=2;UNTIL=20261231T235959Z")
                && l.contains(&"URL:https://example.test/x"),
            "{out}"
        );
        // what can't be read is left out: the end in another form, a priority that isn't a number, an unknown status
        assert!(!out.contains("DTEND:2026") && !out.contains("PRIORITY") && !out.contains("STATUS"), "{out}");
        assert_eq!(l[3], "METHOD:PUBLISH");
    }

    /// Nothing to add: no event, not vCalendar 1.0 at all, or empty.
    #[test]
    fn files_without_events_give_nothing() {
        assert_eq!(
            from_vcalendar_at(
                "BEGIN:VCALENDAR\r\nVERSION:1.0\r\nBEGIN:VTODO\r\nSUMMARY:x\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
                None,
                NOW
            ),
            ""
        );
        assert_eq!(from_vcalendar_at("", None, NOW), "");
        assert_eq!(from_vcalendar_at("garbage\r\n:::\r\n;;;\r\n", None, NOW), "");
        assert!(!is_vcalendar1("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n"));
        assert!(!is_vcalendar1("BEGIN:VCALENDAR\r\nVERSION:1.01\r\nEND:VCALENDAR\r\n"));
        assert!(!is_vcalendar1("VERSION:1.0\r\n"), "no VCALENDAR");
        assert!(is_vcalendar1("begin:vcalendar\nversion:1.0 \nend:vcalendar"));
        // an event that never ends is still closed, and an unfinished one is left out
        assert_eq!(from_vcalendar_at("BEGIN:VCALENDAR\r\nVERSION:1.0\r\nBEGIN:VEVENT\r\nSUMMARY:x\r\n", None, NOW), "");
    }

    /// The 1.0 repeat rules (vCalendar 1.0 section 3.7) and their RRULEs; the ones that can't be read give None.
    #[test]
    fn repeat_rules_in_the_old_syntax() {
        let until = |u: &str| Some(if u.len() == 8 { u.to_string() } else { format!("{}Z", u.trim_end_matches('Z')) });
        for (rule, want) in [
            ("D1 #5", Some("FREQ=DAILY;COUNT=5")),
            ("D1 #0", Some("FREQ=DAILY")),
            ("D1", Some("FREQ=DAILY")),
            ("D7 20261231", Some("FREQ=DAILY;INTERVAL=7;UNTIL=20261231")),
            ("W2 MO WE FR 20261231T000000Z", Some("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE,FR;UNTIL=20261231T000000Z")),
            ("w1 mo$ tu$ #4", Some("FREQ=WEEKLY;BYDAY=MO,TU;COUNT=4")),
            ("MD1 1 LD #0", Some("FREQ=MONTHLY;BYMONTHDAY=1,-1")),
            ("MD1 7- #3", Some("FREQ=MONTHLY;BYMONTHDAY=-7;COUNT=3")),
            ("MD3 15+", Some("FREQ=MONTHLY;INTERVAL=3;BYMONTHDAY=15")),
            ("MP1 1+ MO 1- FR", Some("FREQ=MONTHLY;BYDAY=1MO,-1FR")),
            ("MP2 2+ TU WE #6", Some("FREQ=MONTHLY;INTERVAL=2;BYDAY=2TU,2WE;COUNT=6")),
            ("MP1 3 TH", Some("FREQ=MONTHLY;BYDAY=3TH")),
            ("YM1 6 7 #4", Some("FREQ=YEARLY;BYMONTH=6,7;COUNT=4")),
            ("YD1 1 100 200", Some("FREQ=YEARLY;BYYEARDAY=1,100,200")),
            ("YM1", Some("FREQ=YEARLY")),
            // what can't be read
            ("", None),
            ("X1", None),
            ("D", None),
            ("Dx", None),
            ("W1 XX", None),
            ("D1 MO", None),
            ("MP1 MO", None),
            ("MP1 1+", None),
            ("MP1 12+ MO", None),
            ("MD1 1x", None),
            ("YM1 13", None),
            ("YM1 06", None),
            ("YD1 1000", None),
        ] {
            assert_eq!(rrule1(rule, until).as_deref(), want, "{rule:?}");
        }
        // an end date the file can't convert: no rule
        assert_eq!(rrule1("D1 20261231", |_| None), None);
    }

    /// Offsets as the TZ property writes them.
    #[test]
    fn time_zone_offsets() {
        for (v, want) in [
            ("+01:00", Some(60)),
            ("-0500", Some(-300)),
            ("+1", Some(60)),
            ("-05", Some(-300)),
            (" +0530 ", Some(330)),
            ("+5:30", Some(330)),
            ("+123", Some(83)),
        ] {
            assert_eq!(offset_minutes(v), want, "{v:?}");
        }
        for v in ["", "0100", "+", "+abc", "+01:0", "+01:000", "+12345"] {
            assert_eq!(offset_minutes(v), None, "{v:?}");
        }
    }

    /// People's addresses in the forms 1.0 files use; anything that isn't one address is left out.
    #[test]
    fn addresses_in_the_forms_old_files_use() {
        let a = |v: &str, cn: Option<&str>| address(v, cn).map(|a| (a.email, a.name));
        assert_eq!(a("Jane Doe <jane@example.test>", None), Some(("jane@example.test".into(), "Jane Doe".into())));
        assert_eq!(
            a("\"Doe, Jane\" <MAILTO:jane@example.test>", None),
            Some(("jane@example.test".into(), "Doe, Jane".into()))
        );
        assert_eq!(a("mailto:jane@example.test", Some("J")), Some(("jane@example.test".into(), "J".into())));
        assert_eq!(a("jane@example.test", None), Some(("jane@example.test".into(), String::new())));
        for bad in ["", "jane", "a@b@c", "jane doe@example.test", "<>", "x <a@b> <c@d>", "@example.test"] {
            assert_eq!(a(bad, None), None, "{bad:?}");
        }
    }

    /// Text escaped and parameters quoted as RFC 5545 wants them.
    #[test]
    fn text_and_parameters_are_escaped() {
        assert_eq!(escape_text("a\\b;c,d\r\ne\nf"), "a\\\\b\\;c\\,d\\ne\\nf");
        assert_eq!(quote_param("Ann Berg"), "Ann Berg");
        assert_eq!(quote_param("Berg, Ann \"AB\""), "\"Berg, Ann 'AB'\"");
    }

    /// Text in another charset, base64 that isn't quite right (as Node reads it) and a charset no one knows.
    #[test]
    fn encoded_values_are_decoded_leniently() {
        assert_eq!(parse_line("SUMMARY;ENCODING=BASE64:SGVq-_8").unwrap().value.as_bytes()[..3], *b"Hej");
        assert_eq!(parse_line("SUMMARY;BASE64;CHARSET=ISO-8859-1:5Q==").unwrap().value, "å");
        assert_eq!(
            parse_line("SUMMARY;ENCODING=BASE64;CHARSET=x-unknown:SGVq").unwrap().value,
            "SGVq",
            "left as it is"
        );
        assert_eq!(
            parse_line("SUMMARY;QUOTED-PRINTABLE;CHARSET=ISO-8859-1:Sm=E5land =ZZ").unwrap().value,
            "Småland =ZZ"
        );
        assert_eq!(parse_line("SUMMARY;CHARSET=nonsense;ENCODING=QUOTED-PRINTABLE:a=41").unwrap().value, "aA");
        assert!(parse_line(":no name").is_none() && parse_line("no colon").is_none());
    }

    #[test]
    fn millions_of_continuation_lines_are_read_in_linear_time() {
        // each continuation line made the whole joined line be read again, so this took hours
        let mut text = String::from(
            "BEGIN:VCALENDAR\r\nVERSION:1.0\r\nBEGIN:VEVENT\r\nDESCRIPTION;ENCODING=QUOTED-PRINTABLE:a=\r\n",
        );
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
        let lines =
            super::raw_lines("A;ENCODING=QUOTED-PRINTABLE:x=\r\ny\r\nB:z=\r\nw\r\nC\r\n :QUOTED-PRINTABLE;=\r\nD\r\n");
        assert_eq!(lines, ["A;ENCODING=QUOTED-PRINTABLE:xy", "B:z=", "w", "C:QUOTED-PRINTABLE;=", "D"]);
    }
}
