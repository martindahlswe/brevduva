//! Access control lists (RFC 4314) on a plain line connection of their own: imap-next doesn't know the ACL commands
//! (its parser would fail on their answers), so MYRIGHTS (and, with sharing in step 9, GETACL, SETACL, DELETEACL) go
//! over this small client. It signs in as [`crate::imap::Session`] does and reads answers line by line, literals
//! included.

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::imap::ImapError;
use crate::{CONNECT_TIMEOUT, Security, Server, utf7};

const WHAT: &str = "mail server";

// Limits on what the mail server may send in one answer. ACL answers are a folder name and a few short rights
// strings, so real answers stay far below these; past them the server is broken or hostile, and the command fails
// (the folder keeps the rights it had) instead of the app trying to set aside whatever size the server names.

/// Longest literal ({n} followed by n bytes) taken in an answer: 1 MiB. A literal here is a folder or user name.
const MAX_LITERAL: usize = 1024 * 1024;
/// Longest single line read: 64 KiB.
const MAX_LINE: usize = 64 * 1024;
/// Longest whole answer, lines and literals together: 4 MiB.
const MAX_ANSWER: usize = 4 * 1024 * 1024;

pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

pub struct AclSession {
    pub(crate) io: BufReader<Box<dyn Io>>,
    pub(crate) next_tag: u32,
    /// What the server supports after signing in, once asked ([`AclSession::capabilities`]).
    capabilities: Option<Vec<String>>,
    /// COMPRESS DEFLATE went through: both ways are deflated.
    compressed: bool,
}

/// One answer line, with its literals put in place (as quoted strings would be).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line(pub String);

/// The capabilities in a greeting (`* OK [CAPABILITY ...] text`) or a `* CAPABILITY ...` line, upper case.
fn capabilities_in(line: &str) -> Option<Vec<String>> {
    let up = line.to_ascii_uppercase();
    let list = match up.strip_prefix("* CAPABILITY ") {
        Some(l) => l.to_string(),
        None => up.split_once("[CAPABILITY ")?.1.split_once(']')?.0.to_string(),
    };
    Some(list.split_whitespace().map(str::to_string).collect())
}

/// An argument: an atom-safe string goes as it is, others quoted, and anything with CR, LF or 8-bit text as a literal.
fn arg(s: &str) -> Vec<u8> {
    let plain =
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&'+,-./:;<=>?@[]^_`|~".contains(&b));
    if plain {
        return s.as_bytes().to_vec();
    }
    if s.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        return format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")).into_bytes();
    }
    // a literal: {n}\r\n then the bytes (the caller waits for the server's go-ahead)
    let mut v = format!("{{{}}}\r\n", s.len()).into_bytes();
    v.extend_from_slice(s.as_bytes());
    v
}

impl AclSession {
    pub async fn open(server: &Server) -> Result<AclSession, ImapError> {
        tokio::time::timeout(CONNECT_TIMEOUT, Self::open_now(server))
            .await
            .map_err(|_| ImapError::Connect(format!("The {WHAT} {} did not answer in time.", server.host)))?
    }

