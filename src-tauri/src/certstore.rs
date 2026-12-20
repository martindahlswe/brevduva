//! People's certificates that this computer keeps, and the ones it says not to trust. Being kept is not being trusted
//! (mail programs keep every certificate they see), so only certificates trusted for email are taken:
//! - on a Mac, the keychains (the login keychain, where Keychain Access and Mail put them). The core doesn't take
//!   these as trusted: macOS judges each signer, with what you set in Keychain Access ("Always Trust", "Never Trust");
//!   the file only helps find a signer's certificate;
//! - on Windows, the "Trusted People" store, and as distrusted the "Untrusted Certificates" stores (yours and the
//!   computer's: certificates Windows knows to be revoked, or that you distrusted);
//! - on Linux, the shared NSS database (~/.pki/nssdb: Evolution, Chromium): certificates it trusts as a peer for
//!   email, and as distrusted the ones it marks so.
//!
//! They are written to one PEM file that the core reads: a signed message whose certificate is a trusted one counts as
//! trusted for the addresses the certificate names; a distrusted one (as "DISTRUSTED CERTIFICATE") is never trusted.
//! Only public certificates are read: nothing here asks for a password or touches private keys.

use std::path::Path;
use std::process::{Command, Stdio};

/// What messages call the place ("the certificate is the one your keychain holds for ...").
pub fn source() -> &'static str {
    if cfg!(target_os = "macos") {
        "your keychain"
    } else if cfg!(windows) {
        "the Windows certificate store"
    } else {
        "your certificate database"
    }
}

/// The PEM label the core reads as a certificate this computer distrusts.
const DISTRUSTED: &str = "DISTRUSTED CERTIFICATE";

/// A certificate found, as PEM, and whether the computer distrusts it.
type Found = (String, bool);

/// The certificates in `text`, as PEM blocks.
fn pems(text: &str) -> Vec<String> {
    labelled(text, "CERTIFICATE")
}

/// The PEM blocks labelled `label` in `text`.
fn labelled(text: &str, label: &str) -> Vec<String> {
    let (begin, end) = (format!("-----BEGIN {label}-----"), format!("-----END {label}-----"));
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(b) = rest.find(&begin) {
        let after = &rest[b..];
        let Some(e) = after.find(&end) else { break };
        out.push(after[..e + end.len()].to_string());
        rest = &after[e + end.len()..];
    }
    out
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let mut c = Command::new(cmd);
    c.args(args).stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let out = c.output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"))
}

/// The trusted certificates in `text`, then the ones written there with the distrusted label (the keychain's and
/// Windows' lists; Linux reads its certificate folders instead).
#[cfg_attr(all(unix, not(target_os = "macos")), allow(dead_code))]
fn found_in(text: &str) -> Vec<Found> {
    pems(text)
        .into_iter()
        .map(|p| (p, false))
        .chain(labelled(text, DISTRUSTED).into_iter().map(|p| (p, true)))
        .collect()
}

#[cfg(target_os = "macos")]
fn read() -> Option<Vec<Found>> {
    // the keychain search list (login and System); certificates are not secret, so no access prompt is shown
    run("/usr/bin/security", &["find-certificate", "-a", "-p"]).map(|t| found_in(&t))
}

#[cfg(windows)]
fn read() -> Option<Vec<Found>> {
    let script = "$ErrorActionPreference='SilentlyContinue';\
        function Out($p, $l) { Get-ChildItem -Path $p | ForEach-Object {\
         ('-----BEGIN ' + $l + '-----'); [Convert]::ToBase64String($_.RawData, 'InsertLineBreaks'); ('-----END ' + $l + '-----') } };\
        Out 'Cert:\\CurrentUser\\TrustedPeople' 'CERTIFICATE';\
        Out 'Cert:\\CurrentUser\\Disallowed' 'DISTRUSTED CERTIFICATE';\
        Out 'Cert:\\LocalMachine\\Disallowed' 'DISTRUSTED CERTIFICATE'";
    run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", script]).map(|t| found_in(&t))
}

/// What NSS's trust flags for email (certutil's middle field) say: trusted as a peer ("P"), distrusted (a "p" without
/// "P", what "Distrust" in a browser sets), or nothing either way.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn email_trust(flags: &str) -> Option<bool> {
    let email = flags.split(',').nth(1)?;
    if email.contains('P') {
        Some(true)
    } else if email.contains('p') {
        Some(false)
    } else {
        None
    }
}

