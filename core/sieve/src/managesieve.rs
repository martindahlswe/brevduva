//! A small ManageSieve (RFC 5804) client (NCMail's sieve/managesieve.ts): enough to list, read, check, upload and
//! activate scripts.
//!
//! The server is chosen by the user (or is their mail provider), so its replies are untrusted: at most [`MAX_RESPONSE`]
//! bytes may be waiting at once (scripts are small; Dovecot's default limit is 1 MB), and one reply must be complete
//! within the read deadline however slowly the server trickles it.

use std::time::{Duration, Instant};

use base64::Engine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use brevduva_mail::Security;

pub const MAX_RESPONSE: usize = 2 * 1024 * 1024;
/// The most lines one reply may have before its final OK / NO / BYE. Every line is kept in memory until the reply
/// ends, so a server sending short lines for the whole read deadline could otherwise fill gigabytes. The longest
/// real reply is LISTSCRIPTS: one line per script, and people have a handful of scripts.
const MAX_RESPONSE_LINES: usize = 10_000;
/// The most bytes all lines of one reply may add up to. The biggest real reply is GETSCRIPT: one script, sent as a
/// literal of at most [`MAX_RESPONSE`] (2 MB) bytes, so twice that is plenty.
const MAX_RESPONSE_TOTAL: usize = 2 * MAX_RESPONSE;
const IDLE: Duration = Duration::from_secs(20);
const CONNECT: Duration = Duration::from_secs(10);

fn read_deadline() -> Duration {
    Duration::from_millis(std::env::var("BREVDUVA_SIEVE_DEADLINE_MS").ok().and_then(|v| v.parse().ok()).filter(|v| *v > 0).unwrap_or(60_000))
}

/// Where and how to reach the Sieve service.
#[derive(Clone)]
pub struct SieveConn {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub username: String,
    pub password: String,
}

/// A refusal or failure, with the status NCMail answers it with (400: the server said no; 502: it couldn't be done).
#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct SieveError {
    pub status: u16,
    pub message: String,
}

fn err(message: impl Into<String>) -> SieveError {
    SieveError { status: 502, message: message.into() }
}

/// The connection: plain (also before STARTTLS) or TLS.
enum Conn {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::TlsStream<TcpStream>>),
    Gone,
}

impl Conn {
    async fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(t) => t.read(buf).await,
            Conn::Tls(t) => t.read(buf).await,
            Conn::Gone => Ok(0),
        }
    }
    async fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        match self {
            Conn::Plain(t) => {
                t.write_all(buf).await?;
                t.flush().await
            }
            Conn::Tls(t) => {
                t.write_all(buf).await?;
                t.flush().await
            }
            Conn::Gone => Err(std::io::Error::new(std::io::ErrorKind::NotConnected, "The connection closed")),
        }
    }
    async fn shutdown(&mut self) {
        let _ = match self {
            Conn::Plain(t) => t.shutdown().await,
            Conn::Tls(t) => t.shutdown().await,
            Conn::Gone => Ok(()),
        };
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Status {
    Ok,
    No,
    Bye,
}

struct Response {
    status: Status,
    text: String,
    lines: Vec<Vec<String>>,
}

pub struct ManageSieve {
    io: Conn,
    buf: Vec<u8>,
    closed: Option<SieveError>,
    /// The Sieve extensions the server has (its "SIEVE" capability), lowercase.
    extensions: Vec<String>,
}

/// The extensions named in a capability listing.
fn extensions_of(lines: &[Vec<String>]) -> Option<Vec<String>> {
    let l = lines.iter().find(|l| l.first().is_some_and(|k| k.eq_ignore_ascii_case("SIEVE")))?;
    Some(l.get(1).map(|v| v.split_ascii_whitespace().map(str::to_ascii_lowercase).collect()).unwrap_or_default())
}

/// Node's name for a connection failure ("ECONNREFUSED"), as NCMail reports it.
fn code_of(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        ConnectionRefused => "ECONNREFUSED".into(),
        ConnectionReset => "ECONNRESET".into(),
        TimedOut => "ETIMEDOUT".into(),
        HostUnreachable => "EHOSTUNREACH".into(),
        NetworkUnreachable => "ENETUNREACH".into(),
        AddrNotAvailable => "EADDRNOTAVAIL".into(),
        _ if e.to_string().contains("failed to lookup") || e.to_string().contains("nodename nor servname") => "ENOTFOUND".into(),
        _ => e.to_string(),
    }
}