    async fn open_now(server: &Server) -> Result<AclSession, ImapError> {
        let mut tcp = TcpStream::connect((server.host.as_str(), server.port))
            .await
            .map_err(|e| ImapError::Connect(crate::connect_error(WHAT, &server.host, server.port, &e)))?;
        // without encryption a password only goes to this computer or the local network: the address connected to
        let plain_ok =
            server.security != Security::None || tcp.peer_addr().is_ok_and(|a| crate::password_may_go_plain(a.ip()));
        let (mut s, greeting) = match server.security {
            Security::Tls => {
                let mut s = AclSession::wrap(Box::new(crate::imap::upgrade(tcp, &server.host).await?));
                let g = s.line().await?;
                (s, g.0)
            }
            Security::Starttls => {
                // greeting and STARTTLS straight on the socket, a byte at a time, so nothing is read past the OK and
                // the TLS handshake starts on a clean stream
                let g = bare_line(&mut tcp).await?;
                tcp.write_all(b"S STARTTLS\r\n").await.map_err(lost)?;
                loop {
                    let l = bare_line(&mut tcp).await?;
                    if let Some(rest) = l.strip_prefix("S ") {
                        if !rest.to_ascii_uppercase().starts_with("OK") {
                            return Err(ImapError::Refused(format!("The {WHAT} refused STARTTLS: {rest}")));
                        }
                        break;
                    }
                }
                (AclSession::wrap(Box::new(crate::imap::upgrade(tcp, &server.host).await?)), g)
            }
            Security::None => {
                let mut s = AclSession::wrap(Box::new(tcp));
                let g = s.line().await?;
                (s, g.0)
            }
        };
        if !crate::imap::signed_in_by_greeting(greeting.to_ascii_uppercase().starts_with("* PREAUTH"), server.security)
        {
            // what may be done before signing in: from the greeting, else (and always after STARTTLS) by asking
            let said = if server.security == Security::Starttls { None } else { capabilities_in(&greeting) };
            let caps = match said {
                Some(c) => c,
                None => s.run(&["CAPABILITY"]).await?.iter().find_map(|l| capabilities_in(&l.0)).unwrap_or_default(),
            };
            let how = crate::imap::sign_in_way(&caps, server.security != Security::None)?;
            if !plain_ok {
                return Err(ImapError::Refused(crate::plain_password_refused(WHAT, &server.host)));
            }
            // what the server supports once signed in: from the OK to the sign-in where it says (RFC 9051 §7.1.2)
            s.capabilities = None;
            let mut outcome = Ok(());
            if how == crate::imap::SignIn::Plain {
                outcome = s
                    .authenticate_plain(&server.username, &server.password, caps.iter().any(|c| c == "SASL-IR"))
                    .await?;
            }
            // LOGIN where the server lists no AUTH=PLAIN, or once when it couldn't parse AUTHENTICATE (a BAD without a code)
            let retry = matches!(&outcome, Err((bad, code, _)) if *bad && code.is_empty() && !caps.iter().any(|c| c == "LOGINDISABLED"));
            if how == crate::imap::SignIn::Login || retry {
                outcome = s
                    .run_coded(&["LOGIN", &server.username, &server.password])
                    .await?
                    .map(|_| ())
                    .map_err(|(c, t)| (false, c, t));
            }
            if let Err((_, code, text)) = outcome {
                return Err(crate::imap::login_refused(&code, &text));
            }
        }
        s.compress().await
    }

    /// COMPRESS DEFLATE (RFC 4978) where the server lists COMPRESS=DEFLATE after signing in, as
    /// [`crate::imap::Session`] does: from the server's OK on both ways are deflated. A refusal changes nothing.
    async fn compress(mut self) -> Result<AclSession, ImapError> {
        if self.compressed || !self.capabilities().await?.iter().any(|c| c == "COMPRESS=DEFLATE") {
            return Ok(self);
        }
        match self.run(&["COMPRESS", "DEFLATE"]).await {
            Ok(_) => {}
            Err(ImapError::Refused(_)) => return Ok(self),
            Err(e) => return Err(e),
        }
        let AclSession { io, next_tag, capabilities, .. } = self;
        // anything already read past the OK is compressed
        let already = io.buffer().to_vec();
        let deflated: Box<dyn Io> = Box::new(crate::wire::Deflate::new(io.into_inner(), &already));
        Ok(AclSession { io: BufReader::new(deflated), next_tag, capabilities, compressed: true })
    }

    /// Whether this connection is compressed (COMPRESS DEFLATE went through).
    pub fn compressed(&self) -> bool {
        self.compressed
    }

    fn wrap(io: Box<dyn Io>) -> AclSession {
        AclSession { io: BufReader::new(io), next_tag: 1, capabilities: None, compressed: false }
    }

