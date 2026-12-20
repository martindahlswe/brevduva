//! Calendars and contacts: the CalDAV and CardDAV client, iCalendar and vCard, invitations from mail (iCalendar,
//! vCalendar 1.0, Outlook's winmail.dat) and the answers carried back.
//!
//! Part of brevduva-core: no HTTP, Tauri or UI types here (`scripts/check-core.sh`).

pub mod client;
pub mod events;
pub mod ical;
pub mod invite;
pub mod sharing;
pub mod tasks;
pub mod vcard;

/// HTTPS (reqwest) uses rustls with ring, as the mail connections do, so the app links to no OpenSSL: set ring as the
/// process's provider before a client is made (once; later calls do nothing)
pub fn use_ring() {
    // ring, not aws-lc-rs: no CMake or NASM in the build (the deprecation is its key exchange, not post-quantum yet)
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// For the tests of the limits on what others' data can make this crate do.
#[cfg(test)]
pub(crate) mod limit_tests {
    use std::time::Duration;

    /// Runs `f` on a thread with a 2 MB stack (as the app's worker threads have) and fails the test when it takes more
    /// than `secs` (the thread is left to spin: a hang without the fix shows as this failure, not as a test run that
    /// never ends). A stack overflow there aborts the test run, as it would abort the app.
    pub fn quickly<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || {
                let _ = tx.send(f());
            })
            .unwrap();
        rx.recv_timeout(Duration::from_secs(secs))
            .unwrap_or_else(|_| panic!("still working after {secs} s (or panicked)"))
    }
}
