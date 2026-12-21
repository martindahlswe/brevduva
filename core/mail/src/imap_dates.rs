//! The one place Brevduva still touches chrono: imap-types (the IMAP parser under imap-next) has its date types on
//! chrono, so a day for SEARCH goes in, and an INTERNALDATE comes out, through here. Everything else is on jiff
//! (brevduva-time).

use imap_next::imap_types::datetime::{DateTime as ImapDateTime, NaiveDate as ImapDay};

/// A day as imap-types writes it in SEARCH SINCE and BEFORE (`1-Feb-2026`). As before, unchecked: imap-types checks
/// IMAP's years (0 to 9999) only in debug builds.
pub(crate) fn search_day(day: brevduva_time::Date) -> ImapDay {
    let d = chrono::NaiveDate::from_ymd_opt(i32::from(day.year()), day.month() as u32, day.day() as u32)
        .expect("every day jiff holds is one chrono holds");
    ImapDay::unvalidated(d)
}

/// An INTERNALDATE (`17-Jul-1996 02:44:25 -0700`) in ms since 1970.
pub(crate) fn internal_date_ms(d: &ImapDateTime) -> i64 {
    d.as_ref().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_days_are_the_same_days() {
        let d = |y, m, d| brevduva_time::Date::new(y, m, d).unwrap();
        let c = |y, m, d| chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(*search_day(d(2026, 2, 1)).as_ref(), c(2026, 2, 1));
        assert_eq!(*search_day(d(2024, 2, 29)).as_ref(), c(2024, 2, 29));
        assert_eq!(*search_day(d(1970, 1, 1)).as_ref(), c(1970, 1, 1));
        assert_eq!(*search_day(d(9999, 12, 31)).as_ref(), c(9999, 12, 31));
    }

    #[test]
    fn internal_dates_keep_their_offset() {
        let at = |s: &str| {
            let t = chrono::DateTime::parse_from_str(s, "%d-%b-%Y %H:%M:%S %z").unwrap();
            internal_date_ms(&ImapDateTime::try_from(t).unwrap())
        };
        assert_eq!(at("17-Jul-1996 02:44:25 -0700"), 837_596_665_000);
        assert_eq!(at("17-Jul-1996 09:44:25 +0000"), 837_596_665_000);
        assert_eq!(at("01-Jan-2026 00:00:00 +0100"), 1_767_222_000_000);
    }
}