    /// AUTHENTICATE PLAIN (RFC 4616), in the command itself where the server lists SASL-IR (RFC 4959). A refusal is
    /// (whether it was BAD, its response code, its words).
    async fn authenticate_plain(
        &mut self,
        user: &str,
        password: &str,
        at_once: bool,
    ) -> Result<Result<(), (bool, String, String)>, ImapError> {
        use base64::Engine;
        let tag = format!("C{}", self.next_tag);
        self.next_tag += 1;
        let message = base64::engine::general_purpose::STANDARD.encode(crate::imap::plain_message(user, password));
        let command = if at_once {
            format!("{tag} AUTHENTICATE PLAIN {message}\r\n")
        } else {
            format!("{tag} AUTHENTICATE PLAIN\r\n")
        };
        self.send(command.as_bytes()).await?;
        let mut sent = at_once;
        loop {
            let l = self.line().await?;
            if l.0.starts_with('+') {
                // the credentials once; asked again, the exchange is called off ("*", RFC 9051 §6.2.2)
                let answer = if sent { "*\r\n".to_string() } else { format!("{message}\r\n") };
                sent = true;
                self.send(answer.as_bytes()).await?;
                continue;
            }
            if let Some(rest) = l.0.strip_prefix(&format!("{tag} ")) {
                self.note_capabilities(&l.0);
                return Ok(match outcome_of(rest) {
                    Ok(()) => Ok(()),
                    Err((code, text)) => {
                        Err((rest.get(..3).is_some_and(|w| w.eq_ignore_ascii_case("BAD")), code, text))
                    }
                });
            }
            if l.0.to_ascii_uppercase().starts_with("* BYE") {
                return Err(ImapError::Lost(format!("The {WHAT} closed the connection.")));
            }
        }
    }

    async fn send(&mut self, bytes: &[u8]) -> Result<(), ImapError> {
        let io = self.io.get_mut();
        io.write_all(bytes).await.map_err(lost)?;
        io.flush().await.map_err(lost)
    }

    /// Capabilities a final answer lists (`C1 OK [CAPABILITY ...] Logged in`) are the ones the server has from then on.
    fn note_capabilities(&mut self, tagged: &str) {
        if let Some(caps) = capabilities_in(tagged) {
            self.capabilities = Some(caps);
        }
    }

    /// What the server supports now (asked once, after signing in, unless the sign-in's OK said), upper case.
    pub(crate) async fn capabilities(&mut self) -> Result<Vec<String>, ImapError> {
        if let Some(c) = &self.capabilities {
            return Ok(c.clone());
        }
        let caps: Vec<String> =
            self.run(&["CAPABILITY"]).await?.iter().filter_map(|l| capabilities_in(&l.0)).flatten().collect();
        self.capabilities = Some(caps.clone());
        Ok(caps)
    }

    /// One answer line, literals included.
    pub(crate) async fn line(&mut self) -> Result<Line, ImapError> {
        let mut out = String::new();
        loop {
            let mut raw = Vec::new();
            // read at most one byte past the line limit, so a line without an end can't grow without bound
            let n = (&mut self.io).take(MAX_LINE as u64 + 1).read_until(b'\n', &mut raw).await.map_err(lost)?;
            if n == 0 {
                return Err(ImapError::Lost(format!("The {WHAT} closed the connection.")));
            }
            if n > MAX_LINE || out.len() + n > MAX_ANSWER {
                return Err(too_long());
            }
            let text = String::from_utf8_lossy(&raw);
            let text = text.trim_end_matches(['\r', '\n']);
            // a literal at the end of the line: {n} then n bytes, then the line goes on
            if let Some(open) = text.rfind('{')
                && text.ends_with('}')
                && let Ok(len) = text[open + 1..text.len() - 1].trim_end_matches('+').parse::<usize>()
            {
                if len > MAX_LITERAL || out.len() + len > MAX_ANSWER {
                    return Err(too_long());
                }
                out.push_str(&text[..open]);
                let mut buf = vec![0; len];
                self.io.read_exact(&mut buf).await.map_err(lost)?;
                let lit = String::from_utf8_lossy(&buf);
                out.push('"');
                out.push_str(&lit.replace('\\', "\\\\").replace('"', "\\\""));
                out.push('"');
                continue;
            }
            out.push_str(text);
            return Ok(Line(out));
        }
    }