/// From `certutil -L`: each certificate's name and whether it is trusted (true) or distrusted (false) for email; the
/// others are left out.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn certutil_names(list: &str) -> Vec<(String, bool)> {
    let mut names: Vec<(String, bool)> = Vec::new();
    for line in list.lines() {
        // "Name    u,u,u": the name, then the trust flags
        let t = line.trim_end();
        let Some((name, flags)) = t.rsplit_once(char::is_whitespace) else { continue };
        if flags.split(',').count() == 3 && flags.chars().all(|c| c == ',' || c.is_ascii_alphabetic()) {
            let n = name.trim().to_string();
            if let Some(trusted) = email_trust(flags) {
                if !n.is_empty() && !names.iter().any(|(m, _)| *m == n) {
                    names.push((n, trusted));
                }
            }
        }
    }
    names
}

#[cfg(all(unix, not(target_os = "macos")))]
fn read() -> Option<Vec<Found>> {
    let Some(home) = std::env::var_os("HOME") else { return Some(Vec::new()) };
    let db = Path::new(&home).join(".pki").join("nssdb");
    if !db.join("cert9.db").exists() {
        return Some(Vec::new());
    }
    let arg = format!("sql:{}", db.display());
    // certutil comes with libnss3-tools, which many desktops don't install: then the database itself, as 0.12 did
    if Command::new("certutil")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return Some(nss_direct(&db.join("cert9.db")));
    }
    let list = run("certutil", &["-L", "-d", &arg])?;
    // one that can't be read fails the whole reading: a distrusted certificate left out would no longer be distrusted
    let mut out = Vec::new();
    for (n, trusted) in certutil_names(&list) {
        let t = run("certutil", &["-L", "-d", &arg, "-n", &n, "-a"])?;
        out.extend(pems(&t).into_iter().map(|p| (p, !trusted)));
    }
    Some(out)
}

/// NSS's trust objects (pkcs11n.h): the object class, the attributes for trust in email and for the certificate's
/// SHA-1, and the trust values. In the database a column is named "a" and the attribute's number in hex.
const CKO_NSS_TRUST: u32 = 0xCE53_4353;
const CKA_TRUST_EMAIL_PROTECTION: &str = "ace53635b";
const CKA_CERT_SHA1_HASH: &str = "ace5363b4";
const CKT_NSS_TRUSTED: u32 = 0xCE53_4351;
const CKT_NSS_NOT_TRUSTED: u32 = 0xCE53_435A;

