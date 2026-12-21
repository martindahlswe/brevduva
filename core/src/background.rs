//! What runs on its own while the app is open (NCMail's idle.ts and startBackgroundSync):
//! - per account, one connection hears about new mail. Where the server has NOTIFY (RFC 5465) it hears about every
//!   folder over that one connection, and a folder it names is synced at once. Elsewhere it waits in IDLE on the
//!   Inbox, and up to two more connections wait in IDLE on the busiest other folders (by the mail they got in the
//!   last two weeks); the account's settings can lower that to one or none. A server without IDLE is left to the cycle
//!   below.
//! - each connection reconnects with growing pauses (2 s up to a minute) and catches up each time it's back. One that
//!   stops answering is dropped after its IDLE should have ended, and after the computer wakes from sleep every
//!   connection is made afresh and each account caught up.
//! - every 30 seconds, each account whose turn it is gets its folder list, counts and Inbox synced, then Sent and
//!   Drafts and the folders whose new mail is announced: every 15 minutes while its connection is up (it only backs
//!   up what NOTIFY or IDLE already brings at once), every minute otherwise. These jobs, and every other one, use the
//!   signed-in connections kept in pool.rs instead of signing in each time.
//! - a server that says it is busy or has too many connections is left alone longer (5 minutes, up to 15) before the
//!   next try; after the computer wakes, accounts reconnect a few seconds apart.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;
use tokio::sync::Notify;

use crate::Core;
use crate::mail::imap::{IdleEnd, Session};
use crate::mail::notify::{Change, Notifier, Waited};
use crate::store::rusqlite::{OptionalExtension, params};

const TICK: Duration = Duration::from_secs(30);
const HEALTHY_EVERY: Duration = Duration::from_secs(15 * 60);
const DEGRADED_EVERY: Duration = Duration::from_secs(60);
/// How often the account list is checked for watchers to start or stop.
const RECONCILE_EVERY: Duration = Duration::from_secs(15);
/// IDLE is renewed well before servers end it (RFC 2177: at least every 29 minutes); a connection that hasn't
/// answered by then and [`STALE_AFTER`] more is taken for dead (a network that changed under it).
const IDLE_RENEW: Duration = Duration::from_secs(10 * 60);
const STALE_AFTER: Duration = Duration::from_secs(60);
/// How often the clocks are compared to notice the computer slept.
const WAKE_TICK: Duration = Duration::from_secs(5);
/// Extra IDLE connections per account, at most (when the server has no NOTIFY).
pub const MAX_EXTRA: u8 = 2;
/// How often the busiest folders are chosen again.
const EXTRAS_EVERY: Duration = Duration::from_secs(10 * 60);
/// The mail of the last this-many days makes a folder busy.
const BUSY_DAYS: i64 = 14;
/// Bursts of announcements are gathered into one sync.
const COALESCE: Duration = Duration::from_millis(300);
/// The pause before trying again a server that said it is busy or has too many connections, at least and at most.
const BUSY_PAUSE: Duration = Duration::from_secs(5 * 60);
const BUSY_PAUSE_MAX: Duration = Duration::from_secs(15 * 60);
/// After waking, each further account reconnects this much later than the one before.
const WAKE_STAGGER: Duration = Duration::from_secs(3);
/// A catch-up sync right after a connection came up is skipped when the folder was synced this recently (seconds).
const FRESH_ENOUGH: i64 = 15;

/// Whether an error says the server is busy or turns away connections (RFC 5530's UNAVAILABLE, Dovecot's and
/// others' connection limits): worth a long pause, not a quick retry.
pub(crate) fn server_busy(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    [
        "unavailable",
        "too many",
        "maximum number of connections",
        "connection limit",
        "try again later",
        "server busy",
        "overquota",
    ]
    .iter()
    .any(|w| m.contains(w))
}

pub(crate) type Watchers = Arc<Mutex<HashMap<String, Watcher>>>;

/// One account's connections.
pub(crate) struct Watcher {
    main: Live,
    /// Extra IDLE connections on busy folders, by folder id (path, connection).
    extras: HashMap<i64, (String, Live)>,
    extras_checked: Option<Instant>,
}

/// One connection: its state ("idle" while it's up, "error: ..." when it can't connect) and last event, how it hears
/// about mail ("notify", "idle", "poll"), and how to stop it.
#[derive(Clone)]
struct Live {
    state: Arc<Mutex<(String, Option<String>)>>,
    mode: Arc<Mutex<&'static str>>,
    stop: Arc<Notify>,
    stopped: Arc<AtomicBool>,
    /// Whether the connection was up before: a reconnect always catches up (mail may have come while it was down).
    was_up: Arc<AtomicBool>,
}