    /// Sends a command and collects its untagged answers until the tagged one: OK gives them, NO or BAD refuses.
    pub async fn run(&mut self, parts: &[&str]) -> Result<Vec<Line>, ImapError> {
        self.run_coded(parts).await?.map_err(|(code, text)| crate::imap::describe(&code, &text, "do this"))
    }

    /// As [`AclSession::run`], but a refusal comes back as its response code ("" for none) and the server's words.
    async fn run_coded(&mut self, parts: &[&str]) -> Result<Result<Vec<Line>, (String, String)>, ImapError> {
        let tag = format!("C{}", self.next_tag);
        self.next_tag += 1;
        let mut chunks: Vec<Vec<u8>> = vec![tag.clone().into_bytes()];
        for (i, p) in parts.iter().enumerate() {
            chunks.push(if i == 0 { p.as_bytes().to_vec() } else { arg(p) });
        }
        // write piece by piece: after each literal's announcement, wait for the go-ahead
        let mut pending: Vec<u8> = Vec::new();
        for (i, c) in chunks.iter().enumerate() {
            if i > 0 {
                pending.push(b' ');
            }
            if let Some(at) = c.windows(2).position(|w| w == b"\r\n") {
                pending.extend_from_slice(&c[..at + 2]);
                self.send(&pending).await?;
                pending.clear();
                let go = self.line().await?;
                if !go.0.starts_with('+') {
                    return Err(ImapError::Refused(format!("The {WHAT} refused: {}", go.0)));
                }
                pending.extend_from_slice(&c[at + 2..]);
            } else {
                pending.extend_from_slice(c);
            }
        }
        pending.extend_from_slice(b"\r\n");
        self.io.get_mut().write_all(&pending).await.map_err(lost)?;
        self.io.get_mut().flush().await.map_err(lost)?;
        let mut data = Vec::new();
        loop {
            let l = self.line().await?;
            if let Some(rest) = l.0.strip_prefix(&format!("{tag} ")) {
                self.note_capabilities(&l.0);
                return Ok(outcome_of(rest).map(|()| data));
            }
            if l.0.starts_with('*') {
                if l.0.to_ascii_uppercase().starts_with("* BYE") {
                    return Err(ImapError::Lost(format!("The {WHAT} closed the connection.")));
                }
                data.push(l);
            }
        }
    }

