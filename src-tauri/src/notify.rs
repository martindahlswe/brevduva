//! Notifications: new mail, as refresh() in src/main.ts (the service says which messages to announce, and which of the
//! ones shown have been read since; at most five are shown and the rest summed up; a click opens the message), and
//! reminders for calendar events (the service works out which alarms are due, asked at the turn of each minute).
//!
//! Buttons: new mail has Reply, Archive (when the account has an Archive folder) and Mark as read; those two are the
//! message list's own change, made through the service (queued when offline), and the notification goes. Reply takes
//! the answer in the notification itself where the system can (macOS, Windows): the service sends it as the composer
//! would (`/api/desktop/notifications/reply`: the signature, the quote, the undo-send delay), and if it can't, a notice
//! says so and a click on it opens the reply composer with what was typed. On Linux Reply opens the composer.
//!
//! Quiet hours (the service says which new mail is `quiet`): shown without a banner or a sound, only listed, where the
//! system can (macOS: a passive notification; Windows: a toast that goes straight to the notification centre), and not
//! at all on Linux. The system's own Focus / Do Not Disturb is left to the system. A reminder has Join (when the event has an online meeting; the page joins it as the menu bar
//! does) and Snooze, which the service hands out again five minutes later. A click on a reminder opens the event in
//! the calendar. Alarms missed while the computer slept come as one notice.
//!
//! macOS: UNUserNotificationCenter, which reports clicks and buttons (categories with actions; Reply and Join bring the
//! app forward, the others don't). It works only in an app bundle (the binary on its own has no bundle identifier,
//! and the framework then throws instead of failing): run the spike as an .app (see docs/history/webview-spike.md).
//! Linux: the desktop's notification service (notify-rust), with a default action for the click and an action per
//! button (shown by desktops that show actions: GNOME and KDE do).
//! Windows: toasts that open a brevduva: link when clicked, brevduva:message/<id>, and from their buttons
//! brevduva:archive/<id>, brevduva:read/<id>, brevduva:reply/<id>, brevduva:join/<id>, brevduva:snooze/<id> (the
//! installer registers the scheme): Windows starts the app with it, and the copy already running gets it (single
//! instance), also from the notification centre after a restart. Archive, Mark as read and Snooze work without the
//! window, so their links carry a proof made with a key kept in the data folder (`asked`): any web page can open a
//! brevduva: link, and one without the proof only opens the message. A toast's own click event only fires while the app
//! still holds the toast. They go under the app's ID, which the installer's Start menu shortcut registers, tagged with
//! the notification's id so they can be withdrawn.

use crate::lang::{tr, trf};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        LazyLock, Mutex, OnceLock,
    },
    time::Duration,
};

use serde_json::{json, Value};
use tauri::AppHandle;

/// What a notification is, for its buttons.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// No buttons (a summary, the updater's).
    Plain,
    /// A new message: Reply, Mark as read, and Archive when there's an Archive folder.
    Mail { archive: bool },
    /// An event's reminder: Snooze, and Join when it has an online meeting.
    Reminder { join: bool },
}

/// One notification to show.
pub struct Note<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub subtitle: &'a str,
    pub body: &'a str,
    pub kind: Kind,
    /// Quiet hours: no banner and no sound.
    pub quiet: bool,
}

/// The buttons, in the order they're shown: (action id, label).
pub fn buttons(kind: Kind) -> Vec<(&'static str, &'static str)> {
    match kind {
        Kind::Plain => vec![],
        Kind::Mail { archive: true } => vec![("reply", tr("Reply")), ("archive", tr("Archive")), ("read", tr("Mark as Read"))],
        Kind::Mail { archive: false } => vec![("reply", tr("Reply")), ("read", tr("Mark as Read"))],
        Kind::Reminder { join: true } => vec![("join", tr("Join")), ("snooze", tr("Snooze 5 min"))],
        Kind::Reminder { join: false } => vec![("snooze", tr("Snooze 5 min"))],
    }
}

/// A notification with no buttons (the updater's, the checks').
pub fn show(id: &str, title: &str, subtitle: &str, body: &str) {
    show_note(&Note { id, title, subtitle, body, kind: Kind::Plain, quiet: false });
}

/// The reminders shown, by notification id ("r-<launch>-<n>"), for their buttons (a restart forgets them: a click then
/// opens the calendar).
static REMINDERS: Mutex<Option<HashMap<String, Value>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);
/// This run (ms, at its first reminder): the system keeps notifications across restarts, so a reminder's id names the
/// run too, or an old notification's buttons would act on a new reminder with the same number.
static LAUNCH: LazyLock<i64> = LazyLock::new(|| chrono::Utc::now().timestamp_millis());

