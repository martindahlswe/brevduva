//! The key that encrypts stored passwords, in the app's own keychain entry (docs/rust-tauri-plan.md, "Moving people over
//! from Electron", item 3). Under Electron it's in `secret-key.enc`, encrypted with Chromium's safeStorage; the launcher
//! reads that once (legacy/safestorage.mjs), hands the key to the shell in its ready line, and the shell keeps it here.
//! From then on the launcher gets it from the shell, and Electron's keychain item and `Local State` (Windows) are no
//! longer needed. `secret-key.enc` stays as it is, so an Electron Brevduva could still read the folder.
//!
//! An entry is for one data folder (its path), and `secret-key.check` in the folder holds a hash of the key: an entry
//! whose key doesn't match it (an old one for a folder since made anew) is not used.
//!
//! - macOS: a generic password in the login keychain (security-framework).
//! - Windows: a generic credential in the Credential Manager.
//! - Linux: the Secret Service, through `secret-tool` (libsecret-tools, a dependency of the .deb); without it, or
//!   without a keyring, the key is read from `secret-key.enc` each time, as before.

use std::path::Path;

use sha2::{Digest, Sha256};

const CHECK: &str = "secret-key.check";

fn check_of(key: &str) -> String {
    let hash = Sha256::digest(format!("brevduva secret-key check\0{key}").as_bytes());
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// A run of the checks on a copy of a data folder uses no keychain unless asked to (BREVDUVA_KEYSTORE=1), so a check on
/// this Mac never writes to the user's keychain.
fn enabled() -> bool {
    std::env::var_os("BREVDUVA_SPIKE_DATA").is_none() || std::env::var_os("BREVDUVA_KEYSTORE").is_some_and(|v| v == "1")
}

/// "Brevduva", or "Brevduva (development)": the data folder's name.
fn service(data: &Path) -> String {
    format!("{} Data Key", data.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Brevduva".into()))
}

/// Where a key can be kept: the system's keychain ([`System`]), or a test's stand-in, so no test ever reaches the
/// real one.
pub trait Backend {
    /// Whether this run uses it at all.
    fn used(&self) -> bool;
    fn get(&self, service: &str, account: &str) -> Option<String>;
    fn set(&self, service: &str, account: &str, key: &str) -> Result<(), String>;
}

/// The system's keychain (or credential store, or Secret Service).
pub struct System;

impl Backend for System {
    fn used(&self) -> bool {
        enabled()
    }
    fn get(&self, service: &str, account: &str) -> Option<String> {
        sys::get(service, account)
    }
    fn set(&self, service: &str, account: &str, key: &str) -> Result<(), String> {
        sys::set(service, account, key)
    }
}

/// The key kept for this folder, if there is one and it matches the folder's check.
pub fn get(data: &Path) -> Option<String> {
    get_in(&System, data)
}

pub fn get_in(store: &dyn Backend, data: &Path) -> Option<String> {
    if !store.used() {
        return None;
    }
    let check = std::fs::read_to_string(data.join(CHECK)).ok()?;
    let key = store.get(&service(data), &data.to_string_lossy())?;
    (check_of(&key) == check.trim()).then_some(key)
}

/// Whether a key was ever kept in the keychain for this folder (its check is there).
pub fn kept_before(data: &Path) -> bool {
    data.join(CHECK).is_file()
}

/// Keeps the key for this folder. Says how it went, without the key.
pub fn set(data: &Path, key: &str) {
    match keep(&System, data, key) {
        Ok(()) => eprintln!("[shell] the key is now kept in the app's own keychain entry"),
        Err(e) => eprintln!("[shell] could not keep the key in the keychain ({e}): it's read from secret-key.enc again next time"),
    }
}

/// Keeps the key for this folder and reads it back the way the next start will: Ok only when that gives the same
/// key, so a caller may then let go of any other copy.
pub fn keep(store: &dyn Backend, data: &Path, key: &str) -> Result<(), String> {
    if !store.used() {
        return Err("no keychain for this run".into());
    }
    store.set(&service(data), &data.to_string_lossy(), key)?;
    std::fs::write(data.join(CHECK), check_of(key)).map_err(|e| format!("could not write {CHECK}: {e}"))?;
    match get_in(store, data) {
        Some(k) if k == key => Ok(()),
        _ => Err("it was kept but could not be read back".into()),
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use security_framework::passwords::{get_generic_password, set_generic_password};

    pub fn get(service: &str, account: &str) -> Option<String> {
        get_generic_password(service, account).ok().and_then(|b| String::from_utf8(b).ok())
    }

    pub fn set(service: &str, account: &str, key: &str) -> Result<(), String> {
        set_generic_password(service, account, key.as_bytes()).map_err(|e| e.to_string())
    }
}

#[cfg(windows)]
mod sys {
    use windows::{
        core::{HSTRING, PCWSTR, PWSTR},
        Win32::Security::Credentials::{CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC},
    };

    fn target(service: &str, account: &str) -> HSTRING {
        HSTRING::from(format!("{service}:{account}"))
    }

    pub fn get(service: &str, account: &str) -> Option<String> {
        let target = target(service, account);
        let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: CredReadW fills `cred` with memory that CredFree releases; the blob is read before that.
        unsafe {
            CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut cred).ok()?;
            let c = &*cred;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec();
            CredFree(cred as *const _);
            String::from_utf8(bytes).ok()
        }
    }

    pub fn set(service: &str, account: &str, key: &str) -> Result<(), String> {
        let target = target(service, account);
        let user = HSTRING::from(account);
        let mut blob = key.as_bytes().to_vec();
        let cred = CREDENTIALW {
            Flags: CRED_FLAGS(0),
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_ptr() as *mut _),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: PWSTR(user.as_ptr() as *mut _),
            ..Default::default()
        };
        // SAFETY: every pointer in `cred` lives until CredWriteW returns.
        unsafe { CredWriteW(&cred, 0) }.map_err(|e| e.to_string())
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use std::io::Write;
    use std::process::{Command, Stdio};

    const APPLICATION: &str = "brevduva-data-key";

    pub fn get(_service: &str, account: &str) -> Option<String> {
        let out = Command::new("secret-tool").args(["lookup", "application", APPLICATION, "folder", account]).stderr(Stdio::null()).output().ok()?;
        let key = String::from_utf8(out.stdout).ok()?;
        (out.status.success() && !key.trim().is_empty()).then(|| key.trim().to_string())
    }

    pub fn set(service: &str, account: &str, key: &str) -> Result<(), String> {
        // the key goes in on stdin, never on the command line
        let mut child = Command::new("secret-tool")
            .args(["store", "--label", service, "application", APPLICATION, "folder", account])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("secret-tool: {e}"))?;
        child.stdin.take().ok_or("no stdin")?.write_all(key.as_bytes()).map_err(|e| e.to_string())?;
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_check_names_one_key() {
        let a = super::check_of("AAAA");
        assert_eq!(a.len(), 64);
        assert_eq!(a, super::check_of("AAAA"));
        assert_ne!(a, super::check_of("AAAB"));
    }
}
