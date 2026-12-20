//! The menu bar icon (a Mac) and the tray icon (Windows, Linux): what they show, worked out from what the page tells the
//! app (window.brevduvaDesktop.setMenuBar). The page sends
//! each Inbox's unread count and the meetings from now to the end of tomorrow, and the countdown is worked out here every
//! minute, so the page needs no timer. Nothing here uses Tauri; main.rs draws it.

use crate::lang::{tr, trf as tr2};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Inbox {
    #[serde(rename = "accountId")]
    pub account_id: String,
    pub name: String,
    pub unread: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    pub id: String,
    pub title: String,
    pub start: String,
    pub end: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r#where: Option<String>,
    pub joinable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct State {
    pub mail: Vec<Inbox>,
    pub events: Vec<Event>,
}

/// What a click on a line asks the page to do (sent back as `brevduva:menubar-action`, the same JSON as Electron's).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Action {
    Event {
        id: String,
    },
    Join {
        id: String,
    },
    Inbox {
        #[serde(rename = "accountId")]
        account_id: String,
    },
    Compose,
    NewEvent,
}

/// A line of the menu: a heading (no action), an action for the page, or a separator.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Item { label: String, action: Option<Action>, bold: bool },
    Separator,
}

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    /// Next to the icon in a Mac's menu bar ("" for none): "4 · Standup in 12 min".
    pub title: String,
    /// The tray icon's tooltip: "Brevduva · 4 unread · Standup in 12 min".
    pub tooltip: String,
    /// Unread mail in all the Inboxes, for the count on the icon.
    pub unread: u64,
    /// The menu's lines about mail and meetings (the app adds its own: Open, Quit).
    pub lines: Vec<Line>,
    /// When the view changes by itself (a meeting starts or ends, a minute passes in a countdown), in ms since the epoch.
    pub refresh_at: Option<i64>,
}

/// Collapses runs of white space, trims, and cuts to `max` characters ("" for anything that isn't a string).
fn text(v: &Value, max: usize) -> String {
    v.as_str()
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect())
        .unwrap_or_default()
}

/// A time as the page sends it (an ISO string), in ms since the epoch.
fn parse_time(s: &str) -> Option<i64> {
    // without a zone: local time, as JavaScript's Date.parse reads "2026-12-08T10:00:00" (but for a time the clocks
    // skip or repeat: see brevduva_time::local_earliest)
    brevduva_time::rfc3339_ms(s).or_else(|| brevduva_time::local_iso_ms(s))
}

/// The state as sent by the page, or None when it is not one (anything from the page is checked).
pub fn parse(v: &Value) -> Option<State> {
    let mail = v.get("mail")?.as_array()?;
    let events = v.get("events")?.as_array()?;
    let mail = mail
        .iter()
        .take(20)
        .filter_map(|m| {
            let id = text(&m["accountId"], 200);
            let unread = match &m["unread"] {
                Value::Number(n) => n.as_f64()?,
                Value::String(s) => s.trim().parse::<f64>().ok()?,
                _ => return None,
            };
            if id.is_empty() || !unread.is_finite() {
                return None;
            }
            let name = text(&m["name"], 80);
            Some(Inbox {
                account_id: id,
                name: if name.is_empty() { "Mail".into() } else { name },
                unread: unread.max(0.0).floor() as u64,
            })
        })
        .collect();
    let events = events
        .iter()
        .take(20)
        .filter_map(|e| {
            let id = text(&e["id"], 200);
            let (start, end) = (text(&e["start"], 200), text(&e["end"], 200));
            if id.is_empty() || parse_time(&start).is_none() || parse_time(&end).is_none() {
                return None;
            }
            let title = text(&e["title"], 120);
            let place = text(&e["where"], 80);
            Some(Event {
                id,
                title: if title.is_empty() { tr("(No title)").into() } else { title },
                start,
                end,
                r#where: (!place.is_empty()).then_some(place),
                joinable: e["joinable"] == Value::Bool(true),
            })
        })
        .collect();
    Some(State { mail, events })
}

const MIN: i64 = 60_000;

/// A moment in this computer's zone (now where there is none).
fn local(t: i64) -> brevduva_time::ZonedDateTime {
    brevduva_time::moment(t)
        .unwrap_or_else(brevduva_time::Timestamp::now)
        .to_zoned_datetime(brevduva_time::TimeZone::system())
}