/// Asks the service what to announce and withdraws what has been read; called with each reading of the unread count.
pub async fn check(app: &AppHandle, service: &crate::tray::Service) {
    let got = service.json(true, "/api/desktop/notifications").await;
    let Some(n) = got else { return };
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let fresh: Vec<&Value> = n["new"].as_array().map(|a| a.iter().filter(|m| m["id"].is_string()).collect()).unwrap_or_default();
    let done: Vec<String> = n["done"].as_array().map(|a| a.iter().map(text).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
    if !fresh.is_empty() || !done.is_empty() {
        eprintln!("[spike] new mail: {} to announce, {} read since", fresh.len(), done.len());
    }
    withdraw(&done);
    for m in fresh.iter().take(5) {
        let (id, from, subject) = (text(&m["id"]), text(&m["from"]), text(&m["subject"]));
        // the account, and the folder when it isn't the Inbox (a shared folder switched on)
        let subtitle = match (text(&m["account"]), text(&m["folder"])) {
            (a, f) if f.is_empty() => a,
            (a, f) if a.is_empty() => f,
            (a, f) => format!("{a} \u{2013} {f}"),
        };
        show_note(&Note {
            id: &id,
            title: if from.is_empty() { tr("New mail") } else { &from },
            subtitle: &subtitle,
            body: if subject.is_empty() { tr("(no subject)") } else { &subject },
            kind: Kind::Mail { archive: m["canArchive"].as_bool().unwrap_or(false) },
            quiet: m["quiet"].as_bool().unwrap_or(false),
        });
    }
    if fresh.len() > 5 {
        let id = format!("more-{}", chrono::Utc::now().timestamp_millis());
        let body = trf("{0} more new messages", &[&(fresh.len() - 5).to_string()]);
        let quiet = fresh[5..].iter().all(|m| m["quiet"].as_bool().unwrap_or(false));
        show_note(&Note { id: &id, title: tr("New mail"), subtitle: "", body: &body, kind: Kind::Plain, quiet });
    }
    let _ = app;
}

/// Event reminders: asks the service at the turn of each minute (a little after, so an alarm at 12:50:00 is due).
pub async fn remind(app: AppHandle) {
    loop {
        let now = chrono::Utc::now().timestamp_millis();
        let wait = 60_000 - now.rem_euclid(60_000) + 300;
        tokio::time::sleep(Duration::from_millis(wait as u64)).await;
        let Some(service) = crate::tray::service(&app) else { continue };
        let Some(r) = service.json(true, "/api/desktop/reminders").await else { continue };
        let due = r["due"].as_array().cloned().unwrap_or_default();
        let missed = r["missed"].as_array().cloned().unwrap_or_default();
        if !due.is_empty() || !missed.is_empty() {
            eprintln!("[spike] reminders: {} due, {} missed", due.len(), missed.len());
        }
        for d in due {
            show_reminder(d, "");
        }
        match missed.len() {
            0 => {}
            1 => show_reminder(missed[0].clone(), tr("Missed: ")),
            n => {
                let titles: Vec<&str> = missed.iter().filter_map(|m| m["title"].as_str()).take(2).collect();
                let body = if n > 2 { trf("{0} and {1} more", &[&titles.join(", "), &(n - 2).to_string()]) } else { trf("{0} and {1}", &[titles.first().copied().unwrap_or(""), titles.get(1).copied().unwrap_or("")]) };
                let id = format!("missed-{}", chrono::Utc::now().timestamp_millis());
                show(&id, tr("Missed reminders"), "", &body);
            }
        }
    }
}

fn show_reminder(r: Value, prefix: &str) {
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let id = format!("r-{}-{n}", *LAUNCH);
    let title = format!("{prefix}{}", r["title"].as_str().unwrap_or(tr("Event")));
    let body = crate::lang::reminder_line(r["body"].as_str().unwrap_or(""));
    let join = r["joinable"].as_bool().unwrap_or(false);
    {
        let mut reminders = REMINDERS.lock().unwrap();
        let reminders = reminders.get_or_insert_with(HashMap::new);
        reminders.insert(id.clone(), r);
        keep_recent(reminders, n);
    }
    show_note(&Note { id: &id, title: &title, subtitle: "", body: &body, kind: Kind::Reminder { join }, quiet: false });
}

/// Reminders whose buttons still act: the last ones shown. An older one's click opens the calendar, as after a restart;
/// without a limit the list would grow by every reminder for as long as the app runs.
const REMINDERS_KEPT: u64 = 100;

/// Forgets the reminders shown before the last REMINDERS_KEPT (`newest`: the number of the one just shown).
fn keep_recent(reminders: &mut HashMap<String, Value>, newest: u64) {
    reminders.retain(|id, _| id.rsplit('-').next().and_then(|n| n.parse::<u64>().ok()).is_some_and(|n| n + REMINDERS_KEPT > newest));
}

/// A click on a notification: its message opens (a summary just brings the window up), or its event.
pub(crate) fn clicked(app: &AppHandle, id: &str) {
    acted(app, id, "");
}

/// A click ("") or a button of a notification.
pub(crate) fn acted(app: &AppHandle, id: &str, action: &str) {
    eprintln!("[spike] notification {}: {id}", if action.is_empty() { "clicked" } else { action });
    // the updater's own notification is macOS only (updater.rs)
    #[cfg(target_os = "macos")]
    if id == crate::updater::NOTIFICATION {
        crate::updater::clicked(app);
        return;
    }
    if id.starts_with("missed-") {
        crate::navigate(app, json!({ "view": "calendar" }));
        return;
    }
    if id.starts_with("r-") {
        let r = REMINDERS.lock().unwrap().get_or_insert_with(HashMap::new).get(id).cloned();
        let Some(r) = r else {
            // from before a restart: the calendar, at least
            crate::navigate(app, json!({ "view": "calendar" }));
            return;
        };
        let start = chrono::DateTime::from_timestamp_millis(r["start"].as_i64().unwrap_or(0)).map(|d| d.to_rfc3339()).unwrap_or_default();
        match action {
            "snooze" => {
                withdraw(&[id.to_string()]);
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let body = json!({ "reminder": r, "minutes": 5 });
                    if send(&app, "/api/desktop/reminders/snooze", body).await.is_none() {
                        eprintln!("[spike] could not snooze the reminder");
                    }
                });
            }
            "join" => crate::navigate(app, json!({ "event": r["eventId"], "start": start, "join": true })),
            _ => crate::navigate(app, json!({ "event": r["eventId"], "start": start })),
        }
        return;
    }
    if id.starts_with("unsent-") {
        // a reply that could not be sent: the composer, with what was typed
        let unsent = UNSENT.lock().unwrap().get_or_insert_with(HashMap::new).remove(id);
        match unsent {
            Some((message, text)) => crate::navigate(app, json!({ "reply": message, "text": text })),
            None => crate::show(app),
        }
        return;
    }
    if id.starts_with("more-") || id.is_empty() {
        crate::show(app);
        return;
    }
    match action {
        "archive" | "read" => {
            withdraw(&[id.to_string()]);
            let (app, id, action) = (app.clone(), id.to_string(), action.to_string());
            tauri::async_runtime::spawn(async move {
                if send(&app, "/api/desktop/notifications/act", json!({ "id": id, "action": action })).await.is_none() {
                    eprintln!("[spike] notification {action} of {id} failed");
                }
            });
        }
        "reply" => crate::navigate(app, json!({ "reply": id })),
        _ => crate::navigate(app, json!({ "message": id })),
    }
}

