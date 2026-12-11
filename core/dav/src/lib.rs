//! Calendars and contacts: the CalDAV and CardDAV client, iCalendar and vCard, invitations from mail (iCalendar,
//! vCalendar 1.0, Outlook's winmail.dat) and the answers carried back.
//!
//! Part of brevduva-core: no HTTP, Tauri or UI types here (`scripts/check-core.sh`).

pub mod client;
pub mod events;
pub mod ical;
pub mod invite;
pub mod vcard;