enum Parsed {
    /// More bytes are needed.
    Partial,
    Line(Vec<String>, usize),
}

impl ManageSieve {
    pub async fn open(c: &SieveConn) -> Result<ManageSieve, SieveError> {
        let tcp = match tokio::time::timeout(CONNECT, TcpStream::connect((c.host.as_str(), c.port))).await {
            Err(_) => return Err(err("Timed out connecting to the Sieve server")),
            Ok(Err(e)) => return Err(err(format!("Could not reach the Sieve server on {}:{} ({})", c.host, c.port, code_of(&e)))),
            Ok(Ok(t)) => t,
        };
        // without encryption the password only goes to this computer or the local network: the address connected to
        let plain_ok = c.security != Security::None || tcp.peer_addr().is_ok_and(|a| brevduva_mail::password_may_go_plain(a.ip()));
        let secure = |e: brevduva_mail::imap::ImapError| err(format!("Could not secure the connection ({e})"));
        let mut m = match c.security {
            Security::Tls => ManageSieve { io: Conn::Tls(Box::new(brevduva_mail::imap::upgrade(tcp, &c.host).await.map_err(secure)?)), buf: Vec::new(), closed: None, extensions: Vec::new() },
            _ => ManageSieve { io: Conn::Plain(tcp), buf: Vec::new(), closed: None, extensions: Vec::new() },
        };
        // the greeting, with the capabilities
        let hello = m.read().await?;
        m.extensions = extensions_of(&hello.lines).unwrap_or_default();
        if c.security == Security::Starttls {
            m.cmd("STARTTLS", false).await?;
            // nothing may follow the OK before the handshake: the plain stream is taken back as it is
            let Conn::Plain(tcp) = std::mem::replace(&mut m.io, Conn::Gone) else { return Err(err("Could not secure the connection")) };
            m.io = Conn::Tls(Box::new(brevduva_mail::imap::upgrade(tcp, &c.host).await.map_err(secure)?));
            m.buf.clear();
            // the capabilities again, now over TLS (they may be more than before)
            let hello = m.read().await?;
            if let Some(x) = extensions_of(&hello.lines) {
                m.extensions = x;
            }
        }
        if !plain_ok {
            return Err(SieveError { status: 400, message: brevduva_mail::plain_password_refused("filter (Sieve) server", &c.host) });
        }
        let token = base64::engine::general_purpose::STANDARD.encode(format!("\0{}\0{}", c.username, c.password));
        let r = m.cmd(&format!("AUTHENTICATE \"PLAIN\" \"{token}\""), true).await?;
        if r.status != Status::Ok {
            return Err(SieveError { status: 400, message: "The mail server did not accept the login for filters".into() });
        }
        Ok(m)
    }

