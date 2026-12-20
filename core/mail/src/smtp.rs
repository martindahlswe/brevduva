//! SMTP (lettre): signing in to the outgoing server, and sending finished messages as they are (the envelope apart).

use std::pin::Pin;
use std::task::{Context, Poll};

use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::AsyncTokioStream;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;

use crate::{CONNECT_TIMEOUT, Security, Server, tls};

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
    // without encryption: the address is looked up here and connected to as such, so the one checked is the one used
    let (dial, plain_ok) = if server.security == Security::None {
        let found =
            match tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::lookup_host((server.host.as_str(), server.port)))
                .await
            {
                Ok(Ok(mut a)) => a.next(),
                Ok(Err(e)) => {
                    return Err(SmtpError(crate::connect_error(WHAT, &server.host, server.port, &e), Failure::Offline));
                }
                Err(_) => return Err(late()),
            };
        let Some(addr) = found else {
            return Err(SmtpError(format!("The {WHAT} {} could not be found.", server.host), Failure::Offline));
        };
        (addr.ip().to_string(), crate::password_may_go_plain(addr.ip()))
    } else {
        (server.host.clone(), true)
    };
    // TLS (from the start, or after STARTTLS) is made here, with the same checks as the incoming server's
    // ([`tls::config`]: the system's own judgement of the certificate), and the encrypted connection handed to lettre
    let mut conn = match server.security {
        Security::None => within!(AsyncSmtpConnection::connect_tokio1(
            (dial.as_str(), server.port),
            Some(CONNECT_TIMEOUT),
            &hello,
            None,
            None
        ))?,
        Security::Tls | Security::Starttls => {
            let stream = match tokio::time::timeout(CONNECT_TIMEOUT, encrypted(server, &hello)).await {
                Ok(r) => r?,
                Err(_) => return Err(late()),
            };
            within!(AsyncSmtpConnection::connect_with_transport(stream, &hello))?
        }
    };
    let r = async {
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

/// A TLS connection to `server`: from the first byte (security "TLS"), or after STARTTLS on a plain one. The greeting,
/// EHLO and STARTTLS are read straight off the socket a byte at a time, so nothing sent before the encryption is read
/// as if it came after it; the TLS handshake starts on a clean stream.
async fn encrypted(
    server: &Server,
    hello: &lettre::transport::smtp::extension::ClientId,
) -> Result<Box<dyn AsyncTokioStream>, SmtpError> {
    let host = server.host.as_str();
    let io = |e: std::io::Error| SmtpError(crate::connect_error(WHAT, host, server.port, &e), io_failure(&e));
    let mut tcp = TcpStream::connect((host, server.port)).await.map_err(io)?;
    if server.security == Security::Tls {
        let tls = handshake(tcp, host).await?;
        return Ok(Box::new(tls));
    }
    let (code, said) = bare_reply(&mut tcp).await.map_err(io)?;
    if code != 220 {
        return Err(refused(code, &said.join(" ")));
    }
    tcp.write_all(format!("EHLO {hello}\r\n").as_bytes()).await.map_err(io)?;
    let (code, said) = bare_reply(&mut tcp).await.map_err(io)?;
    if code != 250 {
        return Err(refused(code, &said.join(" ")));
    }
    let offers_starttls =
        said.iter().skip(1).any(|l| l.split_whitespace().next().is_some_and(|k| k.eq_ignore_ascii_case("STARTTLS")));
    if !offers_starttls {
        return Err(SmtpError::permanent(format!(
            "The {WHAT} {host} does not offer STARTTLS. Choose TLS (port 465) or check the port under Security."
        )));
    }
    tcp.write_all(b"STARTTLS\r\n").await.map_err(io)?;
    let (code, said) = bare_reply(&mut tcp).await.map_err(io)?;
    if code != 220 {
        return Err(refused(code, &said.join(" ")));
    }
    let tls = handshake(tcp, host).await?;
    // lettre starts by reading a greeting, then says EHLO again (RFC 3207 §4.2): the greeting is the server's 220 above
    Ok(Box::new(Greeted { greeting: b"220 STARTTLS done\r\n".to_vec(), at: 0, inner: tls }))
}

/// The TLS handshake over `tcp`, checked by [`tls::config`].
async fn handshake(tcp: TcpStream, host: &str) -> Result<Tls, SmtpError> {
    let config = tls::config().map_err(SmtpError::permanent)?;
    let name = rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|_| SmtpError::permanent(format!("\"{host}\" is not a server address.")))?;
    match tokio_rustls::TlsConnector::from(config).connect(name, tcp).await {
        Ok(s) => Ok(Tls(s)),
        // a certificate or protocol refused stays refused; a connection lost on the way may work another time
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            Err(SmtpError::permanent(tls::handshake_error(WHAT, host, &e)))
        }
        Err(e) => Err(SmtpError(tls::handshake_error(WHAT, host, &e), io_failure(&e))),
    }
}

