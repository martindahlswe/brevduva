//! Whether the computer runs on its battery, so background work that can wait (search by meaning reading the older
//! mail) waits for the charger. A computer without a battery, or one that can't tell, counts as plugged in.

/// Whether the computer runs on its battery now.
pub fn on_battery() -> bool {
    if let Ok(v) = std::env::var("BREVDUVA_ON_BATTERY") {
        // for tests and for trying it out
        return v == "1";
    }
    imp::on_battery()
}

#[cfg(target_os = "macos")]
mod imp {
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        /// The time left on the battery in seconds: -2 (kIOPSTimeRemainingUnlimited) when on the charger, -1 when it
        /// is still being worked out.
        fn IOPSGetTimeRemainingEstimate() -> f64;
    }

    pub fn on_battery() -> bool {
        // SAFETY: a plain function with no arguments that returns a number.
        let left = unsafe { IOPSGetTimeRemainingEstimate() };
        left != -2.0
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::path::Path;

    pub fn on_battery() -> bool {
        on_battery_in(Path::new("/sys/class/power_supply"))
    }

    /// From the kernel's power supplies: on the battery when there is one and no mains supply is online.
    pub fn on_battery_in(dir: &Path) -> bool {
        let Ok(list) = std::fs::read_dir(dir) else { return false };
        let (mut battery, mut mains) = (false, false);
        for e in list.flatten() {
            let read = |f: &str| std::fs::read_to_string(e.path().join(f)).unwrap_or_default().trim().to_string();
            match read("type").as_str() {
                "Battery" if read("scope") != "Device" => battery = true,
                "Mains" | "USB" if read("online") == "1" => mains = true,
                _ => {}
            }
        }
        battery && !mains
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn supply(dir: &Path, name: &str, kind: &str, online: Option<&str>) {
            let d = dir.join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("type"), format!("{kind}\n")).unwrap();
            if let Some(o) = online {
                std::fs::write(d.join("online"), format!("{o}\n")).unwrap();
            }
        }

        #[test]
        fn on_the_battery_only_with_a_battery_and_no_charger() {
            let dir = tempfile::tempdir().unwrap();
            assert!(!on_battery_in(dir.path()), "a desktop: no supplies");
            supply(dir.path(), "BAT0", "Battery", None);
            supply(dir.path(), "AC", "Mains", Some("0"));
            assert!(on_battery_in(dir.path()));
            supply(dir.path(), "AC", "Mains", Some("1"));
            assert!(!on_battery_in(dir.path()));
        }
    }
}

#[cfg(windows)]
mod imp {
    #[repr(C)]
    #[derive(Default)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
    }

    pub fn on_battery() -> bool {
        let mut s = SystemPowerStatus::default();
        // SAFETY: the struct is the size and layout Windows writes (SYSTEM_POWER_STATUS).
        let ok = unsafe { GetSystemPowerStatus(&mut s) } != 0;
        // 0: offline; 1: online; 255: unknown. Battery flag 128: no battery.
        ok && s.ac_line_status == 0 && s.battery_flag != 128
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod imp {
    pub fn on_battery() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_answers_without_failing() {
        // whatever this computer runs on: no panic, and the answer is the same twice in a row
        let a = super::imp::on_battery();
        assert_eq!(a, super::imp::on_battery());
    }
}