/// The data folder, for the key that proves a notification's links are the app's own (set at start).
static LINK_FOLDER: OnceLock<std::path::PathBuf> = OnceLock::new();
static LINK_KEY: OnceLock<[u8; 32]> = OnceLock::new();
const LINK_KEY_FILE: &str = "notification-key";

/// Where the key for notification links is kept: the data folder (read when first needed).
pub fn keep_links_in(data: &std::path::Path) {
    let _ = LINK_FOLDER.set(data.to_path_buf());
}

/// This install's key for notification links: kept in the data folder, so a toast still in the notification centre
/// after a restart keeps working. Without the folder, one for this run.
pub(crate) fn link_key() -> &'static [u8; 32] {
    LINK_KEY.get_or_init(|| {
        let file = LINK_FOLDER.get().map(|d| d.join(LINK_KEY_FILE));
        let read = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| {
            let t = t.trim();
            let b: Option<Vec<u8>> = (t.len() == 64).then(|| (0..32).map(|i| u8::from_str_radix(&t[2 * i..2 * i + 2], 16).ok()).collect()).flatten();
            b.and_then(|b| <[u8; 32]>::try_from(b).ok())
        });
        if let Some(k) = read {
            return k;
        }
        let mut k = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rng(), &mut k);
        if let Some(f) = file {
            let _ = std::fs::remove_file(&f);
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            use std::io::Write;
            let hex: String = k.iter().map(|b| format!("{b:02x}")).collect();
            if let Err(e) = f.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| o.open(&f)).and_then(|mut w| w.write_all(hex.as_bytes())) {
                eprintln!("[spike] could not keep the notification link key: {e}");
            }
        }
        k
    })
}

/// The proof in a background button's link that the app made it: HMAC-SHA256 of "<action>/<id>" with the install's
/// key (hex, the first 128 bits).
fn proof(key: &[u8; 32], action: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    let pad = |x: u8| -> Vec<u8> {
        let mut p = [x; 64];
        p.iter_mut().zip(key).for_each(|(p, k)| *p ^= k);
        p.to_vec()
    };
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(format!("{action}/{id}")).finalize();
    let mac = Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize();
    mac.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// The buttons that act without the window: their links must carry the proof.
const BACKGROUND: [&str; 3] = ["archive", "read", "snooze"];

/// A brevduva: link with the id in it (percent-encoded), and for a background button the proof that the app made it.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn link(key: &[u8; 32], what: &str, id: &str) -> String {
    let enc: String = id.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    if BACKGROUND.contains(&what) { format!("brevduva:{what}/{enc}?k={}", proof(key, what, id)) } else { format!("brevduva:{what}/{enc}") }
}

