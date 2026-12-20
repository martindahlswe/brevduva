//! The repeat rule examples of RFC 5545 section 3.8.5.3, run through [`expand`] as the calendar view runs them. The
//! expected dates are the ones the RFC lists, so they don't come from this code. The RFC writes its examples in
//! America/New_York; here most use UTC (the dates are the same, and the times need no conversion), and the time zone
//! examples keep New York to check the change to and from summer time.

use super::*;

/// The starts (ISO, UTC) of the first `n` occurrences of an event with this DTSTART line and these lines after it.
fn starts(dtstart: &str, lines: &str, n: usize) -> Vec<String> {
    starts_with(dtstart, lines, "", n)
}

fn starts_with(dtstart: &str, lines: &str, vtimezone: &str, n: usize) -> Vec<String> {
    let data = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Test//Test//EN\r\n{vtimezone}BEGIN:VEVENT\r\nUID:rfc@example.test\r\n\
         DTSTAMP:19970901T000000Z\r\n{dtstart}\r\nDURATION:PT1H\r\n{lines}END:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let from = js_date_parse("1990-01-01T00:00:00Z").unwrap();
    let to = js_date_parse("2010-01-01T00:00:00Z").unwrap();
    let ev = expand(&data, from, to, &mut Budget::default()).unwrap();
    ev.into_iter().take(n).map(|e| e.start).collect()
}

/// "19970902" as the ISO start of an occurrence at 09:00 UTC on that day.
fn at_nine(days: &[&str]) -> Vec<String> {
    days.iter().map(|d| format!("{}-{}-{}T09:00:00.000Z", &d[0..4], &d[4..6], &d[6..8])).collect()
}

