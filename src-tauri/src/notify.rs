//! Notifications for new mail, as refresh() in src/main.ts: the service says which messages to announce (and which of
//! the ones shown have been read since), at most five are shown and the rest summed up, and a click opens the message.
//!
//! macOS: UNUserNotificationCenter, which reports clicks. It works only in an app bundle (the binary on its own has no
//! bundle identifier, and the framework then throws instead of failing): run the spike as an .app (see
//! docs/webview-spike.md). Windows and Linux come in Phase 1 (toasts with an activation handler, notify-rust with actions).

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
            .header("x-ncmail-desktop", token)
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

/// A click on a notification: its message opens (a summary just brings the window up). macOS so far: Windows and Linux
/// notifications don't report clicks yet (a Phase 1 item).
#[cfg(target_os = "macos")]
fn clicked(app: &AppHandle, id: &str) {
    eprintln!("[spike] notification clicked: {id}");
    if id == crate::updater::NOTIFICATION {
        crate::updater::clicked(app);
    } else if id.starts_with("more-") || id.is_empty() {
        crate::show(app);
    } else {
        crate::navigate(app, serde_json::json!({ "message": id }));
    }
}

#[cfg(target_os = "macos")]
pub use mac::{delivered, setup, show, withdraw};

#[cfg(not(target_os = "macos"))]
pub fn setup(_app: &AppHandle) {}
#[cfg(not(target_os = "macos"))]
pub fn show(_id: &str, _title: &str, _subtitle: &str, _body: &str) {}
#[cfg(not(target_os = "macos"))]
pub fn withdraw(_ids: &[String]) {}
#[cfg(not(target_os = "macos"))]
pub fn delivered(_done: impl FnOnce(Vec<String>) + Send + 'static) {}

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
