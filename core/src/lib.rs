//! brevduva-core: what Brevduva does, as plain Rust types and async functions (`Core::open(data_dir, key)`,
//! `core.accounts()`, `core.sync()`, `core.search(query)`, `core.send(draft)`, `core.events()`), with no HTTP request
//! or response anywhere in it. The adapters (adapters/http, adapters/tauri) put it in front of the UI. See "Phase 2" in
//! docs/history/rust-tauri-plan.md.
//!
//! No HTTP, Tauri or UI types in this crate or the ones it re-exports (`scripts/check-core.sh`).

pub use brevduva_dav as dav;
pub use brevduva_mail as mail;
pub use brevduva_nextcloud as nextcloud;
pub use brevduva_secure as secure;
pub use brevduva_sieve as sieve;
pub use brevduva_store as store;

pub mod accounts;
pub mod alarms;
pub mod authserv;
pub mod background;
pub mod bodyindex;
pub mod calendar;
pub mod cards;
pub mod changes;
pub mod cloud;
pub mod compose;
pub mod contacts;
pub mod crash;
pub mod encryption;
mod events;
pub mod filters;
pub(crate) mod filters_nc;
pub mod folders;
pub mod followups;
pub mod invites;
pub mod keys;
pub mod labels;
pub mod log;
pub mod messages;
pub mod mute;
pub mod notices;
pub mod outbox;
mod pool;
pub mod power;
pub mod protect;
pub mod reading;
pub mod screener;
pub mod search;
#[cfg(feature = "bench")]
pub mod seed;
mod senders;
pub mod settings;
pub mod shared_senders;
pub mod sharing;
pub mod smart;
pub mod spotlight;
pub mod subscriptions;
pub mod sync;
pub mod tasks;
pub mod threads;
pub mod uploads;
pub mod vips;

use std::path::Path;
use std::sync::{Arc, Mutex};

pub use events::Event;
use store::{Secrets, Store};
use tokio::sync::broadcast;

/// The service's version, as `GET /api/health` gives it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Where the app keeps people's certificates from this computer's certificate store (a PEM file it keeps up to date),
/// and what messages call that store ("your keychain").
pub fn set_trusted_certs(file: std::path::PathBuf, source: &str) {
    brevduva_secure::smime::set_system_certs(file, source);
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Store(#[from] store::StoreError),
    #[error(transparent)]
    Secret(#[from] store::SecretError),
    #[error("the core stopped while working: {0}")]
    Stopped(String),
    /// The request doesn't have the right shape (answered 400 "Invalid input", with the issues).
    #[error("Invalid input")]
    Invalid(Vec<Issue>),
    /// Refused, with the reason in words for the user.
    #[error("{1}")]
    Refused(Refusal, String),
}

/// What's wrong with one field of a request.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Issue {
    pub path: Vec<String>,
    pub message: String,
}

/// Why the core said no (the adapters turn these into status codes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The request can't be done as asked (400).
    BadInput,
    /// It isn't there (404).
    NotFound,
    /// It clashes with what's there (409).
    Conflict,
    /// Too many at once; try later (429).
    TooMany,
    /// The mail server refused or couldn't be reached (502).
    Unavailable,
    /// The connection to the mail server went away in the middle (502); worth trying again.
    Lost,
    /// Too large to be handled here (413).
    TooLarge,
    /// Not allowed here (403), such as a change to a read-only calendar.
    Forbidden,
    /// No longer possible (410), such as an Undo whose time has passed.
    Gone,
    /// Needs the mail server, which can't be reached right now (503).
    Offline,
}

/// What the health check reports.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Health {
    pub version: &'static str,
}

/// The mail servers' alerts kept for windows that open later.
const MAX_ALERTS: usize = 50;

