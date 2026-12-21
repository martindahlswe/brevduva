//! When a message proposes something: the words that say it ("Thursday next week at 2", "torsdag nästa vecka kl 14",
//! "7 January 14:00–15:30") as a day and a time. Done here, not by the model: small models get dates wrong (they copy
//! today's date, miscount weekdays, pick the wrong year). Read against the day the message was sent, so "tomorrow" in a
//! mail from last week is the day after it was sent. English and Swedish.
//!
//! Only what the words say is used: no day in them, no answer (a time alone is not enough). A time without "am"/"pm"
//! that can only be an afternoon one in office hours ("at 2", "kl 3") is read as the afternoon.

use std::sync::LazyLock;

use brevduva_time::Date;
use regex::Regex;

/// A time of day: (hour, minute).
pub type Hm = (i8, i8);

/// A day and, if the words say one, a time: the start, and the end (said, or an hour after the start).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct When {
    pub date: Date,
    pub start: Option<Hm>,
    pub end: Option<Hm>,
    /// The end isn't in the words: it is the start and an hour.
    pub end_guessed: bool,
}

const WEEKDAYS: &str =
    "monday|tuesday|wednesday|thursday|friday|saturday|sunday|måndag|tisdag|onsdag|torsdag|fredag|lördag|söndag";
const MONTHS: &str = "january|february|march|april|may|june|july|august|september|october|november|december|januari|februari|mars|maj|juni|juli|augusti|oktober|jan|feb|mar|apr|jun|jul|aug|sept|sep|oct|okt|nov|dec";

static ISO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d{4})-(\d{1,2})-(\d{1,2})\b").unwrap());
static DAY_MONTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"\b(\d{{1,2}})(?:st|nd|rd|th|:e|:a)?\.?\s+(?:of\s+)?({MONTHS})\b\.?(?:\s+(\d{{4}}))?"))
        .unwrap()
});
static MONTH_DAY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"\b({MONTHS})\.?\s+(\d{{1,2}})(?:st|nd|rd|th)?\b(?:,?\s+(\d{{4}}))?")).unwrap()
});
static WEEKDAY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"\b(next\s+|nästa\s+)?({WEEKDAYS})(?:en|s)?\b")).unwrap());
static NEXT_WEEK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(next week|nästa vecka|veckan efter)\b").unwrap());
static RELATIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(the day after tomorrow|i övermorgon|övermorgon|tomorrow|i morgon|imorgon|today|tonight|this afternoon|this morning|i dag|idag|i kväll|ikväll|i eftermiddag)\b").unwrap()
});
/// A time: a word before it ("at", "kl"), the hour, minutes, am/pm.
const ONE_TIME: &str = r"(\d{1,2})(?:[:.](\d{2}))?\s*(a\.?m\.?|p\.?m\.?)?";
static RANGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"\b(kl\.?\s*|klockan\s+|at\s+|from\s+|från\s+|between\s+|mellan\s+)?{ONE_TIME}\s*(?:-|–|—|to|till|until|and|och)\s*(?:kl\.?\s*)?{ONE_TIME}"
    ))
    .unwrap()
});
static SINGLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"\b(kl\.?\s*|klockan\s+|at\s+|@\s*)?{ONE_TIME}")).unwrap());

