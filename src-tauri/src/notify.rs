//! Notifications for new mail, as refresh() in src/main.ts: the service says which messages to announce (and which of
//! the ones shown have been read since), at most five are shown and the rest summed up, and a click opens the message.
//!
//! macOS: UNUserNotificationCenter, which reports clicks. It works only in an app bundle (the binary on its own has no
//! bundle identifier, and the framework then throws instead of failing): run the spike as an .app (see
//! docs/webview-spike.md).
//! Linux: the desktop's notification service (notify-rust), with a default action for the click.
//! Windows: toasts that open a brevduva:message/<id> link when clicked (the installer registers the scheme): Windows starts
//! the app with it, and the copy already running gets it (single instance), also from the notification centre after a
//! restart. A toast's own click event only fires while the app still holds the toast. They go under the app's ID, which
//! the installer's Start menu shortcut registers, tagged with the message's id so they can be withdrawn.

use serde_json::Value;
use tauri::AppHandle;

/// One new message to announce, as the service sends it.
struct NewMail {
    id: String,
    subject: String,
    from: String,
    account: String,
}

/// Asks the service what to announce and withdraws what has been read; called with each reading of the unread count.
pub async fn check(app: &AppHandle, client: &reqwest::Client, origin: &str, token: &str) {
    let got = async {
        let r = client
            .post(format!("{origin}/api/desktop/notifications"))
            .header("x-brevduva-desktop", token)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        serde_json::from_slice::<Value>(&r.bytes().await.ok()?).ok()
    }
    .await;
    let Some(n) = got else { return };
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let fresh: Vec<NewMail> = n["new"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|m| m["id"].is_string())
                .map(|m| NewMail { id: text(&m["id"]), subject: text(&m["subject"]), from: text(&m["from"]), account: text(&m["account"]) })
                .collect()
        })
        .unwrap_or_default();
    let done: Vec<String> = n["done"].as_array().map(|a| a.iter().map(text).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
    if !fresh.is_empty() || !done.is_empty() {
        eprintln!("[spike] new mail: {} to announce, {} read since", fresh.len(), done.len());
    }
    withdraw(&done);
    for m in fresh.iter().take(5) {
        show(&m.id, if m.from.is_empty() { "New mail" } else { &m.from }, &m.account, if m.subject.is_empty() { "(no subject)" } else { &m.subject });
    }
    if fresh.len() > 5 {
        let id = format!("more-{}", chrono::Utc::now().timestamp_millis());
        show(&id, "New mail", "", &format!("{} more new messages", fresh.len() - 5));
    }
    let _ = app;
}

/// A click on a notification: its message opens (a summary just brings the window up).
pub(crate) fn clicked(app: &AppHandle, id: &str) {
    eprintln!("[spike] notification clicked: {id}");
    // the updater's own notification is macOS only (updater.rs)
    #[cfg(target_os = "macos")]
    if id == crate::updater::NOTIFICATION {
        crate::updater::clicked(app);
        return;
    }
    if id.starts_with("more-") || id.is_empty() {
        crate::show(app);
    } else {
        crate::navigate(app, serde_json::json!({ "message": id }));
    }
}

#[cfg(target_os = "macos")]
pub use mac::{delivered, setup, show, withdraw};

#[cfg(target_os = "linux")]
pub use linux::{delivered, setup, show, withdraw};
#[cfg(windows)]
pub use win::{delivered, setup, show, withdraw};

#[cfg(target_os = "macos")]
mod mac {
    use std::{ptr::NonNull, sync::OnceLock};

    use block2::RcBlock;
    use objc2::{define_class, msg_send, rc::Retained, runtime::{Bool, ProtocolObject}, AllocAnyThread, DefinedClass};
    use objc2_foundation::{NSArray, NSBundle, NSError, NSObject, NSObjectProtocol, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationPresentationOptions, UNNotificationRequest,
        UNNotificationResponse, UNNotificationSettings, UNNotificationSound, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
    };
    use tauri::AppHandle;

