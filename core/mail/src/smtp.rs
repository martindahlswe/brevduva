//! SMTP (lettre): signing in to the outgoing server, and sending finished messages as they are (the envelope apart).

use lettre::AsyncSmtpTransport;
use lettre::Tokio1Executor;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};

use crate::{CONNECT_TIMEOUT, Security, Server};

const WHAT: &str = "outgoing mail server";

/// A failure in words for the user, and whether sending it again later can help.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct SmtpError(pub String, pub Failure);

/// What kind of failure it was, for the outbox: try again later, wait for the connection, or stop and say why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// No network (no route, the name can't be looked up): wait for the connection, without counting tries.
    Offline,
    /// It may work in a moment: a connection that dropped or timed out, the server busy (4xx).
    Temporary,
    /// Trying again won't help until something changes: a refused recipient or sign-in, a message too large (5xx).
    Permanent,
}

impl SmtpError {
    fn permanent(message: String) -> Self {
        SmtpError(message, Failure::Permanent)
    }
}

/// The transport for `server`, signed in with its login (`login`), or not: a server that offers no AUTH at all (a
/// local relay, a test server) is used without signing in, as nodemailer does.
pub fn transport(server: &Server, login: bool) -> Result<AsyncSmtpTransport<Tokio1Executor>, SmtpError> {
    let params = || {
        TlsParameters::builder(server.host.clone())
            .build_rustls()
            .map_err(|e| SmtpError::permanent(format!("TLS could not be set up for {}: {e}", server.host)))
    };
    let tls = match server.security {
        Security::Tls => Tls::Wrapper(params()?),
        Security::Starttls => Tls::Required(params()?),
        Security::None => Tls::None,
    };
    let b = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(server.host.clone())
        .port(server.port)
        .tls(tls)
        .timeout(Some(CONNECT_TIMEOUT));
    Ok(if login { b.credentials(Credentials::new(server.username.clone(), server.password.clone())) } else { b }.build())
}

/// Connects and signs in, then says goodbye.
pub async fn check(server: &Server) -> Result<(), SmtpError> {
    let mut r = tokio::time::timeout(CONNECT_TIMEOUT, transport(server, true)?.test_connection()).await;
    if let Ok(Err(e)) = &r
        && offers_no_login(e)
    {
        r = tokio::time::timeout(CONNECT_TIMEOUT, transport(server, false)?.test_connection()).await;
    }
    match r {
        Err(_) => Err(SmtpError(format!("The {WHAT} {} did not answer in time.", server.host), Failure::Temporary)),
        Ok(Ok(true)) => Ok(()),
        Ok(Ok(false)) => Err(SmtpError(format!("The {WHAT} {} closed the connection.", server.host), Failure::Temporary)),
        Ok(Err(e)) => Err(failure(server, &e)),
    }
}

/// Sends `raw` (a finished message) from `from` to `to` (the envelope: Bcc recipients included, nothing read from the
/// message's own headers). A server that offers no sign-in is used without one, as in [`check`].
pub async fn send(server: &Server, from: &str, to: &[String], raw: &[u8]) -> Result<(), SmtpError> {
    use lettre::AsyncTransport;
    use lettre::address::{Address, Envelope};
    let addr = |a: &str| a.parse::<Address>().map_err(|_| SmtpError::permanent(format!("\"{a}\" is not an address the {WHAT} can be given.")));
    let to: Vec<Address> = to.iter().map(|a| addr(a)).collect::<Result<_, _>>()?;
    let envelope = Envelope::new(Some(addr(from)?), to).map_err(|e| SmtpError::permanent(format!("The message has no recipients ({e}).")))?;
    let mut r = transport(server, true)?.send_raw(&envelope, raw).await;
    if let Err(e) = &r
        && offers_no_login(e)
    {
        r = transport(server, false)?.send_raw(&envelope, raw).await;
    }
    r.map(|_| ()).map_err(|e| failure(server, &e))
}

/// The server advertised no AUTH mechanism lettre knows (nodemailer then goes on without signing in).
pub fn offers_no_login(e: &lettre::transport::smtp::Error) -> bool {
    e.is_client() && e.to_string().contains("No compatible authentication mechanism")
}

/// The error in words, and what kind of failure it is.
fn failure(server: &Server, e: &lettre::transport::smtp::Error) -> SmtpError {
    // a connection error carries the io::Error underneath
    let mut src: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(e);
    while let Some(s) = src {
        if let Some(io) = s.downcast_ref::<std::io::Error>() {
            return SmtpError(crate::connect_error(WHAT, &server.host, server.port, io), io_failure(io));
        }
        src = s.source();
    }
    if e.is_timeout() {
        return SmtpError(format!("The {WHAT} {} did not answer in time.", server.host), Failure::Temporary);
    }
    if e.is_tls() {
        return SmtpError::permanent(format!("A secure connection to the {WHAT} {} could not be made ({e}). Check the security setting and the port.", server.host));
    }
    if let Some(code) = e.status() {
        let code: u16 = code.to_string().parse().unwrap_or(0);
        let text = e.to_string();
        // "permanent error (550): 5.1.1 <bo@x>: Recipient address rejected" → the server's own words
        let said = text.split_once("): ").map(|(_, t)| t.trim()).unwrap_or("");
        return refused(code, said);
    }
    if e.is_client() {
        return SmtpError::permanent(format!("Could not use the {WHAT} {}: {e}", server.host));
    }
    // a broken reply, the connection gone: worth another try
    SmtpError(format!("Could not use the {WHAT} {}: {e}", server.host), Failure::Temporary)
}