/// Every example that needs no time zone: (what the RFC calls it, DTSTART, RRULE and the like, the dates it lists).
/// For rules without an end the first dates the RFC lists are compared.
const CASES: &[(&str, &str, &str, &[&str])] = &[
    (
        "daily for 10 occurrences",
        "19970902",
        "RRULE:FREQ=DAILY;COUNT=10",
        &[
            "19970902", "19970903", "19970904", "19970905", "19970906", "19970907", "19970908", "19970909", "19970910",
            "19970911",
        ],
    ),
    (
        "every other day, forever",
        "19970902",
        "RRULE:FREQ=DAILY;INTERVAL=2",
        &["19970902", "19970904", "19970906", "19970908", "19970910", "19970912"],
    ),
    (
        "every 10 days, 5 occurrences",
        "19970902",
        "RRULE:FREQ=DAILY;INTERVAL=10;COUNT=5",
        &["19970902", "19970912", "19970922", "19971002", "19971012"],
    ),
    (
        "weekly for 10 occurrences",
        "19970902",
        "RRULE:FREQ=WEEKLY;COUNT=10",
        &[
            "19970902", "19970909", "19970916", "19970923", "19970930", "19971007", "19971014", "19971021", "19971028",
            "19971104",
        ],
    ),
    (
        "every other week, forever",
        "19970902",
        "RRULE:FREQ=WEEKLY;INTERVAL=2;WKST=SU",
        &["19970902", "19970916", "19970930", "19971014", "19971028", "19971111", "19971125", "19971209", "19971223"],
    ),
    (
        "weekly on Tuesday and Thursday for five weeks, with UNTIL",
        "19970902",
        "RRULE:FREQ=WEEKLY;UNTIL=19971007T000000Z;WKST=SU;BYDAY=TU,TH",
        &[
            "19970902", "19970904", "19970909", "19970911", "19970916", "19970918", "19970923", "19970925", "19970930",
            "19971002",
        ],
    ),
    (
        "weekly on Tuesday and Thursday for five weeks, with COUNT",
        "19970902",
        "RRULE:FREQ=WEEKLY;COUNT=10;WKST=SU;BYDAY=TU,TH",
        &[
            "19970902", "19970904", "19970909", "19970911", "19970916", "19970918", "19970923", "19970925", "19970930",
            "19971002",
        ],
    ),
    (
        "every other week on Monday, Wednesday and Friday until 24 December 1997",
        "19970901",
        "RRULE:FREQ=WEEKLY;INTERVAL=2;UNTIL=19971224T000000Z;WKST=SU;BYDAY=MO,WE,FR",
        &[
            "19970901", "19970903", "19970905", "19970915", "19970917", "19970919", "19970929", "19971001", "19971003",
            "19971013", "19971015", "19971017", "19971027", "19971029", "19971031", "19971110", "19971112", "19971114",
            "19971124", "19971126", "19971128", "19971208", "19971210", "19971212", "19971222",
        ],
    ),
    (
        "every other week on Tuesday and Thursday, 8 occurrences",
        "19970902",
        "RRULE:FREQ=WEEKLY;INTERVAL=2;COUNT=8;WKST=SU;BYDAY=TU,TH",
        &["19970902", "19970904", "19970916", "19970918", "19970930", "19971002", "19971014", "19971016"],
    ),
    (
        "monthly on the first Friday for 10 occurrences",
        "19970905",
        "RRULE:FREQ=MONTHLY;COUNT=10;BYDAY=1FR",
        &[
            "19970905", "19971003", "19971107", "19971205", "19980102", "19980206", "19980306", "19980403", "19980501",
            "19980605",
        ],
    ),
    (
        "monthly on the first Friday until 24 December 1997",
        "19970905",
        "RRULE:FREQ=MONTHLY;UNTIL=19971224T000000Z;BYDAY=1FR",
        &["19970905", "19971003", "19971107", "19971205"],
    ),
    (
        "every other month on the first and last Sunday, 10 occurrences",
        "19970907",
        "RRULE:FREQ=MONTHLY;INTERVAL=2;COUNT=10;BYDAY=1SU,-1SU",
        &[
            "19970907", "19970928", "19971102", "19971130", "19980104", "19980125", "19980301", "19980329", "19980503",
            "19980531",
        ],
    ),
    (
        "monthly on the second-to-last Monday for 6 months",
        "19970922",
        "RRULE:FREQ=MONTHLY;COUNT=6;BYDAY=-2MO",
        &["19970922", "19971020", "19971117", "19971222", "19980119", "19980216"],
    ),
    (
        "monthly on the third-to-last day, forever",
        "19970928",
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=-3",
        &["19970928", "19971029", "19971128", "19971229", "19980129", "19980226"],
    ),
    (
        "monthly on the 2nd and 15th for 10 occurrences",
        "19970902",
        "RRULE:FREQ=MONTHLY;COUNT=10;BYMONTHDAY=2,15",
        &[
            "19970902", "19970915", "19971002", "19971015", "19971102", "19971115", "19971202", "19971215", "19980102",
            "19980115",
        ],
    ),
    (
        "monthly on the first and last day for 10 occurrences",
        "19970930",
        "RRULE:FREQ=MONTHLY;COUNT=10;BYMONTHDAY=1,-1",
        &[
            "19970930", "19971001", "19971031", "19971101", "19971130", "19971201", "19971231", "19980101", "19980131",
            "19980201",
        ],
    ),
    (
        "every 18 months on the 10th to the 15th, 10 occurrences",
        "19970910",
        "RRULE:FREQ=MONTHLY;INTERVAL=18;COUNT=10;BYMONTHDAY=10,11,12,13,14,15",
        &[
            "19970910", "19970911", "19970912", "19970913", "19970914", "19970915", "19990310", "19990311", "19990312",
            "19990313",
        ],
    ),
    (
        "every Tuesday, every other month",
        "19970902",
        "RRULE:FREQ=MONTHLY;INTERVAL=2;BYDAY=TU",
        &[
            "19970902", "19970909", "19970916", "19970923", "19970930", "19971104", "19971111", "19971118", "19971125",
            "19980106", "19980113", "19980120", "19980127", "19980303",
        ],
    ),
    (
        "yearly in June and July for 10 occurrences",
        "19970610",
        "RRULE:FREQ=YEARLY;COUNT=10;BYMONTH=6,7",
        &[
            "19970610", "19970710", "19980610", "19980710", "19990610", "19990710", "20000610", "20000710", "20010610",
            "20010710",
        ],
    ),
    (
        "every other year in January, February and March, 10 occurrences",
        "19970310",
        "RRULE:FREQ=YEARLY;INTERVAL=2;COUNT=10;BYMONTH=1,2,3",
        &[
            "19970310", "19990110", "19990210", "19990310", "20010110", "20010210", "20010310", "20030110", "20030210",
            "20030310",
        ],
    ),
    (
        "every third year on the 1st, 100th and 200th day, 10 occurrences",
        "19970101",
        "RRULE:FREQ=YEARLY;INTERVAL=3;COUNT=10;BYYEARDAY=1,100,200",
        &[
            "19970101", "19970410", "19970719", "20000101", "20000409", "20000718", "20030101", "20030410", "20030719",
            "20060101",
        ],
    ),
    (
        "every Thursday in March, forever",
        "19970313",
        "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=TH",
        &[
            "19970313", "19970320", "19970327", "19980305", "19980312", "19980319", "19980326", "19990304", "19990311",
            "19990318", "19990325",
        ],
    ),
    (
        "every Thursday, but only in June, July and August",
        "19970605",
        "RRULE:FREQ=YEARLY;BYDAY=TH;BYMONTH=6,7,8",
        &[
            "19970605", "19970612", "19970619", "19970626", "19970703", "19970710", "19970717", "19970724", "19970731",
            "19970807", "19970814", "19970821", "19970828", "19980604",
        ],
    ),
    (
        "every Friday the 13th, forever (the start left out with EXDATE)",
        "19970902",
        "EXDATE:19970902T090000Z\r\nRRULE:FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13",
        &["19980213", "19980313", "19981113", "19990813", "20001013"],
    ),
    (
        "the first Saturday after the first Sunday of the month",
        "19970913",
        "RRULE:FREQ=MONTHLY;BYDAY=SA;BYMONTHDAY=7,8,9,10,11,12,13",
        &[
            "19970913", "19971011", "19971108", "19971213", "19980110", "19980207", "19980307", "19980411", "19980509",
            "19980613",
        ],
    ),
    (
        "US presidential election day, every four years",
        "19961105",
        "RRULE:FREQ=YEARLY;INTERVAL=4;BYMONTH=11;BYDAY=TU;BYMONTHDAY=2,3,4,5,6,7,8",
        &["19961105", "20001107", "20041102", "20081104"],
    ),
    (
        "the third Tuesday, Wednesday or Thursday of the month, for 3 months",
        "19970904",
        "RRULE:FREQ=MONTHLY;COUNT=3;BYDAY=TU,WE,TH;BYSETPOS=3",
        &["19970904", "19971007", "19971106"],
    ),
    (
        "the second-to-last weekday of the month",
        "19970929",
        "RRULE:FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-2",
        &["19970929", "19971030", "19971127", "19971230", "19980129", "19980226", "19980330"],
    ),
    (
        "every other week on Tuesday and Sunday, weeks starting on Monday",
        "19970805",
        "RRULE:FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=MO",
        &["19970805", "19970810", "19970819", "19970824"],
    ),
    (
        "the same with weeks starting on Sunday",
        "19970805",
        "RRULE:FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=SU",
        &["19970805", "19970817", "19970819", "19970831"],
    ),
    (
        "a day that doesn't exist (30 February) is left out",
        "20070115",
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=15,30;COUNT=5",
        &["20070115", "20070130", "20070215", "20070315", "20070330"],
    ),
    // 29 February in a year without one is left out, not moved to 1 March (ical.js, which Nextcloud's web calendar
    // uses, moves it)
    ("yearly from 29 February", "20000229", "RRULE:FREQ=YEARLY;COUNT=3", &["20000229", "20040229", "20080229"]),
    // RDATE without RRULE: the recurrence set includes DTSTART (RFC 5545 3.8.5.2; ical.js leaves it out)
    ("RDATE alone", "19970902", "RDATE:19970904T090000Z,19970907T090000Z", &["19970902", "19970904", "19970907"]),
];