impl Live {
    /// Why a just-made connection syncs its folder: the first time, or again after it was down.
    fn catch_up_why(&self) -> &'static str {
        if self.was_up.swap(true, Ordering::SeqCst) { "connected (catch-up)" } else { "connected (catch-up, first)" }
    }

    fn new() -> Live {
        Live {
            state: Arc::new(Mutex::new(("starting".into(), None))),
            mode: Arc::new(Mutex::new("")),
            stop: Arc::new(Notify::new()),
            stopped: Arc::new(AtomicBool::new(false)),
            was_up: Arc::new(AtomicBool::new(false)),
        }
    }
    fn end(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.stop.notify_waiters();
    }
    /// Until [`Live::end`], also when it came before this was asked (`notify_waiters` keeps nothing for later: the
    /// waiter is registered first, then the flag looked at).
    async fn ended(&self) {
        let n = self.stop.notified();
        tokio::pin!(n);
        n.as_mut().enable();
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        n.await
    }
    fn set(&self, s: &str) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).0 = s.to_string();
    }
    fn state(&self) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).0.clone()
    }
    fn set_mode(&self, m: &'static str) {
        *self.mode.lock().unwrap_or_else(|p| p.into_inner()) = m;
    }
    fn mode(&self) -> &'static str {
        *self.mode.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Watcher {
    fn end(&mut self) {
        self.main.end();
        for (_, (_, l)) in self.extras.drain() {
            l.end();
        }
    }
}

/// What a connection waits on.
#[derive(Clone)]
enum Target {
    /// The account: NOTIFY for every folder, else IDLE on the Inbox.
    Account,
    /// IDLE on one more folder.
    Folder(i64, String),
}

/// One account's IDLE connection, as `/api/idle` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdleState {
    pub account_id: String,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_event: Option<String>,
    /// How new mail is heard of: "notify" (every folder over one connection), "idle" (the Inbox, and `watching`),
    /// "poll" (the server has no IDLE); empty until connected.
    #[serde(skip_serializing_if = "str::is_empty")]
    pub mode: &'static str,
    /// The other folders with a connection of their own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub watching: Vec<String>,
}

/// How an account hears about new mail in folders other than the Inbox (`/api/accounts/{id}/watch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Watching {
    /// Extra connections allowed when the server has no NOTIFY (0 to [`MAX_EXTRA`]).
    pub extra: u8,
    pub max: u8,
    pub mode: &'static str,
    /// The folders with a connection of their own now.
    pub folders: Vec<String>,
}

fn watch_key(account_id: &str) -> String {
    format!("watch.extra.{account_id}")
}

/// Whether the time between two looks at the clocks says the computer slept (or the app was stopped): either clock
/// moved on much more than the pause asked for. (Monotonic clocks stop while asleep on macOS and Linux; the wall clock
/// doesn't.)
pub(crate) fn slept(wall: Duration, mono: Duration, tick: Duration) -> bool {
    let limit = tick + Duration::from_secs(20);
    wall > limit || mono > limit
}

/// NOTIFY is used where the server has it, unless BREVDUVA_NOTIFY=off (to compare, or to rule it out when a server
/// misbehaves): then the Inbox and the busiest folders get IDLE connections of their own.
fn notify_allowed() -> bool {
    std::env::var("BREVDUVA_NOTIFY").map_or(true, |v| v != "off")
}

fn unavailable(e: crate::mail::imap::ImapError) -> crate::Error {
    crate::Error::Refused(crate::Refusal::Unavailable, e.to_string())
}