fn month_of(name: &str) -> Option<i8> {
    let n = name.trim_end_matches('.');
    let m = match n.get(..3)? {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" | "maj" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" | "okt" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    Some(m)
}

/// Monday 0 … Sunday 6.
fn weekday_of(name: &str) -> Option<i8> {
    let i = [
        ["monday", "måndag"],
        ["tuesday", "tisdag"],
        ["wednesday", "onsdag"],
        ["thursday", "torsdag"],
        ["friday", "fredag"],
        ["saturday", "lördag"],
        ["sunday", "söndag"],
    ]
    .iter()
    .position(|w| w.iter().any(|x| name.starts_with(x)))?;
    Some(i as i8)
}

fn plus(d: Date, days: i64) -> Option<Date> {
    d.checked_add(brevduva_time::Span::new().days(days)).ok()
}

/// The words as one lower-case line.
fn norm(s: &str) -> String {
    s.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A day of the month, in this year or (if it has gone by when the message was sent) the next.
fn day_in(year: Option<&str>, month: i8, day: i8, sent: Date) -> Option<Date> {
    if let Some(y) = year.and_then(|y| y.parse::<i16>().ok()) {
        return Date::new(y, month, day).ok();
    }
    let this = Date::new(sent.year(), month, day).ok()?;
    if this < sent { Date::new(sent.year() + 1, month, day).ok() } else { Some(this) }
}

/// The day the words name, read from the day the message was sent.
fn day(s: &str, sent: Date) -> Option<Date> {
    if let Some(c) = ISO.captures(s) {
        return Date::new(c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?).ok();
    }
    if let Some(c) = DAY_MONTH.captures(s) {
        return day_in(c.get(3).map(|m| m.as_str()), month_of(&c[2])?, c[1].parse().ok()?, sent);
    }
    if let Some(c) = MONTH_DAY.captures(s) {
        return day_in(c.get(3).map(|m| m.as_str()), month_of(&c[1])?, c[2].parse().ok()?, sent);
    }
    if let Some(c) = WEEKDAY.captures(s) {
        let want = i64::from(weekday_of(&c[2])?);
        let today = i64::from(sent.weekday().to_monday_zero_offset());
        if NEXT_WEEK.is_match(s) {
            // that day in the week after the one the message was sent in
            return plus(sent, 7 - today + want);
        }
        // the next such day after the message was sent
        let ahead = (want - today).rem_euclid(7);
        return plus(sent, if ahead == 0 { 7 } else { ahead });
    }
    if let Some(c) = RELATIVE.captures(s) {
        let days = match &c[1] {
            "the day after tomorrow" | "i övermorgon" | "övermorgon" => 2,
            "tomorrow" | "i morgon" | "imorgon" => 1,
            _ => 0,
        };
        return plus(sent, days);
    }
    None
}

/// One time, as written: (hour, minute, said am/pm).
fn clock(h: &str, m: Option<&str>, ampm: Option<&str>) -> Option<(i8, i8, Option<bool>)> {
    let (mut h, m): (i8, i8) = (h.parse().ok()?, m.map_or(Some(0), |m| m.parse().ok())?);
    let pm = ampm.map(|a| a.starts_with('p'));
    match pm {
        Some(true) if h < 12 => h += 12,
        Some(false) if h == 12 => h = 0,
        _ => {}
    }
    (h <= 23 && m <= 59 && (pm.is_none() || (1..=23).contains(&h) || h == 0)).then_some((h, m, pm))
}

/// An hour said without am/pm that can only mean the afternoon in office hours: "at 2" is 14:00.
fn afternoon(h: i8) -> i8 {
    if (1..=7).contains(&h) { h + 12 } else { h }
}

/// Not a time: digits that go on as a date or a number ("15.01.2027", "2.5 million").
fn goes_on(s: &str, end: usize) -> bool {
    let rest = &s[end..];
    rest.starts_with(|c: char| c.is_ascii_digit())
        || (rest.starts_with(['.', ':', '/']) && rest[1..].starts_with(|c: char| c.is_ascii_digit()))
}

/// The time the words name: the start and, if said, the end.
fn time(s: &str) -> Option<(Hm, Option<Hm>)> {
    for c in RANGE.captures_iter(s) {
        let anchored = c.get(1).is_some();
        let (Some(a), Some(b)) = (
            clock(&c[2], c.get(3).map(|m| m.as_str()), c.get(4).map(|m| m.as_str())),
            clock(&c[5], c.get(6).map(|m| m.as_str()), c.get(7).map(|m| m.as_str())),
        ) else {
            continue;
        };
        // "7-8 people" is no time: a word before it, minutes or am/pm
        let said = anchored || c.get(3).is_some() || c.get(6).is_some() || a.2.is_some() || b.2.is_some();
        if !said || goes_on(s, c.get(0)?.end()) {
            continue;
        }
        let (mut sh, mut eh) = (a.0, b.0);
        if a.2.is_none() && b.2 == Some(true) && sh + 12 <= eh {
            sh += 12; // "2-3pm"
        }
        if a.2.is_none() && b.2.is_none() {
            sh = afternoon(sh);
            eh = afternoon(eh);
        }
        if i16::from(eh) * 60 + i16::from(b.1) > i16::from(sh) * 60 + i16::from(a.1) {
            return Some(((sh, a.1), Some((eh, b.1))));
        }
    }
    for c in SINGLE.captures_iter(s) {
        let anchored = c.get(1).is_some();
        let Some(a) = clock(&c[2], c.get(3).map(|m| m.as_str()), c.get(4).map(|m| m.as_str())) else { continue };
        if !(anchored || c.get(3).is_some() || a.2.is_some()) || goes_on(s, c.get(0)?.end()) {
            continue;
        }
        let h = if a.2.is_none() { afternoon(a.0) } else { a.0 };
        return Some(((h, a.1), None));
    }
    None
}

/// The day and time `words` say, read from the day the message was `sent`.
pub fn resolve(words: &str, sent: Date) -> Option<When> {
    let s = norm(words);
    let date = day(&s, sent)?;
    let Some((start, end)) = time(&s) else {
        return Some(When { date, start: None, end: None, end_guessed: false });
    };
    let (end, end_guessed) = match end {
        Some(e) => (e, false),
        None if start.0 < 23 => ((start.0 + 1, start.1), true),
        None => ((23, 59), true),
    };
    Some(When { date, start: Some(start), end: Some(end), end_guessed })
}

/// Whether a text names a day at all (a weekday, "tomorrow", a date): if not, there is nothing to put in a calendar and
/// the model isn't asked.
pub fn mentions_a_day(text: &str) -> bool {
    let s = norm(text);
    ISO.is_match(&s)
        || DAY_MONTH.is_match(&s)
        || MONTH_DAY.is_match(&s)
        || WEEKDAY.is_match(&s)
        || RELATIVE.is_match(&s)
}

/// The numbers, months and weekdays a text names: numbers without leading zeros ("08.30" is 8 and 30), months and
/// weekdays as numbers whatever the language ("January" and "januari" are both month 1). ("may" is left out: it is a
/// word more often than a month.)
fn facts(text: &str) -> (Vec<String>, Vec<i8>, Vec<i8>) {
    let s = norm(text);
    let (mut numbers, mut months, mut days) = (Vec::new(), Vec::new(), Vec::new());
    for w in s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        let digits: String = w.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            let n = digits.trim_start_matches('0');
            numbers.push(if n.is_empty() { "0".to_string() } else { n.to_string() });
        } else if let Some(d) = (w.chars().count() >= 5).then(|| weekday_of(w)).flatten() {
            days.push(d);
        } else if w != "may" && MONTH_WORD.is_match(w) {
            months.extend(month_of(w));
        }
    }
    (numbers, months, days)
}
static MONTH_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^(?:{MONTHS})$")).unwrap());