    /// One logical line (with any literals) from the buffer.
    fn parse(&self) -> Result<Parsed, SieveError> {
        let b = &self.buf;
        let mut i = 0;
        let mut tokens = Vec::new();
        let malformed = || err("The Sieve server sent a malformed literal");
        while i < b.len() {
            let ch = b[i];
            if ch == b'\r' {
                if i + 1 >= b.len() {
                    return Ok(Parsed::Partial);
                }
                return Ok(Parsed::Line(tokens, i + 2));
            }
            if ch == b' ' {
                i += 1;
                continue;
            }
            if ch == b'"' {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                if j >= b.len() {
                    return Ok(Parsed::Partial);
                }
                let mut raw = Vec::new();
                let mut k = i + 1;
                while k < j {
                    if b[k] == b'\\' && k + 1 < j {
                        raw.push(b[k + 1]);
                        k += 2;
                    } else {
                        raw.push(b[k]);
                        k += 1;
                    }
                }
                tokens.push(String::from_utf8_lossy(&raw).into_owned());
                i = j + 1;
                continue;
            }
            if ch == b'{' {
                let Some(end) = b[i..].iter().position(|&x| x == b'}').map(|p| p + i) else {
                    if b.len() - i > 12 {
                        return Err(malformed());
                    }
                    return Ok(Parsed::Partial);
                };
                let inner = String::from_utf8_lossy(&b[i + 1..end]).into_owned();
                let digits = inner.strip_suffix('+').unwrap_or(&inner);
                if digits.is_empty() || digits.len() > 7 || !digits.bytes().all(|d| d.is_ascii_digit()) {
                    return Err(malformed());
                }
                let n: usize = digits.parse().map_err(|_| malformed())?;
                if n > MAX_RESPONSE {
                    return Err(malformed());
                }
                if b.len() < end + 3 {
                    return Ok(Parsed::Partial);
                }
                if b[end + 1] != b'\r' || b[end + 2] != b'\n' {
                    return Err(malformed());
                }
                let start = end + 3;
                if b.len() < start + n {
                    return Ok(Parsed::Partial);
                }
                tokens.push(String::from_utf8_lossy(&b[start..start + n]).into_owned());
                i = start + n;
                continue;
            }
            let mut j = i;
            while j < b.len() && b[j] != b' ' && b[j] != b'\r' {
                j += 1;
            }
            if j >= b.len() {
                return Ok(Parsed::Partial);
            }
            tokens.push(String::from_utf8_lossy(&b[i..j]).into_owned());
            i = j;
        }
        Ok(Parsed::Partial)
    }

