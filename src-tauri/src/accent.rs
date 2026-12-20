//! The system's accent colour, for the page's macOS, GNOME and KDE themes (--system-accent): in the window's native
//! info when it's made, and sent again as `brevduva:accent` when it changes.
//! macOS (NSColor), Windows (UISettings, the colour in Settings > Personalisation > Colours) and Linux (the XDG desktop
//! portal's `org.freedesktop.appearance accent-color`, else GNOME's `accent-color` setting). Where none can be read,
//! null: the page keeps its own accent.

use serde_json::Value;
use tauri::AppHandle;

/// The accent colour as "#rrggbb", or null where it can't be read.
pub fn current() -> Value {
    #[cfg(target_os = "macos")]
    if let Some(c) = mac::accent() {
        return Value::String(c);
    }
    #[cfg(windows)]
    if let Some(c) = win::accent() {
        return Value::String(c);
    }
    #[cfg(target_os = "linux")]
    if let Some(c) = linux::accent() {
        return Value::String(c);
    }
    Value::Null
}

/// Sends the colour to the main window whenever the user changes it.
#[allow(unused_variables)]
pub fn watch(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    mac::watch(app.clone());
    #[cfg(windows)]
    win::watch(app.clone());
    #[cfg(target_os = "linux")]
    linux::watch(app.clone());
}

/// "#rrggbb" from red, green and blue between 0 and 1; None when one is outside (the portal's "not set").
#[allow(dead_code)]
fn hex(r: f64, g: f64, b: f64) -> Option<String> {
    if ![r, g, b].iter().all(|v| (0.0..=1.0).contains(v)) {
        return None;
    }
    let byte = |v: f64| (v * 255.0).round() as u8;
    Some(format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b)))
}

/// GNOME's named accent colours (`org.gnome.desktop.interface accent-color`, GNOME 47), as libadwaita draws them.
#[allow(dead_code)]
fn gnome_named(name: &str) -> Option<&'static str> {
    Some(match name.trim().trim_matches('\'').trim_matches('"') {
        "blue" => "#3584e4",
        "teal" => "#2190a4",
        "green" => "#3a944a",
        "yellow" => "#c88800",
        "orange" => "#ed5b00",
        "red" => "#e62d42",
        "pink" => "#d56199",
        "purple" => "#9141ac",
        "slate" => "#6f8396",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn colours() {
        assert_eq!(super::hex(1.0, 0.5, 0.0).as_deref(), Some("#ff8000"));
        assert_eq!(super::hex(-1.0, 0.5, 0.0), None);
        assert_eq!(super::gnome_named("'purple'\n"), Some("#9141ac"));
        assert_eq!(super::gnome_named("'nope'"), None);
    }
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
        Some(format!(
            "#{:02x}{:02x}{:02x}",
            byte(srgb.redComponent()),
            byte(srgb.greenComponent()),
            byte(srgb.blueComponent())
        ))
    }

    pub fn watch(app: AppHandle) {
        let block = RcBlock::new(move |_note: NonNull<NSNotification>| {
            let _ = app.emit_to(crate::MAIN, "brevduva:accent", super::current());
        });
        let center = NSDistributedNotificationCenter::defaultCenter();
        let name = NSString::from_str("AppleColorPreferencesChangedNotification");
        // SAFETY: the block only sends an event; it runs on the main queue, and the observer lives as long as the app.
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(&name),
                None,
                Some(&NSOperationQueue::mainQueue()),
                &block,
            )
        };
        std::mem::forget(observer);
    }
}

#[cfg(windows)]
mod win {
    use tauri::{AppHandle, Emitter};
    use windows::core::IInspectable;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::ViewManagement::{UIColorType, UISettings};

    /// Settings > Personalisation > Colours > Accent colour.
    pub fn accent() -> Option<String> {
        let c = UISettings::new().ok()?.GetColorValue(UIColorType::Accent).ok()?;
        Some(format!("#{:02x}{:02x}{:02x}", c.R, c.G, c.B))
    }

    pub fn watch(app: AppHandle) {
        let Ok(settings) = UISettings::new() else { return };
        let handler = TypedEventHandler::<UISettings, IInspectable>::new(move |_, _| {
            let _ = app.emit_to(crate::MAIN, "brevduva:accent", super::current());
            Ok(())
        });
        if settings.ColorValuesChanged(&handler).is_ok() {
            // the event only comes while the settings object lives: as long as the app
            std::mem::forget(settings);
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use tauri::{AppHandle, Emitter};
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{OwnedValue, Value};

    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const SETTINGS: &str = "org.freedesktop.portal.Settings";
    const NAMESPACE: &str = "org.freedesktop.appearance";
    const KEY: &str = "accent-color";

    /// The portal's colour, (ddd) in sRGB, perhaps wrapped in variants (the older `Read` wraps it twice).
    fn colour(v: &Value) -> Option<String> {
        match v {
            Value::Value(inner) => colour(inner),
            Value::Structure(s) => match s.fields() {
                [Value::F64(r), Value::F64(g), Value::F64(b)] => super::hex(*r, *g, *b),
                _ => None,
            },
            _ => None,
        }
    }

    fn proxy(bus: &Connection) -> Option<Proxy<'static>> {
        Proxy::new(bus, PORTAL, PATH, SETTINGS).ok()
    }

    fn from_portal() -> Option<String> {
        let bus = Connection::session().ok()?;
        let p = proxy(&bus)?;
        let v: OwnedValue = p.call("ReadOne", &(NAMESPACE, KEY)).or_else(|_| p.call("Read", &(NAMESPACE, KEY))).ok()?;
        colour(&v)
    }

    /// GNOME 47's own setting, for a desktop without the portal's accent colour.
    fn from_gsettings() -> Option<String> {
        let out = std::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "accent-color"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        super::gnome_named(&String::from_utf8_lossy(&out.stdout)).map(str::to_string)
    }

    pub fn accent() -> Option<String> {
        from_portal().or_else(from_gsettings)
    }

    /// The portal says when a setting changes; the accent colour's change is sent on.
    pub fn watch(app: AppHandle) {
        std::thread::spawn(move || {
            let Ok(bus) = Connection::session() else { return };
            let Some(p) = proxy(&bus) else { return };
            let Ok(changes) = p.receive_signal("SettingChanged") else { return };
            for m in changes {
                let Ok((namespace, key, _)) = m.body().deserialize::<(String, String, OwnedValue)>() else { continue };
                if namespace == NAMESPACE && key == KEY {
                    let _ = app.emit_to(crate::MAIN, "brevduva:accent", super::current());
                }
            }
        });
    }
}
