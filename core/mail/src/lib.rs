//! Mail: IMAP sync (folders, headers, flags, IDLE, CONDSTORE/QRESYNC, the window of synced months, shared folders),
//! SMTP sending, MIME parsing and building, conversations, search, the offline queue and the outbox (undo send, send
//! later).
//!
//! So far (phase 2, step 6): signing in to a mail server to test an account ([`imap`], [`smtp`], [`test_servers`]),
//! finding a domain's servers ([`discover`]), cleaning a pasted HTML signature ([`signature`]), syncing ([`mailbox`],
//! [`headers`]), reading ([`body`], [`parts`], [`sanitize`], [`auth`], [`listunsub`], [`mdn`]) and writing mail
//! ([`compose`], [`smtp::send`]).
//!
//! Part of brevduva-core: no HTTP, Tauri or UI types here (`scripts/check-core.sh`).

pub mod acl;
pub mod auth;
pub mod body;
pub mod category;
pub mod compose;
pub mod discover;
#[cfg(any(test, feature = "test-support"))]
pub mod fake_imap;
#[cfg(any(test, feature = "test-support"))]
pub mod fake_smtp;
pub mod headers;
pub mod imap;
mod imap_dates;
pub mod inline_styles;
pub mod invite;
pub mod listunsub;
pub mod mailbox;
pub mod mdn;
pub mod notify;
pub mod parts;
pub mod reopened;
pub mod sanitize;
#[cfg(any(test, feature = "test-support"))]
pub mod scripted;
pub mod shown;
pub mod signature;
pub mod smtp;
mod special_use;
mod special_use_names;
mod tls;
mod utf7;
pub mod wire;

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// How long connecting and signing in may take before the server counts as not answering.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Whether a password may go to this address over a connection without encryption (security "None"): only to this
/// computer and the local network (private, link-local and shared address space: a home server, a VPN, Proton Bridge,
/// the test servers). Anywhere else it could be read on the way (RFC 9051 §11.1, RFC 4954 §4, RFC 8314 §5).
pub fn password_may_go_plain(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    let v4 = |a: std::net::Ipv4Addr| {
        let [b0, b1, ..] = a.octets();
        // 100.64.0.0/10: shared address space (carrier-grade NAT, Tailscale)
        a.is_loopback() || a.is_private() || a.is_link_local() || (b0 == 100 && (64..128).contains(&b1))
    };
    match ip {
        IpAddr::V4(a) => v4(a),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(m) => v4(m),
            // fc00::/7 unique local, fe80::/10 link-local
            None => a.is_loopback() || (a.segments()[0] & 0xfe00) == 0xfc00 || (a.segments()[0] & 0xffc0) == 0xfe80,
        },
    }
}

/// Said when a password would go unencrypted to a server on the internet.
pub fn plain_password_refused(what: &str, host: &str) -> String {
    format!(
        "Brevduva won't send your password unencrypted to the {what} {host}: it is on the internet, where it could be read on the way. Choose TLS or STARTTLS for it under Security (\"None\" is only for this computer and your local network)."
    )
}

/// How a connection to a mail server is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS from the first byte (IMAP 993, SMTP 465).
    Tls,
    /// Plain first, then upgraded (IMAP 143, SMTP 587).
    Starttls,
    /// Unencrypted: a password goes only to this computer and the local network ([`password_may_go_plain`]).
    None,
}

impl Security {
    pub fn as_str(self) -> &'static str {
        match self {
            Security::Tls => "tls",
            Security::Starttls => "starttls",
            Security::None => "none",
        }
    }

    pub fn parse(s: &str) -> Option<Security> {
        match s {
            "tls" => Some(Security::Tls),
            "starttls" => Some(Security::Starttls),
            "none" => Some(Security::None),
            _ => None,
        }
    }
}

/// A mail server and the login to it.
#[derive(Clone, PartialEq, Eq)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // never the password, not even in a log
        write!(f, "{}@{}:{} ({})", self.username, self.host, self.port, self.security.as_str())
    }
}