    /// Lines until the final OK / NO / BYE.
    async fn read(&mut self) -> Result<Response, SieveError> {
        let mut lines = Vec::new();
        let mut total = 0;
        let deadline = Instant::now() + read_deadline();
        loop {
            match self.parse()? {
                Parsed::Line(tokens, used) => {
                    self.buf.drain(..used);
                    total += used;
                    if lines.len() >= MAX_RESPONSE_LINES || total > MAX_RESPONSE_TOTAL {
                        // the rest of this reply is still coming, so the connection can't be used for more commands
                        let e = err("The Sieve server sent more than a reply can hold");
                        self.closed = Some(e.clone());
                        return Err(e);
                    }
                    let first = tokens.first().map(|t| t.to_ascii_uppercase()).unwrap_or_default();
                    let status = match first.as_str() {
                        "OK" => Some(Status::Ok),
                        "NO" => Some(Status::No),
                        "BYE" => Some(Status::Bye),
                        _ => None,
                    };
                    if let Some(status) = status {
                        let text = tokens[1..].iter().filter(|t| !t.starts_with('(')).cloned().collect::<Vec<_>>().join(" ");
                        return Ok(Response { status, text, lines });
                    }
                    lines.push(tokens);
                }
                Parsed::Partial => {
                    if let Some(c) = &self.closed {
                        return Err(c.clone());
                    }
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(err("The Sieve server took too long to answer"));
                    }
                    let mut chunk = [0u8; 16384];
                    match tokio::time::timeout(left.min(IDLE), self.io.read(&mut chunk)).await {
                        Err(_) if left <= IDLE => return Err(err("The Sieve server took too long to answer")),
                        Err(_) => return Err(err("The Sieve server did not answer")),
                        Ok(Ok(0)) => self.closed = Some(err("Lost the connection to the Sieve server (The connection closed)")),
                        Ok(Ok(n)) => {
                            if self.buf.len() + n > MAX_RESPONSE {
                                self.closed = Some(err("The Sieve server sent more than a reply can hold"));
                            } else {
                                self.buf.extend_from_slice(&chunk[..n]);
                            }
                        }
                        Ok(Err(e)) => self.closed = Some(err(format!("Lost the connection to the Sieve server ({e})"))),
                    }
                }
            }
        }
    }

    async fn send(&mut self, bytes: &[u8]) -> Result<(), SieveError> {
        self.io.write_all(bytes).await.map_err(|e| err(format!("Lost the connection to the Sieve server ({e})")))
    }

    async fn cmd(&mut self, line: &str, allow_no: bool) -> Result<Response, SieveError> {
        self.send(format!("{line}\r\n").as_bytes()).await?;
        let r = self.read().await?;
        if r.status != Status::Ok && !allow_no {
            let word = line.split(' ').next().unwrap_or_default();
            let message = if r.text.is_empty() { format!("The Sieve server refused {word}") } else { r.text.clone() };
            return Err(SieveError { status: if r.status == Status::No { 400 } else { 502 }, message });
        }
        Ok(r)
    }

    /// The Sieve extensions the server has ("fileinto", "body"…), lowercase.
    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    /// The scripts, and which is active.
    pub async fn list(&mut self) -> Result<Vec<(String, bool)>, SieveError> {
        let r = self.cmd("LISTSCRIPTS", false).await?;
        Ok(r.lines.into_iter().filter_map(|l| {
            let name = l.first()?.clone();
            Some((name, l.get(1).is_some_and(|a| a.eq_ignore_ascii_case("ACTIVE"))))
        }).collect())
    }

    pub async fn get(&mut self, name: &str) -> Result<Option<String>, SieveError> {
        self.send(format!("GETSCRIPT {}\r\n", Self::string(name)).as_bytes()).await?;
        let r = self.read().await?;
        if r.status == Status::No {
            return Ok(None);
        }
        Ok(Some(r.lines.first().and_then(|l| l.first()).cloned().unwrap_or_default()))
    }

    fn lit(s: &str) -> String {
        format!("{{{}+}}\r\n{s}", s.len())
    }

    /// A string argument (RFC 5804 section 4): quoted, with `"` and `\` escaped, when it can be; as a literal when it has
    /// a line break or NUL in it (which a quoted string can't hold) or is long. Letters outside ASCII go as UTF-8 either way.
    fn string(s: &str) -> String {
        if s.len() > 1024 || s.contains(['\r', '\n', '\0']) {
            return Self::lit(s);
        }
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }

    /// The server's own syntax check: its message (line and column) when the script is wrong.
    pub async fn check(&mut self, script: &str) -> Result<(), SieveError> {
        self.cmd(&format!("CHECKSCRIPT {}", Self::lit(script)), false).await.map(|_| ())
    }

    pub async fn put(&mut self, name: &str, script: &str) -> Result<(), SieveError> {
        self.cmd(&format!("PUTSCRIPT {} {}", Self::string(name), Self::lit(script)), false).await.map(|_| ())
    }

    /// Makes a script the active one; "" switches filtering off.
    pub async fn set_active(&mut self, name: &str) -> Result<(), SieveError> {
        self.cmd(&format!("SETACTIVE {}", Self::string(name)), false).await.map(|_| ())
    }

    /// Removes a script (not the active one: the server refuses that).
    pub async fn delete(&mut self, name: &str) -> Result<(), SieveError> {
        self.cmd(&format!("DELETESCRIPT {}", Self::string(name)), false).await.map(|_| ())
    }

    pub async fn close(mut self) {
        let _ = tokio::time::timeout(Duration::from_secs(2), self.send(b"LOGOUT\r\n")).await;
        self.io.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_extensions() {
        let lines = vec![
            vec!["IMPLEMENTATION".to_string(), "Dovecot Pigeonhole".to_string()],
            vec!["SIEVE".to_string(), "fileinto reject envelope Body imap4flags".to_string()],
        ];
        assert_eq!(extensions_of(&lines).unwrap(), ["fileinto", "reject", "envelope", "body", "imap4flags"]);
        assert_eq!(extensions_of(&lines[..1]), None);
    }

    #[test]
    fn names_are_quoted_or_sent_as_literals() {
        assert_eq!(ManageSieve::string("ncmail"), "\"ncmail\"");
        assert_eq!(ManageSieve::string(""), "\"\"");
        assert_eq!(ManageSieve::string(r#"Kim's "rules" \ old"#), r#""Kim's \"rules\" \\ old""#);
        assert_eq!(ManageSieve::string("Räkningar från Åsa"), "\"Räkningar från Åsa\"");
        // a line break can't be in a quoted string: a literal, counted in bytes
        assert_eq!(ManageSieve::string("a\r\nö"), "{5+}\r\na\r\nö");
        let long = "x".repeat(1025);
        assert_eq!(ManageSieve::string(&long), format!("{{1025+}}\r\n{long}"));
    }

    /// What the client sends for a name with quotes, a backslash and å/ä/ö, and that it reads such names back (quoted
    /// with escapes, or as a literal) from LISTSCRIPTS.
    #[tokio::test]
    async fn names_go_out_escaped_and_come_back_whole() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            // SETACTIVE, then LISTSCRIPTS
            for answer in [b"OK\r\n".as_slice(), "\"Kim \\\"x\\\" \\\\ å\" ACTIVE\r\n{6}\r\nä\"\\ö\r\nOK\r\n".as_bytes()] {
                let n = s.read(&mut buf).await.unwrap();
                got.extend_from_slice(&buf[..n]);
                s.write_all(answer).await.unwrap();
            }
            String::from_utf8(got).unwrap()
        });
        let tcp = TcpStream::connect(addr).await.unwrap();
        let mut m = ManageSieve { io: Conn::Plain(tcp), buf: Vec::new(), closed: None, extensions: Vec::new() };
        m.set_active(r#"Kim "x" \ å"#).await.unwrap();
        let list = m.list().await.unwrap();
        assert_eq!(list, [(r#"Kim "x" \ å"#.to_string(), true), ("ä\"\\ö".to_string(), false)]);
        assert_eq!(server.await.unwrap(), "SETACTIVE \"Kim \\\"x\\\" \\\\ å\"\r\nLISTSCRIPTS\r\n");
    }

    /// A server that answers LISTSCRIPTS with endless lines (short ones, or long ones)
    /// must make that command fail soon, not fill the memory until the read deadline.
    #[tokio::test]
    async fn endless_reply_is_cut_off() {
        for line in [b"a\r\n".to_vec(), [b"\"".as_slice(), &[b'x'; 1000], b"\"\r\n"].concat()] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut cmd = [0u8; 64];
                let _ = s.read(&mut cmd).await;
                let chunk = line.repeat(65536 / line.len());
                // lines, never an OK, until the client hangs up
                while s.write_all(&chunk).await.is_ok() {}
            });
            let tcp = TcpStream::connect(addr).await.unwrap();
            let mut m = ManageSieve { io: Conn::Plain(tcp), buf: Vec::new(), closed: None, extensions: Vec::new() };
            let started = Instant::now();
            let e = m.list().await.map(|_| ()).unwrap_err();
            assert_eq!(e.message, "The Sieve server sent more than a reply can hold");
            assert!(started.elapsed() < Duration::from_secs(20), "cut off soon, not at the read deadline");
            // the connection is not used again
            assert!(m.list().await.is_err());
            drop(m);
            server.await.unwrap();
        }
    }
}

