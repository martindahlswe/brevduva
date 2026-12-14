//! SMTP (lettre): signing in to the outgoing server, and sending finished messages as they are (the envelope apart).

use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::TlsParameters;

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
    /// It failed after the message itself went (the connection lost, no answer to it): the server may have taken it,
    /// so it is never sent again by itself.
    MaybeSent,
}

impl SmtpError {
    fn permanent(message: String) -> Self {
        SmtpError(message, Failure::Permanent)
    }
}

/// Connects to `server` and signs in: over TLS, after STARTTLS, or (security "None") without encryption. A server that
/// offers no AUTH at all (a local relay, a test server) is used without signing in, as nodemailer does. Without
/// encryption the password only goes to this computer or the local network, checked against the address connected to
/// ([`crate::password_may_go_plain`]): a server elsewhere that asks for it is refused instead (RFC 4954 §4).
async fn open(server: &Server) -> Result<lettre::transport::smtp::client::AsyncSmtpConnection, SmtpError> {
    use lettre::transport::smtp::authentication::DEFAULT_MECHANISMS;
    use lettre::transport::smtp::client::AsyncSmtpConnection;
    use lettre::transport::smtp::extension::ClientId;
    let late = || SmtpError(format!("The {WHAT} {} did not answer in time.", server.host), Failure::Temporary);
    macro_rules! within {
        ($f:expr) => {
            match tokio::time::timeout(CONNECT_TIMEOUT, $f).await {
                Ok(Ok(v)) => Ok(v),
                Ok(Err(e)) => Err(failure(server, &e)),
                Err(_) => Err(late()),
            }
        };
    }
    let hello = ClientId::default();
    let params = || TlsParameters::builder(server.host.clone()).build_rustls().map_err(|e| failure(server, &e));
    // without encryption: the address is looked up here and connected to as such, so the one checked is the one used
    let (dial, plain_ok) = if server.security == Security::None {
        let found = match tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::lookup_host((server.host.as_str(), server.port))).await {
            Ok(Ok(mut a)) => a.next(),
            Ok(Err(e)) => return Err(SmtpError(crate::connect_error(WHAT, &server.host, server.port, &e), Failure::Offline)),
            Err(_) => return Err(late()),
        };
        let Some(addr) = found else { return Err(SmtpError(format!("The {WHAT} {} could not be found.", server.host), Failure::Offline)) };
        (addr.ip().to_string(), crate::password_may_go_plain(addr.ip()))
    } else {
        (server.host.clone(), true)
    };
    let wrapper = if server.security == Security::Tls { Some(params()?) } else { None };
    let mut conn = within!(AsyncSmtpConnection::connect_tokio1((dial.as_str(), server.port), Some(CONNECT_TIMEOUT), &hello, wrapper, None))?;
    let r = async {
        if server.security == Security::Starttls {
            within!(conn.starttls(params()?, &hello))?;
        }
        // a server that offers no sign-in is used without one (nodemailer does the same)
        if conn.server_info().get_auth_mechanism(DEFAULT_MECHANISMS).is_none() {
            return Ok(());
        }
        if !plain_ok {
            return Err(SmtpError::permanent(crate::plain_password_refused(WHAT, &server.host)));
        }
        let credentials = Credentials::new(server.username.clone(), server.password.clone());
        within!(conn.auth(DEFAULT_MECHANISMS, &credentials)).map(|_| ())
    }
    .await;
    match r {
        Ok(()) => Ok(conn),
        Err(e) => {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.abort()).await;
            Err(e)
        }
    }
}

/// Connects and signs in, then says goodbye.
pub async fn check(server: &Server) -> Result<(), SmtpError> {
    let mut conn = open(server).await?;
    let _ = tokio::time::timeout(CONNECT_TIMEOUT, conn.quit()).await;
    Ok(())
}

/// How long the server has, after the whole message went, to say it took it (spam and virus scanning can be slow).
const DATA_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);
/// Said of a send that failed once the message itself was on its way: the server may have taken it.
pub const MAYBE_SENT: &str = "It may have been delivered: check Sent before sending it again.";