/// What a brevduva: link asks for.
#[derive(Debug, PartialEq)]
pub(crate) enum Asked {
    /// Open the notification's message or event (a click on it).
    Click(String),
    /// A button that acts without the window (Archive, Mark as read, Snooze), from a notification the app showed.
    Background(&'static str, String),
    /// A button that opens the window (Reply, Join).
    Open(&'static str, String),
    /// Just the window.
    Show,
}

/// What a brevduva: link (its path and query) asks for. Anything can open such a link (a web page, a document), so a
/// background button counts only with the proof the app put in its own notification's link; any other link to one
/// only opens the message, where the user decides, so nothing in the mailbox changes without them seeing it.
pub(crate) fn asked(key: &[u8; 32], path: &str, query: Option<&str>) -> Asked {
    let Some((what, id)) = path.split_once('/') else { return Asked::Show };
    let id = crate::percent_decode(id);
    match what {
        "message" => Asked::Click(id),
        "archive" | "read" | "snooze" => {
            let action = BACKGROUND.into_iter().find(|a| *a == what).unwrap_or("read");
            let given = query.unwrap_or("").split('&').find_map(|p| p.strip_prefix("k=")).unwrap_or("");
            let want = proof(key, action, &id);
            let same = given.len() == want.len() && given.bytes().zip(want.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0;
            if same { Asked::Background(action, id) } else { Asked::Click(id) }
        }
        "reply" => Asked::Open("reply", id),
        "join" => Asked::Open("join", id),
        // a toast's Send this run no longer holds (after a restart): what was typed is lost, the composer opens
        "send" => Asked::Open("reply", id),
        _ => Asked::Show,
    }
}

/// Replies that could not be sent, by their notice's id: (the message, what was typed), for a click on the notice.
static UNSENT: Mutex<Option<HashMap<String, (String, String)>>> = Mutex::new(None);

/// A reply typed into the notification of message `id`: sent by the service as the composer sends one, and the
/// notification goes. An empty one opens the composer instead; one that can't be sent leaves a notice whose click
/// opens the composer with it.
pub(crate) fn replied(app: &AppHandle, id: &str, text: &str) {
    eprintln!("[spike] notification reply: {id}");
    if text.trim().is_empty() {
        crate::navigate(app, json!({ "reply": id }));
        return;
    }
    withdraw(&[id.to_string()]);
    let (app, id, text) = (app.clone(), id.to_string(), text.to_string());
    tauri::async_runtime::spawn(async move {
        let sent = send(&app, "/api/desktop/notifications/reply", json!({ "id": id, "text": text })).await;
        if sent.is_some_and(|r| r["ok"].as_bool() == Some(true)) {
            return;
        }
        eprintln!("[spike] the reply to {id} was not sent");
        let note = format!("unsent-{}-{}", *LAUNCH, NEXT.fetch_add(1, Ordering::SeqCst));
        UNSENT.lock().unwrap().get_or_insert_with(HashMap::new).insert(note.clone(), (id, text));
        show(&note, tr("Your reply was not sent"), "", tr("Click to finish it in Brevduva."));
    });
}

/// POSTs to the service, waiting for it to be up (a button may start the app: Windows, and macOS after a restart).
async fn send(app: &AppHandle, path: &str, body: Value) -> Option<Value> {
    for _ in 0..120 {
        if let Some(service) = crate::tray::service(app) {
            return service.post(path, &body).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    None
}

#[cfg(target_os = "macos")]
pub use mac::{delivered, setup, show_note, withdraw};
#[cfg(target_os = "linux")]
pub use linux::{delivered, setup, show_note, withdraw};
#[cfg(windows)]
pub use win::{delivered, setup, show_note, withdraw};

/// A Linux notification's body: the subject with the account under it, as there is no subtitle. Notification
/// services read the body as markup (links, bold, pictures), so &, < and > are written as text: a subject can't add a
/// link or hide the account line.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn linux_body(body: &str, subtitle: &str) -> String {
    let text = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    if subtitle.is_empty() { text(body) } else { format!("{}\n{}", text(body), text(subtitle)) }
}

/// The language changed (lang.rs): the buttons the system keeps (macOS registers them once) take the new words.
pub fn relabel() {
    #[cfg(target_os = "macos")]
    mac::relabel();
}

#[cfg(target_os = "macos")]
mod mac {
    use std::{ptr::NonNull, sync::OnceLock};

    use block2::RcBlock;
    use objc2::{define_class, msg_send, rc::Retained, runtime::{Bool, ProtocolObject}, sel, AllocAnyThread, DefinedClass};
    use objc2_foundation::{NSArray, NSBundle, NSError, NSObject, NSObjectProtocol, NSSet, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationAction, UNNotificationActionOptions,
        UNNotificationCategory, UNNotificationCategoryOptions, UNNotificationDefaultActionIdentifier, UNNotificationDismissActionIdentifier,
        UNNotificationInterruptionLevel, UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse, UNNotificationSettings,
        UNNotificationSound, UNTextInputNotificationAction, UNTextInputNotificationResponse, UNUserNotificationCenter,
        UNUserNotificationCenterDelegate,
    };
    use tauri::AppHandle;

    use super::{buttons, tr, Kind, Note};

    /// The category of a kind of notification (its buttons), or None for none.
    fn category(kind: Kind) -> Option<&'static str> {
        match kind {
            Kind::Plain => None,
            Kind::Mail { archive: true } => Some("mail"),
            Kind::Mail { archive: false } => Some("mail-no-archive"),
            Kind::Reminder { join: true } => Some("reminder-join"),
            Kind::Reminder { join: false } => Some("reminder"),
        }
    }

    /// The categories, each with its buttons: Join brings the app forward, the others work in the background. Reply takes
    /// the answer in the notification (a text field with Send).
    fn categories() -> Retained<NSSet<UNNotificationCategory>> {
        let kinds = [Kind::Mail { archive: true }, Kind::Mail { archive: false }, Kind::Reminder { join: true }, Kind::Reminder { join: false }];
        let list: Vec<Retained<UNNotificationCategory>> = kinds
            .iter()
            .filter_map(|&k| {
                let actions: Vec<Retained<UNNotificationAction>> = buttons(k)
                    .into_iter()
                    .map(|(id, label)| {
                        if id == "reply" {
                            let field = UNTextInputNotificationAction::actionWithIdentifier_title_options_textInputButtonTitle_textInputPlaceholder(
                                &NSString::from_str(id),
                                &NSString::from_str(label),
                                UNNotificationActionOptions::empty(),
                                &NSString::from_str(tr("Send")),
                                &NSString::from_str(tr("Reply")),
                            );
                            return Retained::into_super(field);
                        }
                        let options = if id == "join" { UNNotificationActionOptions::Foreground } else { UNNotificationActionOptions::empty() };
                        UNNotificationAction::actionWithIdentifier_title_options(&NSString::from_str(id), &NSString::from_str(label), options)
                    })
                    .collect();
                Some(UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                    &NSString::from_str(category(k)?),
                    &NSArray::from_retained_slice(&actions),
                    &NSArray::new(),
                    UNNotificationCategoryOptions::empty(),
                ))
            })
            .collect();
        NSSet::from_retained_slice(&list)
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements, and the delegate keeps no Objective-C state of its own.
        #[unsafe(super(NSObject))]
        #[name = "BrevduvaSpikeNotificationDelegate"]
        #[ivars = AppHandle]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            /// A click on a notification (its default action), or one of its buttons.
            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(&self, _center: &UNUserNotificationCenter, response: &UNNotificationResponse, handler: &block2::DynBlock<dyn Fn()>) {
                let id = response.notification().request().identifier().to_string();
                let action = response.actionIdentifier();
                // SAFETY: the framework's constant strings, there for as long as the framework is loaded.
                let (default, dismiss) = unsafe { (UNNotificationDefaultActionIdentifier, UNNotificationDismissActionIdentifier) };
                if *action == *dismiss {
                    // (only sent for categories that ask for it: none do)
                } else if *action == *default {
                    super::clicked(self.ivars(), &id);
                } else if let Some(typed) = response.downcast_ref::<UNTextInputNotificationResponse>() {
                    super::replied(self.ivars(), &id, &typed.userText().to_string());
                } else {
                    super::acted(self.ivars(), &id, &action.to_string());
                }
                handler.call(());
            }

            /// A notification arriving while the app is in front: shown anyway, as Electron's are.
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                notification: &UNNotification,
                handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                // (one in quiet hours: only listed)
                let quiet = passive_known() && notification.request().content().interruptionLevel() == UNNotificationInterruptionLevel::Passive;
                handler.call((if quiet {
                    UNNotificationPresentationOptions::List
                } else {
                    UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List | UNNotificationPresentationOptions::Sound
                },));
            }
        }
    );

