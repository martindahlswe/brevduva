//! People's certificates that this computer keeps (src/certstore.ts, as the Electron app and 0.12's launcher read them):
//! the keychains on a Mac (the login keychain, where Keychain Access and Mail put them), the "Other People", "Personal"
//! and "Trusted People" stores on Windows (where Outlook puts them), and the shared NSS database on Linux (~/.pki/nssdb:
//! Evolution, Chromium). They are written to one PEM file that the core reads: a signed message whose certificate is
//! among them counts as trusted for the addresses the certificate names. The core ignores CA certificates and ones
//! without an address, so everything found is written as it is. Only public certificates are read: nothing here asks
//! for a password or touches private keys.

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

/// The certificates in `text`, as PEM blocks.
fn pems(text: &str) -> Vec<String> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(b) = rest.find(BEGIN) {
        let after = &rest[b..];
        let Some(e) = after.find(END) else { break };
        out.push(after[..e + END.len()].to_string());
        rest = &after[e + END.len()..];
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

#[cfg(target_os = "macos")]
fn read() -> Vec<String> {
    // the keychain search list (login and System); certificates are not secret, so no access prompt is shown
    run("/usr/bin/security", &["find-certificate", "-a", "-p"]).map(|t| pems(&t)).unwrap_or_default()
}

#[cfg(windows)]
fn read() -> Vec<String> {
    let script = "$ErrorActionPreference='SilentlyContinue';\
        foreach ($s in 'AddressBook','My','TrustedPeople') { Get-ChildItem -Path ('Cert:\\CurrentUser\\' + $s) | ForEach-Object {\
         '-----BEGIN CERTIFICATE-----'; [Convert]::ToBase64String($_.RawData, 'InsertLineBreaks'); '-----END CERTIFICATE-----' } }";
    run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", script]).map(|t| pems(&t)).unwrap_or_default()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn read() -> Vec<String> {
    let Some(home) = std::env::var_os("HOME") else { return Vec::new() };
    let db = Path::new(&home).join(".pki").join("nssdb");
    if !db.join("cert9.db").exists() {
        return Vec::new();
    }
    let arg = format!("sql:{}", db.display());
    // certutil comes with libnss3-tools, which many desktops don't install: then nothing (0.12 read the database itself)
    let Some(list) = run("certutil", &["-L", "-d", &arg]) else { return Vec::new() };
    let mut names: Vec<String> = Vec::new();
    for line in list.lines() {
        // "Name    u,u,u": the name, then the trust flags
        let t = line.trim_end();
        let Some((name, flags)) = t.rsplit_once(char::is_whitespace) else { continue };
        if flags.split(',').count() == 3 && flags.chars().all(|c| c == ',' || c.is_ascii_alphabetic()) {
            let n = name.trim().to_string();
            if !n.is_empty() && !names.contains(&n) {
                names.push(n);
            }
        }
    }
    names.iter().filter_map(|n| run("certutil", &["-L", "-d", &arg, "-n", n, "-a"])).flat_map(|t| pems(&t)).collect()
}

/// Writes the certificates to `file` when they changed (the core reads the file again when it changes). Returns how
/// many there are, or None when nothing was written.
pub fn sync(file: &Path) -> Option<usize> {
    let mut certs: Vec<String> = Vec::new();
    for c in read().into_iter().map(|c| c.trim().to_string()) {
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
        assert_eq!(pems(t), vec!["-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----", "-----BEGIN CERTIFICATE-----\nBBB\n-----END CERTIFICATE-----"]);
        assert!(pems("-----BEGIN CERTIFICATE-----\nno end").is_empty());
    }
}