fn same_day(a: i64, b: i64) -> bool {
    local(a).date() == local(b).date()
}

/// Cut a meeting's name for the menu bar, at a word when one is near.
fn short(t: &str, max: usize) -> String {
    let chars: Vec<char> = t.chars().collect();
    if chars.len() <= max {
        return t.to_string();
    }
    let cut: String = chars[..max - 1].iter().collect();
    let at = cut.rfind(' ').map(|i| cut[..i].chars().count());
    let kept = match at {
        Some(n) if n > max / 2 => cut.chars().take(n).collect::<String>(),
        _ => cut,
    };
    format!("{}…", kept.trim_end_matches(|c: char| c.is_whitespace() || ",;:.(-".contains(c)))
}

/// What the icon and its menu show at `now` (ms). `clock` writes a time of day ("10:00"). `total` is the unread count
/// to show when the app knows it from elsewhere (the service's own count, there before the page has said anything).
pub fn view(state: Option<&State>, now: i64, clock: &dyn Fn(i64) -> String, total: Option<u64>) -> View {
    let unread = total.unwrap_or_else(|| state.map(|s| s.mail.iter().map(|m| m.unread).sum()).unwrap_or(0));
    let mut events: Vec<(&Event, i64, i64)> = state
        .map(|s| s.events.iter().filter_map(|e| Some((e, parse_time(&e.start)?, parse_time(&e.end)?))).collect())
        .unwrap_or_default();
    events.retain(|(_, _, e)| *e > now);
    events.sort_by_key(|(_, s, _)| *s);

    let mut lines = Vec::new();
    let item = |label: String, action: Option<Action>| Line::Item { label, action, bold: false };
    let mut soon = String::new();
    let mut refresh_at: Option<i64> = None;
    let mut later = |t: i64| {
        if t > now && !matches!(refresh_at, Some(r) if r <= t) {
            refresh_at = Some(t);
        }
    };

    if let Some(&(next, s, e)) = events.first() {
        let going = s <= now;
        let mins = (s - now + MIN - 1).div_euclid(MIN); // Math.ceil for a positive span
        let on_today = same_day(s, now);
        let span = format!("{}–{}", clock(s), clock(e));
        let when = if going {
            tr2("Now · until {0}", &[&clock(e)])
        } else if mins <= 60 {
            tr2("In {0} min · {1}", &[&mins.to_string(), &span])
        } else if on_today {
            tr2("Today · {0}", &[&span])
        } else {
            tr2("Tomorrow · {0}", &[&span])
        };
        if on_today || going {
            soon = if going {
                tr2("{0} now", &[&short(&next.title, 22)])
            } else if mins <= 60 {
                tr2("{0} in {1} min", &[&short(&next.title, 22), &mins.to_string()])
            } else {
                tr2("{0} at {1}", &[&short(&next.title, 22), &clock(s)])
            };
        }
        lines.push(item(when, None));
        lines.push(item(next.title.clone(), Some(Action::Event { id: next.id.clone() })));
        if let Some(place) = &next.r#where {
            lines.push(item(place.clone(), None));
        }
        if next.joinable {
            lines.push(Line::Item {
                label: tr("Join Meeting").into(),
                action: Some(Action::Join { id: next.id.clone() }),
                bold: true,
            });
        }
        // the countdown moves each minute in the last hour; otherwise the view changes when the meeting starts or ends
        if going {
            later(e);
        } else if mins <= 60 {
            later(s - (mins - 1) * MIN);
        } else {
            later(s - 60 * MIN);
        }
        let day = if on_today || going { now } else { s };
        let rest: Vec<_> = events[1..].iter().filter(|(_, rs, _)| same_day(*rs, day)).take(5).collect();
        if !rest.is_empty() {
            lines.push(Line::Separator);
            lines.push(item(tr(if on_today || going { "Later Today" } else { "Later Tomorrow" }).into(), None));
            for (re, rs, _) in rest {
                lines.push(item(format!("{}   {}", clock(*rs), re.title), Some(Action::Event { id: re.id.clone() })));
            }
        }
        for (_, rs, _) in &events[1..] {
            later(rs - 60 * MIN);
        }
    } else {
        lines.push(item(tr("No more meetings today").into(), None));
    }
    // at midnight "today" and "tomorrow" move on
    let midnight = local(now).date().tomorrow().ok().and_then(|d| brevduva_time::local_earliest(d.at(0, 0, 0, 0)));
    if let Some(m) = midnight {
        later(m.as_millisecond());
    }

    lines.push(Line::Separator);
    lines.push(item(tr("Mail").into(), None));
    for m in state.map(|s| s.mail.as_slice()).unwrap_or(&[]) {
        let label =
            if m.unread > 0 { tr2("{0} — {1} unread", &[&m.name, &m.unread.to_string()]) } else { m.name.clone() };
        lines.push(item(label, Some(Action::Inbox { account_id: m.account_id.clone() })));
    }
    lines.push(item(tr("New Message").into(), Some(Action::Compose)));
    lines.push(item(tr("New Event").into(), Some(Action::NewEvent)));

    let count = if unread > 0 { unread.to_string() } else { String::new() };
    let unread_text = if unread > 0 { tr2("{0} unread", &[&unread.to_string()]) } else { String::new() };
    let join = |parts: &[&str]| parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" · ");
    View { title: join(&[&count, &soon]), tooltip: join(&["Brevduva", &unread_text, &soon]), unread, lines, refresh_at }
}