/// Brevduva for one person: their data folder, opened with the key from the system keychain. Cheap to clone; every
/// clone is the same core.
#[derive(Clone)]
pub struct Core {
    store: Store,
    secrets: Secrets,
    events: broadcast::Sender<Event>,
    lookups: Arc<Mutex<settings::Lookups>>,
    syncs: sync::Syncs,
    heavy: Arc<sync::Heavy>,
    watchers: background::Watchers,
    searches: Arc<search::Searches>,
    index: Arc<bodyindex::Indexer>,
    uploads: Arc<uploads::Uploads>,
    outbox: Arc<outbox::Outbox>,
    changes: Arc<changes::Changes>,
    contact_syncs: Arc<contacts::ContactSyncs>,
    cal_syncs: Arc<calendar::CalSyncs>,
    locks: Arc<filters::Locks>,
    cloud: Arc<cloud::Cloud>,
    smart: Arc<smart::Smart>,
    /// The mail servers' alerts of this run, oldest first: (account, words).
    alerts_shown: Arc<Mutex<Vec<(String, String)>>>,
    /// Signed-in IMAP connections kept for the next job (pool.rs).
    pool: Arc<pool::Pool>,
    /// Whether the IDLE watchers and the cycle run (the app and the service start them; tests don't).
    background: Arc<std::sync::atomic::AtomicBool>,
    /// Wakes the desktop app's Spotlight indexing (spotlight.rs): the switch changed, an account went.
    spotlight_wake: Arc<tokio::sync::Notify>,
    /// Whether the desktop app keeps the system's search filled (it says so once its indexer runs); without that the
    /// switch would do nothing, so Settings hides it.
    spotlight_indexer: Arc<std::sync::atomic::AtomicBool>,
}

impl Core {
    /// Opens the data folder's database (creating it and bringing its schema up to date) with the folder's key.
    pub async fn open(data_dir: &Path, key: [u8; 32]) -> Result<Core, Error> {
        let dir = data_dir.to_path_buf();
        let store = blocking(move || Store::open(&dir)).await??;
        // a window that reads slower than this many events behind misses some; it then reloads (Event::Lagged)
        let (events, _) = broadcast::channel(256);
        Ok(Core {
            store,
            secrets: Secrets::new(&key),
            events,
            lookups: Arc::default(),
            syncs: Arc::default(),
            heavy: Arc::default(),
            watchers: Arc::default(),
            searches: Arc::default(),
            index: Arc::default(),
            uploads: Arc::default(),
            outbox: Arc::default(),
            changes: Arc::default(),
            contact_syncs: Arc::default(),
            cal_syncs: Arc::default(),
            locks: Arc::default(),
            cloud: Arc::default(),
            background: Arc::default(),
            spotlight_wake: Arc::default(),
            spotlight_indexer: Arc::default(),
            smart: Arc::default(),
            alerts_shown: Arc::default(),
            pool: Arc::default(),
        })
    }

    /// The database answers.
    pub async fn health(&self) -> Result<Health, Error> {
        let store = self.store.clone();
        blocking(move || store.with(|c| c.query_row("select 1", [], |r| r.get::<_, i64>(0))))
            .await?
            .map_err(store::StoreError::from)?;
        Ok(Health { version: VERSION })
    }

    /// What happens from now on: a sync finished, the outbox changed, a search pulled in older mail.
    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Tells every open window (nobody listening is fine).
    pub fn publish(&self, event: Event) {
        let _ = self.events.send(event);
    }

    /// Shows the alerts the account's mail server sent on this connection (it must be told to the user, RFC 9051
    /// §7.1), each text once in this run: many servers repeat theirs at every sign-in. A window that opens later
    /// asks for them with [`Core::server_alerts`].
    pub(crate) fn note_alerts(&self, account_id: &str, s: &mut crate::mail::imap::Session) {
        self.show_alerts(account_id, s.take_alerts());
    }

    /// The mail servers' alerts of this run, oldest first, as [`Event::Alert`] sends them.
    pub fn server_alerts(&self) -> Vec<Event> {
        let shown = self.alerts_shown.lock().map(|s| s.clone()).unwrap_or_default();
        shown.into_iter().map(|(account_id, text)| Event::Alert { account_id, text }).collect()
    }

