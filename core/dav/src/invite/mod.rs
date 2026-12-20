//! Calendar invitations that arrive by mail (NCMail's calendar/ics.ts, vcal.ts and tnef.ts): iCalendar read and turned
//! into calendar entries, vCalendar 1.0 converted by [`vcal`], Outlook's winmail.dat (TNEF) converted by [`tnef`].

pub mod ics;
pub mod tnef;
pub mod vcal;

use crate::ical::time::days_from_civil;

/// A person on a message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Addr {
    pub email: String,
    pub name: String,
}

/// Date.UTC(year, month0, day, hours, minutes, seconds): out-of-range parts roll over; a year 0-99 is 1900-1999.
pub(crate) fn utc_ms(year: i64, month0: i64, day: i64, h: i64, mi: i64, s: i64) -> i64 {
    let year = if (0..=99).contains(&year) { 1900 + year } else { year };
    let (y, m) = (year + month0.div_euclid(12), month0.rem_euclid(12));
    (days_from_civil(y, m + 1, 1) + day - 1) * 86_400_000 + h * 3_600_000 + mi * 60_000 + s * 1000
}

/// Date.toISOString(); None where JS throws (an invalid date).
pub(crate) fn js_iso(ms: i64) -> Option<String> {
    if ms.abs() > 8_640_000_000_000_000 {
        return None;
    }
    // worked out here rather than with jiff, whose years end at ±9999: JS's go on (+010000-01-01T00:00:00.000Z), and
    // these did to ±262143 (the years chrono, used here before, had)
    let (days, in_day) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (y, m, d) = brevduva_time::civil_from_days(days);
    if !(-262_143..=262_142).contains(&y) {
        return None;
    }
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else {
        format!("{}{:06}", if y < 0 { "-" } else { "+" }, y.abs())
    };
    let (h, mi, s, milli) = (in_day / 3_600_000, in_day / 60_000 % 60, in_day / 1000 % 60, in_day % 1000);
    Some(format!("{year}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{milli:03}Z"))
}