/// The name of the count image for `n` unread (assets/tray/tray-<name>.png), or None for none.
pub fn count_name(n: u64) -> Option<String> {
    match n {
        0 => None,
        1..=9 => Some(n.to_string()),
        _ => Some("9plus".into()),
    }
}

/// A time of day in local time, as HH:MM.
pub fn clock(t: i64) -> String {
    local(t).strftime("%H:%M").to_string()
}

#[cfg(test)]
mod tests {
    //! The same cases as test/menubar.test.ts.
    use super::*;
    use serde_json::json;

    #[test]
    fn times_from_the_page() {
        assert_eq!(parse_time("2026-12-08T09:00:00.000Z"), Some(1_796_720_400_000));
        assert_eq!(parse_time("2026-12-08T10:00:00+01:00"), Some(1_796_720_400_000));
        assert_eq!(parse_time("2026-12-08T10:00:00"), Some(at(10, 0, 8)));
        assert_eq!(parse_time("2026-12-08T10:00:00.5"), Some(at(10, 0, 8) + 500));
        assert_eq!(parse_time("2026-12-08"), None);
        assert_eq!(parse_time("10:00"), None);
    }

    fn at(h: i8, m: i8, day: i8) -> i64 {
        let wall = brevduva_time::Date::new(2026, 12, day).unwrap().at(h, m, 0, 0);
        brevduva_time::local_earliest(wall).unwrap().as_millisecond()
    }
    fn iso(t: i64) -> String {
        brevduva_time::iso_millis(t)
    }
    fn ev(id: &str, title: &str, s: i64, e: i64, place: Option<&str>, joinable: bool) -> Event {
        Event {
            id: id.into(),
            title: title.into(),
            start: iso(s),
            end: iso(e),
            r#where: place.map(Into::into),
            joinable,
        }
    }
    fn state() -> State {
        State {
            mail: vec![
                Inbox { account_id: "a1".into(), name: "Work".into(), unread: 3 },
                Inbox { account_id: "a2".into(), name: "Personal".into(), unread: 1 },
            ],
            events: vec![
                ev("e1", "Weekly standup", at(10, 0, 8), at(10, 30, 8), Some("Microsoft Teams meeting"), true),
                ev("e2", "Design review", at(13, 0, 8), at(14, 0, 8), None, false),
                ev("e3", "1:1 with Ada", at(15, 30, 8), at(16, 0, 8), None, false),
                ev("e4", "Planning", at(9, 0, 9), at(10, 0, 9), None, false),
            ],
        }
    }
    fn labels(v: &View) -> Vec<String> {
        v.lines
            .iter()
            .map(|l| match l {
                Line::Separator => "---".into(),
                Line::Item { label, .. } => label.clone(),
            })
            .collect()
    }

    #[test]
    fn countdown_in_the_last_hour_with_the_unread_count() {
        let s = state();
        let v = view(Some(&s), at(9, 48, 8), &clock, None);
        assert_eq!(v.title, "4 · Weekly standup in 12 min");
        assert_eq!(v.tooltip, "Brevduva · 4 unread · Weekly standup in 12 min");
        assert_eq!(v.unread, 4);
        assert_eq!(
            labels(&v),
            [
                "In 12 min · 10:00–10:30",
                "Weekly standup",
                "Microsoft Teams meeting",
                "Join Meeting",
                "---",
                "Later Today",
                "13:00   Design review",
                "15:30   1:1 with Ada",
                "---",
                "Mail",
                "Work — 3 unread",
                "Personal — 1 unread",
                "New Message",
                "New Event",
            ]
        );
        let join = v.lines.iter().find_map(|l| match l {
            Line::Item { label, action, .. } if label == "Join Meeting" => action.clone(),
            _ => None,
        });
        assert_eq!(join, Some(Action::Join { id: "e1".into() }));
        assert_eq!(v.refresh_at, Some(at(9, 49, 8))); // the next minute of the countdown
    }