fn stale() -> crate::Error {
    crate::Error::Refused(
        crate::Refusal::Unavailable,
        "The connection to the mail server went quiet; connecting again.".into(),
    )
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
        // search by meaning: the next messages read into its index (nothing when it is off)
        let core = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                core.meaning_tick().await;
            }
        });
        // calendar copies: changes made offline every half minute, every shown calendar every few minutes
        let every =
            std::env::var("BREVDUVA_DAV_SYNC_MS").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(5 * 60_000);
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
                core.imap_sweep().await;
                tokio::time::sleep(RECONCILE_EVERY).await;
            }
        });
        // after sleep, connections are likely dead without knowing it: all made afresh, every account caught up
        let core = self.clone();
        tokio::spawn(async move {
            let (mut wall, mut mono) = (SystemTime::now(), Instant::now());
            loop {
                tokio::time::sleep(WAKE_TICK).await;
                let (w, m) = (SystemTime::now(), Instant::now());
                if slept(w.duration_since(wall).unwrap_or_default(), m - mono, WAKE_TICK) {
                    crate::note!("woke up: reconnecting");
                    core.after_wake().await;
                }
                (wall, mono) = (w, m);
            }
        });
        let core = self.clone();
        tokio::spawn(async move {
            let mut last: HashMap<String, Instant> = HashMap::new();
            let mut last_ran: std::collections::HashSet<String> = std::collections::HashSet::new();
            loop {
                tokio::time::sleep(TICK).await;
                let Ok(accounts) = core.accounts().await else { continue };
                for a in accounts {
                    let every = if core.is_idle_healthy(&a.id) { HEALTHY_EVERY } else { DEGRADED_EVERY };
                    if last.get(&a.id).is_some_and(|t| t.elapsed() < every) {
                        continue;
                    }
                    last.insert(a.id.clone(), Instant::now());
                    // just synced (the account was added, or its connection came up): the Inbox isn't synced again
                    let mut inbox_fresh = false;
                    if !last_ran.contains(&a.id) {
                        last_ran.insert(a.id.clone());
                        if let Ok(Some((inbox, _))) = core.inbox(&a.id).await {
                            inbox_fresh = core.folder_is_fresh(&inbox.to_string(), 60).await.unwrap_or(false);
                        }
                    }
                    let core = core.clone();
                    tokio::spawn(async move {
                        if !inbox_fresh && let Err(e) = core.sync_account(&a.id).await {
                            crate::note!("background sync failed: {e}");
                            return;
                        }
                        for f in core.special_folders(&a.id, &["\\Sent", "\\Drafts"]).await.unwrap_or_default() {
                            let _ = core.sync_folder(&f).await;
                        }
                        // folders whose new mail is announced: NOTIFY may not cover them, and nothing else syncs them
                        for f in core.announced_folders(&a.id).await.unwrap_or_default() {
                            let _ = core.sync_folder(&f).await;
                        }
                    });
                }
            }
        });
    }

    /// Watchers for new accounts, none for removed ones; extra connections on busy folders where the server has no
    /// NOTIFY.
    pub(crate) async fn reconcile_idle(&self) {
        if !self.background.load(Ordering::SeqCst) {
            return;
        }
        let Ok(accounts) = self.accounts().await else { return };
        let ids: Vec<String> = accounts.into_iter().map(|a| a.id).collect();
        // which accounts' busy folders to choose again
        let mut due = Vec::new();
        {
            let mut w = self.watchers.lock().unwrap_or_else(|p| p.into_inner());
            w.retain(|id, watcher| {
                let keep = ids.contains(id);
                if !keep {
                    watcher.end();
                }
                keep
            });
            for id in &ids {
                let watcher = w.entry(id.clone()).or_insert_with(|| {
                    let main = Live::new();
                    let (core, live, account) = (self.clone(), main.clone(), id.clone());
                    tokio::spawn(async move { core.watch(account, Target::Account, live).await });
                    Watcher { main, extras: HashMap::new(), extras_checked: None }
                });
                let idle = watcher.main.mode() == "idle" && watcher.main.state() == "idle";
                if !idle {
                    // NOTIFY hears every folder; without IDLE (or while down) extra connections wouldn't help
                    for (_, (_, l)) in watcher.extras.drain() {
                        l.end();
                    }
                    watcher.extras_checked = None;
                } else if watcher.extras_checked.is_none_or(|t| t.elapsed() >= EXTRAS_EVERY) {
                    due.push(id.clone());
                }
            }
        }
        for id in due {
            let Ok(busy) = self.busiest(&id).await else { continue };
            let mut w = self.watchers.lock().unwrap_or_else(|p| p.into_inner());
            let Some(watcher) = w.get_mut(&id) else { continue };
            watcher.extras_checked = Some(Instant::now());
            watcher.extras.retain(|fid, (_, l)| {
                let keep = busy.iter().any(|(b, _)| b == fid);
                if !keep {
                    l.end();
                }
                keep
            });
            for (fid, path) in busy {
                if let std::collections::hash_map::Entry::Vacant(e) = watcher.extras.entry(fid) {
                    let live = Live::new();
                    let (core, l, account, target) =
                        (self.clone(), live.clone(), id.clone(), Target::Folder(fid, path.clone()));
                    tokio::spawn(async move { core.watch(account, target, l).await });
                    e.insert((path, live));
                }
            }
        }
    }

    /// The folders (besides the Inbox, Sent, Drafts, Junk and Trash) that got the most mail in the last two weeks, as
    /// many as the account allows extra connections: (id, path).
    async fn busiest(&self, account_id: &str) -> Result<Vec<(i64, String)>, crate::Error> {
        let n = self.watching_extra(account_id).await?;
        if n == 0 {
            return Ok(Vec::new());
        }
        let (id, since) = (account_id.to_string(), crate::store::now_ms() - BUSY_DAYS * 86_400_000);
        self.read(move |c| {
            let mut q = c.prepare(
                "select f.id, f.path from folders f join messages m on m.folder_id = f.id
                 where f.account_id = ?1 and f.selectable and f.namespace = 'personal' and upper(f.path) <> 'INBOX'
                   and coalesce(f.special_use, '') not in ('\\Inbox', '\\Sent', '\\Drafts', '\\Junk', '\\Trash')
                   and f.unavailable_at is null and m.date > ?2
                 group by f.id order by count(*) desc, f.id limit ?3",
            )?;
            q.query_map(params![id, since, n], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
        })
        .await
    }

    async fn watching_extra(&self, account_id: &str) -> Result<u8, crate::Error> {
        Ok(self
            .setting(&watch_key(account_id))
            .await?
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(MAX_EXTRA)
            .min(MAX_EXTRA))
    }

    /// How the account hears about new mail in its other folders.
    pub async fn watching(&self, account_id: &str) -> Result<Watching, crate::Error> {
        if !self.accounts().await?.iter().any(|a| a.id == account_id) {
            return Err(crate::Error::Refused(crate::Refusal::NotFound, "Account not found".into()));
        }
        let extra = self.watching_extra(account_id).await?;
        let w = self.watchers.lock().unwrap_or_else(|p| p.into_inner());
        let (mode, folders) = match w.get(account_id) {
            Some(w) => (w.main.mode(), extra_paths(w)),
            None => ("", Vec::new()),
        };
        Ok(Watching { extra, max: MAX_EXTRA, mode, folders })
    }

    /// Allows `extra` connections (0 to [`MAX_EXTRA`]) on busy folders when the server has no NOTIFY.
    pub async fn set_watching(&self, account_id: &str, extra: u8) -> Result<Watching, crate::Error> {
        if extra > MAX_EXTRA {
            return Err(crate::Error::Invalid(vec![crate::Issue {
                path: vec!["extra".into()],
                message: format!("Number must be less than or equal to {MAX_EXTRA}"),
            }]));
        }
        self.watching(account_id).await?;
        self.set_setting(&watch_key(account_id), Some(&extra.to_string())).await?;
        if let Some(w) = self.watchers.lock().unwrap_or_else(|p| p.into_inner()).get_mut(account_id) {
            w.extras_checked = None;
        }
        self.reconcile_idle().await;
        self.watching(account_id).await
    }

    /// Drops and recreates one account's watchers (its server or password changed).
    pub(crate) async fn restart_idle(&self, account_id: &str) {
        if let Some(mut w) = self.watchers.lock().unwrap_or_else(|p| p.into_inner()).remove(account_id) {
            w.end();
        }
        self.reconcile_idle().await;
    }

    /// Back from sleep: every connection anew, every account caught up.
    async fn after_wake(&self) {
        for (_, mut w) in self.watchers.lock().unwrap_or_else(|p| p.into_inner()).drain() {
            w.end();
        }
        // kept connections are likely dead too: dropped without a word, new ones are made as needed
        self.imap_forget_all();
        self.reconcile_idle().await;
        let Ok(accounts) = self.accounts().await else { return };
        for (i, a) in accounts.into_iter().enumerate() {
            let core = self.clone();
            tokio::spawn(async move {
                // not every account at the same moment (servers that share an address see them all at once)
                tokio::time::sleep(WAKE_STAGGER * i as u32).await;
                if let Err(e) = core.sync_account(&a.id).await {
                    crate::note!("sync after waking failed: {e}");
                }
            });
        }
    }

    /// Whether the account's live connection is up.
    pub fn is_idle_healthy(&self, account_id: &str) -> bool {
        self.watchers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(account_id)
            .is_some_and(|w| w.main.state() == "idle")
    }

    pub fn idle_status(&self) -> Vec<IdleState> {
        let w = self.watchers.lock().unwrap_or_else(|p| p.into_inner());
        w.iter()
            .map(|(id, w)| {
                let (state, last) = w.main.state.lock().unwrap_or_else(|p| p.into_inner()).clone();
                IdleState {
                    account_id: id.clone(),
                    state,
                    last_event: last,
                    mode: w.main.mode(),
                    watching: extra_paths(w),
                }
            })
            .collect()
    }

    async fn watch(&self, account_id: String, target: Target, live: Live) {
        let mut backoff = Duration::from_secs(2);
        while !live.stopped.load(Ordering::SeqCst) {
            let run = async {
                match &target {
                    Target::Account => self.watch_account(&account_id, &live, &mut backoff).await,
                    Target::Folder(id, path) => self.watch_folder(&account_id, *id, path, &live, &mut backoff).await,
                }
            };
            let result: Result<(), crate::Error> = tokio::select! {
                r = run => r,
                _ = live.ended() => Ok(()),
            };
            if live.stopped.load(Ordering::SeqCst) {
                break;
            }
            match result {
                Ok(()) => live.set("disconnected"),
                Err(e) => {
                    let said = e.to_string();
                    if server_busy(&said) {
                        backoff = backoff.max(BUSY_PAUSE).min(BUSY_PAUSE_MAX);
                    }
                    live.set(&format!("error: {said}"));
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(backoff) => {}
                _ = live.ended() => {}
            }
            backoff = if backoff >= BUSY_PAUSE {
                (backoff * 2).min(BUSY_PAUSE_MAX)
            } else {
                (backoff * 2).min(Duration::from_secs(60))
            };
        }
        live.set("stopped");
    }

    /// The account's own connection: NOTIFY where the server has it, else IDLE on the Inbox.
    async fn watch_account(&self, account_id: &str, live: &Live, backoff: &mut Duration) -> Result<(), crate::Error> {
        let inbox = match self.inbox(account_id).await? {
            Some(i) => i,
            None => {
                self.sync_account(account_id).await?;
                self.inbox(account_id)
                    .await?
                    .ok_or_else(|| crate::Error::Refused(crate::Refusal::NotFound, "INBOX not found".into()))?
            }
        };
        let (imap, _) = self.account_servers(account_id).await?;
        let notify = if notify_allowed() { Notifier::open(&imap).await.map_err(unavailable)? } else { None };
        if let Some(mut n) = notify {
            live.set_mode("notify");
            live.set("idle");
            self.trigger(account_id, inbox.0, live.catch_up_why(), &live.state);
            loop {
                let waited = tokio::time::timeout(IDLE_RENEW + STALE_AFTER, n.wait(IDLE_RENEW, &live.stop))
                    .await
                    .map_err(|_| stale())?;
                let waited = waited.map_err(unavailable)?;
                // a whole wait went well: the next failure starts again from the shortest pause
                *backoff = Duration::from_secs(2);
                match waited {
                    Waited::Changed(changes) => {
                        let (mut list, mut overflow) = (false, false);
                        for c in changes {
                            match c {
                                Change::Folder(path) => {
                                    list |= !self.trigger_path(account_id, &path, &live.state).await
                                }
                                Change::Folders => list = true,
                                Change::Overflow => overflow = true,
                            }
                        }
                        if overflow {
                            // the server stopped announcing changes (it had too many to send): every folder is
                            // brought up to date, and NOTIFY is set again so announcements start once more
                            let (core, account) = (self.clone(), account_id.to_string());
                            tokio::spawn(async move {
                                tokio::time::sleep(COALESCE).await;
                                if let Err(e) = core.sync_every_folder(&account).await {
                                    crate::note!("catching up after missed change notices failed ({account}): {e}");
                                }
                            });
                            n.refresh().await.map_err(unavailable)?;
                        } else if list {
                            // a folder made, renamed or deleted: the list again, and NOTIFY again to cover new folders
                            let (core, account) = (self.clone(), account_id.to_string());
                            tokio::spawn(async move {
                                tokio::time::sleep(COALESCE).await;
                                let _ = core.sync_account(&account).await;
                            });
                            n.refresh().await.map_err(unavailable)?;
                        }
                    }
                    Waited::Quiet => n.refresh().await.map_err(unavailable)?,
                    Waited::Stopped => {
                        n.logout().await;
                        return Ok(());
                    }
                }
            }
        }
        let mut s = Session::open(&imap).await.map_err(unavailable)?;
        s.examine(&inbox.1).await.map_err(unavailable)?;
        self.note_alerts(account_id, &mut s);
        let idle = s.has("IDLE");
        live.set_mode(if idle { "idle" } else { "poll" });
        live.set(if idle { "idle" } else { "polling (server has no IDLE)" });
        self.trigger(account_id, inbox.0, live.catch_up_why(), &live.state);
        if !idle {
            // the background cycle covers it; this connection only waits to be stopped
            live.ended().await;
            s.logout().await;
            return Ok(());
        }
        self.idle_on(account_id, inbox.0, s, live, backoff).await
    }

    /// An extra connection waiting in IDLE on one busy folder.
    async fn watch_folder(
        &self,
        account_id: &str,
        fid: i64,
        path: &str,
        live: &Live,
        backoff: &mut Duration,
    ) -> Result<(), crate::Error> {
        let (imap, _) = self.account_servers(account_id).await?;
        let mut s = Session::open(&imap).await.map_err(unavailable)?;
        s.examine(path).await.map_err(unavailable)?;
        if !s.has("IDLE") {
            live.ended().await;
            s.logout().await;
            return Ok(());
        }
        live.set_mode("idle");
        live.set("idle");
        self.trigger(account_id, fid, live.catch_up_why(), &live.state);
        self.idle_on(account_id, fid, s, live, backoff).await
    }

    /// Waits in IDLE on the open folder until stopped, syncing it after each change. Each whole wait that went well
    /// puts the pause before reconnecting back to the shortest (not connecting alone: a server that takes the
    /// connection and then fails at once is tried less and less often).
    async fn idle_on(
        &self,
        account_id: &str,
        fid: i64,
        mut s: Session,
        live: &Live,
        backoff: &mut Duration,
    ) -> Result<(), crate::Error> {
        loop {
            let ended = tokio::time::timeout(IDLE_RENEW + STALE_AFTER, s.idle(IDLE_RENEW, &live.stop))
                .await
                .map_err(|_| stale())?;
            let ended = ended.map_err(unavailable)?;
            self.note_alerts(account_id, &mut s);
            *backoff = Duration::from_secs(2);
            match ended {
                IdleEnd::Changed => self.trigger(account_id, fid, "changed", &live.state),
                IdleEnd::Quiet => {}
                IdleEnd::Stopped => {
                    s.logout().await;
                    return Ok(());
                }
            }
        }
    }

    /// A change NOTIFY announced in the folder at `path`: synced shortly. False when no such folder is mirrored yet.
    async fn trigger_path(&self, account_id: &str, path: &str, state: &Arc<Mutex<(String, Option<String>)>>) -> bool {
        let (id, p) = (account_id.to_string(), path.to_string());
        let fid: Option<i64> = self
            .read(move |c| {
                c.query_row(
                    "select id from folders where account_id = ?1 and selectable
                       and (path = ?2 or (upper(?2) = 'INBOX' and special_use = '\\Inbox')) order by path = ?2 desc limit 1",
                    params![id, p],
                    |r| r.get(0),
                )
                .optional()
            })
            .await
            .ok()
            .flatten();
        // a folder the server listed in raw UTF-8 is kept with marks the announcement doesn't have
        let fid = match fid {
            Some(fid) => Some(fid),
            None => {
                let (id, p) = (account_id.to_string(), path.to_string());
                self.read(move |c| {
                    let mut st = c.prepare("select id, path from folders where account_id = ?1 and selectable")?;
                    let rows = st
                        .query_map([&id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows
                        .into_iter()
                        .find(|(_, kept)| crate::mail::notify::is_announced(kept, &p))
                        .map(|(fid, _)| fid))
                })
                .await
                .ok()
                .flatten()
            }
        };
        match fid {
            Some(fid) => {
                self.trigger(account_id, fid, &format!("changed: {path}"), state);
                true
            }
            None => false,
        }
    }

    /// A change: the folder is synced shortly (a burst of announcements makes one sync; one landing during a sync
    /// makes it run once more).
    fn trigger(&self, account_id: &str, folder: i64, why: &str, state: &Arc<Mutex<(String, Option<String>)>>) {
        state.lock().unwrap_or_else(|p| p.into_inner()).1 =
            Some(format!("{why} @ {}", crate::store::iso(crate::store::now_ms())));
        let core = self.clone();
        let account = account_id.to_string();
        // only the first connection's catch-up is skipped after a fresh sync (the account was just added or synced)
        let catch_up = why == "connected (catch-up, first)";
        tokio::spawn(async move {
            tokio::time::sleep(COALESCE).await;
            if catch_up && core.folder_is_fresh(&folder.to_string(), FRESH_ENOUGH).await.unwrap_or(false) {
                return;
            }
            if let Err(e) = core.sync_folder(&folder.to_string()).await {
                crate::note!("folder sync after a change failed ({account}): {e}");
            }
        });
    }
}

fn extra_paths(w: &Watcher) -> Vec<String> {
    let mut v: Vec<String> = w.extras.values().filter(|(_, l)| l.state() == "idle").map(|(p, _)| p.clone()).collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_shows_as_a_clock_that_jumped() {
        let tick = WAKE_TICK;
        assert!(!slept(Duration::from_secs(5), Duration::from_secs(5), tick));
        // a busy machine runs late, but not this late
        assert!(!slept(Duration::from_secs(12), Duration::from_secs(12), tick));
        // macOS and Linux: the monotonic clock stood still while asleep, the wall clock didn't
        assert!(slept(Duration::from_secs(3600), Duration::from_secs(5), tick));
        // Windows: both moved on
        assert!(slept(Duration::from_secs(3600), Duration::from_secs(3600), tick));
    }

    #[test]
    fn a_busy_server_is_recognised() {
        assert!(server_busy("Maximum number of connections from user+IP exceeded (mail_max_userip_connections=10)"));
        assert!(server_busy("[UNAVAILABLE] Temporary failure, try again later"));
        assert!(server_busy("Too many simultaneous connections. (Failure)"));
        assert!(!server_busy("The mail server did not accept the user name and password."));
        assert!(!server_busy("The connection to the mail server was lost (Connection reset by peer)."));
    }

    /// A stop that came while nothing was waiting for it (connecting, syncing) is not lost.
    #[tokio::test]
    async fn a_stop_before_the_wait_is_kept() {
        let live = Live::new();
        live.end();
        assert!(tokio::time::timeout(Duration::from_millis(200), live.ended()).await.is_ok());
        // and one during the wait
        let live = Live::new();
        let l = live.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            l.end();
        });
        assert!(tokio::time::timeout(Duration::from_secs(2), live.ended()).await.is_ok());
    }

    /// A server that takes the connection and then fails at once: the pause before the next try isn't shortened.
    #[tokio::test]
    async fn connecting_alone_does_not_reset_the_pause() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut io = BufReader::new(tcp);
            io.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
            let mut line = String::new();
            while io.read_line(&mut line).await.unwrap_or(0) > 0 {
                let tag = line.split(' ').next().unwrap_or("*").to_string();
                let answer = if line.contains("CAPABILITY") {
                    format!("* CAPABILITY IMAP4rev1 IDLE\r\n{tag} OK done\r\n")
                } else if line.contains("IDLE") {
                    format!("{tag} BAD not now\r\n")
                } else {
                    format!("{tag} OK done\r\n")
                };
                io.get_mut().write_all(answer.as_bytes()).await.unwrap();
                line.clear();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let server = |port: u16| crate::accounts::ServerInput {
            host: "127.0.0.1".into(),
            port: i64::from(port),
            security: "none".into(),
            username: "me".into(),
            password: "pw".into(),
        };
        let input = crate::accounts::AccountInput {
            name: "Work".into(),
            sender_name: None,
            email: "me@example.com".into(),
            imap: server(port),
            smtp: server(1),
            sync_months: None,
        };
        let a = core.add_account(input).await.unwrap().id;
        let mut backoff = Duration::from_secs(16);
        assert!(core.watch_folder(&a, 1, "Lists", &Live::new(), &mut backoff).await.is_err());
        assert_eq!(backoff, Duration::from_secs(16));
    }

    #[tokio::test]
    async fn extra_connections_are_a_setting_of_the_account() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert!(core.watching("nope").await.is_err());
        let server = |h: &str| crate::accounts::ServerInput {
            host: h.into(),
            port: 993,
            security: "tls".into(),
            username: "me".into(),
            password: "pw".into(),
        };
        let input = crate::accounts::AccountInput {
            name: "Work".into(),
            sender_name: Some("Me".into()),
            email: "me@example.com".into(),
            imap: server("imap.example.com"),
            smtp: server("smtp.example.com"),
            sync_months: None,
        };
        let a = core.add_account(input).await.unwrap().id;
        let w = core.watching(&a).await.unwrap();
        assert_eq!((w.extra, w.max, w.mode, w.folders.len()), (2, 2, "", 0));
        assert_eq!(core.set_watching(&a, 0).await.unwrap().extra, 0);
        assert!(core.set_watching(&a, 3).await.is_err());
        assert_eq!(core.watching(&a).await.unwrap().extra, 0);
        // with no mail, no folder is busy
        core.set_watching(&a, 2).await.unwrap();
        assert!(core.busiest(&a).await.unwrap().is_empty());
    }
}

