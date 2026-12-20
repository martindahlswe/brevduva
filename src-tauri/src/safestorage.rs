//! Reads what Electron's safeStorage wrote (Chromium's os_crypt): the data key of a folder the Electron app (0.11 and
//! before) made, kept in `secret-key.enc` (docs/history/rust-tauri-plan.md, "Moving people over from Electron", 3). Read only:
//! nothing is written back, so an Electron Brevduva could still read the folder.
//!
//! Still needed with PostgreSQL gone (1.3): a folder 1.x moved over from Electron keeps its key here where the app's
//! own keychain entry can't be kept (Linux without a keyring reads it from `secret-key.enc` at every start), so this is
//! the key of data already in SQLite, not only of data still in PostgreSQL.
//!   macOS    "v10" + AES-128-CBC; key = PBKDF2-SHA1(keychain password, "saltysalt", 1003, 16); the password is the
//!            keychain item "<name> Safe Storage" (account "<name> Key")
//!   Windows  "v10" + 12-byte nonce + AES-256-GCM (16-byte tag at the end); the key is in the profile's "Local State"
//!            (os_crypt.encrypted_key: "DPAPI" + a blob only this Windows user can unprotect)
//!   Linux    "v11" + AES-128-CBC; key = PBKDF2-SHA1(password, "saltysalt", 1, 16), the password from the system keyring
//!            (Secret Service or KWallet); or "v10" the same with the fixed password "peanuts" (no keyring)
//! The IV for AES-CBC is 16 spaces. What comes from the system goes through [`Sys`], so tests give blobs and passwords
//! without a keychain.

use std::path::Path;
use std::process::{Command, Stdio};

use aes::cipher::{block_padding::Pkcs7, BlockModeDecrypt, KeyIvInit};
use aes_gcm::aead::{AeadInOut, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;

/// Which system's format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Windows,
    Linux,
}

impl Platform {
    pub fn here() -> Platform {
        if cfg!(target_os = "macos") {
            Platform::Mac
        } else if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }
}

type Lookup<T> = Box<dyn Fn(&str) -> T>;
type Unprotect = Box<dyn Fn(&[u8]) -> Result<Vec<u8>, String>>;

/// What the reader needs from the system.
pub struct Sys {
    /// macOS: the keychain item's password for an app called this, if there is one.
    pub keychain_password: Lookup<Option<String>>,
    /// Linux: the passwords the keyring holds for an app called this, as (where, password).
    pub keyring_passwords: Lookup<Vec<(String, String)>>,
    /// Windows: a DPAPI blob unprotected for this Windows user.
    pub dpapi_unprotect: Unprotect,
}

const IV: [u8; 16] = [0x20; 16];

/// AES-128-CBC as Chromium does it on macOS and Linux.
pub fn decrypt_cbc(blob: &[u8], password: &str, iterations: u32) -> Result<String, String> {
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password.as_bytes(), b"saltysalt", iterations, &mut key);
    let body = blob.get(3..).ok_or("too short")?;
    let plain = cbc::Decryptor::<aes::Aes128>::new(&key.into(), &IV.into())
        .decrypt_padded_vec::<Pkcs7>(body)
        .map_err(|_| "bad decrypt (another password)".to_string())?;
    String::from_utf8(plain).map_err(|_| "bad decrypt (not text)".to_string())
}

/// AES-256-GCM as Chromium does it on Windows, with the key from Local State.
pub fn decrypt_gcm(blob: &[u8], key: &[u8]) -> Result<String, String> {
    if blob.len() < 3 + 12 + 16 {
        return Err("too short".into());
    }
    let nonce: [u8; 12] = blob[3..15].try_into().expect("12 bytes");
    let tag: [u8; 16] = blob[blob.len() - 16..].try_into().expect("16 bytes");
    let mut body = blob[15..blob.len() - 16].to_vec();
    Aes256Gcm::new_from_slice(key)
        .map_err(|_| "a key that isn't 32 bytes".to_string())?
        .decrypt_inout_detached(&Nonce::from(nonce), b"", body.as_mut_slice().into(), &Tag::from(tag))
        .map_err(|_| "unable to authenticate (another key)".to_string())?;
    String::from_utf8(body).map_err(|_| "not text".to_string())
}