    #[test]
    fn going_on_further_off_and_tomorrow() {
        let s = state();
        let going = view(Some(&s), at(10, 5, 8), &clock, None);
        assert_eq!(going.title, "4 · Weekly standup now");
        assert_eq!(labels(&going)[0], "Now · until 10:30");
        assert_eq!(going.refresh_at, Some(at(10, 30, 8)));

        let later = view(Some(&s), at(11, 0, 8), &clock, None);
        assert_eq!(later.title, "4 · Design review at 13:00");
        assert_eq!(labels(&later)[0], "Today · 13:00–14:00");
        assert_eq!(later.refresh_at, Some(at(12, 0, 8))); // when its countdown starts

        let evening_state = State { mail: vec![], ..state() };
        let evening = view(Some(&evening_state), at(18, 0, 8), &clock, None);
        assert_eq!(evening.title, ""); // nothing unread, nothing more today
        assert_eq!(labels(&evening)[..2], ["Tomorrow · 09:00–10:00", "Planning"]);
        assert_eq!(evening.tooltip, "Brevduva");
    }

    #[test]
    fn no_meetings_no_state_long_names_and_count_images() {
        let none_state =
            State { mail: vec![Inbox { account_id: "a1".into(), name: "Work".into(), unread: 0 }], events: vec![] };
        let none = view(Some(&none_state), at(9, 0, 8), &clock, None);
        assert_eq!(labels(&none), ["No more meetings today", "---", "Mail", "Work", "New Message", "New Event"]);
        assert_eq!(view(None, at(9, 0, 8), &clock, None).unread, 0);
        let long_state = State {
            mail: vec![],
            events: vec![ev(
                "x",
                "Quarterly business review with the whole team",
                at(9, 30, 8),
                at(10, 0, 8),
                None,
                false,
            )],
        };
        assert_eq!(view(Some(&long_state), at(9, 0, 8), &clock, None).title, "Quarterly business… in 30 min");
        let names: Vec<_> = [0, 1, 9, 10, 250].into_iter().map(count_name).collect();
        assert_eq!(names, [None, Some("1".into()), Some("9".into()), Some("9plus".into()), Some("9plus".into())]);
    }

    #[test]
    fn what_the_page_sends_is_checked() {
        assert_eq!(parse(&Value::Null), None);
        assert_eq!(parse(&json!({ "mail": "x", "events": [] })), None);
        let s = parse(&json!({
            "mail": [{ "accountId": "a1", "name": " Work\n", "unread": 2.7 }, { "name": "no id", "unread": 1 }, { "accountId": "a2", "unread": "x" }],
            "events": [
                { "id": "e1", "title": "  A\tmeeting ", "start": "2026-12-08T10:00:00Z", "end": "2026-12-08T10:30:00Z", "joinable": "yes" },
                { "id": "e2", "start": "soon", "end": "later" }
            ],
        }));
        assert_eq!(
            s,
            Some(State {
                mail: vec![Inbox { account_id: "a1".into(), name: "Work".into(), unread: 2 }],
                events: vec![Event {
                    id: "e1".into(),
                    title: "A meeting".into(),
                    start: "2026-12-08T10:00:00Z".into(),
                    end: "2026-12-08T10:30:00Z".into(),
                    r#where: None,
                    joinable: false,
                }],
            })
        );
    }

    #[test]
    fn actions_serialise_as_the_page_expects() {
        assert_eq!(
            serde_json::to_value(Action::Inbox { account_id: "a1".into() }).unwrap(),
            json!({ "kind": "inbox", "accountId": "a1" })
        );
        assert_eq!(serde_json::to_value(Action::NewEvent).unwrap(), json!({ "kind": "new-event" }));
        assert_eq!(
            serde_json::to_value(Action::Join { id: "e1".into() }).unwrap(),
            json!({ "kind": "join", "id": "e1" })
        );
    }
}