/// One reply (all its lines) read a byte at a time: its code and each line's text.
async fn bare_reply(tcp: &mut TcpStream) -> std::io::Result<(u16, Vec<String>)> {
    let broken = || std::io::Error::new(std::io::ErrorKind::InvalidData, "the server's answer could not be read");
    let mut lines = Vec::new();
    loop {
        let mut v = Vec::new();
        loop {
            let b = tcp.read_u8().await?;
            if b == b'\n' {
                break;
            }
            v.push(b);
            if v.len() > 4096 {
                return Err(broken());
            }
        }
        let line = String::from_utf8_lossy(&v).trim_end_matches('\r').to_string();
        let code: u16 = line.get(..3).and_then(|c| c.parse().ok()).ok_or_else(broken)?;
        let more = line.as_bytes().get(3) == Some(&b'-');
        lines.push(line.get(4..).unwrap_or("").to_string());
        if !more {
            return Ok((code, lines));
        }
        if lines.len() > 200 {
            return Err(broken());
        }
    }
}

/// A TLS connection as lettre takes one.
#[derive(Debug)]
struct Tls(tokio_rustls::client::TlsStream<TcpStream>);

impl AsyncTokioStream for Tls {
    fn peer_addr(&self) -> std::io::Result<std::net::SocketAddr> {
        self.0.get_ref().0.peer_addr()
    }
}

