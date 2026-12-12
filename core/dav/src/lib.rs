//! Calendars and contacts: the CalDAV and CardDAV client, iCalendar and vCard, invitations from mail (iCalendar,
//! vCalendar 1.0, Outlook's winmail.dat) and the answers carried back.
//!
//! Part of brevduva-core: no HTTP, Tauri or UI types here (`scripts/check-core.sh`).

pub mod client;
pub mod events;
pub mod ical;
pub mod invite;
pub mod tasks;
pub mod vcard;

/// HTTPS (reqwest) uses rustls with ring, as the mail connections do, so the app links to no OpenSSL: set ring as the
/// process's provider before a client is made (once; later calls do nothing)
pub fn use_ring() {
    // ring, not aws-lc-rs: no CMake or NASM in the build (the deprecation is its key exchange, not post-quantum yet)
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}