    impl Delegate {
        fn new(app: AppHandle) -> Retained<Self> {
            let this = Self::alloc().set_ivars(app);
            // SAFETY: NSObject's init on a freshly allocated object.
            unsafe { msg_send![super(this), init] }
        }
    }

    /// Whether this macOS has interruption levels (12 and later): quiet notifications are passive there.
    fn passive_known() -> bool {
        let content = UNMutableNotificationContent::new();
        content.respondsToSelector(sel!(setInterruptionLevel:))
    }

    /// The center, only in an app bundle (the framework throws without a bundle identifier).
    fn center() -> Option<Retained<UNUserNotificationCenter>> {
        NSBundle::mainBundle().bundleIdentifier()?;
        Some(UNUserNotificationCenter::currentNotificationCenter())
    }

    /// The buttons again, in the language now.
    pub fn relabel() {
        if let Some(center) = center() {
            center.setNotificationCategories(&categories());
        }
    }

    /// The delegate must live as long as the app (the center holds it weakly).
    static DELEGATE: OnceLock<usize> = OnceLock::new();

    /// Asks once for permission (macOS shows its own prompt the first time) and listens for clicks.
    pub fn setup(app: &AppHandle) {
        let Some(center) = center() else {
            eprintln!("[spike] notifications: not in an app bundle, so none are shown (run the spike as an .app)");
            return;
        };
        let delegate = Delegate::new(app.clone());
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        center.setNotificationCategories(&categories());
        let _ = DELEGATE.set(Retained::into_raw(delegate) as usize); // kept for good
        let done = RcBlock::new(|granted: Bool, err: *mut NSError| {
            // SAFETY: the framework passes null or a valid error for the duration of the call.
            let why = unsafe { err.as_ref() }.map(|e| format!(" ({} {}: {})", e.domain(), e.code(), e.localizedDescription())).unwrap_or_default();
            eprintln!("[spike] notifications: {}{why}", if granted.as_bool() { "allowed" } else { "not allowed (System Settings > Notifications)" });
        });
        center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &done);
        if cfg!(debug_assertions) {
            // what macOS has for the app: status 0 not asked, 1 denied, 2 allowed, 3 provisional; style 0 none, 1 banners, 2 alerts
            let seen = RcBlock::new(|s: NonNull<UNNotificationSettings>| {
                // SAFETY: the framework passes valid settings for the duration of the call.
                let s = unsafe { s.as_ref() };
                eprintln!(
                    "[spike] notification settings: status {}, style {}, alerts {}, centre {}, bundle {:?}",
                    s.authorizationStatus().0, s.alertStyle().0, s.alertSetting().0, s.notificationCenterSetting().0,
                    NSBundle::mainBundle().bundleIdentifier().map(|b| b.to_string())
                );
            });
            center.getNotificationSettingsWithCompletionHandler(&seen);
        }
    }

    pub fn show_note(n: &Note) {
        let Some(center) = center() else { return };
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(n.title));
        if !n.subtitle.is_empty() {
            content.setSubtitle(&NSString::from_str(n.subtitle));
        }
        content.setBody(&NSString::from_str(n.body));
        if n.quiet {
            // quiet hours: in Notification Centre, without a banner or a sound (before macOS 12: without a sound)
            if passive_known() {
                content.setInterruptionLevel(UNNotificationInterruptionLevel::Passive);
            }
        } else {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
        }
        if let Some(c) = category(n.kind) {
            content.setCategoryIdentifier(&NSString::from_str(c));
        }
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(n.id), &content, None);
        let id = n.id.to_string();
        let done = RcBlock::new(move |err: *mut NSError| {
            if !err.is_null() {
                eprintln!("[spike] notification {id} was not shown (not allowed?)");
            }
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&done));
    }

    /// Takes away the notifications of messages read since.
    pub fn withdraw(ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let Some(center) = center() else { return };
        let ids: Vec<Retained<NSString>> = ids.iter().map(|s| NSString::from_str(s)).collect();
        center.removeDeliveredNotificationsWithIdentifiers(&NSArray::from_retained_slice(&ids));
    }

    /// The ids of the notifications in Notification Centre now (for checks).
    pub fn delivered(done: impl FnOnce(Vec<String>) + Send + 'static) {
        let Some(center) = center() else { return done(vec![]) };
        let done = std::sync::Mutex::new(Some(done));
        let block = RcBlock::new(move |list: NonNull<NSArray<UNNotification>>| {
            // SAFETY: the framework passes a valid array for the duration of the call.
            let list = unsafe { list.as_ref() };
            let ids = list.iter().map(|n| n.request().identifier().to_string()).collect();
            if let Some(f) = done.lock().unwrap().take() {
                f(ids);
            }
        });
        center.getDeliveredNotificationsWithCompletionHandler(&block);
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        collections::HashMap,
        sync::{Mutex, OnceLock},
    };

    use tauri::AppHandle;

    use super::{buttons, tr, Kind, Note};

    static APP: OnceLock<AppHandle> = OnceLock::new();
    /// What is on screen: the message's id → the notification service's id for it.
    static SHOWN: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    fn shown() -> std::sync::MutexGuard<'static, HashMap<String, u32>> {
        SHOWN.get_or_init(Default::default).lock().unwrap()
    }

    pub fn setup(app: &AppHandle) {
        let _ = APP.set(app.clone());
    }

    /// Shows it and, on a thread of its own, waits for its click or a button (or for it to go). In quiet hours, not at
    /// all: the notification services have no way to only list one.
    pub fn show_note(n: &Note) {
        let Some(app) = APP.get().cloned() else { return };
        if n.quiet {
            return;
        }
        let (id, title, kind) = (n.id.to_string(), n.title.to_string(), n.kind);
        let body = super::linux_body(n.body, n.subtitle);
        std::thread::spawn(move || {
            let mut note = notify_rust::Notification::new();
            note.appname(crate::APP_NAME)
                .summary(&title)
                .body(&body)
                .hint(notify_rust::Hint::DesktopEntry("Brevduva".into()))
                .action("default", tr("Open"));
            match kind {
                Kind::Reminder { .. } => note.icon("appointment-soon").hint(notify_rust::Hint::Category("x-brevduva.reminder".into())),
                _ => note.icon("mail-unread").hint(notify_rust::Hint::Category("email.arrived".into())),
            };
            for (action, label) in buttons(kind) {
                note.action(action, label);
            }
            match note.show() {
                Ok(handle) => {
                    shown().insert(id.clone(), handle.id());
                    handle.wait_for_action(|action| match action {
                        "default" => super::clicked(&app, &id),
                        "__closed" => {}
                        a => super::acted(&app, &id, a),
                    });
                    shown().remove(&id);
                }
                Err(e) => eprintln!("[spike] notification {id} was not shown: {e}"),
            }
        });
    }

    /// Takes away the notifications of messages read since.
    pub fn withdraw(ids: &[String]) {
        let gone: Vec<u32> = {
            let shown = shown();
            ids.iter().filter_map(|i| shown.get(i).copied()).collect()
        };
        if gone.is_empty() {
            return;
        }
        let Ok(bus) = zbus::blocking::Connection::session() else { return };
        for n in gone {
            let _ = bus.call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "CloseNotification",
                &(n,),
            );
        }
    }

    /// The ids of the notifications on screen now (for checks).
    pub fn delivered(done: impl FnOnce(Vec<String>) + Send + 'static) {
        done(shown().keys().cloned().collect())
    }
}