/// Without certutil: the certificates straight from NSS's database (src/certstore.ts `nssDirect`), an SQLite file whose
/// `nssPublic` table holds each object's attributes in columns named after them: `a0` its class (4 bytes, big-endian: 1
/// is a certificate), `a11` its value (the certificate's DER). Whether one is trusted for email is in a trust object
/// (class CKO_NSS_TRUST) that names the certificate by its SHA-1: only certificates it trusts as a peer are taken, and
/// the ones it distrusts are marked. Opened read-only; the browser may have it open. Anything not laid out like that
/// gives nothing.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn nss_direct(file: &Path) -> Vec<Found> {
    use base64::Engine;
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(db) = rusqlite::Connection::open_with_flags(file, flags) else { return Vec::new() };
    let _ = db.busy_timeout(std::time::Duration::from_secs(2));
    let ulong = |b: &[u8]| -> Option<u32> { Some(u32::from_be_bytes(b.try_into().ok()?)) };
    // the email trust of each certificate, by its SHA-1
    let mut trust: std::collections::HashMap<Vec<u8>, bool> = std::collections::HashMap::new();
    let sql = format!("select a0, {CKA_CERT_SHA1_HASH}, {CKA_TRUST_EMAIL_PROTECTION} from nssPublic");
    let Ok(mut q) = db.prepare(&sql) else { return Vec::new() };
    let rows = q.query_map([], |r| {
        Ok((r.get::<_, Option<Vec<u8>>>(0)?, r.get::<_, Option<Vec<u8>>>(1)?, r.get::<_, Option<Vec<u8>>>(2)?))
    });
    let Ok(rows) = rows else { return Vec::new() };
    for (class, sha1, email) in rows.flatten() {
        let (Some(class), Some(sha1), Some(email)) = (class, sha1, email) else { continue };
        if ulong(&class) != Some(CKO_NSS_TRUST) {
            continue;
        }
        match ulong(&email) {
            Some(CKT_NSS_TRUSTED) => trust.insert(sha1, true),
            Some(CKT_NSS_NOT_TRUSTED) => trust.insert(sha1, false),
            _ => None,
        };
    }
    let Ok(mut q) = db.prepare("select a0, a11 from nssPublic") else { return Vec::new() };
    let rows = q.query_map([], |r| Ok((r.get::<_, Option<Vec<u8>>>(0)?, r.get::<_, Option<Vec<u8>>>(1)?)));
    let Ok(rows) = rows else { return Vec::new() };
    let mut out = Vec::new();
    for (class, value) in rows.flatten() {
        let (Some(class), Some(der)) = (class, value) else { continue };
        if class != [0, 0, 0, 1] || der.first() != Some(&0x30) {
            continue;
        }
        let Some(trusted) = trust.get(&brevduva_core::secure::x509::Hash::Sha1.digest(&der)).copied() else { continue };
        let b64 = base64::engine::general_purpose::STANDARD.encode(&der);
        let lines: Vec<&str> = b64.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap_or("")).collect();
        let label = if trusted { "CERTIFICATE" } else { DISTRUSTED };
        out.push((format!("-----BEGIN {label}-----\n{}\n-----END {label}-----", lines.join("\n")), !trusted));
    }
    out
}

/// Writes the certificates to `file` when they changed (the core reads the file again when it changes). Returns how
/// many there are, or None when nothing was written.
pub fn sync(file: &Path) -> Option<usize> {
    sync_from(file, read)
}

