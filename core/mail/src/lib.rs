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
pub mod headers;
pub mod invite;
pub mod imap;
pub mod inline_styles;
pub mod listunsub;
pub mod mailbox;
pub mod mdn;
pub mod notify;
pub mod parts;
pub mod sanitize;
pub mod signature;
pub mod smtp;
#[cfg(test)]
mod scripted;
mod special_use;
mod special_use_names;
mod tls;
mod utf7;

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// How long connecting and signing in may take before the server counts as not answering.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// How a connection to a mail server is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS from the first byte (IMAP 993, SMTP 465).
    Tls,
    /// Plain first, then upgraded (IMAP 143, SMTP 587).
    Starttls,
    /// Unencrypted (test servers only).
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