impl AsyncRead for Tls {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for Tls {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

/// A connection that reads `greeting` first: after STARTTLS, the greeting lettre waits for.
#[derive(Debug)]
struct Greeted<S> {
    greeting: Vec<u8>,
    at: usize,
    inner: S,
}

impl<S: AsyncTokioStream> AsyncTokioStream for Greeted<S> {
    fn peer_addr(&self) -> std::io::Result<std::net::SocketAddr> {
        self.inner.peer_addr()
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Greeted<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        if self.at < self.greeting.len() {
            let n = buf.remaining().min(self.greeting.len() - self.at);
            let at = self.at;
            buf.put_slice(&self.greeting[at..at + n]);
            self.at += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Greeted<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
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
    let addr = |a: &str| {
        a.parse::<Address>()
            .map_err(|_| SmtpError::permanent(format!("\"{a}\" is not an address the {WHAT} can be given.")))
    };
    let to: Vec<Address> = to.iter().map(|a| addr(a)).collect::<Result<_, _>>()?;
    let envelope = Envelope::new(Some(addr(from)?), to)
        .map_err(|e| SmtpError::permanent(format!("The message has no recipients ({e}).")))?;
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
        let non_ascii = envelope.from().is_some_and(|a| !AsRef::<str>::as_ref(a).is_ascii())
            || envelope.to().iter().any(|a| !AsRef::<str>::as_ref(a).is_ascii());
        if non_ascii {
            if !conn.server_info().supports_feature(Extension::SmtpUtfEight) {
                return Err(SmtpError::permanent(format!(
                    "The {WHAT} {} does not take addresses with letters outside English (SMTPUTF8).",
                    server.host
                )));
            }
            options.push(MailParameter::SmtpUtfEight);
        }
        if !raw.is_ascii() {
            if !conn.server_info().supports_feature(Extension::EightBitMime) {
                return Err(SmtpError::permanent(format!(
                    "The {WHAT} {} does not take 8-bit messages (8BITMIME).",
                    server.host
                )));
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
            return Err(SmtpError(
                format!(
                    "Could not use the {WHAT} {}: it did not take the message after DATA ({}).",
                    server.host,
                    go.code()
                ),
                Failure::Temporary,
            ));
        }
        // from here on the server may take the message: only its own answer says it didn't
        match tokio::time::timeout(DATA_TIMEOUT, conn.message(raw)).await {
            Ok(Ok(r)) if r.code().severity == lettre::transport::smtp::response::Severity::PositiveCompletion => Ok(()),
            // any other answer (a 3xx out of place) doesn't say it was taken, nor that it wasn't
            Ok(Ok(r)) => Err(SmtpError(
                format!("The {WHAT} {} answered the message unexpectedly ({}). {MAYBE_SENT}", server.host, r.code()),
                Failure::MaybeSent,
            )),
            Ok(Err(e)) => Err(after_data(failure(server, &e), &e)),
            Err(_) => Err(SmtpError(
                format!("The {WHAT} {} did not confirm the message in time. {MAYBE_SENT}", server.host),
                Failure::MaybeSent,
            )),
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
        || [
            "failed to lookup address",
            "nodename nor servname",
            "Network is unreachable",
            "No route to host",
            "Name or service not known",
            "Temporary failure in name resolution",
        ]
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
        return SmtpError(
            format!("The outgoing mail server is busy or can't take the message right now{server}."),
            Failure::Temporary,
        );
    }
    if code == 552
        || lower.contains("5.3.4")
        || lower.contains("too large")
        || lower.contains("too big")
        || lower.contains("size limit")
        || (lower.contains("exceeds") && lower.contains("size"))
    {
        return SmtpError::permanent(
            "The message is too large for the outgoing mail server. Remove or shrink attachments (or share them as a link), then send it again.".into(),
        );
    }
    let address = said
        .split(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == ',' || c == ';' || c == '"' || c == '\'')
        .map(|w| w.trim_end_matches([':', '.']))
        .find(|w| w.contains('@') && !w.starts_with('@') && !w.ends_with('@'));
    let no_such = [
        "5.1.1",
        "5.1.0",
        "unknown",
        "no such",
        "does not exist",
        "doesn't exist",
        "not found",
        "invalid recipient",
        "user unknown",
        "mailbox unavailable",
        "recipient address rejected",
    ]
    .iter()
    .any(|p| lower.contains(p));
    match address {
        Some(a) if no_such => SmtpError::permanent(format!(
            "The server refused {a}: no such address. Check the address, then send it again."
        )),
        Some(a) if matches!(code, 550 | 551 | 553) => {
            SmtpError::permanent(format!("The server refused {a}{server}. Check the address, then send it again."))
        }
        None if no_such && matches!(code, 550 | 551 | 553) => SmtpError::permanent(format!(
            "The server refused a recipient: no such address{server}. Check the addresses, then send it again."
        )),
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
        assert_eq!(
            io_failure(&Error::other("failed to lookup address information: nodename nor servname provided")),
            Failure::Offline
        );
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
            while {
                line.clear();
                r.read_line(&mut line).await.unwrap_or(0) > 0
            } {
                if in_data {
                    if line == ".\r\n" {
                        if hang_up_at == "." {
                            return;
                        }
                        in_data = false;
                        // "odd": an answer to the message that is neither taken (2xx) nor refused
                        w.write_all(if hang_up_at == "odd" { b"354 more?\r\n" } else { b"250 queued\r\n" })
                            .await
                            .unwrap();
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
        // an answer to the message that isn't "taken" doesn't count as sent, nor as not sent
        let e = send(&fake_server("odd").await, "me@x.test", &to, raw).await.unwrap_err();
        assert_eq!(e.1, Failure::MaybeSent, "{}", e.0);
        assert!(e.0.contains("354") && e.0.ends_with(MAYBE_SENT), "{}", e.0);
    }

    /// A plain server for STARTTLS: greets, answers EHLO with `ehlo`, and after STARTTLS's 220 sends `after` (not TLS).
    async fn starttls_server(ehlo: &'static [u8], after: &'static [u8]) -> Server {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (s, _) = listener.accept().await.unwrap();
            let (r, mut w) = s.into_split();
            let mut r = BufReader::new(r);
            w.write_all(b"220-test ESMTP\r\n220 ready\r\n").await.unwrap();
            let mut line = String::new();
            while {
                line.clear();
                r.read_line(&mut line).await.unwrap_or(0) > 0
            } {
                match line.trim_end().to_uppercase().split(' ').next().unwrap_or("") {
                    "EHLO" => w.write_all(ehlo).await.unwrap(),
                    "STARTTLS" => {
                        w.write_all(b"220 go ahead\r\n").await.unwrap();
                        let _ = w.write_all(after).await;
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                        return;
                    }
                    _ => w.write_all(b"500 what\r\n").await.unwrap(),
                }
            }
        });
        Server {
            host: "127.0.0.1".into(),
            port,
            security: Security::Starttls,
            username: "u".into(),
            password: "p".into(),
        }
    }

    #[tokio::test]
    async fn starttls_is_required_and_checked() {
        // not offered: refused, nothing sent unencrypted
        let e = check(&starttls_server(b"250-test\r\n250 AUTH PLAIN\r\n", b"").await).await.unwrap_err();
        assert_eq!(e.1, Failure::Permanent);
        assert!(e.0.contains("does not offer STARTTLS"), "{}", e.0);
        // offered, but what follows is no TLS (plain text after the 220): the handshake fails, no sign-in is sent
        let e = check(&starttls_server(b"250-test\r\n250-STARTTLS\r\n250 AUTH PLAIN\r\n", b"250 AUTH PLAIN\r\n").await)
            .await
            .unwrap_err();
        assert_eq!(e.1, Failure::Permanent, "{}", e.0);
        assert!(e.0.contains("secure connection") || e.0.contains("certificate"), "{}", e.0);
    }

    #[tokio::test]
    async fn a_reply_over_several_lines_is_read_whole() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let (mut s, _) = listener.accept().await.unwrap();
            s.write_all(b"250-mail.test\r\n250-SIZE 1000\r\n250 STARTTLS\r\nnext").await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        });
        let mut tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (code, lines) = bare_reply(&mut tcp).await.unwrap();
        assert_eq!((code, lines), (250, vec!["mail.test".to_string(), "SIZE 1000".into(), "STARTTLS".into()]));
        // nothing past the reply was read
        let mut rest = [0u8; 4];
        tcp.read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"next");
    }

