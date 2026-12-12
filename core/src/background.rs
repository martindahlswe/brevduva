//! What runs on its own while the app is open (NCMail's idle.ts and startBackgroundSync):
//! - per account, one connection waits in IDLE on the Inbox; a change the server announces syncs the Inbox at once.
//!   It reconnects with growing pauses (2 s up to a minute) and catches up each time it's back. A server without
//!   IDLE is left to the cycle below.
//! - every 30 seconds, each account whose turn it is gets its folder list, counts and Inbox synced, then Sent and
//!   Drafts (IDLE watches only the Inbox): every 3 minutes while its IDLE is up, every minute otherwise.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::Notify;

use crate::Core;
use crate::mail::imap::{IdleEnd, Session};

const TICK: Duration = Duration::from_secs(30);
const HEALTHY_EVERY: Duration = Duration::from_secs(180);
const DEGRADED_EVERY: Duration = Duration::from_secs(60);
/// How often the account list is checked for watchers to start or stop.
const RECONCILE_EVERY: Duration = Duration::from_secs(15);
/// IDLE is renewed before servers end it (RFC 2177: at least every 29 minutes).
const IDLE_RENEW: Duration = Duration::from_secs(25 * 60);
/// Bursts of announcements are gathered into one sync.
const COALESCE: Duration = Duration::from_millis(300);

pub(crate) type Watchers = Arc<Mutex<HashMap<String, Watcher>>>;

pub(crate) struct Watcher {
    state: Arc<Mutex<(String, Option<String>)>>,
    stop: Arc<Notify>,
    stopped: Arc<AtomicBool>,
}

/// One account's IDLE connection, as `/api/idle` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdleState {
    pub account_id: String,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_event: Option<String>,
}