#[cfg(windows)]
mod win {
    use std::collections::VecDeque;
    use std::sync::{Mutex, OnceLock};

    use tauri::AppHandle;
    use windows::{
        core::{IInspectable, Interface, Ref, HSTRING},
        Data::Xml::Dom::XmlDocument,
        Foundation::{IPropertyValue, TypedEventHandler},
        UI::Notifications::{ToastActivatedEventArgs, ToastNotification, ToastNotificationManager},
    };

    use super::{buttons, tr, Kind, Note};

    static APP: OnceLock<AppHandle> = OnceLock::new();
    /// What was shown, for checks.
    static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    /// New-mail toasts shown by this run, kept so their Send (a reply typed into the toast) reaches the app: Windows
    /// tells only the copy that holds the toast. One no longer held (after a restart, or the oldest let go) may reach the
    /// app as brevduva:send/<id>, which opens the composer (main.rs); the toast's Reply opens it too.
    static HELD: Mutex<VecDeque<(String, ToastNotification)>> = Mutex::new(VecDeque::new());
    /// At most this many held: beyond, the oldest is let go.
    const KEEP: usize = 50;
    /// The text field's id in a toast.
    const FIELD: &str = "reply";
    const GROUP: &str = "mail";
    /// PowerShell's, for a build run from the repository, which has no app ID registered
    const POWERSHELL: &str = "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";