    /// Your rights in a folder ("lrs": look up, read, keep seen...) as RFC 4314 letters ([`modern_rights`]), or None
    /// when the server says nothing.
    /// A refusal is `Ok(None)`; only a lost connection is an error.
    pub async fn my_rights(&mut self, path: &str) -> Result<Option<String>, ImapError> {
        match self.run(&["MYRIGHTS", &utf7::encode(path)]).await {
            Ok(lines) => Ok(lines.iter().find_map(|l| rights_of(&l.0)).map(|r| modern_rights(&r))),
            Err(ImapError::Refused(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Who may do what in a folder: (identifier, rights as RFC 4314 letters).
    pub async fn get_acl(&mut self, path: &str) -> Result<Vec<(String, String)>, ImapError> {
        let lines = self.run(&["GETACL", &utf7::encode(path)]).await?;
        let mut out = Vec::new();
        for l in lines {
            let words = words(&l.0);
            if words.len() >= 3 && words[0] == "*" && words[1].eq_ignore_ascii_case("ACL") {
                // * ACL <mailbox> <identifier> <rights> ...
                for pair in words[3..].chunks(2) {
                    if let [who, rights] = pair {
                        out.push((who.clone(), modern_rights(rights)));
                    }
                }
            }
        }
        Ok(out)
    }

    /// Grants `rights` (RFC 4314 letters). A server that lists no RIGHTS= capability may know only the older letters
    /// of RFC 2086, where "c" makes and deletes subfolders and "d" deletes messages: those are sent for it instead.
    pub async fn set_acl(&mut self, path: &str, identifier: &str, rights: &str) -> Result<(), ImapError> {
        let modern = self.capabilities().await?.iter().any(|c| c.starts_with("RIGHTS="));
        let rights = if modern { rights.to_string() } else { legacy_rights(rights) };
        self.run(&["SETACL", &utf7::encode(path), identifier, &rights]).await.map(|_| ())
    }

    pub async fn delete_acl(&mut self, path: &str, identifier: &str) -> Result<(), ImapError> {
        self.run(&["DELETEACL", &utf7::encode(path), identifier]).await.map(|_| ())
    }

    pub async fn logout(mut self) {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), self.run(&["LOGOUT"])).await;
    }
}

/// Rights as RFC 4314 letters. A server that follows only the older RFC 2086 reports "c" (create, which also let
/// you delete a folder) and "d" (delete messages, which also expunged), never "k", "x", "t" or "e"; then "c" counts as
/// "k" and "x", and "d" as "t", "e" and "x" (RFC 4314 §2.1.1). Where any of the newer letters is there, "c" and "d"
/// are only the server's summary of them and change nothing.
pub fn modern_rights(rights: &str) -> String {
    if rights.contains(['k', 'x', 't', 'e']) {
        return rights.to_string();
    }
    let mut out = rights.to_string();
    let mut add = |c: char| {
        if !out.contains(c) {
            out.push(c);
        }
    };
    if rights.contains('c') {
        add('k');
        add('x');
    }
    if rights.contains('d') {
        add('t');
        add('e');
        add('x');
    }
    out
}

/// RFC 4314 letters as an RFC 2086 server knows them: "k" and "x" as "c", "t" and "e" as "d"; the rest as they are.
fn legacy_rights(rights: &str) -> String {
    let mut out = String::new();
    for c in rights.chars() {
        let c = match c {
            'k' | 'x' => 'c',
            't' | 'e' => 'd',
            c => c,
        };
        if !out.contains(c) {
            out.push(c);
        }
    }
    out
}

/// A final answer after its tag: OK, or a refusal's response code ("" for none) and words.
fn outcome_of(rest: &str) -> Result<(), (String, String)> {
    if rest.to_ascii_uppercase().starts_with("OK") {
        return Ok(());
    }
    // "NO [CODE ...] text" or "BAD text"
    let words = rest.split_once(' ').map_or("", |(_, w)| w).trim_start();
    let (code, text) = match words.strip_prefix('[').and_then(|w| w.split_once(']')) {
        Some((c, t)) => (c.split_whitespace().next().unwrap_or("").to_ascii_uppercase(), t.trim_start()),
        None => (String::new(), words),
    };
    Err((code, text.to_string()))
}

/// The words of an answer line: atoms, and quoted strings (literals arrive as those) unquoted.
pub(crate) fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c == ' ' {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut w = String::new();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => {
                        if let Some(n) = chars.next() {
                            w.push(n);
                        }
                    }
                    '"' => break,
                    c => w.push(c),
                }
            }
            out.push(w);
        } else {
            let mut w = String::new();
            while let Some(&c) = chars.peek() {
                if c == ' ' {
                    break;
                }
                w.push(c);
                chars.next();
            }
            out.push(w);
        }
    }
    out
}

/// The rights in `* MYRIGHTS <mailbox> <rights>`: the last word.
fn rights_of(line: &str) -> Option<String> {
    let rest = line.strip_prefix("* ")?;
    if !rest.get(..9)?.eq_ignore_ascii_case("MYRIGHTS ") {
        return None;
    }
    let last = rest.rsplit(' ').next()?.trim_matches('"');
    Some(last.to_string())
}

/// One line read a byte at a time (only before STARTTLS).
async fn bare_line(tcp: &mut TcpStream) -> Result<String, ImapError> {
    let mut v = Vec::new();
    loop {
        let b = tcp.read_u8().await.map_err(lost)?;
        if b == b'\n' {
            return Ok(String::from_utf8_lossy(&v).trim_end_matches('\r').to_string());
        }
        v.push(b);
        if v.len() > 8192 {
            return Err(ImapError::Connect(format!("The {WHAT} sent a line too long to read.")));
        }
    }
}

fn too_long() -> ImapError {
    ImapError::Lost(format!("The {WHAT} sent an answer too long to read."))
}