/// Sends `raw` (a finished message) from `from` to `to` (the envelope: Bcc recipients included, nothing read from the
/// message's own headers). A server that offers no sign-in is used without one, as in [`check`].
///
/// A failure before the message itself went (connecting, signing in, a recipient or DATA refused) delivered nothing and
/// may be tried again. Once the message went, only the server's own answer says it wasn't taken: anything else (the
/// connection lost, no answer in time) may have delivered it, and is [`Failure::MaybeSent`].
pub async fn send(server: &Server, from: &str, to: &[String], raw: &[u8]) -> Result<(), SmtpError> {
    use lettre::address::{Address, Envelope};
    use lettre::transport::smtp::commands::{Data, Mail, Rcpt};
    use lettre::transport::smtp::extension::{Extension, MailBodyParameter, MailParameter};
    let addr = |a: &str| a.parse::<Address>().map_err(|_| SmtpError::permanent(format!("\"{a}\" is not an address the {WHAT} can be given.")));
    let to: Vec<Address> = to.iter().map(|a| addr(a)).collect::<Result<_, _>>()?;
    let envelope = Envelope::new(Some(addr(from)?), to).map_err(|e| SmtpError::permanent(format!("The message has no recipients ({e}).")))?;
    let late = || SmtpError(format!("The {WHAT} {} did not answer in time.", server.host), Failure::Temporary);
    // one step before the message itself: a failure or no answer there can't have delivered anything
    macro_rules! before {
        ($f:expr) => {
            match tokio::time::timeout(CONNECT_TIMEOUT, $f).await {
                Ok(Ok(v)) => Ok(v),
                Ok(Err(e)) => Err(failure(server, &e)),
                Err(_) => Err(late()),
            }
        };
    }
    let mut conn = open(server).await?;
    let r = async {
        let mut options = Vec::new();
        let non_ascii = envelope.from().is_some_and(|a| !AsRef::<str>::as_ref(a).is_ascii()) || envelope.to().iter().any(|a| !AsRef::<str>::as_ref(a).is_ascii());
        if non_ascii {
            if !conn.server_info().supports_feature(Extension::SmtpUtfEight) {
                return Err(SmtpError::permanent(format!("The {WHAT} {} does not take addresses with letters outside English (SMTPUTF8).", server.host)));
            }
            options.push(MailParameter::SmtpUtfEight);
        }
        if !raw.is_ascii() {
            if !conn.server_info().supports_feature(Extension::EightBitMime) {
                return Err(SmtpError::permanent(format!("The {WHAT} {} does not take 8-bit messages (8BITMIME).", server.host)));
            }
            options.push(MailParameter::Body(MailBodyParameter::EightBitMime));
        }
        before!(conn.command(Mail::new(envelope.from().cloned(), options)))?;
        for to in envelope.to() {
            before!(conn.command(Rcpt::new(to.clone(), vec![])))?;
        }
        // the reply to DATA itself (354, or a refusal) still comes before any of the message
        let go = before!(conn.command(Data))?;
        if go.code().to_string() != "354" {
            return Err(SmtpError(format!("Could not use the {WHAT} {}: it did not take the message after DATA ({}).", server.host, go.code()), Failure::Temporary));
        }
        // from here on the server may take the message: only its own answer says it didn't
        match tokio::time::timeout(DATA_TIMEOUT, conn.message(raw)).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(after_data(failure(server, &e), &e)),
            Err(_) => Err(SmtpError(format!("The {WHAT} {} did not confirm the message in time. {MAYBE_SENT}", server.host), Failure::MaybeSent)),
        }
    }
    .await;
    if r.is_ok() {
        let _ = tokio::time::timeout(CONNECT_TIMEOUT, conn.quit()).await;
    } else {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.abort()).await;
    }
    r
}

/// A failure once the message itself went: the server's own answer (4xx, 5xx) says it wasn't taken; anything else (the
/// connection lost, a broken reply) may have delivered it.
fn after_data(f: SmtpError, e: &lettre::transport::smtp::Error) -> SmtpError {
    if e.status().is_some() { f } else { SmtpError(format!("{} {MAYBE_SENT}", f.0.trim_end()), Failure::MaybeSent) }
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

    /// The envelope's addresses go through lettre's own address check: a line break in one can't add a command.
    #[test]
    fn an_envelope_address_with_a_line_break_is_refused() {
        use lettre::address::Address;
        for bad in ["a@x.test\r\nRCPT TO:<b@y.test>", "a\r@x.test", "a@x.test\n", "a b@x.test"] {
            assert!(bad.parse::<Address>().is_err(), "{bad:?}");
        }
        assert!("a@x.test".parse::<Address>().is_ok());
    }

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

    /// A test SMTP server on 127.0.0.1 that hangs up when it gets `hang_up_at` (a command, or "." for the end of the
    /// message, after which it never answers), else answers every step as a server that took the message.
    async fn fake_server(hang_up_at: &'static str) -> Server {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (s, _) = listener.accept().await.unwrap();
            let (r, mut w) = s.into_split();
            let mut r = BufReader::new(r);
            w.write_all(b"220 test ESMTP\r\n").await.unwrap();
            let mut in_data = false;
            let mut line = String::new();
            while { line.clear(); r.read_line(&mut line).await.unwrap_or(0) > 0 } {
                if in_data {
                    if line == ".\r\n" {
                        if hang_up_at == "." {
                            return;
                        }
                        in_data = false;
                        w.write_all(b"250 queued\r\n").await.unwrap();
                    }
                    continue;
                }
                let verb = line.split([' ', '\r']).next().unwrap_or("").to_uppercase();
                if verb == hang_up_at {
                    return;
                }
                let reply: &[u8] = match verb.as_str() {
                    "EHLO" => b"250-test\r\n250 8BITMIME\r\n",
                    "DATA" => {
                        in_data = true;
                        b"354 go on\r\n"
                    }
                    "QUIT" => b"221 bye\r\n",
                    _ => b"250 ok\r\n",
                };
                w.write_all(reply).await.unwrap();
            }
        });
        Server { host: "127.0.0.1".into(), port, security: Security::None, username: "u".into(), password: "p".into() }
    }

    #[tokio::test]
    async fn only_a_failure_before_the_message_went_is_tried_again() {
        let raw = b"From: me@x.test\r\nTo: bo@x.test\r\nSubject: Hi\r\n\r\nHello\r\n";
        let to = ["bo@x.test".to_string()];
        send(&fake_server("none").await, "me@x.test", &to, raw).await.unwrap();
        // the connection lost at MAIL, RCPT or DATA: nothing was delivered, tried again later
        for at in ["MAIL", "RCPT", "DATA"] {
            let e = send(&fake_server(at).await, "me@x.test", &to, raw).await.unwrap_err();
            assert_eq!(e.1, Failure::Temporary, "{at}: {}", e.0);
            assert!(!e.0.contains(MAYBE_SENT), "{at}: {}", e.0);
        }
        // lost after the message went: the server may have taken it, never tried again by itself
        let e = send(&fake_server(".").await, "me@x.test", &to, raw).await.unwrap_err();
        assert_eq!(e.1, Failure::MaybeSent, "{}", e.0);
        assert!(e.0.ends_with(MAYBE_SENT), "{}", e.0);
    }
}
