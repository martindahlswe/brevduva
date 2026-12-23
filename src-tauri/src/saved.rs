//! Files saved from mail are marked as coming from the internet, as browsers and other mail programs mark theirs, so the
//! system asks before it opens a program among them: the quarantine attribute on macOS, the Zone.Identifier stream on
//! Windows. (Linux has no such mark.) The mark never names the sender or the message.

use std::path::Path;

/// Whether a download came by mail: an attachment, or a whole message. What you export yourself (a calendar, contacts,
/// a key's backup) is your own.
pub fn from_mail(path: &str) -> bool {
    path.starts_with("/api/messages/")
}

/// Writes the file, and marks it when it came by mail. A mark that can't be set (a disk without them, say) is logged;
/// the file is saved all the same.
pub fn save(to: &Path, body: &[u8], by_mail: bool) -> std::io::Result<()> {
    std::fs::write(to, body)?;
    if by_mail {
        mark(to);
    }
    Ok(())
}

/// Marks a file that was saved from mail.
pub fn mark(file: &Path) {
    if let Err(e) = set_mark(file) {
        crate::log(&format!("could not mark {} as downloaded: {e}", file.display()));
    }
}

#[cfg(target_os = "macos")]
fn set_mark(file: &Path) -> Result<(), String> {
    use objc2_foundation::{NSDictionary, NSString, NSURLQuarantinePropertiesKey, NSURL};
    let path = NSString::from_str(file.to_str().ok_or("its name is not text")?);
    let url = NSURL::fileURLWithPath(&path);
    // Launch Services' names for them (LSQuarantine.h); the system adds the time
    let mark = NSDictionary::from_slices(
        &[&*NSString::from_str("LSQuarantineAgentName"), &*NSString::from_str("LSQuarantineType")],
        &[&*NSString::from_str("Brevduva"), &*NSString::from_str("LSQuarantineTypeEmailAttachment")],
    );
    // SAFETY: the key takes a dictionary of these keys, each with a string
    unsafe { url.setResourceValue_forKey_error(Some(&mark), NSURLQuarantinePropertiesKey) }
        .map_err(|e| e.localizedDescription().to_string())
}

#[cfg(windows)]
fn set_mark(file: &Path) -> Result<(), String> {
    let (stream, text) = zone_mark(file);
    std::fs::write(stream, text).map_err(|e| e.to_string())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn set_mark(_: &Path) -> Result<(), String> {
    Ok(())
}

/// Windows' mark: the stream beside the file's contents that holds it, and what it says (zone 3 is the internet).
#[cfg(any(windows, test))]
fn zone_mark(file: &Path) -> (std::ffi::OsString, &'static str) {
    let mut stream = file.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    (stream, "[ZoneTransfer]\r\nZoneId=3\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_came_by_mail_and_what_is_your_own() {
        assert!(from_mail("/api/messages/7/attachments/0"));
        assert!(from_mail("/api/messages/7/source"));
        for own in [
            "/api/calendar/event/export",
            "/api/calendar/calendars/1/export",
            "/api/addressbook/export",
            "/api/keys/3/backup",
        ] {
            assert!(!from_mail(own), "{own}");
        }
    }

    #[test]
    fn the_file_is_saved_whole_with_or_without_the_mark() {
        let d = tempfile::tempdir().unwrap();
        for by_mail in [true, false] {
            let to = d.path().join(format!("räkning {by_mail}.command"));
            save(&to, b"#!/bin/sh\n", by_mail).unwrap();
            save(&to, b"hi", by_mail).unwrap(); // over an earlier one
            assert_eq!(std::fs::read(&to).unwrap(), b"hi");
        }
        // a file that can't be marked: nothing but a line in the log
        mark(&d.path().join("not there"));
        assert!(save(&d.path().join("no folder").join("x"), b"hi", true).is_err());
    }

    #[test]
    fn windows_mark_says_the_internet_and_nothing_about_the_mail() {
        let (stream, text) = zone_mark(Path::new("C:\\Users\\me\\Downloads\\setup.exe"));
        assert_eq!(stream, "C:\\Users\\me\\Downloads\\setup.exe:Zone.Identifier");
        assert_eq!(text, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }

    #[cfg(windows)]
    #[test]
    fn a_file_from_mail_has_windows_mark() {
        let d = tempfile::tempdir().unwrap();
        let read = |name: &str| std::fs::read_to_string(zone_mark(&d.path().join(name)).0);
        save(&d.path().join("a.exe"), b"x", true).unwrap();
        save(&d.path().join("b.ics"), b"x", false).unwrap();
        assert_eq!(read("a.exe").unwrap(), "[ZoneTransfer]\r\nZoneId=3\r\n");
        assert!(read("b.ics").is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_from_mail_is_in_quarantine_on_macos() {
        let d = tempfile::tempdir().unwrap();
        let mark_of = |name: &str| {
            let o = std::process::Command::new("/usr/bin/xattr")
                .args(["-p", "com.apple.quarantine"])
                .arg(d.path().join(name))
                .output()
                .unwrap();
            o.status.success().then(|| String::from_utf8(o.stdout).unwrap())
        };
        save(&d.path().join("setup.command"), b"x", true).unwrap();
        save(&d.path().join("calendar.ics"), b"x", false).unwrap();
        let mark = mark_of("setup.command").expect("a mark");
        // flags;time;…: bit 1 says downloaded
        let flags = u32::from_str_radix(mark.split(';').next().unwrap(), 16).unwrap();
        assert_eq!(flags & 1, 1, "{mark}");
        assert_eq!(mark_of("calendar.ics"), None);
    }
}