/// Against the test stack's Dovecot ManageSieve (127.0.0.1:14190, testing/): a script whose name has quotes, a
/// backslash and å/ä/ö is saved, listed, read back, switched on and off and removed. Run with
/// `cargo test -p brevduva-sieve --lib live -- --ignored --nocapture`.
#[cfg(test)]
mod live {
    use super::*;

    #[tokio::test]
    #[ignore = "needs the test stack (testing/)"]
    async fn odd_script_names() {
        let c = SieveConn { host: "127.0.0.1".into(), port: 14190, security: Security::None, username: "u41@example.test".into(), password: "test".into() };
        let mut m = ManageSieve::open(&c).await.unwrap();
        let before = m.list().await.unwrap();
        let name = r#"Kvitton "från" Åsa \ Ödmjuk & ä"#;
        let script = "require \"fileinto\";\r\nif header :contains \"subject\" \"kvitto\" { fileinto \"INBOX\"; }\r\n";
        m.put(name, script).await.unwrap();
        let list = m.list().await.unwrap();
        assert!(list.iter().any(|(n, _)| n == name), "{list:?}");
        assert_eq!(m.get(name).await.unwrap().as_deref(), Some(script));
        m.set_active(name).await.unwrap();
        assert!(m.list().await.unwrap().iter().any(|(n, a)| n == name && *a));
        // put back what was active before, then remove the test script
        let was = before.iter().find(|(_, a)| *a).map(|(n, _)| n.clone()).unwrap_or_default();
        m.set_active(&was).await.unwrap();
        m.delete(name).await.unwrap();
        assert!(!m.list().await.unwrap().iter().any(|(n, _)| n == name));
        println!("extensions: {:?}", m.extensions());
        m.close().await;
    }
}