/// The live connections against a server kept in memory (testkit.rs): what IDLE hears, and the watchers' upkeep.
#[cfg(test)]
mod live {
    use super::*;
    use crate::testkit::{Kit, kit, kit_with, mail};

    /// Waits (a little at a time, ten seconds at most) until `f` holds.
    async fn until(what: &str, mut f: impl AsyncFnMut() -> bool) {
        for _ in 0..1000 {
            if f().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("waited in vain for {what}");
    }

    /// A message mailed just now (so that it makes its folder busy).
    fn recent(subject: &str) -> Vec<u8> {
        let date = brevduva_time::format_utc(brevduva_time::now_ms(), "%a, %d %b %Y %H:%M:%S +0000");
        format!("From: ann@example.test\r\nTo: me@example.test\r\nSubject: {subject}\r\nDate: {date}\r\n\r\nx\r\n")
            .into_bytes()
    }

    /// The account synced, and its watchers started as the app starts them (without the rest of the background).
    async fn watched(k: &Kit) {
        k.core.sync_account("a").await.unwrap();
        k.core.background.store(true, Ordering::SeqCst);
        k.core.reconcile_idle().await;
    }

    async fn idling(k: &Kit, n: usize) {
        until("IDLE", async || k.imap.commands().iter().filter(|c| *c == "IDLE").count() >= n).await;
    }

    async fn mirrored(k: &Kit, path: &str, n: usize) {
        until(&format!("{n} in {path}"), async || k.mirror(path).await.len() == n).await;
    }

    /// The Inbox's connection waits in IDLE; new mail the server announces there is synced at once.
    #[tokio::test]
    async fn new_mail_in_the_inbox_arrives_through_idle() {
        let k = kit().await;
        k.imap.deliver("INBOX", &mail("ann@example.test", "First"), &[]);
        watched(&k).await;
        idling(&k, 1).await;
        assert!(k.core.is_idle_healthy("a"));
        let s = k.core.idle_status();
        assert_eq!((s.len(), s[0].state.as_str(), s[0].mode), (1, "idle", "idle"));
        let mut events = k.core.events();
        k.imap.deliver("INBOX", &mail("ann@example.test", "Second"), &[]);
        mirrored(&k, "INBOX", 2).await;
        let told = tokio::time::timeout(Duration::from_secs(10), events.recv()).await.unwrap().unwrap();
        assert!(matches!(told, crate::Event::Sync { .. }), "{told:?}");
        assert!(k.core.idle_status()[0].last_event.as_deref().is_some_and(|e| e.starts_with("changed")));
        // the account goes: so does its connection
        k.core.remove_account("a").await.unwrap();
        k.core.reconcile_idle().await;
        assert!(k.core.idle_status().is_empty());
    }

    /// The busiest other folder gets a connection of its own (where the server has no NOTIFY), and its new mail
    /// arrives at once too; the account's setting can take it away.
    #[tokio::test]
    async fn a_busy_folder_gets_a_connection_of_its_own() {
        let k = kit().await;
        k.imap.add_folder("Lists", None, 8);
        k.imap.deliver("Lists", &recent("Digest 1"), &[]);
        k.core.sync_account("a").await.unwrap();
        k.core.sync_folder(&k.folder("Lists").await.to_string()).await.unwrap();
        watched(&k).await;
        until("the Inbox idle", async || k.core.is_idle_healthy("a")).await;
        k.core.reconcile_idle().await;
        until("Lists watched", async || k.core.watching("a").await.unwrap().folders == ["Lists"]).await;
        idling(&k, 2).await;
        k.imap.deliver("Lists", &recent("Digest 2"), &[]);
        mirrored(&k, "Lists", 2).await;
        assert_eq!(k.core.idle_status()[0].watching, ["Lists"]);
        let w = k.core.set_watching("a", 0).await.unwrap();
        assert_eq!((w.extra, w.folders.len()), (0, 0));
        assert!(k.core.busiest("a").await.unwrap().is_empty());
    }

    /// A server without IDLE: the connection says so and leaves new mail to the background cycle.
    #[tokio::test]
    async fn a_server_without_idle_is_polled() {
        let k = kit_with(&["UIDPLUS", "MOVE", "UNSELECT", "NAMESPACE", "SPECIAL-USE"]).await;
        watched(&k).await;
        until("polling", async || k.core.idle_status().first().is_some_and(|s| s.mode == "poll")).await;
        assert_eq!(k.core.idle_status()[0].state, "polling (server has no IDLE)");
        assert!(!k.core.is_idle_healthy("a"));
        assert!(!k.imap.commands().iter().any(|c| c == "IDLE"));
    }

    /// A connection the server drops shows as an error (the offline queue takes changes meanwhile), and comes back on
    /// its own after a pause, catching up on what came while it was down.
    #[tokio::test]
    async fn a_dropped_connection_comes_back_and_catches_up() {
        let k = kit().await;
        watched(&k).await;
        idling(&k, 1).await;
        k.imap.hang_up_at("DONE");
        k.imap.deliver("INBOX", &mail("ann@example.test", "While away"), &[]);
        // the change ends the wait, DONE is cut off: the connection is down, and back after the first pause (2 s)
        mirrored(&k, "INBOX", 1).await;
        until("back in IDLE", async || {
            k.core.is_idle_healthy("a") && k.imap.commands().iter().filter(|c| *c == "IDLE").count() >= 2
        })
        .await;
        k.imap.deliver("INBOX", &mail("ann@example.test", "After"), &[]);
        mirrored(&k, "INBOX", 2).await;
    }

    /// Restarting an account's watchers (its server changed) ends the old connection and makes a new one.
    #[tokio::test]
    async fn restarting_the_watchers_connects_again() {
        let k = kit().await;
        watched(&k).await;
        idling(&k, 1).await;
        let before = k.imap.connections();
        k.core.restart_idle("a").await;
        idling(&k, 2).await;
        assert!(k.imap.connections() > before);
        assert_eq!(k.core.idle_status().len(), 1);
    }
}