    define_class!(
        // SAFETY: NSObject has no subclassing requirements, and the delegate keeps no Objective-C state of its own.
        #[unsafe(super(NSObject))]
        #[name = "BrevduvaSpikeNotificationDelegate"]
        #[ivars = AppHandle]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            /// A click on a notification (or on its default action).
            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(&self, _center: &UNUserNotificationCenter, response: &UNNotificationResponse, handler: &block2::DynBlock<dyn Fn()>) {
                let id = response.notification().request().identifier().to_string();
                super::clicked(self.ivars(), &id);
                handler.call(());
            }

            /// A notification arriving while the app is in front: shown anyway, as Electron's are.
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _notification: &UNNotification,
                handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                handler.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List | UNNotificationPresentationOptions::Sound,));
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

    /// The center, only in an app bundle (the framework throws without a bundle identifier).
    fn center() -> Option<Retained<UNUserNotificationCenter>> {
        NSBundle::mainBundle().bundleIdentifier()?;
        Some(UNUserNotificationCenter::currentNotificationCenter())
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

    pub fn show(id: &str, title: &str, subtitle: &str, body: &str) {
        let Some(center) = center() else { return };
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        if !subtitle.is_empty() {
            content.setSubtitle(&NSString::from_str(subtitle));
        }
        content.setBody(&NSString::from_str(body));
        content.setSound(Some(&UNNotificationSound::defaultSound()));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(id), &content, None);
        let id = id.to_string();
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

    static APP: OnceLock<AppHandle> = OnceLock::new();
    /// What is on screen: the message's id → the notification service's id for it.
    static SHOWN: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    fn shown() -> std::sync::MutexGuard<'static, HashMap<String, u32>> {
        SHOWN.get_or_init(Default::default).lock().unwrap()
    }

    pub fn setup(app: &AppHandle) {
        let _ = APP.set(app.clone());
    }

    /// Shows it and, on a thread of its own, waits for its click (or for it to go).
    pub fn show(id: &str, title: &str, subtitle: &str, body: &str) {
        let Some(app) = APP.get().cloned() else { return };
        let (id, title) = (id.to_string(), title.to_string());
        // the account under the subject, as there is no subtitle
        let body = if subtitle.is_empty() { body.to_string() } else { format!("{body}\n{subtitle}") };
        std::thread::spawn(move || {
            let shown_now = notify_rust::Notification::new()
                .appname(crate::APP_NAME)
                .summary(&title)
                .body(&body)
                .icon("mail-unread")
                .hint(notify_rust::Hint::DesktopEntry("Brevduva".into()))
                .hint(notify_rust::Hint::Category("email.arrived".into()))
                .action("default", "Open")
                .show();
            match shown_now {
                Ok(handle) => {
                    shown().insert(id.clone(), handle.id());
                    handle.wait_for_action(|action| {
                        if action == "default" {
                            super::clicked(&app, &id);
                        }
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
    use std::sync::{Mutex, OnceLock};

    use tauri::AppHandle;
    use windows::{
        core::HSTRING,
        Data::Xml::Dom::XmlDocument,
        UI::Notifications::{ToastNotification, ToastNotificationManager},
    };

    static APP: OnceLock<AppHandle> = OnceLock::new();
    /// What was shown, for checks.
    static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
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

    pub fn show(id: &str, title: &str, subtitle: &str, body: &str) {
        let Some(app) = APP.get() else { return };
        let link = if id.starts_with("more-") {
            "brevduva:show".to_string()
        } else {
            let enc: String = id.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
            format!("brevduva:message/{enc}")
        };
        let account = if subtitle.is_empty() { String::new() } else { format!(r#"<text placement="attribution">{}</text>"#, xml(subtitle)) };
        let toast = format!(
            r#"<toast activationType="protocol" launch="{}"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text>{account}</binding></visual></toast>"#,
            xml(&link), xml(title), xml(body)
        );
        let shown = (|| -> windows::core::Result<()> {
            let doc = XmlDocument::new()?;
            doc.LoadXml(&HSTRING::from(toast))?;
            let note = ToastNotification::CreateToastNotification(&doc)?;
            note.SetTag(&HSTRING::from(tag(id)))?;
            note.SetGroup(&HSTRING::from(GROUP))?;
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id(app)))?.Show(&note)
        })();
        match shown {
            Ok(()) => SHOWN.lock().unwrap().push(id.to_string()),
            Err(e) => eprintln!("[spike] notification {id} was not shown: {e}"),
        }
    }

    /// Takes away the notifications of messages read since.
    pub fn withdraw(ids: &[String]) {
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
