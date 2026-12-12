//! Mail in Spotlight (macOS), when the person switches it on in Settings (off by default). The core says what to hand
//! over and what to take back (core/src/spotlight.rs); this does it with Core Spotlight, after a sync (the core's
//! events), when the switch changes or an account goes, and every few minutes. A result opened in Spotlight comes back
//! as a user activity, which opens that message (as a notification's click does).
//!
//! Core Spotlight is reached through the Objective-C runtime (objc2's `msg_send!`), so no crate beyond what the app
//! already uses is needed; the framework is linked here. Other systems have no such index: nothing runs there, and
//! Settings hides the switch (the core says it isn't available).

use tauri::AppHandle;

/// Ready for results opened in Spotlight (the main thread, once the app's delegate is there).
pub fn setup(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    mac::setup(app);
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// Keeps Spotlight in step with the mail, once the core runs.
pub fn start(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { mac::run(app).await });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// A message's identifier in Spotlight, and back.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn item_id(message: &str) -> String {
    format!("message:{message}")
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn message_of(item: &str) -> Option<&str> {
    item.strip_prefix("message:").filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::CString;
    use std::sync::OnceLock;
    use std::time::Duration;

    use block2::RcBlock;
    use brevduva_core::Core;
    use brevduva_core::spotlight::{BATCH, SpotlightBatch, SpotlightItem};
    use objc2::encode::Encode;
    use objc2::rc::{Allocated, Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::{msg_send, sel};
    use objc2_foundation::{NSArray, NSError, NSString};
    use serde_json::json;
    use tauri::AppHandle;

    #[link(name = "CoreSpotlight", kind = "framework")]
    extern "C" {
        static CSSearchableItemActionType: &'static NSString;
        static CSSearchableItemActivityIdentifier: &'static NSString;
    }

    static APP: OnceLock<AppHandle> = OnceLock::new();

    /// Teaches the app's delegate (tao's) `application:continueUserActivity:restorationHandler:`, which AppKit calls
    /// for a Spotlight result of this app.
    pub fn setup(app: &AppHandle) {
        let _ = APP.set(app.clone());
        unsafe {
            let Some(ns_app_class) = AnyClass::get(c"NSApplication") else { return };
            let ns_app: Option<Retained<AnyObject>> = msg_send![ns_app_class, sharedApplication];
            let Some(ns_app) = ns_app else { return };
            let delegate: Option<Retained<AnyObject>> = msg_send![&*ns_app, delegate];
            let Some(delegate) = delegate else {
                crate::log("spotlight: the app has no delegate; results open the app only");
                return;
            };
            let class = delegate.class() as *const AnyClass as *mut AnyClass;
            let types = CString::new(format!("{}@:@@@?", Bool::ENCODING)).unwrap_or_default();
            type Continue = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut AnyObject) -> Bool;
            let imp: Imp = std::mem::transmute::<Continue, Imp>(continue_activity);
            let added = objc2::ffi::class_addMethod(class, sel!(application:continueUserActivity:restorationHandler:), imp, types.as_ptr());
            if !added.as_bool() {
                crate::log("spotlight: the app's delegate already continues activities; Spotlight results may not open their message");
            }
        }
    }

    unsafe extern "C-unwind" fn continue_activity(_this: *mut AnyObject, _cmd: Sel, _app: *mut AnyObject, activity: *mut AnyObject, _handler: *mut AnyObject) -> Bool {
        unsafe {
            let Some(activity) = activity.as_ref() else { return Bool::NO };
            let kind: Option<Retained<NSString>> = msg_send![activity, activityType];
            if kind.map(|k| k.to_string()) != Some(CSSearchableItemActionType.to_string()) {
                return Bool::NO;
            }
            let info: Option<Retained<AnyObject>> = msg_send![activity, userInfo];
            let Some(info) = info else { return Bool::NO };
            let key: &NSString = CSSearchableItemActivityIdentifier;
            let id: Option<Retained<AnyObject>> = msg_send![&*info, objectForKey: key];
            let Some(id) = id.and_then(|id| id.downcast::<NSString>().ok()) else { return Bool::NO };
            let id = id.to_string();
            match (super::message_of(&id), APP.get()) {
                (Some(message), Some(app)) => {
                    crate::navigate(app, json!({ "message": message }));
                    Bool::YES
                }
                _ => Bool::NO,
            }
        }
    }

    /// Batches until there is nothing to do, then waits for a sync, the switch, or a few minutes.
    pub async fn run(app: AppHandle) {
        let Some(adapter) = crate::service::adapter(&app) else { return };
        let core = adapter.core().clone();
        let mut events = core.events();
        loop {
            catch_up(&core).await;
            tokio::select! {
                r = events.recv() => {
                    if matches!(r, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                        return;
                    }
                }
                _ = core.spotlight_wake().notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(300)) => {}
            }
            // a sync is often several events in a row: one round for them all
            tokio::time::sleep(Duration::from_secs(2)).await;
            while events.try_recv().is_ok() {}
        }
    }

    async fn catch_up(core: &Core) {
        // at most 100 batches (20,000 messages) at a time; the rest after the next wake
        for _ in 0..100 {
            let batch = match core.spotlight_batch(BATCH).await {
                Ok(b) if !b.is_empty() => b,
                Ok(_) => return,
                Err(e) => return crate::log(&format!("spotlight: {e}")),
            };
            let (wipe, added, removed) = (batch.wipe, batch.add.iter().map(|i| i.id.clone()).collect::<Vec<_>>(), batch.remove.clone());
            match tokio::task::spawn_blocking(move || apply(&batch)).await {
                Ok(Ok(())) => {
                    if let Err(e) = core.spotlight_done(wipe, added, removed).await {
                        return crate::log(&format!("spotlight: {e}"));
                    }
                }
                Ok(Err(e)) => return crate::log(&format!("spotlight: {e}")),
                Err(e) => return crate::log(&format!("spotlight: {e}")),
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// One batch, done in Spotlight; each step waits for Spotlight to say it is done.
    pub(super) fn apply(b: &SpotlightBatch) -> Result<(), String> {
        autoreleasepool(|_| unsafe {
            let class = AnyClass::get(c"CSSearchableIndex").ok_or("Core Spotlight is not available")?;
            let index: Option<Retained<AnyObject>> = msg_send![class, defaultSearchableIndex];
            let index = index.ok_or("no Spotlight index")?;
            if b.wipe {
                wait(|done| {
                    let _: () = msg_send![&*index, deleteAllSearchableItemsWithCompletionHandler: done];
                })?;
            }
            if !b.remove.is_empty() {
                let ids: Vec<Retained<NSString>> = b.remove.iter().map(|id| NSString::from_str(&super::item_id(id))).collect();
                let ids = NSArray::from_retained_slice(&ids);
                wait(|done| {
                    let _: () = msg_send![&*index, deleteSearchableItemsWithIdentifiers: &*ids, completionHandler: done];
                })?;
            }
            if !b.add.is_empty() {
                let items = b.add.iter().map(|i| item(i)).collect::<Result<Vec<_>, _>>()?;
                let items = NSArray::from_retained_slice(&items);
                wait(|done| {
                    let _: () = msg_send![&*index, indexSearchableItems: &*items, completionHandler: done];
                })?;
            }
            Ok(())
        })
    }

    /// Calls `f` with a completion handler and waits (up to a minute) for it.
    fn wait(f: impl FnOnce(&block2::Block<dyn Fn(*mut NSError)>)) -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
        let done = RcBlock::new(move |err: *mut NSError| {
            let why = unsafe { err.as_ref() }.map(|e| e.localizedDescription().to_string());
            let _ = tx.send(why);
        });
        f(&done);
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(None) => Ok(()),
            Ok(Some(why)) => Err(why),
            Err(_) => Err("Spotlight did not answer".into()),
        }
    }

    /// A message as a searchable item: its subject, its sender, the start of its text and its date; kept until taken
    /// back (an item expires after a month unless told otherwise).
    pub(super) unsafe fn item(i: &SpotlightItem) -> Result<Retained<AnyObject>, String> {
        unsafe {
            let set_class = AnyClass::get(c"CSSearchableItemAttributeSet").ok_or("Core Spotlight is not available")?;
            let item_class = AnyClass::get(c"CSSearchableItem").ok_or("Core Spotlight is not available")?;
            let date_class = AnyClass::get(c"NSDate").ok_or("no NSDate")?;
            let kind = NSString::from_str("public.email-message");
            let set: Allocated<AnyObject> = msg_send![set_class, alloc];
            let set: Option<Retained<AnyObject>> = msg_send![set, initWithItemContentType: &*kind];
            let set = set.ok_or("could not make an attribute set")?;
            let subject = if i.subject.trim().is_empty() { "(no subject)" } else { i.subject.as_str() };
            let subject = NSString::from_str(subject);
            let _: () = msg_send![&*set, setTitle: &*subject];
            let _: () = msg_send![&*set, setDisplayName: &*subject];
            if !i.snippet.is_empty() {
                let snippet = NSString::from_str(&i.snippet);
                let _: () = msg_send![&*set, setContentDescription: &*snippet];
            }
            let who = if i.from_name.is_empty() { &i.from_addr } else { &i.from_name };
            if !who.is_empty() {
                let names = NSArray::from_retained_slice(&[NSString::from_str(who)]);
                let _: () = msg_send![&*set, setAuthorNames: &*names];
            }
            if !i.from_addr.is_empty() {
                let addrs = NSArray::from_retained_slice(&[NSString::from_str(&i.from_addr)]);
                let _: () = msg_send![&*set, setAuthorEmailAddresses: &*addrs];
            }
            let when: Option<Retained<AnyObject>> = msg_send![date_class, dateWithTimeIntervalSince1970: i.date as f64 / 1000.0];
            if let Some(when) = when {
                let _: () = msg_send![&*set, setContentCreationDate: &*when];
            }
            let id = NSString::from_str(&super::item_id(&i.id));
            let domain = NSString::from_str(&i.account_id);
            let item: Allocated<AnyObject> = msg_send![item_class, alloc];
            let item: Option<Retained<AnyObject>> = msg_send![item, initWithUniqueIdentifier: &*id, domainIdentifier: &*domain, attributeSet: &*set];
            let item = item.ok_or("could not make a searchable item")?;
            let never: Option<Retained<AnyObject>> = msg_send![date_class, distantFuture];
            if let Some(never) = never {
                let _: () = msg_send![&*item, setExpirationDate: &*never];
            }
            Ok(item)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_message_and_its_spotlight_item_name_each_other() {
        assert_eq!(super::item_id("42"), "message:42");
        assert_eq!(super::message_of("message:42"), Some("42"));
        assert_eq!(super::message_of("message:"), None);
        assert_eq!(super::message_of("message:4/2"), None);
        assert_eq!(super::message_of("event:1"), None);
    }

    /// The Objective-C calls match Core Spotlight's methods (debug builds check each call's types): an item is made.
    /// Nothing is handed to Spotlight.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_message_becomes_a_searchable_item() {
        let i = brevduva_core::spotlight::SpotlightItem {
            id: "7".into(),
            account_id: "a1".into(),
            subject: "Budget 2027".into(),
            from_name: "Bo".into(),
            from_addr: "bo@example.com".into(),
            snippet: "The numbers are attached.".into(),
            date: 1_796_895_000_123,
        };
        objc2::rc::autoreleasepool(|_| {
            let item = unsafe { super::mac::item(&i) }.unwrap();
            let id: Option<objc2::rc::Retained<objc2_foundation::NSString>> = unsafe { objc2::msg_send![&*item, uniqueIdentifier] };
            assert_eq!(id.unwrap().to_string(), "message:7");
        });
    }

    /// Talks to this computer's Spotlight (takes back an item that was never there): run by hand,
    /// `cargo test -p brevduva spotlight -- --ignored`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn spotlight_answers() {
        let b = brevduva_core::spotlight::SpotlightBatch { wipe: false, add: vec![], remove: vec!["0".into()] };
        let r = super::mac::apply(&b);
        eprintln!("Spotlight said: {r:?}");
    }
}
