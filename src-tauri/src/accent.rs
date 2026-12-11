//! The system's accent colour, for the page's macOS, GNOME and KDE themes (--system-accent): in the window's native
//! info when it's made, and sent again as `brevduva:accent` when it changes, as src/main.ts and src/linuxlook.ts do.
//! macOS for now; Windows (UISettings) and Linux (the XDG desktop portal) come in Phase 1.

use serde_json::Value;
use tauri::AppHandle;

/// The accent colour as "#rrggbb", or null where the spike can't read it yet.
pub fn current() -> Value {
    #[cfg(target_os = "macos")]
    if let Some(c) = mac::accent() {
        return Value::String(c);
    }
    Value::Null
}

/// Sends the colour to the main window whenever the user changes it.
#[allow(unused_variables)]
pub fn watch(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    mac::watch(app.clone());
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2_app_kit::{NSColor, NSColorSpace};
    use objc2_foundation::{NSDistributedNotificationCenter, NSNotification, NSOperationQueue, NSString};
    use tauri::{AppHandle, Emitter};

    /// System Settings > Appearance > Accent colour, in sRGB (the "multicolour" setting reads as blue).
    pub fn accent() -> Option<String> {
        let color = NSColor::controlAccentColor();
        let srgb = color.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
        let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        Some(format!("#{:02x}{:02x}{:02x}", byte(srgb.redComponent()), byte(srgb.greenComponent()), byte(srgb.blueComponent())))
    }

    pub fn watch(app: AppHandle) {
        let block = RcBlock::new(move |_note: NonNull<NSNotification>| {
            let _ = app.emit_to(crate::MAIN, "brevduva:accent", super::current());
        });
        let center = NSDistributedNotificationCenter::defaultCenter();
        let name = NSString::from_str("AppleColorPreferencesChangedNotification");
        // SAFETY: the block only sends an event; it runs on the main queue, and the observer lives as long as the app.
        let observer = unsafe { center.addObserverForName_object_queue_usingBlock(Some(&name), None, Some(&NSOperationQueue::mainQueue()), &block) };
        std::mem::forget(observer);
    }
}