/// Whether a line written about a message names only numbers, months and weekdays the message names too: a small
/// model can make up a date ("4 June" for "Thursday at 2").
pub fn same_facts(line: &str, text: &str) -> bool {
    let (ln, lm, ld) = facts(line);
    let (tn, tm, td) = facts(text);
    ln.iter().all(|n| tn.contains(n)) && lm.iter().all(|m| tm.contains(m)) && ld.iter().all(|d| td.contains(d))
}

/// Whether `words` stand in `text` (case and spaces aside): the model may only point at what the message says.
pub fn said_in(words: &str, text: &str) -> bool {
    let w = norm(words);
    !w.is_empty() && norm(text).contains(&w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Date {
        brevduva_time::ymd(s).unwrap()
    }
    /// Monday 21 December 2026.
    fn monday() -> Date {
        d("2026-12-21")
    }
    fn at(words: &str) -> (String, Option<String>, Option<String>, bool) {
        let w = resolve(words, monday()).unwrap_or_else(|| panic!("nothing in {words:?}"));
        let hm = |t: Option<(i8, i8)>| t.map(|(h, m)| format!("{h:02}:{m:02}"));
        (w.date.to_string(), hm(w.start), hm(w.end), w.end_guessed)
    }

    #[test]
    fn weekdays_from_the_day_it_was_sent() {
        assert_eq!(at("Thursday").0, "2026-12-24");
        assert_eq!(at("on thursday next week at 2").0, "2026-12-31");
        assert_eq!(at("torsdag nästa vecka kl 14").0, "2026-12-31");
        assert_eq!(at("på fredag").0, "2026-12-25");
        // the same weekday as the day it was sent: next week's
        assert_eq!(at("Monday 10:00").0, "2026-12-28");
        assert_eq!(at("next Monday").0, "2026-12-28");
        assert_eq!(at("måndag nästa vecka").0, "2026-12-28");
        assert_eq!(at("on Sunday morning").0, "2026-12-27");
        // sent on a Wednesday: Monday next week is five days on
        assert_eq!(resolve("monday next week", d("2026-12-23")).unwrap().date, d("2026-12-28"));
    }

    #[test]
    fn dates_in_words_and_numbers() {
        assert_eq!(at("7 January 14:00").0, "2027-01-07"); // gone by this year: next year's
        assert_eq!(at("January 7th").0, "2027-01-07");
        assert_eq!(at("den 7 jan kl 9").0, "2027-01-07");
        assert_eq!(at("28 december").0, "2026-12-28");
        assert_eq!(at("on the 3rd of March 2027").0, "2027-03-03");
        assert_eq!(at("den 2:a februari").0, "2027-02-02");
        assert_eq!(at("2027-01-12 at 13:15").0, "2027-01-12");
        assert_eq!(at("tomorrow at 10").0, "2026-12-22");
        assert_eq!(at("i övermorgon").0, "2026-12-23");
        assert_eq!(at("idag kl 15").0, "2026-12-21");
        // a day that isn't there
        assert!(resolve("31 February", monday()).is_none());
    }

    #[test]
    fn times_and_their_end() {
        assert_eq!(at("Thursday at 2"), ("2026-12-24".into(), Some("14:00".into()), Some("15:00".into()), true));
        assert_eq!(at("torsdag kl 14-15.30"), ("2026-12-24".into(), Some("14:00".into()), Some("15:30".into()), false));
        assert_eq!(at("Thursday 2-3pm").1.as_deref(), Some("14:00"));
        assert_eq!(at("Thursday 2-3pm").2.as_deref(), Some("15:00"));
        assert_eq!(at("Thursday 10am").1.as_deref(), Some("10:00"));
        assert_eq!(at("Thursday at 9:30 am").1.as_deref(), Some("09:30"));
        assert_eq!(at("Thursday 12pm").1.as_deref(), Some("12:00"));
        assert_eq!(at("Thursday at 8").1.as_deref(), Some("08:00")); // morning hours stay
        assert_eq!(at("fredag 13.15").1.as_deref(), Some("13:15"));
        assert_eq!(at("Friday between 10 and 11:30").2.as_deref(), Some("11:30"));
        assert_eq!(at("Friday from 2 to 4").1.as_deref(), Some("14:00"));
        // a day alone
        assert_eq!(at("on Friday"), ("2026-12-25".into(), None, None, false));
        // late: the end stays on the day
        assert_eq!(at("Friday at 23:30").2.as_deref(), Some("23:59"));
    }

    #[test]
    fn numbers_that_are_no_times() {
        assert_eq!(at("Friday, 7-8 people").1, None);
        assert_eq!(at("Friday, order 15.01.2027").1, None);
        assert_eq!(at("Friday, room 4").1, None);
        assert_eq!(at("Friday, 2.5 million").1, None);
    }

    #[test]
    fn a_time_alone_is_not_enough() {
        assert!(resolve("at 2", monday()).is_none());
        assert!(resolve("kl 14:00", monday()).is_none());
        assert!(resolve("", monday()).is_none());
    }

    #[test]
    fn knows_text_that_names_a_day() {
        assert!(mentions_a_day("Could we meet Thursday next week?"));
        assert!(mentions_a_day("Ses vi i morgon?"));
        assert!(mentions_a_day("Deadline 15 Jan"));
        assert!(!mentions_a_day("Here are the numbers for the quarter."));
        assert!(!mentions_a_day("The new heat pump costs 148,500 SEK"));
    }

    #[test]
    fn a_line_names_only_what_the_message_names() {
        let sara = "Could we go through the Q1 plan on Thursday next week at 2?";
        assert!(same_facts("Review the Q1 plan with Sara on Thursday at 2", sara));
        assert!(!same_facts("Mejlet ber Erik om Q1 planen den 4:e juni kl. 2:00", sara), "a made-up date");
        assert!(!same_facts("Review the Q1 plan on Friday", sara), "another weekday");
        let dentist = "Din tid är bokad måndag 11 januari kl 08.30–09.15 hos tandläkare Berg.";
        assert!(
            same_facts("Appointment on Monday, January 11th at 8:30-9:15", dentist),
            "the same facts in another language"
        );
        assert!(!same_facts("Appointment on Monday, February 11th", dentist));
        // words that look like months or days but aren't
        assert!(same_facts("Mark may want the report", "Mark says the report is late"));
    }

    #[test]
    fn words_must_stand_in_the_message() {
        assert!(said_in("Thursday next  week", "Could we go through it on thursday next week at 2?"));
        assert!(!said_in("Friday", "Could we go through it on Thursday?"));
        assert!(!said_in("  ", "anything"));
    }
}
