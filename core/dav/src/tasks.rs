//! Tasks: the VTODOs of a CalDAV task list (Nextcloud Tasks and the like), read and written. Changes keep everything
//! the app doesn't show (alarms, subtasks' links, other apps' properties) as it was.

use serde::Serialize;

use crate::events::{Budget, PRODID};
use crate::ical::{self, Comp, R, Time, Zones, refuse};

/// A task as the Tasks view shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Todo {
    pub uid: String,
    pub title: String,
    pub note: String,
    /// "2027-01-02" (a day) or "2027-01-02T09:30:00Z" (a moment, in UTC).
    pub due: Option<String>,
    /// 0: none; 1 (highest) to 9 (lowest), as iCalendar counts.
    pub priority: u8,
    pub done: bool,
    /// When it was done, in UTC.
    pub completed: Option<String>,
    pub percent: u8,
    /// Its link (a task made from a message links back to the message).
    pub url: String,
    /// The task it belongs under (RELATED-TO), by uid.
    pub parent: String,
    pub categories: Vec<String>,
    /// It repeats: done and due are about its first time.
    pub repeats: bool,
    pub created: Option<String>,
}

/// What a change sets: None leaves it as it is (`due: Some(None)` takes the due date away).
#[derive(Debug, Clone, Default)]
pub struct TodoFields {
    pub title: Option<String>,
    pub note: Option<String>,
    pub due: Option<Option<String>>,
    pub priority: Option<u8>,
    pub done: Option<bool>,
    pub url: Option<String>,
}

fn iso_utc(ms: i64) -> String {
    brevduva_time::format_utc(ms, "%Y-%m-%dT%H:%M:%SZ")
}

/// A day ("2027-01-02") or a moment ("2027-01-02T09:30:00Z", "…:00.000Z", with an offset).
pub fn due_ok(v: &str) -> bool {
    parse_due(v).is_some()
}

fn parse_due(v: &str) -> Option<Time> {
    if v.len() == 10 {
        let d = brevduva_time::ymd(v)?;
        return Some(Time::date(i64::from(d.year()), i64::from(d.month()), i64::from(d.day())));
    }
    let ms = brevduva_time::rfc3339_ms(v)?;
    Some(Time::from_ms(ms, true))
}

fn when(c: &Comp, name: &str, z: &Zones) -> Option<String> {
    let mut t = c.first(name)?.time(z, &c.name).ok()?;
    Some(if t.is_date() { t.to_string() } else { iso_utc(t.to_ms()) })
}

fn todo_of(c: &Comp, z: &Zones) -> Todo {
    let status = c.text("status").to_ascii_uppercase();
    let percent = c.first("percent-complete").and_then(|p| ical::parse_int(&p.value)).unwrap_or(0).clamp(0, 100) as u8;
    let completed = when(c, "completed", z);
    Todo {
        uid: c.text("uid"),
        title: c.text("summary"),
        note: c.text("description"),
        due: when(c, "due", z),
        priority: c.first("priority").and_then(|p| ical::parse_int(&p.value)).unwrap_or(0).clamp(0, 9) as u8,
        done: status == "COMPLETED" || (status.is_empty() && (completed.is_some() || percent == 100)),
        completed,
        percent,
        url: c.text("url"),
        parent: c
            .all("related-to")
            .find(|p| p.param("reltype").is_none_or(|r| r.eq_ignore_ascii_case("parent")))
            .map(|p| p.text())
            .unwrap_or_default(),
        categories: c
            .all("categories")
            .flat_map(|p| {
                p.value.split(',').map(|v| ical::unescape(v.trim())).filter(|v| !v.is_empty()).collect::<Vec<_>>()
            })
            .collect(),
        repeats: c.has("rrule") || c.has("rdate"),
        created: when(c, "created", z),
    }
}

/// The tasks in one object (a repeating task once: its series, not each time).
pub fn todos(data: &str) -> R<Vec<Todo>> {
    todos_by(data, &mut Budget::default())
}

