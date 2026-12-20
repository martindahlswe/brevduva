//! Which parts of a message can hold a calendar invitation (NCMail's calendar/parts.ts):
//!  - iCalendar: text/calendar, application/ics (and the x- and other spellings seen in the wild), .ics / .ical /
//!    .icalendar files
//!  - vCalendar 1.0: text/x-vcalendar, .vcs files (older Outlook, Lotus Notes, phones)
//!  - Outlook's winmail.dat (application/ms-tnef): a meeting request in TNEF

fn bare(ty: &str) -> String {
    ty.split(';').next().unwrap_or_default().trim().to_ascii_lowercase()
}

const CAL_TYPES: [&str; 12] = [
    "text/calendar",
    "text/x-vcalendar",
    "text/vcalendar",
    "text/x-calendar",
    "application/ics",
    "application/x-ics",
    "application/calendar",
    "application/ical",
    "application/x-ical",
    "application/x-vcalendar",
    "application/vcalendar",
    "application/x-vcal",
];
const CAL_NAMES: [&str; 5] = [".ics", ".ical", ".icalendar", ".ical.txt", ".vcs"];

pub fn is_calendar_part(ty: &str, name: &str) -> bool {
    let n = name.trim().to_lowercase();
    CAL_TYPES.contains(&bare(ty).as_str()) || CAL_NAMES.iter().any(|e| n.ends_with(e))
}

pub fn is_tnef_part(ty: &str, name: &str) -> bool {
    matches!(bare(ty).as_str(), "application/ms-tnef" | "application/vnd.ms-tnef")
        || name.trim().eq_ignore_ascii_case("winmail.dat")
}

/// A part that may hold an invitation (a winmail.dat only may: it's read to find out).
pub fn may_hold_invite(ty: &str, name: &str) -> bool {
    is_calendar_part(ty, name) || is_tnef_part(ty, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts() {
        assert!(
            may_hold_invite("text/calendar; method=REQUEST", "")
                && may_hold_invite("application/octet-stream", "invite.ICS")
        );
        assert!(
            !may_hold_invite("application/pdf", "x.pdf") && is_tnef_part("application/octet-stream", "WINMAIL.DAT")
        );
    }
}