    fn to(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// The message arrives as it was written: lines starting with a dot come through (dot-stuffing is undone by the
    /// server), and the envelope is the one given, not the headers.
    #[tokio::test]
    async fn a_message_arrives_whole_with_its_envelope() {
        use crate::fake_smtp::FakeSmtp;
        let fake = FakeSmtp::start().await;
        let raw = b"From: me@example.test\r\nTo: bo@example.test\r\nSubject: Dots\r\n\r\n.starts with a dot\r\n..two\r\n.\r\nend\r\n";
        send(&fake.server(), "me@example.test", &to(&["bo@example.test", "hidden@example.test"]), raw).await.unwrap();
        let taken = fake.taken();
        assert_eq!(taken.len(), 1);
        assert_eq!(
            (taken[0].from.as_str(), taken[0].to.clone()),
            ("me@example.test", to(&["bo@example.test", "hidden@example.test"]))
        );
        assert_eq!(taken[0].data, raw);
        // no sign-in offered: none tried; the session ends with QUIT
        let commands = fake.commands();
        assert!(!commands.iter().any(|c| c.starts_with("AUTH")), "{commands:?}");
        assert_eq!(commands.last().map(String::as_str), Some("QUIT"));
    }

    /// One recipient refused: nothing is sent to the others either, and the error says who, as a refusal to stop at.
    #[tokio::test]
    async fn a_refused_recipient_sends_nothing() {
        use crate::fake_smtp::{FakeSmtp, Reply};
        let fake = FakeSmtp::start().await;
        fake.on(
            "RCPT nobody@example.test",
            Reply::Say("550 5.1.1 <nobody@example.test>: Recipient address rejected: User unknown".into()),
        );
        let e = send(
            &fake.server(),
            "me@example.test",
            &to(&["bo@example.test", "nobody@example.test"]),
            b"Subject: x\r\n\r\nx\r\n",
        )
        .await
        .unwrap_err();
        assert_eq!(e.1, Failure::Permanent, "{}", e.0);
        assert_eq!(
            e.0,
            "The server refused nobody@example.test: no such address. Check the address, then send it again."
        );
        assert!(fake.taken().is_empty());
        assert!(!fake.commands().iter().any(|c| c == "DATA"), "{:?}", fake.commands());
    }

    /// The server's own answers decide: busy before the message (421, 451) may pass and is tried again; a refusal
    /// of the message itself once it was sent (554) is not, and says the server refused it, not that it may have gone.
    #[tokio::test]
    async fn the_servers_answer_says_whether_to_try_again() {
        use crate::fake_smtp::{FakeSmtp, Reply};
        let raw = b"Subject: x\r\n\r\nx\r\n";
        for (at, said, kind) in [
            ("CONNECT", "421 4.3.2 too busy, come back later", Failure::Temporary),
            ("MAIL", "451 4.3.0 try again", Failure::Temporary),
            ("DATA", "554 5.7.1 not from you", Failure::Permanent),
            (".", "554 5.7.1 looks like spam", Failure::Permanent),
            (".", "452 4.3.1 out of room", Failure::Temporary),
        ] {
            let fake = FakeSmtp::start().await;
            fake.on(at, Reply::Say(said.into()));
            let e = send(&fake.server(), "me@example.test", &to(&["bo@example.test"]), raw).await.unwrap_err();
            assert_eq!(e.1, kind, "{at} {said}: {}", e.0);
            assert!(!e.0.contains(MAYBE_SENT), "{at}: {}", e.0);
            assert!(fake.taken().is_empty());
        }
    }

    /// A sign-in the server offers is made (to 127.0.0.1 without encryption, which may be given a password); a refused
    /// one stops sending, as a sign-in problem, before any message goes.
    #[tokio::test]
    async fn a_refused_sign_in_stops_before_the_message() {
        use crate::fake_smtp::{FakeSmtp, Reply};
        let fake = FakeSmtp::with_extensions(&["8BITMIME", "AUTH PLAIN"]).await;
        send(&fake.server(), "me@example.test", &to(&["bo@example.test"]), b"Subject: x\r\n\r\nx\r\n").await.unwrap();
        assert!(fake.commands().iter().any(|c| c.starts_with("AUTH PLAIN")), "{:?}", fake.commands());
        check(&fake.server()).await.unwrap();
        fake.on("AUTH", Reply::Say("535 5.7.8 Authentication credentials invalid".into()));
        let e = send(&fake.server(), "me@example.test", &to(&["bo@example.test"]), b"Subject: x\r\n\r\nx\r\n")
            .await
            .unwrap_err();
        assert_eq!(e.1, Failure::Permanent);
        assert!(e.0.contains("sign-in"), "{}", e.0);
        assert_eq!(fake.taken().len(), 1);
        let e = check(&fake.server()).await.unwrap_err();
        assert!(e.0.contains("sign-in"), "{}", e.0);
    }

    /// 8-bit text and addresses outside English need the server to say it takes them; asked for when it does, and
    /// refused before anything goes when it doesn't.
    #[tokio::test]
    async fn eight_bit_mail_needs_the_server_to_take_it() {
        use crate::fake_smtp::FakeSmtp;
        let raw = "Subject: Hälsningar\r\n\r\nGrüße\r\n".as_bytes();
        let plain = FakeSmtp::with_extensions(&[]).await;
        let e = send(&plain.server(), "me@example.test", &to(&["bo@example.test"]), raw).await.unwrap_err();
        assert_eq!(e.1, Failure::Permanent);
        assert!(e.0.contains("8BITMIME"), "{}", e.0);
        let e = send(&plain.server(), "me@example.test", &to(&["björn@example.test"]), b"Subject: x\r\n\r\nx\r\n")
            .await
            .unwrap_err();
        assert!(e.0.contains("SMTPUTF8"), "{}", e.0);
        assert!(plain.taken().is_empty());
        let full = FakeSmtp::with_extensions(&["8BITMIME", "SMTPUTF8"]).await;
        send(&full.server(), "me@example.test", &to(&["björn@example.test"]), raw).await.unwrap();
        let mail = full.commands().into_iter().find(|c| c.starts_with("MAIL")).unwrap();
        assert!(mail.contains("BODY=8BITMIME") && mail.contains("SMTPUTF8"), "{mail}");
        assert_eq!(full.taken()[0].data, raw);
    }

    /// No server at the address: the connection is refused, a failure that may pass.
    #[tokio::test]
    async fn no_server_listening_is_tried_again() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let server = Server {
            host: "127.0.0.1".into(),
            port,
            security: Security::None,
            username: "u".into(),
            password: "p".into(),
        };
        let e =
            send(&server, "me@example.test", &to(&["bo@example.test"]), b"Subject: x\r\n\r\nx\r\n").await.unwrap_err();
        assert_eq!(e.1, Failure::Temporary, "{}", e.0);
    }

    /// Addresses that can't be given to a server are refused before connecting.
    #[tokio::test]
    async fn a_bad_envelope_is_refused_before_connecting() {
        use crate::fake_smtp::FakeSmtp;
        let fake = FakeSmtp::start().await;
        let e = send(&fake.server(), "me@example.test", &to(&["not an address"]), b"x").await.unwrap_err();
        assert_eq!(e.1, Failure::Permanent);
        assert!(e.0.contains("\"not an address\""), "{}", e.0);
        assert_eq!(fake.connections(), 0);
    }
}
