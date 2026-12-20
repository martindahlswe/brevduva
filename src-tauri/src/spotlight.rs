//! Mail in Spotlight (macOS), when the person switches it on in Settings (off by default). The core says what to hand
//! over and what to take back (core/src/spotlight.rs); this does it with Core Spotlight, after a sync (the core's
//! events), when the switch changes or an account goes, and every few minutes. A result opened in Spotlight comes back
//! as a user activity, which opens that message (as a notification's click does).
//!
//! Core Spotlight is reached through the Objective-C runtime (objc2's `msg_send!`), so no crate beyond what the app
//! already uses is needed; the framework is linked here. Other systems have no such index: nothing runs there, and
//! Settings hides the switch (the core offers it only once the indexer here says it runs).

use tauri::AppHandle;

/// Takes results opened in Spotlight from the app's delegate: on the main thread, once the app is built (the delegate
/// is there) and before it runs.
pub fn install() {
    #[cfg(target_os = "macos")]
    mac::install();
}

/// Opens the results that came before the app was set up, and the rest as they come.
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
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    use block2::RcBlock;
    use brevduva_core::spotlight::{SpotlightBatch, SpotlightItem, BATCH};
    use brevduva_core::Core;
    use objc2::encode::Encode;
    use objc2::rc::{autoreleasepool, Allocated, Retained};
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
    /// Tao's own `application:continueUserActivity:restorationHandler:` (web links, Handoff), called for every other
    /// kind of activity.
    static TAO: OnceLock<Imp> = OnceLock::new();
    /// Results opened before the app was set up (a click that started the app): opened once it is.
    static EARLY: Mutex<Vec<String>> = Mutex::new(Vec::new());

    type Continue =
        unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut AnyObject) -> Bool;

    /// Puts this app's handling in front of the delegate's (tao's) `application:continueUserActivity:restorationHandler:`,
    /// which AppKit calls for a Spotlight result of this app. Called as soon as the app is built, before it runs, so a
    /// result that started the app is not missed; `setup` then opens what came early.
    pub fn install() {
        unsafe {
            let Some(ns_app_class) = AnyClass::get(c"NSApplication") else { return };
            let ns_app: Option<Retained<AnyObject>> = msg_send![ns_app_class, sharedApplication];
            let Some(ns_app) = ns_app else { return };
            let delegate: Option<Retained<AnyObject>> = msg_send![&*ns_app, delegate];
            let Some(delegate) = delegate else {
                crate::log("spotlight: the app has no delegate; results open the app only");
                return;
            };
            if !swap(delegate.class()) {
                crate::log("spotlight: could not take over continuing activities; Spotlight results may not open their message");
            }
        }
    }

    /// Replaces the class's implementation (keeping the old one in TAO, to pass other activities on to), or adds one
    /// where there is none. False if neither worked, or it was done before.
    pub(super) unsafe fn swap(class: &AnyClass) -> bool {
        unsafe {
            let sel = sel!(application:continueUserActivity:restorationHandler:);
            let imp: Imp = std::mem::transmute::<Continue, Imp>(continue_activity);
            match class.instance_method(sel) {
                Some(method) => {
                    if TAO.get().is_some() {
                        return false;
                    }
                    let old = method.set_implementation(imp);
                    let _ = TAO.set(old);
                    true
                }
                None => {
                    let types = CString::new(format!("{}@:@@@?", Bool::ENCODING)).unwrap_or_default();
                    let class = class as *const AnyClass as *mut AnyClass;
                    objc2::ffi::class_addMethod(class, sel, imp, types.as_ptr()).as_bool()
                }
            }
        }
    }

    /// Spotlight results that came before setup are opened now.
    pub fn setup(app: &AppHandle) {
        let _ = APP.set(app.clone());
        let early: Vec<String> = std::mem::take(&mut *EARLY.lock().unwrap_or_else(|e| e.into_inner()));
        for message in early {
            crate::navigate(app, json!({ "message": message }));
        }
    }

    /// The message a Spotlight result names, or None for any other activity.
    unsafe fn spotlight_message(activity: &AnyObject) -> Option<Option<String>> {
        unsafe {
            let kind: Option<Retained<NSString>> = msg_send![activity, activityType];
            if kind.map(|k| k.to_string()) != Some(CSSearchableItemActionType.to_string()) {
                return None;
            }
            let info: Option<Retained<AnyObject>> = msg_send![activity, userInfo];
            let Some(info) = info else { return Some(None) };
            let key: &NSString = CSSearchableItemActivityIdentifier;
            let id: Option<Retained<AnyObject>> = msg_send![&*info, objectForKey: key];
            let Some(id) = id.and_then(|id| id.downcast::<NSString>().ok()) else { return Some(None) };
            Some(super::message_of(&id.to_string()).map(str::to_string))
        }
    }

    unsafe extern "C-unwind" fn continue_activity(
        this: *mut AnyObject,
        cmd: Sel,
        app: *mut AnyObject,
        activity: *mut AnyObject,
        handler: *mut AnyObject,
    ) -> Bool {
        unsafe {
            let Some(found) = activity.as_ref() else { return Bool::NO };
            match spotlight_message(found) {
                // not Spotlight's: as tao would (a web link, say)
                None => match TAO.get() {
                    Some(&old) => std::mem::transmute::<Imp, Continue>(old)(this, cmd, app, activity, handler),
                    None => Bool::NO,
                },
                Some(None) => Bool::NO,
                Some(Some(message)) => {
                    match APP.get() {
                        Some(app) => crate::navigate(app, json!({ "message": message })),
                        None => EARLY.lock().unwrap_or_else(|e| e.into_inner()).push(message),
                    }
                    Bool::YES
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn early() -> Vec<String> {
        EARLY.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// An activity of the given type (Spotlight's when None), naming `item` as Spotlight does.
    #[cfg(test)]
    pub(super) unsafe fn activity(kind: Option<&str>, item: &str) -> Retained<AnyObject> {
        unsafe {
            let class = AnyClass::get(c"NSUserActivity").unwrap();
            let kind = kind.map(NSString::from_str);
            let kind: &NSString = kind.as_deref().unwrap_or(CSSearchableItemActionType);
            let a: Allocated<AnyObject> = msg_send![class, alloc];
            let a: Option<Retained<AnyObject>> = msg_send![a, initWithActivityType: kind];
            let a = a.unwrap();
            let dict = AnyClass::get(c"NSDictionary").unwrap();
            let item = NSString::from_str(item);
            let key: &NSString = CSSearchableItemActivityIdentifier;
            let info: Option<Retained<AnyObject>> = msg_send![dict, dictionaryWithObject: &*item, forKey: key];
            let _: () = msg_send![&*a, setUserInfo: &*info.unwrap()];
            a
        }
    }

    /// Batches until there is nothing to do, then waits for a sync, the switch, or a few minutes.
    pub async fn run(app: AppHandle) {
        let Some(adapter) = crate::service::adapter(&app) else { return };
        let core = adapter.core().clone();
        // Settings offers the switch only now (the HTTP server alone fills no search)
        core.spotlight_indexer_runs();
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
            match core.spotlight_step(BATCH, apply).await {
                Ok(true) => {}
                Ok(false) => return,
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
                let ids: Vec<Retained<NSString>> =
                    b.remove.iter().map(|id| NSString::from_str(&super::item_id(id))).collect();
                let ids = NSArray::from_retained_slice(&ids);
                wait(|done| {
                    let _: () =
                        msg_send![&*index, deleteSearchableItemsWithIdentifiers: &*ids, completionHandler: done];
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
            let subject =
                if i.subject.trim().is_empty() { crate::lang::tr("(no subject)") } else { i.subject.as_str() };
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
            let when: Option<Retained<AnyObject>> =
                msg_send![date_class, dateWithTimeIntervalSince1970: i.date as f64 / 1000.0];
            if let Some(when) = when {
                let _: () = msg_send![&*set, setContentCreationDate: &*when];
            }
            let id = NSString::from_str(&super::item_id(&i.id));
            let domain = NSString::from_str(&i.account_id);
            let item: Allocated<AnyObject> = msg_send![item_class, alloc];
            let item: Option<Retained<AnyObject>> =
                msg_send![item, initWithUniqueIdentifier: &*id, domainIdentifier: &*domain, attributeSet: &*set];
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
            let id: Option<objc2::rc::Retained<objc2_foundation::NSString>> =
                unsafe { objc2::msg_send![&*item, uniqueIdentifier] };
            assert_eq!(id.unwrap().to_string(), "message:7");
        });
    }

    /// The handler goes in front of the delegate's own (tao defines one, so adding would fail): a Spotlight result is
    /// taken (held until the app is set up, here for good), anything else goes on to the old one.
    #[cfg(target_os = "macos")]
    #[test]
    fn continuing_an_activity_is_taken_over_and_passed_on() {
        use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
        use objc2::{msg_send, sel};
        use std::sync::atomic::{AtomicUsize, Ordering};
        static OLD_CALLS: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C-unwind" fn old(
            _: *mut AnyObject,
            _: Sel,
            _: *mut AnyObject,
            _: *mut AnyObject,
            _: *mut AnyObject,
        ) -> Bool {
            OLD_CALLS.fetch_add(1, Ordering::SeqCst);
            Bool::YES
        }
        objc2::rc::autoreleasepool(|_| unsafe {
            // a delegate class that already continues activities, as tao's does
            let superclass = AnyClass::get(c"NSObject").unwrap();
            let class = objc2::ffi::objc_allocateClassPair(superclass, c"BrevduvaTestDelegate".as_ptr(), 0);
            assert!(!class.is_null());
            type F = unsafe extern "C-unwind" fn(
                *mut AnyObject,
                Sel,
                *mut AnyObject,
                *mut AnyObject,
                *mut AnyObject,
            ) -> Bool;
            let imp = std::mem::transmute::<F, objc2::runtime::Imp>(old);
            let types = std::ffi::CString::new(format!("{}@:@@@", <Bool as objc2::encode::Encode>::ENCODING)).unwrap();
            assert!(objc2::ffi::class_addMethod(
                class,
                sel!(application:continueUserActivity:restorationHandler:),
                imp,
                types.as_ptr()
            )
            .as_bool());
            objc2::ffi::objc_registerClassPair(class);
            let class = &*class;

            assert!(super::mac::swap(class));
            let delegate: objc2::rc::Retained<AnyObject> = msg_send![class, new];
            let none = std::ptr::null_mut::<AnyObject>();

            let web = super::mac::activity(Some("NSUserActivityTypeBrowsingWeb"), "message:1");
            let r: Bool =
                msg_send![&*delegate, application: none, continueUserActivity: &*web, restorationHandler: none];
            assert!(r.as_bool());
            assert_eq!(OLD_CALLS.load(Ordering::SeqCst), 1, "another kind of activity goes on to the old handler");
            assert!(super::mac::early().is_empty());

            let found = super::mac::activity(None, "message:42");
            let r: Bool =
                msg_send![&*delegate, application: none, continueUserActivity: &*found, restorationHandler: none];
            assert!(r.as_bool());
            assert_eq!(OLD_CALLS.load(Ordering::SeqCst), 1, "a Spotlight result is not passed on");
            assert_eq!(super::mac::early(), vec!["42".to_string()], "held until the app is set up");

            let stray = super::mac::activity(None, "event:1");
            let r: Bool =
                msg_send![&*delegate, application: none, continueUserActivity: &*stray, restorationHandler: none];
            assert!(!r.as_bool());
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