/// The ISO time without dashes, colons and milliseconds: an iCalendar UTC time (20261210T120000Z).
pub(crate) fn js_iso_stamp(ms: i64) -> Option<String> {
    let s = js_iso(ms)?;
    let s = s.replace(['-', ':'], "");
    // .\d+ taken out
    Some(match s.find('.') {
        Some(dot) => {
            let digits = s[dot + 1..].bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0 { format!("{}{}", &s[..dot], &s[dot + 1 + digits..]) } else { s }
        }
        None => s,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_iso_writes_what_javascript_does() {
        assert_eq!(js_iso(0).as_deref(), Some("1970-01-01T00:00:00.000Z"));
        assert_eq!(js_iso(-1).as_deref(), Some("1969-12-31T23:59:59.999Z"));
        assert_eq!(js_iso(1_765_533_600_250).as_deref(), Some("2025-12-12T10:00:00.250Z"));
        assert_eq!(js_iso(utc_ms(9999, 11, 31, 23, 59, 59) + 999).as_deref(), Some("9999-12-31T23:59:59.999Z"));
        assert_eq!(js_iso(utc_ms(10000, 0, 1, 0, 0, 0)).as_deref(), Some("+010000-01-01T00:00:00.000Z"));
        assert_eq!(js_iso(utc_ms(-1, 0, 1, 0, 0, 0)).as_deref(), Some("-000001-01-01T00:00:00.000Z"));
        assert_eq!(js_iso(utc_ms(262_142, 11, 31, 23, 59, 59)).as_deref(), Some("+262142-12-31T23:59:59.000Z"));
        assert_eq!(js_iso(utc_ms(-262_143, 0, 1, 0, 0, 0)).as_deref(), Some("-262143-01-01T00:00:00.000Z"));
        // past the years chrono had (where this was worked out before), as then: none
        assert_eq!(js_iso(utc_ms(262_143, 0, 1, 0, 0, 0)), None);
        assert_eq!(js_iso(utc_ms(-262_143, 0, 1, 0, 0, 0) - 1), None);
        assert_eq!(js_iso(8_640_000_000_000_001), None);
        assert_eq!(js_iso_stamp(1_765_533_600_250).as_deref(), Some("20251212T100000Z"));
    }

    #[test]
    fn js_dates() {
        assert_eq!(utc_ms(2024, 0, 1, 0, 0, 0), 1_704_067_200_000);
        assert_eq!(utc_ms(2024, 12, 1, 0, 0, 0), utc_ms(2025, 0, 1, 0, 0, 0));
        assert_eq!(js_iso_stamp(1_704_067_200_000).as_deref(), Some("20240101T000000Z"));
    }

    /// Compares with NCMail's calendar/ics.ts, vcal.ts and tnef.ts: `BREVDUVA_INVITE_CASES` names a file of cases made by a
    /// script that runs them (with the clock fixed). Not run by default.
    #[test]
    #[ignore]
    fn same_as_ncmail() {
        use base64::Engine;
        use serde_json::{Value, json};
        let Ok(path) = std::env::var("BREVDUVA_INVITE_CASES") else {
            // straight to stderr: the test harness keeps back what eprintln! writes in a test that passes
            let _ = std::io::Write::write_all(&mut std::io::stderr(), b"skipped: BREVDUVA_INVITE_CASES not set\n");
            return;
        };
        let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let now = all["now"].as_i64().unwrap();
        let stamp = js_iso_stamp(now).unwrap();
        let ours_prodid =
            |v: &Value| json!(v.as_str().map(|s| s.replace("-//NCMail//", "-//Brevduva//")).unwrap_or_default());
        let addr = |v: &Value| {
            v.get("email")
                .and_then(Value::as_str)
                .map(|e| Addr { email: e.into(), name: v["name"].as_str().unwrap_or_default().into() })
        };
        let mut different = 0;
        let mut report = |what: &str, i: usize, input: &str, theirs: &Value, ours: &Value| {
            if theirs != ours {
                different += 1;
                if different <= 8 {
                    println!("--- {what} {i}\n{input}\nNCMail: {theirs}\nours:   {ours}");
                }
            }
        };
        let mine = ["me@x.org".to_string(), "Other@Y.org".to_string()];
        for (i, c) in all["ics"].as_array().unwrap().iter().enumerate() {
            let text = c["text"].as_str().unwrap();
            report("parse", i, text, &c["parsed"], &serde_json::to_value(ics::parse_ics(text)).unwrap());
            let keep = c["keep"].as_object().map(|k| ics::Keep {
                partstat: k.get("partstat").and_then(Value::as_str).map(str::to_string),
                status: k.get("status").and_then(Value::as_str).map(str::to_string),
            });
            let o = ics::to_calendar_object_at(text, &mine, c["cancel"].as_bool().unwrap(), keep.as_ref(), &stamp);
            report("object", i, text, &c["object"], &json!(o));
            let (k, seq) = ics::my_answer(text, &mine);
            let mut a = serde_json::Map::new();
            if let Some(p) = k.partstat {
                a.insert("partstat".into(), json!(p));
            }
            if let Some(s) = k.status {
                a.insert("status".into(), json!(s));
            }
            a.insert("sequence".into(), json!(seq));
            report("answer", i, text, &c["answer"], &Value::Object(a));
        }
        for (i, c) in all["vcal"].as_array().unwrap().iter().enumerate() {
            let text = c["text"].as_str().unwrap();
            report("is1", i, text, &c["is1"], &json!(vcal::is_vcalendar1(text)));
            let out = vcal::from_vcalendar_at(text, addr(&c["from"]).as_ref(), now);
            report("vcal", i, text, &ours_prodid(&c["out"]), &json!(out));
        }
        for (i, c) in all["rules"].as_array().unwrap().iter().enumerate() {
            let rule = c["rule"].as_str().unwrap();
            let out = vcal::rrule1(rule, |u| Some(if u.len() == 8 { u.to_string() } else { format!("{u}Z") }));
            report("rrule", i, rule, &c["out"], &json!(out));
        }
        for (i, c) in all["tnef"].as_array().unwrap().iter().enumerate() {
            let b = base64::engine::general_purpose::STANDARD.decode(c["b64"].as_str().unwrap()).unwrap();
            let m = &c["mail"];
            let people = tnef::MailPeople {
                from: addr(&m["from"]),
                to: m["to"].as_array().map(|a| a.iter().filter_map(addr).collect()).unwrap_or_default(),
                cc: m["cc"].as_array().map(|a| a.iter().filter_map(addr).collect()).unwrap_or_default(),
            };
            let ours = match tnef::tnef_to_ics_at(&b, &people, now) {
                Ok(s) => json!(s),
                Err(_) => json!({ "error": "truncated TNEF" }),
            };
            let theirs = match &c["out"] {
                Value::String(_) => ours_prodid(&c["out"]),
                // any error: the stream can't be read
                _ => json!({ "error": "truncated TNEF" }),
            };
            report("tnef", i, c["b64"].as_str().unwrap(), &theirs, &ours);
        }
        println!("{different} different");
        assert_eq!(different, 0);
    }
}