/// The text in `file` (secret-key.enc), for an Electron app called one of `names` (tried in turn), with `profile` the
/// folder Electron kept its profile in (the data folder: "Local State" on Windows). (text, how it was read).
pub fn read(
    file: &Path,
    names: &[&str],
    platform: Platform,
    profile: &Path,
    sys: &Sys,
) -> Result<(String, String), String> {
    let blob = std::fs::read(file).map_err(|e| format!("could not read {}: {e}", file.display()))?;
    let kind = String::from_utf8_lossy(blob.get(..3).unwrap_or(&blob)).into_owned();
    let mut tried: Vec<String> = Vec::new();
    match platform {
        Platform::Windows => {
            if kind != "v10" {
                return Err(format!("{} is not in the format Electron writes on Windows ({kind:?})", file.display()));
            }
            let state_file = profile.join("Local State");
            let state: serde_json::Value = std::fs::read_to_string(&state_file)
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .ok_or_else(|| format!("could not read {}", state_file.display()))?;
            let wrapped =
                STANDARD.decode(state["os_crypt"]["encrypted_key"].as_str().unwrap_or_default()).unwrap_or_default();
            if wrapped.get(..5) != Some(b"DPAPI".as_slice()) {
                return Err(format!("the key in {} is not one Electron wrote", state_file.display()));
            }
            let key = (sys.dpapi_unprotect)(&wrapped[5..])?;
            Ok((decrypt_gcm(&blob, &key)?, "the Windows user's key (DPAPI)".into()))
        }
        Platform::Mac => {
            if kind != "v10" {
                return Err(format!("{} is not in the format Electron writes on macOS ({kind:?})", file.display()));
            }
            for name in names {
                let Some(password) = (sys.keychain_password)(name) else {
                    tried.push(format!("no keychain item \"{name} Safe Storage\""));
                    continue;
                };
                match decrypt_cbc(&blob, &password, 1003) {
                    Ok(t) => return Ok((t, format!("the keychain item \"{name} Safe Storage\""))),
                    Err(e) => tried.push(format!("\"{name} Safe Storage\": {e}")),
                }
            }
            Err(format!("could not read {} with the keychain ({})", file.display(), tried.join("; ")))
        }
        Platform::Linux => {
            if kind == "v10" {
                return Ok((decrypt_cbc(&blob, "peanuts", 1)?, "Chromium's fixed key (no keyring was used)".into()));
            }
            if kind != "v11" {
                return Err(format!("{} is not in the format Electron writes on Linux ({kind:?})", file.display()));
            }
            for name in names {
                for (place, password) in (sys.keyring_passwords)(name) {
                    match decrypt_cbc(&blob, &password, 1) {
                        Ok(t) => return Ok((t, format!("the password in {place}"))),
                        Err(e) => tried.push(format!("{place}: {e}")),
                    }
                }
            }
            let why = if tried.is_empty() {
                "no password for it found in the Secret Service or KWallet".to_string()
            } else {
                tried.join("; ")
            };
            Err(format!("could not read {} with the system keyring ({why})", file.display()))
        }
    }
}

/// The data key the Electron app kept in `data`'s `secret-key.enc`, read on this system. (key, how it was read).
pub fn read_data_key(data: &Path) -> Result<(String, String), String> {
    read(&data.join("secret-key.enc"), electron_names(data), Platform::here(), data, &system())
}

/// The names the Electron app may have had for `data`, likeliest first: the installed app's is "Brevduva", its
/// development build's "Electron".
fn electron_names(data: &Path) -> &'static [&'static str] {
    let dev = data.file_name().is_some_and(|n| n.to_string_lossy().ends_with("(development)"));
    if dev {
        &["Electron", "Brevduva"]
    } else {
        &["Brevduva", "Electron"]
    }
}