/// `sync`, with what `read` finds. When reading fails (the tool failed, or a policy blocked it) the file stays as it
/// was: written empty, the certificates the computer distrusts would no longer be marked so.
fn sync_from(file: &Path, read: impl FnOnce() -> Option<Vec<Found>>) -> Option<usize> {
    let Some(found) = read() else {
        crate::log(&format!("could not read the certificates in {}; keeping the ones read before", source()));
        return None;
    };
    let mut certs: Vec<String> = Vec::new();
    for (c, distrusted) in found {
        let c = c.trim();
        // a certificate distrusted anywhere is written as such, whatever else says
        let c = if distrusted {
            c.replace("BEGIN CERTIFICATE", &format!("BEGIN {DISTRUSTED}"))
                .replace("END CERTIFICATE", &format!("END {DISTRUSTED}"))
        } else {
            c.to_string()
        };
        if !certs.contains(&c) {
            certs.push(c);
        }
    }
    let text = if certs.is_empty() { String::new() } else { format!("{}\n", certs.join("\n")) };
    if file.exists() && std::fs::read_to_string(file).ok().as_deref() == Some(text.as_str()) {
        return None;
    }
    let tmp = file.with_extension("pem.tmp");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    use std::io::Write;
    o.open(&tmp).and_then(|mut f| f.write_all(text.as_bytes())).ok()?;
    std::fs::rename(&tmp, file).ok()?;
    Some(certs.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_each_certificate() {
        let t = "junk\n-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----\nx\n-----BEGIN CERTIFICATE-----\nBBB\n-----END CERTIFICATE-----";
        assert_eq!(
            pems(t),
            vec![
                "-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----",
                "-----BEGIN CERTIFICATE-----\nBBB\n-----END CERTIFICATE-----"
            ]
        );
        assert!(pems("-----BEGIN CERTIFICATE-----\nno end").is_empty());
    }

    /// Windows and the keychain write distrusted certificates with their own label; both kinds are found.
    #[test]
    fn finds_distrusted_certificates() {
        let t = "-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----\n-----BEGIN DISTRUSTED CERTIFICATE-----\nBBB\n-----END DISTRUSTED CERTIFICATE-----";
        let found = found_in(t);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0], ("-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----".to_string(), false));
        assert!(found[1].0.contains("BBB") && found[1].1);
    }

    /// From certutil, only certificates trusted as a peer for email are taken, and distrusted ones are marked: one that
    /// is merely kept (no flags for email) or trusted only for websites is left out.
    #[test]
    fn certutil_trust_for_email() {
        let list = "\nCertificate Nickname                                         Trust Attributes\n                                                             SSL,S/MIME,JAR/XPI\n\n\
            Ada Lovelace                                                 ,P,\n\
            Kept from mail                                               ,,\n\
            Some website                                                 P,,\n\
            Mallory                                                      p,p,p\n\
            My CA                                                        CT,C,C\n";
        assert_eq!(certutil_names(list), vec![("Ada Lovelace".to_string(), true), ("Mallory".to_string(), false)]);
    }

    /// A reading that fails leaves the file as it was, distrusted certificates included; one that finds nothing empties it.
    #[test]
    fn a_failed_reading_keeps_the_file() {
        let dir = std::env::temp_dir().join(format!("brevduva-certs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("trusted-certs.pem");
        let found = vec![("-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----".to_string(), true)];
        assert_eq!(sync_from(&file, || Some(found)), Some(1));
        let before = std::fs::read_to_string(&file).unwrap();
        assert!(before.contains("BEGIN DISTRUSTED CERTIFICATE"), "{before}");
        assert_eq!(sync_from(&file, || None), None);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        assert_eq!(sync_from(&file, || Some(Vec::new())), Some(0));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_nss_without_certutil() {
        let dir = std::env::temp_dir().join(format!("brevduva-nss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cert9.db");
        let db = rusqlite::Connection::open(&file).unwrap();
        db.execute_batch(&format!("create table nssPublic (id integer primary key, a0 blob, a11 blob, {CKA_CERT_SHA1_HASH} blob, {CKA_TRUST_EMAIL_PROTECTION} blob)")).unwrap();
        // 100-byte certificates (DER starts with 0x30): one trusted for email, one distrusted, one with no trust
        // object; a key (class 3); and a certificate row whose value isn't DER
        let cert = |n: u8| -> Vec<u8> { std::iter::once(0x30).chain((1..100u8).map(|i| i.wrapping_mul(n))).collect() };
        let (trusted, distrusted, kept) = (cert(7), cert(11), cert(13));
        for (class, value) in [
            (vec![0u8, 0, 0, 1], trusted.clone()),
            (vec![0, 0, 0, 1], distrusted.clone()),
            (vec![0, 0, 0, 1], kept.clone()),
            (vec![0, 0, 0, 3], trusted.clone()),
            (vec![0, 0, 0, 1], vec![1, 2, 3]),
        ] {
            db.execute("insert into nssPublic (a0, a11) values (?1, ?2)", (class, value)).unwrap();
        }
        let sha1 = |d: &[u8]| brevduva_core::secure::x509::Hash::Sha1.digest(d);
        for (der, value) in [(&trusted, CKT_NSS_TRUSTED), (&distrusted, CKT_NSS_NOT_TRUSTED)] {
            db.execute(
                &format!("insert into nssPublic (a0, {CKA_CERT_SHA1_HASH}, {CKA_TRUST_EMAIL_PROTECTION}) values (?1, ?2, ?3)"),
                (CKO_NSS_TRUST.to_be_bytes().to_vec(), sha1(der), value.to_be_bytes().to_vec()),
            )
            .unwrap();
        }
        drop(db);
        let found = nss_direct(&file);
        assert_eq!(found.len(), 2);
        let body = |p: &str| -> Vec<u8> {
            use base64::Engine;
            let b64: String = p.lines().filter(|l| !l.starts_with("-----")).collect();
            base64::engine::general_purpose::STANDARD.decode(b64).unwrap()
        };
        assert!(found[0].0.lines().all(|l| l.len() <= 64));
        assert_eq!((body(&found[0].0), found[0].1), (trusted, false));
        assert_eq!((body(&found[1].0), found[1].1), (distrusted, true));
        assert!(found[1].0.starts_with("-----BEGIN DISTRUSTED CERTIFICATE-----"));
        assert!(nss_direct(&dir.join("none.db")).is_empty());
        std::fs::write(dir.join("other.db"), "not sqlite").unwrap();
        assert!(nss_direct(&dir.join("other.db")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