/// What the IMAP server supports, as the account form shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Capabilities {
    pub condstore: bool,
    pub qresync: bool,
    pub idle: bool,
    #[serde(rename = "move")]
    pub move_: bool,
}

/// One server's answer to a test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tested<C> {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<C>,
}

/// Both servers' answers (NCMail's `TestResult`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TestResult {
    pub imap: Tested<Capabilities>,
    pub smtp: Tested<()>,
}

/// Signs in to both servers, at the same time, and says how each went. Nothing is kept.
pub async fn test_servers(imap: &Server, smtp: &Server) -> TestResult {
    let (i, s) = tokio::join!(imap::check(imap), smtp::check(smtp));
    TestResult {
        imap: match i {
            Ok(caps) => Tested { ok: true, error: None, capabilities: Some(caps) },
            Err(e) => Tested { ok: false, error: Some(e.to_string()), capabilities: None },
        },
        smtp: match s {
            Ok(()) => Tested { ok: true, error: None, capabilities: None },
            Err(e) => Tested { ok: false, error: Some(e.to_string()), capabilities: None },
        },
    }
}

/// A connection that couldn't be made, in words a person can act on. `what` is "mail server" or "outgoing mail server".
pub fn connect_error(what: &str, host: &str, port: u16, e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        ConnectionRefused => format!("The {what} {host} refused the connection on port {port}. Check the port."),
        TimedOut => format!("The {what} {host} did not answer in time."),
        NotFound => format!("The {what} address \"{host}\" could not be found."),
        _ if e.to_string().contains("failed to lookup address") || e.to_string().contains("nodename nor servname") => {
            format!("The {what} address \"{host}\" could not be found.")
        }
        _ => format!("Could not connect to the {what} {host}:{port}: {e}"),
    }
}

#[cfg(test)]
mod tests {
    /// Unencrypted, a password goes to this computer and the local network only.
    #[test]
    fn where_a_password_may_go_unencrypted() {
        let ok = |a: &str| super::password_may_go_plain(a.parse().unwrap());
        for a in [
            "127.0.0.1",
            "::1",
            "10.1.2.3",
            "172.16.0.9",
            "172.31.255.1",
            "192.168.1.20",
            "169.254.3.4",
            "100.101.102.103",
            "fd12:3456::1",
            "fe80::1",
            "::ffff:192.168.0.2",
        ] {
            assert!(ok(a), "{a}");
        }
        for a in ["8.8.8.8", "172.32.0.1", "100.128.0.1", "193.0.2.1", "2001:db8::1", "2a00:1450::5", "::ffff:8.8.8.8"]
        {
            assert!(!ok(a), "{a}");
        }
    }

    /// Every test user the Rust tests sign in as (uNN@example.test) is on the test stack's Dovecot, so a live test
    /// cannot fail in CI only because its user is missing there.
    #[test]
    fn the_test_stack_has_every_test_user() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let users = std::fs::read_to_string(root.join("testing/users")).unwrap();
        let known: Vec<&str> = users.lines().filter_map(|l| l.split(':').next()).collect();
        let mut missing = Vec::new();
        let mut dirs = vec![root.join("core"), root.join("adapters"), root.join("src-tauri/src")];
        while let Some(dir) = dirs.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = e.path();
                if path.is_dir() {
                    if !path.ends_with("target") && !path.ends_with("node_modules") {
                        dirs.push(path);
                    }
                    continue;
                }
                if path.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let b = text.as_bytes();
                for (i, _) in text.match_indices("@example.test") {
                    let digits = i >= 3 && b[i - 3] == b'u' && b[i - 2].is_ascii_digit() && b[i - 1].is_ascii_digit();
                    let word_start = i < 4 || !b[i - 4].is_ascii_alphanumeric();
                    if digits && word_start {
                        let user = &text[i - 3..i + "@example.test".len()];
                        if !known.contains(&user) {
                            missing.push(format!("{user} in {}", path.display()));
                        }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "add these to testing/users: {missing:?}");
    }
}