#[test]
fn the_examples_of_rfc_5545_repeat_on_the_days_it_lists() {
    let mut wrong = Vec::new();
    for (what, start, lines, days) in CASES {
        let want = at_nine(days);
        let got = starts(&format!("DTSTART:{start}T090000Z"), &format!("{lines}\r\n"), want.len() + 1);
        // a rule with an end gives exactly the dates listed; one without gives at least those first
        let ends = lines.contains("COUNT=") || lines.contains("UNTIL=");
        let got_prefix = if ends { got.clone() } else { got.iter().take(want.len()).cloned().collect() };
        if got_prefix != want {
            wrong.push(format!("{what}:\n  want {want:?}\n  got  {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The RFC's "daily until 24 December 1997" in New York: the meeting stays at 09:00 local time, so in UTC it moves an
/// hour later when summer time ends on 26 October 1997.
#[test]
fn a_daily_meeting_keeps_its_local_time_over_the_end_of_summer_time() {
    let got =
        starts("DTSTART;TZID=America/New_York:19970902T090000", "RRULE:FREQ=DAILY;UNTIL=19971224T000000Z\r\n", 200);
    assert_eq!(got.len(), 113, "2 September to 23 December");
    assert_eq!(got[0], "1997-09-02T13:00:00.000Z");
    let i = got.iter().position(|s| s.starts_with("1997-10-25")).unwrap();
    assert_eq!(got[i], "1997-10-25T13:00:00.000Z");
    assert_eq!(got[i + 1], "1997-10-26T14:00:00.000Z");
    assert_eq!(got.last().unwrap(), "1997-12-23T14:00:00.000Z");
}

/// New York as RFC 5545 describes it in its own VTIMEZONE example (the rules of 1987 to 2006): read from the object,
/// not from the time zone database, and summer time starts on the first Sunday of April.
const NEW_YORK_1987: &str = "BEGIN:VTIMEZONE\r\nTZID:America/New_York\r\nBEGIN:DAYLIGHT\r\nDTSTART:19870405T020000\r\nRRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=4\r\n\
    TZOFFSETFROM:-0500\r\nTZOFFSETTO:-0400\r\nTZNAME:EDT\r\nEND:DAYLIGHT\r\nBEGIN:STANDARD\r\nDTSTART:19671029T020000\r\n\
    RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\r\nTZOFFSETFROM:-0400\r\nTZOFFSETTO:-0500\r\nTZNAME:EST\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";

#[test]
fn a_weekly_meeting_follows_the_time_zone_written_in_the_object() {
    // Fridays at 09:00 New York time, from March 1998: summer time began on 5 April 1998
    let got = starts_with(
        "DTSTART;TZID=America/New_York:19980320T090000",
        "RRULE:FREQ=WEEKLY;COUNT=4\r\n",
        NEW_YORK_1987,
        10,
    );
    assert_eq!(
        got,
        [
            "1998-03-20T14:00:00.000Z",
            "1998-03-27T14:00:00.000Z",
            "1998-04-03T14:00:00.000Z",
            "1998-04-10T13:00:00.000Z"
        ]
    );
}

/// The RFC's "every 3 hours from 09:00 to 17:00 on one day": an hourly rule is expanded too (only minutely and secondly
/// ones are not).
#[test]
fn every_three_hours_until_five_in_the_afternoon() {
    let got = starts("DTSTART:19970902T090000Z", "RRULE:FREQ=HOURLY;INTERVAL=3;UNTIL=19970902T170000Z\r\n", 10);
    assert_eq!(got, ["1997-09-02T09:00:00.000Z", "1997-09-02T12:00:00.000Z", "1997-09-02T15:00:00.000Z"]);
}

/// UNTIL includes an occurrence that falls on it; COUNT counts the first occurrence, so COUNT=1 is just the start.
#[test]
fn until_includes_its_own_moment_and_count_includes_the_start() {
    let until = starts("DTSTART:19970902T090000Z", "RRULE:FREQ=DAILY;UNTIL=19970905T090000Z\r\n", 10);
    let count = starts("DTSTART:19970902T090000Z", "RRULE:FREQ=DAILY;COUNT=4\r\n", 10);
    assert_eq!(until, at_nine(&["19970902", "19970903", "19970904", "19970905"]));
    assert_eq!(until, count);
    assert_eq!(starts("DTSTART:19970902T090000Z", "RRULE:FREQ=DAILY;COUNT=1\r\n", 10), at_nine(&["19970902"]));
    // an UNTIL a second before the fourth occurrence leaves it out
    assert_eq!(starts("DTSTART:19970902T090000Z", "RRULE:FREQ=DAILY;UNTIL=19970905T085959Z\r\n", 10).len(), 3);
}

/// 29 February: a yearly rule for that day repeats in leap years only (RFC 5545: a day that doesn't exist is left out,
/// not moved), and "the last day of February" finds the 29th in a leap year.
#[test]
fn the_29th_of_february_comes_only_in_leap_years() {
    assert_eq!(
        starts("DTSTART:19960229T090000Z", "RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29;COUNT=3\r\n", 10),
        at_nine(&["19960229", "20000229", "20040229"])
    );
    assert_eq!(
        starts("DTSTART:20030131T090000Z", "RRULE:FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=14\r\n", 20)[13],
        "2004-02-29T09:00:00.000Z"
    );
    // the 29th of every month: February 2003 has none, 2004 has one
    assert_eq!(
        starts("DTSTART:20030129T090000Z", "RRULE:FREQ=MONTHLY;COUNT=3\r\n", 10),
        at_nine(&["20030129", "20030329", "20030429"])
    );
    // 2000 is a leap year (divisible by 400), so every fourth year from 1996 meets it
    assert_eq!(
        starts("DTSTART:19960229T090000Z", "RRULE:FREQ=YEARLY;INTERVAL=4;COUNT=2\r\n", 10),
        at_nine(&["19960229", "20000229"])
    );
}

/// EXDATE takes occurrences out after COUNT has counted them (RFC 5545 3.8.5.1), RDATE adds its own, also outside
/// the rule.
#[test]
fn exdate_and_rdate_change_the_set_the_rule_makes() {
    let lines = "RRULE:FREQ=DAILY;COUNT=5\r\nEXDATE:19970903T090000Z,19970905T090000Z\r\nRDATE:19970910T090000Z\r\n";
    assert_eq!(
        starts("DTSTART:19970902T090000Z", lines, 10),
        at_nine(&["19970902", "19970904", "19970906", "19970910"])
    );
    // EXDATE on more lines, and one not on the rule: nothing else changes
    let lines = "RRULE:FREQ=WEEKLY;COUNT=4\r\nEXDATE:19970909T090000Z\r\nEXDATE:19970910T090000Z\r\nEXDATE:19970923T090000Z\r\n";
    assert_eq!(starts("DTSTART:19970902T090000Z", lines, 10), at_nine(&["19970902", "19970916"]));
}

/// An all-day series with EXDATE as dates: those days are left out.
#[test]
fn all_day_series_leave_out_dates() {
    let data = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:d@example.test\r\nDTSTART;VALUE=DATE:20240226\r\nDTEND;VALUE=DATE:20240227\r\n\
        RRULE:FREQ=DAILY;COUNT=5\r\nEXDATE;VALUE=DATE:20240228,20240301\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let from = js_date_parse("2024-01-01T00:00:00Z").unwrap();
    let ev = expand(data, from, from + 90 * DAY_MS, &mut Budget::default()).unwrap();
    let days: Vec<&str> = ev.iter().map(|e| e.start.as_str()).collect();
    assert_eq!(days, ["2024-02-26", "2024-02-27", "2024-02-29"]);
    assert!(ev.iter().all(|e| e.all_day));
}

/// Where ical.js 2.2.1 (which Nextcloud's web calendar uses, and this code follows step by step) gives other dates than
/// RFC 5545 lists, and this code still does as ical.js: (what, DTSTART, lines, the dates the RFC gives, the dates
/// ical.js and this code give). This describes Nextcloud's web calendar only; it is no one's expectation.
type Differs = (&'static str, &'static str, &'static str, &'static [&'static str], &'static [&'static str]);

const ICAL_JS_DIFFERS: &[Differs] = &[
    // the 20th Monday of each year: ical.js takes every Monday from the start
    (
        "every 20th Monday of the year",
        "19970519",
        "RRULE:FREQ=YEARLY;BYDAY=20MO",
        &["19970519", "19980518", "19990517"],
        &["19970519", "19970526", "19970602"],
    ),
    // ical.js tests BYWEEKNO with indexOf() as a truth: every Monday but those of the week named first
    (
        "the Monday of week number 20",
        "19970512",
        "RRULE:FREQ=YEARLY;BYWEEKNO=20;BYDAY=MO",
        &["19970512", "19980511", "19990517"],
        &["19970519", "19970526", "19970602"],
    ),
];

// The user chose on 2026-12-19: with a Nextcloud connected, the days Nextcloud's server (sabre/vobject) gives, not its
// web calendar (ical.js); without one, RFC 5545. A case brought in line moves to `CASES`.
#[test]
fn where_ical_js_differs_from_the_rfc_the_calendar_shows_what_nextcloud_shows() {
    for (what, start, lines, rfc, ical_js) in ICAL_JS_DIFFERS {
        let got = starts(&format!("DTSTART:{start}T090000Z"), &format!("{lines}\r\n"), ical_js.len());
        assert_eq!(got, at_nine(ical_js), "{what}");
        assert_ne!(got, at_nine(rfc), "{what}: now as the RFC has it; move it to CASES");
    }
}