fn run(cmd: &str, args: &[&str], env: &[(&str, &str)]) -> Option<String> {
    let mut c = Command::new(cmd);
    c.args(args).stdin(Stdio::null()).stderr(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let out = c.output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The keychain item's password (macOS asks once whether this may read the Electron app's item). With `keychain`, only
/// that keychain file is looked in (the tests' throwaway one).
pub fn keychain_password(name: &str, keychain: Option<&Path>) -> Option<String> {
    let (service, account) = (format!("{name} Safe Storage"), format!("{name} Key"));
    let mut args = vec!["find-generic-password", "-w", "-s", service.as_str(), "-a", account.as_str()];
    let k = keychain.map(|k| k.to_string_lossy().into_owned());
    if let Some(k) = &k {
        args.push(k.as_str());
    }
    run("/usr/bin/security", &args, &[]).map(|o| o.trim().to_string())
}

/// kwallet-query found the entry (it says so in its output, with success, when it didn't).
fn kwallet_found(out: &str) -> bool {
    let lower = out.to_lowercase();
    !out.is_empty() && !lower.contains("not found") && !lower.contains("failed")
}

/// What this system offers the reader.
pub fn system() -> Sys {
    Sys {
        keychain_password: Box::new(|name| keychain_password(name, None)),
        keyring_passwords: Box::new(|name| {
            let mut found = Vec::new();
            // the Secret Service (libsecret's secret-tool, with the attributes Chromium uses; Electron names the
            // application after the app) and KWallet
            for app in [name.to_string(), name.to_lowercase()] {
                for schema in ["chrome_libsecret_os_crypt_password_v2", "chrome_libsecret_os_crypt_password_v1"] {
                    if let Some(out) = run("secret-tool", &["lookup", "xdg:schema", schema, "application", &app], &[])
                        .filter(|o| !o.is_empty())
                    {
                        found.push((
                            format!("the Secret Service ({schema}, application {app})"),
                            out.trim_end_matches('\n').to_string(),
                        ));
                    }
                }
            }
            for tool in ["kwallet-query", "kwallet-query6", "kwallet-query5"] {
                let (entry, folder) = (format!("{name} Safe Storage"), format!("{name} Keys"));
                if let Some(out) = run(tool, &["-r", &entry, "-f", &folder, "kdewallet"], &[]) {
                    if kwallet_found(&out) {
                        found.push((
                            format!("KWallet (\"{name} Safe Storage\")"),
                            out.trim_end_matches('\n').to_string(),
                        ));
                        break;
                    }
                }
            }
            found
        }),
        dpapi_unprotect: Box::new(|blob| {
            // through PowerShell, as 0.12's launcher did
            let script = "Add-Type -AssemblyName System.Security; [Convert]::ToBase64String([Security.Cryptography.ProtectedData]::Unprotect([Convert]::FromBase64String($env:BD_BLOB), $null, 'CurrentUser'))";
            let encoded = STANDARD.encode(blob);
            let out = run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", script], &[("BD_BLOB", encoded.as_str())])
                .ok_or("Windows could not unprotect the key in Local State (DPAPI): is this the Windows user that used the Electron app?")?;
            STANDARD.decode(out.trim()).map_err(|_| "Windows gave back something that isn't a key".to_string())
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockModeEncrypt;

    const KEY: &str = "q83vEjRWeJq83vEjRWeJq83vEjRWeJq83vEjRWeJq80=";

    fn cbc(prefix: &str, password: &str, iterations: u32) -> Vec<u8> {
        let mut key = [0u8; 16];
        pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password.as_bytes(), b"saltysalt", iterations, &mut key);
        let mut out = prefix.as_bytes().to_vec();
        out.extend(
            cbc::Encryptor::<aes::Aes128>::new(&key.into(), &IV.into()).encrypt_padded_vec::<Pkcs7>(KEY.as_bytes()),
        );
        out
    }

    fn none() -> Sys {
        Sys {
            keychain_password: Box::new(|_| None),
            keyring_passwords: Box::new(|_| Vec::new()),
            dpapi_unprotect: Box::new(|_| Err("no".into())),
        }
    }

    #[test]
    fn mac_tries_the_names_in_turn() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("mac.enc");
        std::fs::write(&f, cbc("v10", "hunter2", 1003)).unwrap();
        let sys = Sys { keychain_password: Box::new(|n| (n == "Brevduva").then(|| "hunter2".to_string())), ..none() };
        let (text, how) = read(&f, &["Electron", "Brevduva"], Platform::Mac, d.path(), &sys).unwrap();
        assert_eq!(text, KEY);
        assert!(how.contains("Brevduva Safe Storage"));
        assert!(read(&f, &["Brevduva"], Platform::Mac, d.path(), &none()).unwrap_err().contains("no keychain item"));
        let wrong = Sys { keychain_password: Box::new(|_| Some("nope".into())), ..none() };
        assert!(read(&f, &["Brevduva"], Platform::Mac, d.path(), &wrong).is_err());
    }

    #[test]
    fn linux_v11_with_the_keyring_v10_with_the_fixed_password() {
        let d = tempfile::tempdir().unwrap();
        let v11 = d.path().join("l11.enc");
        std::fs::write(&v11, cbc("v11", "s3cret", 1)).unwrap();
        let sys = Sys {
            keyring_passwords: Box::new(|n| {
                if n == "Brevduva" {
                    vec![("the Secret Service".into(), "wrong".into()), ("KWallet".into(), "s3cret".into())]
                } else {
                    Vec::new()
                }
            }),
            ..none()
        };
        assert_eq!(read(&v11, &["Brevduva"], Platform::Linux, d.path(), &sys).unwrap().0, KEY);
        assert!(read(&v11, &["Brevduva"], Platform::Linux, d.path(), &none())
            .unwrap_err()
            .contains("no password for it found"));
        let v10 = d.path().join("l10.enc");
        std::fs::write(&v10, cbc("v10", "peanuts", 1)).unwrap();
        assert_eq!(read(&v10, &["Brevduva"], Platform::Linux, d.path(), &none()).unwrap().0, KEY);
    }

    #[test]
    fn windows_gcm_with_the_key_from_local_state() {
        let d = tempfile::tempdir().unwrap();
        let (key, nonce) = ([9u8; 32], [3u8; 12]);
        let mut body = KEY.as_bytes().to_vec();
        let tag = Aes256Gcm::new_from_slice(&key)
            .unwrap()
            .encrypt_inout_detached(&Nonce::from(nonce), b"", body.as_mut_slice().into())
            .unwrap();
        let mut blob = b"v10".to_vec();
        blob.extend(nonce);
        blob.extend(&body);
        blob.extend(tag.as_slice());
        let f = d.path().join("win.enc");
        std::fs::write(&f, &blob).unwrap();
        let wrapped = b"not really dpapi".to_vec();
        let mut state = b"DPAPI".to_vec();
        state.extend(&wrapped);
        std::fs::write(
            d.path().join("Local State"),
            serde_json::json!({ "os_crypt": { "encrypted_key": STANDARD.encode(&state) } }).to_string(),
        )
        .unwrap();
        let sys = Sys {
            dpapi_unprotect: Box::new(move |b| {
                assert_eq!(b, wrapped.as_slice());
                Ok(key.to_vec())
            }),
            ..none()
        };
        assert_eq!(read(&f, &["Brevduva"], Platform::Windows, d.path(), &sys).unwrap().0, KEY);
        let other = Sys { dpapi_unprotect: Box::new(|_| Ok(vec![1u8; 32])), ..none() };
        assert!(read(&f, &["Brevduva"], Platform::Windows, d.path(), &other).is_err());
    }

    /// A folder the Electron development build made is tried under its name first.
    #[test]
    fn the_development_builds_folder_tries_electron_first() {
        assert_eq!(electron_names(Path::new("/x/Brevduva (development)")), ["Electron", "Brevduva"]);
        assert_eq!(electron_names(Path::new("/x/Brevduva")), ["Brevduva", "Electron"]);
        assert_eq!(electron_names(Path::new("/")), ["Brevduva", "Electron"]);
    }

    #[test]
    fn what_kwallet_query_says_when_it_finds_nothing() {
        assert!(kwallet_found("s3cret\n"));
        assert!(!kwallet_found(""));
        assert!(!kwallet_found("The folder Brevduva Keys was not found."));
        assert!(!kwallet_found("Failed to read entry"));
    }

    /// A tool's output, only when it ran and succeeded (no keychain involved).
    #[cfg(unix)]
    #[test]
    fn running_a_tool() {
        assert_eq!(run("/bin/sh", &["-c", "printf \"$BD_X\""], &[("BD_X", "hi")]).as_deref(), Some("hi"));
        assert_eq!(run("/bin/sh", &["-c", "echo out; exit 3"], &[]), None);
        assert_eq!(run("/no/such/tool", &[], &[]), None);
    }

    /// Files that aren't what Electron writes are refused with why, on each system, before anything is asked of it.
    #[test]
    fn files_electron_did_not_write() {
        let d = tempfile::tempdir().unwrap();
        let missing =
            read(&d.path().join("secret-key.enc"), &["Brevduva"], Platform::Mac, d.path(), &none()).unwrap_err();
        assert!(missing.starts_with("could not read"), "{missing}");
        let f = d.path().join("odd.enc");
        std::fs::write(&f, b"v99 something").unwrap();
        for (platform, system) in [(Platform::Mac, "macOS"), (Platform::Windows, "Windows"), (Platform::Linux, "Linux")]
        {
            let e = read(&f, &["Brevduva"], platform, d.path(), &none()).unwrap_err();
            assert!(e.contains(&format!("not in the format Electron writes on {system}")), "{e}");
        }
        // Windows: no Local State, or a key in it that isn't DPAPI's
        std::fs::write(&f, b"v10 something").unwrap();
        assert!(read(&f, &["Brevduva"], Platform::Windows, d.path(), &none()).unwrap_err().contains("could not read"));
        std::fs::write(d.path().join("Local State"), r#"{"os_crypt":{"encrypted_key":"bm90IGRwYXBp"}}"#).unwrap();
        assert!(read(&f, &["Brevduva"], Platform::Windows, d.path(), &none())
            .unwrap_err()
            .contains("is not one Electron wrote"));
        // too short to hold a nonce and a tag
        assert!(decrypt_gcm(b"v10short", &[0u8; 32]).is_err());
        assert!(decrypt_gcm(&[0u8; 40], &[0u8; 5]).is_err());
    }

    /// macOS: the keychain lookup the app makes, on a throwaway item (made by `security` itself, so reading it back
    /// asks nothing, and deleted afterwards): `cargo test -p brevduva keychain -- --ignored`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn keychain_lookup_with_a_throwaway_item() {
        let name = format!("BrevduvaKeyCheck-{}", std::process::id());
        let (service, account) = (format!("{name} Safe Storage"), format!("{name} Key"));
        let add = |args: &[&str]| Command::new("/usr/bin/security").args(args).status().unwrap().success();
        assert!(add(&[
            "add-generic-password",
            "-s",
            &service,
            "-a",
            &account,
            "-w",
            "throwaway-pw",
            "-T",
            "/usr/bin/security"
        ]));
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("secret-key.enc"), cbc("v10", "throwaway-pw", 1003)).unwrap();
        let sys = Sys { keychain_password: Box::new(|n| keychain_password(n, None)), ..none() };
        let got = read(&d.path().join("secret-key.enc"), &["NoSuchApp", &name], Platform::Mac, d.path(), &sys);
        let removed = add(&["delete-generic-password", "-s", &service, "-a", &account]);
        let (text, how) = got.unwrap();
        assert_eq!(text, KEY);
        assert!(how.contains(&service), "{how}");
        assert!(removed, "the throwaway item was removed");
    }

    /// The real Electron's blobs and what it kept (BREVDUVA_SAFESTORAGE_FIXTURES: folders each with secret-key.enc,
    /// expected.json, and for macOS keychain.txt with the password, for Linux keyring.txt with the keyring's).
    #[test]
    #[ignore]
    fn the_real_electrons_blobs() {
        let Ok(dir) = std::env::var("BREVDUVA_SAFESTORAGE_FIXTURES") else {
            eprintln!("skipped: BREVDUVA_SAFESTORAGE_FIXTURES is not set");
            return;
        };
        let mut n = 0;
        for e in std::fs::read_dir(dir).unwrap() {
            let d = e.unwrap().path();
            let Ok(exp) = std::fs::read_to_string(d.join("expected.json")) else { continue };
            let exp: serde_json::Value = serde_json::from_str(&exp).unwrap();
            let platform = match exp["backend"].as_str().unwrap() {
                "darwin" => Platform::Mac,
                "win32" => Platform::Windows,
                _ => Platform::Linux,
            };
            let pw = |f: &str| std::fs::read_to_string(d.join(f)).ok().map(|t| t.trim_end_matches('\n').to_string());
            let (mac, linux) = (pw("keychain.txt"), pw("keyring.txt"));
            let name = exp["name"].as_str().unwrap_or("Brevduva").to_string();
            let sys = Sys {
                keychain_password: Box::new(move |_| mac.clone()),
                keyring_passwords: Box::new(move |_| {
                    linux.clone().map(|p| vec![("the fixture's keyring".to_string(), p)]).unwrap_or_default()
                }),
                ..none()
            };
            let (text, how) = read(&d.join("secret-key.enc"), &[name.as_str()], platform, &d, &sys).unwrap();
            assert_eq!(text, exp["key"].as_str().unwrap(), "{}", d.display());
            eprintln!("{}: read with {how}", d.display());
            n += 1;
        }
        assert!(n > 0, "no fixtures");
    }
}