    pub fn setup(app: &AppHandle) {
        let _ = APP.set(app.clone());
    }

    fn app_id(app: &AppHandle) -> String {
        if crate::bundled(app).is_some() { app.config().identifier.clone() } else { POWERSHELL.to_string() }
    }

    fn xml(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
    }

    /// The toast's tag (at most 64 characters): the message's id, or a hash of a longer one.
    fn tag(id: &str) -> String {
        if id.len() <= 64 {
            return id.to_string();
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut h);
        format!("{:016x}", h.finish())
    }

    /// A brevduva: link with the id in it, and the proof for a background button (see `super::asked`).
    fn link(what: &str, id: &str) -> String {
        super::link(super::link_key(), what, id)
    }

    pub fn show_note(n: &Note) {
        let Some(app) = APP.get() else { return };
        let (id, title, subtitle, body) = (n.id, n.title, n.subtitle, n.body);
        // a click: the message, the event; a summary just brings the window up
        let click = if id.starts_with("more-") || id.starts_with("missed-") { "brevduva:show".to_string() } else { link("message", id) };
        let account = if subtitle.is_empty() { String::new() } else { format!(r#"<text placement="attribution">{}</text>"#, xml(subtitle)) };
        // new mail: a text field to reply in, with Send (handled by this run, below), above the buttons
        let mail = matches!(n.kind, Kind::Mail { .. });
        let field = if mail {
            format!(
                r#"<input id="{FIELD}" type="text" placeHolderContent="{}"/><action content="{}" hint-inputId="{FIELD}" activationType="foreground" arguments="{}"/>"#,
                xml(tr("Reply")),
                xml(tr("Send")),
                xml(&link("send", id))
            )
        } else {
            String::new()
        };
        let actions: String = buttons(n.kind)
            .into_iter()
            .map(|(action, label)| format!(r#"<action content="{}" activationType="protocol" arguments="{}"/>"#, xml(label), xml(&link(action, id))))
            .collect();
        let actions = if actions.is_empty() && field.is_empty() { String::new() } else { format!("<actions>{field}{actions}</actions>") };
        // quiet hours: no sound, and (SuppressPopup) no banner
        let audio = if n.quiet { r#"<audio silent="true"/>"# } else { "" };
        let toast = format!(
            r#"<toast activationType="protocol" launch="{}"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text>{account}</binding></visual>{actions}{audio}</toast>"#,
            xml(&click), xml(title), xml(body)
        );
        let shown = (|| -> windows::core::Result<()> {
            let doc = XmlDocument::new()?;
            doc.LoadXml(&HSTRING::from(toast))?;
            let note = ToastNotification::CreateToastNotification(&doc)?;
            note.SetTag(&HSTRING::from(tag(id)))?;
            note.SetGroup(&HSTRING::from(GROUP))?;
            if n.quiet {
                note.SetSuppressPopup(true)?;
            }
            if mail {
                let (app, message) = (app.clone(), id.to_string());
                note.Activated(&TypedEventHandler::new(move |_: Ref<ToastNotification>, args: Ref<IInspectable>| {
                    if let Some(text) = args.as_ref().and_then(typed) {
                        super::replied(&app, &message, &text);
                    }
                    Ok(())
                }))?;
                let mut held = HELD.lock().unwrap();
                held.retain(|(h, _)| h != id);
                while held.len() >= KEEP {
                    held.pop_front();
                }
                held.push_back((id.to_string(), note.clone()));
            }
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id(app)))?.Show(&note)
        })();
        match shown {
            Ok(()) => SHOWN.lock().unwrap().push(id.to_string()),
            Err(e) => eprintln!("[spike] notification {id} was not shown: {e}"),
        }
    }

    /// What was typed into a toast whose Send was pressed; `None` for anything else (only Send is handled here: the
    /// rest are brevduva: links). Text that can't be read comes as "", which opens the composer instead of losing the
    /// reply without a word.
    fn typed(args: &IInspectable) -> Option<String> {
        let args: ToastActivatedEventArgs = args.cast().ok()?;
        if !args.Arguments().ok()?.to_string().starts_with("brevduva:send/") {
            return None;
        }
        let text = (|| -> windows::core::Result<String> {
            let value = args.UserInput()?.Lookup(&HSTRING::from(FIELD))?;
            Ok(value.cast::<IPropertyValue>()?.GetString()?.to_string())
        })();
        Some(text.unwrap_or_default())
    }

    /// Takes away the notifications of messages read since.
    pub fn withdraw(ids: &[String]) {
        HELD.lock().unwrap().retain(|(h, _)| !ids.contains(h));
        let Some(app) = APP.get() else { return };
        let Ok(history) = ToastNotificationManager::History() else { return };
        let (group, app_id) = (HSTRING::from(GROUP), HSTRING::from(app_id(app)));
        for id in ids {
            let _ = history.RemoveGroupedTagWithId(&HSTRING::from(tag(id)), &group, &app_id);
            SHOWN.lock().unwrap().retain(|s| s != id);
        }
    }

    pub fn delivered(done: impl FnOnce(Vec<String>) + Send + 'static) {
        done(SHOWN.lock().unwrap().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(link: &str) -> (String, Option<String>) {
        let u = tauri::Url::parse(link).unwrap();
        (u.path().to_string(), u.query().map(str::to_string))
    }

    /// Only the last reminders are remembered for their buttons, however many are shown.
    #[test]
    fn reminders_shown_long_ago_are_forgotten() {
        let mut reminders = HashMap::new();
        for n in 1..=250u64 {
            reminders.insert(format!("r-1700000000000-{n}"), json!({ "n": n }));
            keep_recent(&mut reminders, n);
        }
        assert_eq!(reminders.len(), REMINDERS_KEPT as usize);
        assert!(reminders.contains_key("r-1700000000000-250") && reminders.contains_key("r-1700000000000-151"));
        assert!(!reminders.contains_key("r-1700000000000-150"));
    }

    #[test]
    fn a_toasts_own_background_buttons_still_act() {
        let key = [3u8; 32];
        for action in ["archive", "read", "snooze"] {
            let (path, query) = parts(&link(&key, action, "42"));
            assert_eq!(asked(&key, &path, query.as_deref()), Asked::Background(action, "42".into()));
        }
        let (path, query) = parts(&link(&key, "archive", "a:b/c"));
        assert_eq!(asked(&key, &path, query.as_deref()), Asked::Background("archive", "a:b/c".into()));
    }

    #[test]
    fn a_link_from_elsewhere_only_opens_the_message() {
        let key = [3u8; 32];
        assert_eq!(asked(&key, "archive/42", None), Asked::Click("42".into()));
        assert_eq!(asked(&key, "read/42", Some("k=00000000000000000000000000000000")), Asked::Click("42".into()));
        // the proof is for one message and one button only
        let (_, query) = parts(&link(&key, "read", "41"));
        assert_eq!(asked(&key, "read/42", query.as_deref()), Asked::Click("42".into()));
        assert_eq!(asked(&key, "archive/41", query.as_deref()), Asked::Click("41".into()));
        // and for this install only
        assert_eq!(asked(&[4u8; 32], "read/41", query.as_deref()), Asked::Click("41".into()));
        // the rest as before
        assert_eq!(asked(&key, "message/42", None), Asked::Click("42".into()));
        assert_eq!(asked(&key, "reply/42", None), Asked::Open("reply", "42".into()));
        assert_eq!(asked(&key, "send/42", None), Asked::Open("reply", "42".into()));
        assert_eq!(asked(&key, "show", None), Asked::Show);
    }

    #[test]
    fn the_proof_is_hmac_sha256() {
        // as Python's hmac.new(bytes([3] * 32), b"read/42", "sha256").hexdigest()[:32]
        assert_eq!(proof(&[3u8; 32], "read", "42"), "085503a651d1b5c71baba444df2dc9ce");
        assert_ne!(proof(&[3u8; 32], "read", "42"), proof(&[3u8; 32], "read", "43"));
    }

    #[test]
    fn a_linux_body_is_text_not_markup() {
        assert_eq!(linux_body("<a href=\"https://x\">Pay</a> & <b>now</b>", ""), "&lt;a href=\"https://x\"&gt;Pay&lt;/a&gt; &amp; &lt;b&gt;now&lt;/b&gt;");
        assert_eq!(linux_body("Hi", "Work <me>"), "Hi\nWork &lt;me&gt;");
    }
}