    fn show_alerts(&self, account_id: &str, alerts: Vec<String>) {
        for text in alerts {
            let key = (account_id.to_string(), text.clone());
            let new = self.alerts_shown.lock().is_ok_and(|mut shown| {
                if shown.contains(&key) {
                    return false;
                }
                if shown.len() >= MAX_ALERTS {
                    shown.remove(0);
                }
                shown.push(key);
                true
            });
            if new {
                crate::note!("the mail server of account {account_id} sent an alert");
                self.publish(Event::Alert { account_id: account_id.to_string(), text });
            }
        }
    }

    /// The desktop app's own setting `key`.
    pub async fn setting(&self, key: &str) -> Result<Option<String>, Error> {
        let (store, key) = (self.store.clone(), key.to_string());
        Ok(blocking(move || store.setting(&key)).await??)
    }

    /// Sets (or with `None` removes) the desktop app's own setting `key`.
    pub async fn set_setting(&self, key: &str, value: Option<&str>) -> Result<(), Error> {
        let (store, key, value) = (self.store.clone(), key.to_string(), value.map(str::to_string));
        Ok(blocking(move || store.set_setting(&key, value.as_deref())).await??)
    }

    /// The data folder's secrets (for the parts of the core that store passwords and keys).
    pub fn secrets(&self) -> &Secrets {
        &self.secrets
    }
}

/// Runs blocking work (SQLite) off the async threads.
async fn blocking<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> Result<R, Error> {
    tokio::task::spawn_blocking(f).await.map_err(|e| Error::Stopped(e.to_string()))
}

#[cfg(test)]
mod fake_dav;
#[cfg(test)]
mod live_shared;
#[cfg(test)]
mod live_sync;
#[cfg(test)]
pub(crate) mod testkit;

#[cfg(test)]
mod tests {
    use super::*;

    /// A mail server's alert reaches the windows once per account, however often the server repeats it.
    #[tokio::test]
    async fn each_alert_is_shown_once() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let mut rx = core.events();
        core.show_alerts("1", vec!["Maintenance tonight".into()]);
        core.show_alerts("1", vec!["Maintenance tonight".into(), "Your mailbox is almost full".into()]);
        core.show_alerts("2", vec!["Maintenance tonight".into()]);
        let mut got = Vec::new();
        while let Ok(e) = rx.try_recv() {
            got.push(e);
        }
        let alert = |a: &str, t: &str| Event::Alert { account_id: a.into(), text: t.into() };
        let all = [
            alert("1", "Maintenance tonight"),
            alert("1", "Your mailbox is almost full"),
            alert("2", "Maintenance tonight"),
        ];
        assert_eq!(got, all);
        // a window that opens later still gets them
        assert_eq!(core.server_alerts(), all);
    }

    #[tokio::test]
    async fn opens_answers_and_tells_every_listener() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert_eq!(core.health().await.unwrap(), Health { version: VERSION });
        assert!(dir.path().join(store::FILE).exists());

        let (mut a, mut b) = (core.events(), core.clone().events());
        core.publish(Event::Sync { account_id: "1".into(), folder_id: Some("5".into()) });
        for rx in [&mut a, &mut b] {
            assert_eq!(rx.recv().await.unwrap(), Event::Sync { account_id: "1".into(), folder_id: Some("5".into()) });
        }
        core.publish(Event::Outbox { account_id: "1".into() }); // and nobody listening is fine
        drop((a, b));
        core.publish(Event::Outbox { account_id: "1".into() });
    }

    #[tokio::test]
    async fn keeps_settings_and_secrets_with_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.set_setting("nextcloud_url", Some("https://cloud.example.com")).await.unwrap();
        let sealed = core.secrets().seal("pw").unwrap();
        drop(core);
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert_eq!(core.setting("nextcloud_url").await.unwrap().as_deref(), Some("https://cloud.example.com"));
        assert_eq!(core.secrets().open(&sealed).unwrap(), "pw");
    }
}