/// [`todos`] of one of many objects, which share what is left of `budget`. Tasks whose time zones take too long to work
/// out are given without their times.
pub fn todos_by(data: &str, budget: &mut Budget) -> R<Vec<Todo>> {
    let root = ical::parse(data)?;
    let z = budget.zones(&root);
    let mut list: Vec<Todo> = root.subs("vtodo").filter(|c| !c.has("recurrence-id")).map(|c| todo_of(c, &z)).collect();
    budget.charge(&z);
    if z.check().is_err() {
        for t in &mut list {
            (t.due, t.completed, t.created) = (None, None, None);
        }
    }
    Ok(list)
}

fn stamp(c: &mut Comp) {
    let now = Time::now_utc();
    c.update_time("dtstamp", &now);
    c.update_time("last-modified", &now);
}

/// A new due date (or moment): DURATION goes (RFC 5545 allows DUE or DURATION, not both), and DTSTART is made the same
/// kind of value as DUE (a day, or a moment: a day's start is midnight here) and taken away when after it.
fn set_due(c: &mut Comp, mut due: Time, z: &Zones) {
    c.remove_all("due");
    c.remove_all("duration");
    if let Some(mut start) = c.first("dtstart").and_then(|p| p.time(z, &c.name).ok()) {
        let converted = start.is_date() != due.is_date();
        if converted {
            start = if due.is_date() {
                Time::date(start.year(), start.month(), start.day())
            } else {
                Time::from_ms(crate::ical::time::local_ms(start.year(), start.month(), start.day(), 0, 0, 0), true)
            };
        }
        // as moments (a floating time, or a zone the object doesn't describe, is this computer's)
        let after = start.to_ms() > due.to_ms();
        if after || converted {
            c.remove_all("dtstart");
            if !after {
                c.add_time("dtstart", &start);
            }
        }
    }
    c.add_time("due", &due);
}

fn apply(c: &mut Comp, f: &TodoFields, z: &Zones) -> R<()> {
    if let Some(t) = &f.title {
        let t = t.trim();
        c.update_text("summary", if t.is_empty() { "New task" } else { t });
    }
    if let Some(n) = &f.note {
        if n.trim().is_empty() {
            c.remove_all("description");
        } else {
            c.update_text("description", n);
        }
    }
    if let Some(due) = &f.due {
        match due {
            Some(d) => {
                let Some(t) = parse_due(d) else { return refuse(400, "The due date is not a date.") };
                set_due(c, t, z);
            }
            None => c.remove_all("due"),
        }
    }
    if let Some(p) = f.priority {
        if p == 0 {
            c.remove_all("priority");
        } else {
            c.update_raw("priority", &p.min(9).to_string());
        }
    }
    if let Some(u) = &f.url {
        if u.is_empty() {
            c.remove_all("url");
        } else {
            c.update_raw("url", u);
        }
    }
    if let Some(done) = f.done {
        let was = todo_of(c, &Zones::of(&Comp::new("vcalendar"))).done;
        if done && !was {
            c.update_raw("status", "COMPLETED");
            c.update_raw("percent-complete", "100");
            c.update_time("completed", &Time::now_utc());
        } else if !done && was {
            c.update_raw("status", "NEEDS-ACTION");
            c.remove_all("completed");
            c.remove_all("percent-complete");
        }
    }
    Ok(())
}

/// A new task list object holding one task.
pub fn new_todo(uid: &str, f: &TodoFields) -> R<String> {
    let mut root = Comp::new("vcalendar");
    root.update_text("prodid", PRODID);
    root.update_text("version", "2.0");
    let mut t = Comp::new("vtodo");
    t.update_text("uid", uid);
    t.update_time("created", &Time::now_utc());
    t.update_raw("status", "NEEDS-ACTION");
    apply(&mut t, &TodoFields { title: Some(f.title.clone().unwrap_or_default()), ..f.clone() }, &Zones::of(&root))?;
    stamp(&mut t);
    root.comps.push(t);
    Ok(root.to_ics())
}