fn lost(e: std::io::Error) -> ImapError {
    ImapError::Lost(format!("The connection to the {WHAT} was lost ({e})."))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This connection says why a sign-in was refused as the main one does.
    #[tokio::test]
    async fn a_refused_sign_in_says_why() {
        use crate::scripted::{scripted, server};
        let port = scripted(vec![("LOGIN", vec!["{tag} NO [ALERT] Please sign in with your web browser first"])]).await;
        let e = AclSession::open(&server(port)).await.err().expect("refused").to_string();
        assert_eq!(
            e,
            "The mail server did not accept the sign-in. It said: Please sign in with your web browser first"
        );
        let port = scripted(vec![("LOGIN", vec!["{tag} NO [UNAVAILABLE] Try later"])]).await;
        assert!(AclSession::open(&server(port)).await.err().expect("refused").to_string().contains("Try again later"));
        let port = scripted(vec![("LOGIN", vec!["{tag} NO [AUTHENTICATIONFAILED] Authentication failed."])]).await;
        assert!(
            AclSession::open(&server(port)).await.err().expect("refused").to_string().contains("Check the password")
        );
    }

    /// This connection signs in with AUTHENTICATE PLAIN too where the server lists it, in one go with SASL-IR or
    /// after the go-ahead, and with LOGIN once where the server couldn't parse AUTHENTICATE.
    #[tokio::test]
    async fn plain_sign_in() {
        use crate::scripted::{scripted_from, server};
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN] ready",
            vec![
                ("AUTHENTICATE PLAIN AHUAcA==", vec!["{tag} OK [CAPABILITY IMAP4rev1] in"]),
                ("NOOP", vec!["{tag} OK"]),
            ],
        )
        .await;
        let mut a = AclSession::open(&server(port)).await.unwrap();
        assert!(a.run(&["NOOP"]).await.is_ok());
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN] ready",
            vec![
                ("AUTHENTICATE PLAIN", vec!["+ "]),
                ("=AHUAcA==", vec!["{tag} OK in"]),
                // no capabilities in the OK: asked for, to know whether to compress
                ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1", "{tag} OK"]),
                ("NOOP", vec!["{tag} OK"]),
            ],
        )
        .await;
        let mut a = AclSession::open(&server(port)).await.unwrap();
        assert!(a.run(&["NOOP"]).await.is_ok());
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN SASL-IR] ready",
            vec![
                ("AUTHENTICATE PLAIN", vec!["{tag} BAD what?"]),
                ("LOGIN u p", vec!["{tag} OK [CAPABILITY IMAP4rev1] in"]),
            ],
        )
        .await;
        assert!(AclSession::open(&server(port)).await.is_ok());
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN SASL-IR] ready",
            vec![("AUTHENTICATE PLAIN", vec!["{tag} NO [AUTHENTICATIONFAILED] Authentication failed."])],
        )
        .await;
        assert!(
            AclSession::open(&server(port)).await.err().expect("refused").to_string().contains("Check the password")
        );
    }

    /// A server that lists COMPRESS=DEFLATE but refuses it leaves the connection as it was: the next command goes
    /// uncompressed and is answered.
    #[tokio::test]
    async fn refused_compression_goes_on_uncompressed() {
        use crate::scripted::{scripted, server};
        let port = scripted(vec![
            ("LOGIN", vec!["{tag} OK [CAPABILITY IMAP4rev1 COMPRESS=DEFLATE] in"]),
            ("COMPRESS DEFLATE", vec!["{tag} NO not now"]),
            ("NOOP", vec!["{tag} OK"]),
        ])
        .await;
        let mut a = AclSession::open(&server(port)).await.unwrap();
        assert!(a.run(&["NOOP"]).await.is_ok());
    }

    /// RFC 2086 servers' "c" and "d" count as the RFC 4314 rights they stood for; next to the newer letters they
    /// change nothing.
    #[test]
    fn older_rights_letters() {
        assert_eq!(modern_rights("lrswicda"), "lrswicdakxte");
        assert_eq!(modern_rights("lrc"), "lrckx");
        assert_eq!(modern_rights("lrsd"), "lrsdtex");
        assert_eq!(modern_rights("lrswipkxtecda"), "lrswipkxtecda");
        assert_eq!(modern_rights("lrs"), "lrs");
        assert_eq!(legacy_rights("lrswipte"), "lrswipd");
        assert_eq!(legacy_rights("lrswipkxtea"), "lrswipcda");
    }

    /// Rights read from an RFC 2086 server come out in RFC 4314 letters; granting on a server without RIGHTS= sends
    /// the older letters, and on one with it the newer.
    #[tokio::test]
    async fn rights_on_an_older_server() {
        use crate::scripted::scripted;
        let port = scripted(vec![
            ("LOGIN", vec!["{tag} OK in"]),
            ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1 ACL", "{tag} OK"]),
            ("MYRIGHTS Shared/team", vec!["* MYRIGHTS Shared/team lrswicd", "{tag} OK"]),
            ("GETACL Shared/team", vec!["* ACL Shared/team anna lrswicda bob lrs", "{tag} OK"]),
            ("SETACL Shared/team carl lrswipd", vec!["{tag} OK"]),
        ])
        .await;
        let mut a = AclSession::open(&crate::scripted::server(port)).await.unwrap();
        assert_eq!(a.my_rights("Shared/team").await.unwrap().as_deref(), Some("lrswicdkxte"));
        assert_eq!(
            a.get_acl("Shared/team").await.unwrap(),
            vec![("anna".into(), "lrswicdakxte".into()), ("bob".into(), "lrs".into())]
        );
        a.set_acl("Shared/team", "carl", "lrswipte").await.unwrap();
        let port = scripted(vec![
            ("LOGIN", vec!["{tag} OK in"]),
            ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1 ACL RIGHTS=texk", "{tag} OK"]),
            ("SETACL Shared/team carl lrswipte", vec!["{tag} OK"]),
        ])
        .await;
        let mut a = AclSession::open(&crate::scripted::server(port)).await.unwrap();
        a.set_acl("Shared/team", "carl", "lrswipte").await.unwrap();
    }

    #[test]
    fn arguments_and_rights() {
        assert_eq!(arg("INBOX"), b"INBOX");
        assert_eq!(arg("Shared/u03/My Team"), b"\"Shared/u03/My Team\"");
        assert_eq!(arg("pa\"ss"), b"\"pa\\\"ss\"");
        assert_eq!(arg("lösen"), b"{6}\r\nl\xc3\xb6sen");
        assert_eq!(rights_of("* MYRIGHTS \"Shared/u03/Team\" lrs"), Some("lrs".into()));
        assert_eq!(rights_of("* MYRIGHTS INBOX \"\""), Some("".into()));
        assert_eq!(rights_of("* OK whatever"), None);
    }

    /// A server naming a literal of 18446744073709551615 bytes made the app try to set
    /// aside that much memory (and abort); a line with no end grew without bound. Both now fail just that answer.
    #[tokio::test]
    async fn huge_literals_and_lines_are_refused() {
        let start = std::time::Instant::now();
        let (client, mut server) = tokio::io::duplex(1 << 16);
        let mut s = AclSession::wrap(Box::new(client));
        server.write_all(b"* MYRIGHTS {18446744073709551615}\r\n").await.unwrap();
        assert!(matches!(s.line().await, Err(ImapError::Lost(_))));

        let (client, mut server) = tokio::io::duplex(1 << 16);
        let mut s = AclSession::wrap(Box::new(client));
        let feed = tokio::spawn(async move {
            let chunk = vec![b'a'; 1 << 16];
            // 200 MB with no line end, then the server hangs up
            for _ in 0..3200 {
                if server.write_all(&chunk).await.is_err() {
                    return;
                }
            }
        });
        assert!(matches!(s.line().await, Err(ImapError::Lost(e)) if e.contains("too long")));
        drop(s);
        feed.await.unwrap();

        // a normal answer with a literal still reads
        let (client, mut server) = tokio::io::duplex(1 << 16);
        let mut s = AclSession::wrap(Box::new(client));
        server.write_all(b"* MYRIGHTS {5}\r\nTeam1 lrs\r\n").await.unwrap();
        assert_eq!(s.line().await.unwrap(), Line("* MYRIGHTS \"Team1\" lrs".into()));
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
    }
}