impl Core {
    /// Starts the IDLE watchers and the background cycle (once, when the app or service starts).
    pub fn start_background(&self) {
        if self.background.swap(true, Ordering::SeqCst) {
            return;
        }
        let core = self.clone();
        tokio::spawn(async move {
            // messages left without a conversation (a sync that stopped halfway)
            if let Ok(accounts) = core.accounts().await {
                for a in accounts {
                    let store = core.store.clone();
                    let _ = crate::blocking(move || store.with(|c| crate::threads::backfill(c, &a.id))).await;
                }
            }
        });
        let core = self.clone();
        tokio::spawn(async move {
            // anything that came due while the app was closed goes first
            loop {
                core.outbox_tick().await;
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        });
        let core = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                core.replay_tick().await;
            }
        });
        let core = self.clone();
        tokio::spawn(async move {
            loop {
                core.wake_snoozes().await;
                core.wake_follow_ups().await;
                tokio::time::sleep(crate::changes::snooze_tick()).await;
            }
        });
        // your answers to invitations, read from the calendar; invitations that could not be added yet
        let core = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(crate::invites::poll_ms().max(1000))).await;
                if let Err(e) = core.poll_answers(None).await {
                    crate::note!("calendar poll failed: {e}");
                }
            }
        });
        let core = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(crate::invites::retry_every_ms())).await;
                if let Err(e) = core.process_invites(None).await {
                    crate::note!("invitation retry failed: {e}");
                }
            }
        });
        let core = self.clone();
        tokio::spawn(async move {
            loop {
                core.sweep_uploads();
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
        });
        let core = self.clone();
        tokio::spawn(async move {
            loop {
                core.index_tick().await;
                tokio::time::sleep(crate::bodyindex::TICK).await;
            }
        });
        // calendar copies: changes made offline every half minute, every shown calendar every few minutes
        let every = std::env::var("BREVDUVA_DAV_SYNC_MS").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(5 * 60_000);
        if every > 0 {
            let core = self.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                    core.calendar_tick(false).await;
                }
            });
            let core = self.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(every)).await;
                    core.calendar_tick(true).await;
                }
            });
        }
        let core = self.clone();
        tokio::spawn(async move {
            loop {
                core.reconcile_idle().await;
                tokio::time::sleep(RECONCILE_EVERY).await;
            }
        });
        let core = self.clone();
        tokio::spawn(async move {
            let mut last: HashMap<String, Instant> = HashMap::new();
            loop {
                tokio::time::sleep(TICK).await;
                let Ok(accounts) = core.accounts().await else { continue };
                for a in accounts {
                    let every = if core.is_idle_healthy(&a.id) { HEALTHY_EVERY } else { DEGRADED_EVERY };
                    if last.get(&a.id).is_some_and(|t| t.elapsed() < every) {
                        continue;
                    }
                    last.insert(a.id.clone(), Instant::now());
                    let core = core.clone();
                    tokio::spawn(async move {
                        if let Err(e) = core.sync_account(&a.id).await {
                            crate::note!("background sync failed: {e}");
                            return;
                        }
                        for f in core.special_folders(&a.id, &["\\Sent", "\\Drafts"]).await.unwrap_or_default() {
                            let _ = core.sync_folder(&f).await;
                        }
                    });
                }
            }
        });
    }

    /// Watchers for new accounts, none for removed ones.
    pub(crate) async fn reconcile_idle(&self) {
        if !self.background.load(Ordering::SeqCst) {
            return;
        }
        let Ok(accounts) = self.accounts().await else { return };
        let ids: Vec<String> = accounts.into_iter().map(|a| a.id).collect();
        let mut w = self.watchers.lock().unwrap_or_else(|p| p.into_inner());
        w.retain(|id, watcher| {
            let keep = ids.contains(id);
            if !keep {
                watcher.stopped.store(true, Ordering::SeqCst);
                watcher.stop.notify_waiters();
            }
            keep
        });
        for id in ids {
            if !w.contains_key(&id) {
                let watcher = Watcher {
                    state: Arc::new(Mutex::new(("starting".into(), None))),
                    stop: Arc::new(Notify::new()),
                    stopped: Arc::new(AtomicBool::new(false)),
                };
                let (core, state, stop, stopped, account) =
                    (self.clone(), watcher.state.clone(), watcher.stop.clone(), watcher.stopped.clone(), id.clone());
                tokio::spawn(async move { core.watch(account, state, stop, stopped).await });
                w.insert(id, watcher);
            }
        }
    }

    /// Drops and recreates one account's watcher (its server or password changed).
    pub(crate) async fn restart_idle(&self, account_id: &str) {
        if let Some(w) = self.watchers.lock().unwrap_or_else(|p| p.into_inner()).remove(account_id) {
            w.stopped.store(true, Ordering::SeqCst);
            w.stop.notify_waiters();
        }
        self.reconcile_idle().await;
    }

    /// Whether the account's IDLE connection is up.
    pub fn is_idle_healthy(&self, account_id: &str) -> bool {
        self.watchers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(account_id)
            .is_some_and(|w| w.state.lock().unwrap_or_else(|p| p.into_inner()).0 == "idle")
    }

    pub fn idle_status(&self) -> Vec<IdleState> {
        let w = self.watchers.lock().unwrap_or_else(|p| p.into_inner());
        w.iter()
            .map(|(id, w)| {
                let (state, last) = w.state.lock().unwrap_or_else(|p| p.into_inner()).clone();
                IdleState { account_id: id.clone(), state, last_event: last }
            })
            .collect()
    }

    async fn watch(&self, account_id: String, state: Arc<Mutex<(String, Option<String>)>>, stop: Arc<Notify>, stopped: Arc<AtomicBool>) {
        let set = |s: &str| state.lock().unwrap_or_else(|p| p.into_inner()).0 = s.to_string();
        let mut backoff = Duration::from_secs(2);
        while !stopped.load(Ordering::SeqCst) {
            let run = async {
                let inbox = match self.inbox(&account_id).await? {
                    Some(i) => i,
                    None => {
                        self.sync_account(&account_id).await?;
                        self.inbox(&account_id).await?.ok_or_else(|| crate::Error::Refused(crate::Refusal::NotFound, "INBOX not found".into()))?
                    }
                };
                let (imap, _) = self.account_servers(&account_id).await?;
                let mut s = Session::open(&imap).await.map_err(|e| crate::Error::Refused(crate::Refusal::Unavailable, e.to_string()))?;
                s.examine(&inbox.1).await.map_err(|e| crate::Error::Refused(crate::Refusal::Unavailable, e.to_string()))?;
                let idle = s.has("IDLE");
                set(if idle { "idle" } else { "polling (server has no IDLE)" });
                backoff = Duration::from_secs(2);
                self.trigger(&account_id, inbox.0, "connected (catch-up)", &state);
                if !idle {
                    // the background cycle covers it; this connection only waits to be stopped
                    stop.notified().await;
                    s.logout().await;
                    return Ok(());
                }
                loop {
                    match s.idle(IDLE_RENEW, &stop).await.map_err(|e| crate::Error::Refused(crate::Refusal::Unavailable, e.to_string()))? {
                        IdleEnd::Changed => self.trigger(&account_id, inbox.0, "changed", &state),
                        IdleEnd::Quiet => {}
                        IdleEnd::Stopped => {
                            s.logout().await;
                            return Ok(());
                        }
                    }
                }
            };
            let result: Result<(), crate::Error> = tokio::select! {
                r = run => r,
                _ = stop.notified() => Ok(()),
            };
            if stopped.load(Ordering::SeqCst) {
                break;
            }
            match result {
                Ok(()) => set("disconnected"),
                Err(e) => set(&format!("error: {e}")),
            }
            tokio::select! {
                _ = tokio::time::sleep(backoff) => {}
                _ = stop.notified() => {}
            }
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
        set("stopped");
    }

    /// A change: the Inbox is synced shortly (a burst of announcements makes one sync; one landing during a sync
    /// makes it run once more).
    fn trigger(&self, account_id: &str, inbox: i64, why: &str, state: &Arc<Mutex<(String, Option<String>)>>) {
        state.lock().unwrap_or_else(|p| p.into_inner()).1 = Some(format!("{why} @ {}", crate::store::iso(crate::store::now_ms())));
        let core = self.clone();
        let account = account_id.to_string();
        tokio::spawn(async move {
            tokio::time::sleep(COALESCE).await;
            if let Err(e) = core.sync_folder(&inbox.to_string()).await {
                crate::note!("Inbox sync after IDLE failed ({account}): {e}");
            }
        });
    }
}