/// The object with the task `uid` changed (a repeating task: its series).
pub fn update_todo(data: &str, uid: &str, f: &TodoFields) -> R<String> {
    let mut root = ical::parse(data)?;
    let z = Zones::of(&root);
    let Some(c) = root
        .comps
        .iter_mut()
        .find(|c| c.name == "vtodo" && !c.has("recurrence-id") && (uid.is_empty() || c.text("uid") == uid))
    else {
        return refuse(404, "That task could not be found in its task list.");
    };
    apply(c, f, &z)?;
    if f.due.is_some() {
        z.check()?;
    }
    stamp(c);
    Ok(root.to_ics())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn due_dates_are_read_and_written_as_before() {
        for ok in [
            "2027-01-02",
            "2027-01-02T09:30:00Z",
            "2027-01-02T09:30:00.000Z",
            "2027-01-02T09:30:00+01:00",
            "2027-01-02 09:30:00z",
        ] {
            assert!(due_ok(ok), "{ok}");
        }
        for bad in ["2027-02-30", "2027-01-02T09:30Z", "2027-01-02T09:30:00", "02-01-2027", "2027-1-2", "20270102"] {
            assert!(!due_ok(bad), "{bad}");
        }
        let due = |v: &str| parse_due(v).map(|mut t| t.to_string());
        assert_eq!(due("2027-01-02T10:30:00+01:00").as_deref(), Some("2027-01-02T09:30:00Z"));
        assert_eq!(due("2027-01-02T09:30:00.999Z").as_deref(), Some("2027-01-02T09:30:00Z"));
        assert_eq!(iso_utc(1_765_533_600_250), "2025-12-12T10:00:00Z");
        assert_eq!(iso_utc(253_402_300_800_000), "1970-01-01T00:00:00Z");
    }

    const NEXTCLOUD: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Nextcloud Tasks v0.16\r\nBEGIN:VTODO\r\nUID:abc-1\r\nCREATED:20261201T100000Z\r\nDTSTAMP:20261201T100000Z\r\n\
SUMMARY:Pay the rent\\, again\r\nDESCRIPTION:Line one\\nLine two\r\nDUE;VALUE=DATE:20261231\r\nPRIORITY:1\r\nSTATUS:NEEDS-ACTION\r\nURL:https://cloud.example/index.php/apps/ncmail/?message=42\r\n\
RELATED-TO:parent-9\r\nCATEGORIES:Home,Money\r\nX-APPLE-SORT-ORDER:3\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";

    #[test]
    fn reads_a_task() {
        let t = &todos(NEXTCLOUD).unwrap()[0];
        assert_eq!(t.uid, "abc-1");
        assert_eq!(t.title, "Pay the rent, again");
        assert_eq!(t.note, "Line one\nLine two");
        assert_eq!(t.due.as_deref(), Some("2026-12-31"));
        assert_eq!(t.priority, 1);
        assert!(!t.done);
        assert_eq!(t.url, "https://cloud.example/index.php/apps/ncmail/?message=42");
        assert_eq!(t.parent, "parent-9");
        assert_eq!(t.categories, ["Home", "Money"]);
        assert_eq!(t.created.as_deref(), Some("2026-12-01T10:00:00Z"));
        // a moment in a time zone (described in the object, as servers send it) comes out in UTC; done by its
        // completion alone
        let z = "BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:Europe/Stockholm\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nEND:STANDARD\r\nBEGIN:DAYLIGHT\r\nDTSTART:19700329T020000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\nBEGIN:VTODO\r\nUID:z\r\nDUE;TZID=Europe/Stockholm:20270115T090000\r\nCOMPLETED:20270116T080000Z\r\nEND:VTODO\r\nEND:VCALENDAR";
        let t = &todos(z).unwrap()[0];
        assert_eq!(t.due.as_deref(), Some("2027-01-15T08:00:00Z"));
        assert!(t.done);
        // events are not tasks
        assert!(
            todos(
                "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:e\r\nDTSTART:20270101T100000Z\r\nEND:VEVENT\r\nEND:VCALENDAR"
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn writes_a_new_task() {
        let f = TodoFields {
            title: Some("  Call Eva ".into()),
            note: Some("About the offer".into()),
            due: Some(Some("2027-02-03".into())),
            priority: Some(5),
            url: Some("https://x.test/?message=7".into()),
            ..Default::default()
        };
        let ics = new_todo("u-1", &f).unwrap();
        assert!(ics.contains("DUE;VALUE=DATE:20270203"), "{ics}");
        let t = &todos(&ics).unwrap()[0];
        assert_eq!(
            (t.uid.as_str(), t.title.as_str(), t.note.as_str(), t.priority, t.done),
            ("u-1", "Call Eva", "About the offer", 5, false)
        );
        assert_eq!(t.url, "https://x.test/?message=7");
        let timed = new_todo(
            "u-2",
            &TodoFields {
                title: Some(String::new()),
                due: Some(Some("2027-02-03T09:30:00.000Z".into())),
                ..Default::default()
            },
        )
        .unwrap();
        let t = &todos(&timed).unwrap()[0];
        assert_eq!((t.title.as_str(), t.due.as_deref()), ("New task", Some("2027-02-03T09:30:00Z")));
        assert!(new_todo("u-3", &TodoFields { due: Some(Some("soon".into())), ..Default::default() }).is_err());
    }

    #[test]
    fn completes_and_reopens_keeping_the_rest() {
        let done = update_todo(NEXTCLOUD, "abc-1", &TodoFields { done: Some(true), ..Default::default() }).unwrap();
        let t = &todos(&done).unwrap()[0];
        assert!(t.done && t.percent == 100 && t.completed.is_some());
        assert!(done.contains("STATUS:COMPLETED"));
        // what the app doesn't show stays
        for keep in [
            "BEGIN:VALARM",
            "TRIGGER:-PT15M",
            "X-APPLE-SORT-ORDER:3",
            "RELATED-TO:parent-9",
            "PRODID:-//Nextcloud Tasks v0.16",
        ] {
            assert!(done.contains(keep), "{keep} in {done}");
        }
        let open = update_todo(&done, "abc-1", &TodoFields { done: Some(false), ..Default::default() }).unwrap();
        let t = &todos(&open).unwrap()[0];
        assert!(!t.done && t.completed.is_none() && t.percent == 0);
        assert!(open.contains("STATUS:NEEDS-ACTION") && !open.contains("COMPLETED:"));
        // other changes: the due date taken away, priority off, the title changed
        let changed = update_todo(
            &open,
            "abc-1",
            &TodoFields {
                due: Some(None),
                priority: Some(0),
                title: Some("Pay rent".into()),
                note: Some(String::new()),
                ..Default::default()
            },
        )
        .unwrap();
        let t = &todos(&changed).unwrap()[0];
        assert_eq!((t.due.as_deref(), t.priority, t.title.as_str(), t.note.as_str()), (None, 0, "Pay rent", ""));
        assert!(update_todo(NEXTCLOUD, "nope", &TodoFields::default()).is_err());
    }

    fn with(props: &str) -> String {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:s\r\n{props}END:VTODO\r\nEND:VCALENDAR\r\n")
    }

    fn due(data: &str, d: &str) -> String {
        update_todo(data, "s", &TodoFields { due: Some(Some(d.into())), ..Default::default() }).unwrap()
    }

    #[test]
    fn a_new_due_date_keeps_the_task_valid() {
        // the start compared as a moment, not by its day: 10:00 is after a 09:00 due time the same day
        let t = due(&with("DTSTART:20270105T100000Z\r\n"), "2027-01-05T09:00:00Z");
        assert!(!t.contains("DTSTART") && t.contains("DUE:20270105T090000Z"), "{t}");
        let t = due(&with("DTSTART:20270105T080000Z\r\n"), "2027-01-05T09:00:00Z");
        assert!(t.contains("DTSTART:20270105T080000Z"), "{t}");
        // a due day: the start becomes a day too
        let t = due(&with("DTSTART;TZID=Europe/Stockholm:20270105T100000\r\n"), "2027-01-05");
        assert!(t.contains("DTSTART;VALUE=DATE:20270105\r\n") && t.contains("DUE;VALUE=DATE:20270105"), "{t}");
        // a due moment: the start day becomes a moment (its midnight)
        let t = due(&with("DTSTART;VALUE=DATE:20270101\r\n"), "2027-01-05T09:00:00Z");
        let start = t.lines().find(|l| l.starts_with("DTSTART")).unwrap();
        assert!(start.starts_with("DTSTART:2026123") || start.starts_with("DTSTART:20270101T"), "{t}");
        assert!(!start.contains("VALUE=DATE"), "{t}");
        // DUE and DURATION never together
        let t = due(&with("DTSTART:20270101T100000Z\r\nDURATION:PT1H\r\n"), "2027-01-05T09:00:00Z");
        assert!(!t.contains("DURATION") && t.contains("DTSTART:20270101T100000Z"), "{t}");
    }
}