/// No network at all (rather than the server saying no): the outbox waits for the connection.
fn io_failure(e: &std::io::Error) -> Failure {
    use std::io::ErrorKind::*;
    let text = e.to_string();
    let offline = matches!(e.kind(), NotFound | AddrNotAvailable | NetworkUnreachable | HostUnreachable | NetworkDown)
        || ["failed to lookup address", "nodename nor servname", "Network is unreachable", "No route to host", "Name or service not known", "Temporary failure in name resolution"]
            .iter()
            .any(|p| text.contains(p));
    if offline { Failure::Offline } else { Failure::Temporary }
}

/// The server answered `code` with `said`: in plain words, with what to do, and whether trying again can help.
pub fn refused(code: u16, said: &str) -> SmtpError {
    let lower = said.to_lowercase();
    let server = if said.is_empty() { String::new() } else { format!(" (the server said: {said})") };
    if matches!(code, 530 | 534 | 535) {
        return SmtpError::permanent("The outgoing mail server did not accept the sign-in. Check the password (or app password) in the account settings, then send it again.".into());
    }
    if (400..500).contains(&code) {
        return SmtpError(format!("The outgoing mail server is busy or can't take the message right now{server}."), Failure::Temporary);
    }
    if code == 552 || lower.contains("5.3.4") || lower.contains("too large") || lower.contains("too big") || lower.contains("size limit") || (lower.contains("exceeds") && lower.contains("size")) {
        return SmtpError::permanent(
            "The message is too large for the outgoing mail server. Remove or shrink attachments (or share them as a link), then send it again.".into(),
        );
    }
    let address = said
        .split(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == ',' || c == ';' || c == '"' || c == '\'')
        .map(|w| w.trim_end_matches([':', '.']))
        .find(|w| w.contains('@') && !w.starts_with('@') && !w.ends_with('@'));
    let no_such = ["5.1.1", "5.1.0", "unknown", "no such", "does not exist", "doesn't exist", "not found", "invalid recipient", "user unknown", "mailbox unavailable", "recipient address rejected"]
        .iter()
        .any(|p| lower.contains(p));
    match address {
        Some(a) if no_such => SmtpError::permanent(format!("The server refused {a}: no such address. Check the address, then send it again.")),
        Some(a) if matches!(code, 550 | 551 | 553) => SmtpError::permanent(format!("The server refused {a}{server}. Check the address, then send it again.")),
        None if no_such && matches!(code, 550 | 551 | 553) => {
            SmtpError::permanent(format!("The server refused a recipient: no such address{server}. Check the addresses, then send it again."))
        }
        _ => SmtpError::permanent(format!("The outgoing mail server refused the message{server}.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_server_is_tried_again() {
        let e = refused(421, "4.7.0 Try again later");
        assert_eq!(e.1, Failure::Temporary);
        assert!(e.0.contains("busy"), "{}", e.0);
        assert_eq!(refused(451, "").1, Failure::Temporary);
    }

    #[test]
    fn a_refused_recipient_stops_and_says_who() {
        let e = refused(550, "5.1.1 <bo@x.test>: Recipient address rejected: User unknown in virtual mailbox table");
        assert_eq!(e.1, Failure::Permanent);
        assert_eq!(e.0, "The server refused bo@x.test: no such address. Check the address, then send it again.");
        let e = refused(553, "sorry, relaying denied for ann@y.test");
        assert!(e.0.starts_with("The server refused ann@y.test (the server said:"), "{}", e.0);
    }

    #[test]
    fn sign_in_and_size_are_permanent() {
        let e = refused(535, "5.7.8 Authentication failed");
        assert_eq!(e.1, Failure::Permanent);
        assert!(e.0.contains("sign-in"));
        let e = refused(552, "5.3.4 Message size exceeds fixed limit");
        assert_eq!(e.1, Failure::Permanent);
        assert!(e.0.contains("too large"));
        assert_eq!(refused(554, "5.7.1 Spam").1, Failure::Permanent);
    }

    #[test]
    fn no_network_waits_for_the_connection() {
        use std::io::{Error, ErrorKind};
        assert_eq!(io_failure(&Error::other("failed to lookup address information: nodename nor servname provided")), Failure::Offline);
        assert_eq!(io_failure(&Error::from(ErrorKind::NetworkUnreachable)), Failure::Offline);
        assert_eq!(io_failure(&Error::from(ErrorKind::ConnectionRefused)), Failure::Temporary);
        assert_eq!(io_failure(&Error::from(ErrorKind::ConnectionReset)), Failure::Temporary);
    }
}
