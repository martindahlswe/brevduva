//! A small PostgreSQL client, enough to read the old database once: the simple query protocol with text results,
//! signing in as the app's PostgreSQL asks (no password on its socket on macOS and Linux, SCRAM-SHA-256 over TCP on
//! Windows; MD5 and a plain password too, for a server set up by hand).

use std::io::{self, Read, Write};
use std::net::TcpStream;
#[cfg(unix)]
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

/// Where the server listens.
#[derive(Debug, Clone)]
pub enum Target {
    Tcp { host: String, port: u16 },
    /// The socket file itself (`<folder>/.s.PGSQL.<port>`).
    #[cfg(unix)]
    Unix(PathBuf),
}

#[derive(Debug, thiserror::Error)]
pub enum PgError {
    #[error("could not talk to the old database: {0}")]
    Io(#[from] io::Error),
    #[error("the old database refused: {0}")]
    Server(String),
    #[error("the old database answered in a way that isn't understood: {0}")]
    Protocol(String),
}

enum Stream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
}

impl Read for Stream {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Tcp(s) => s.read(b),
            #[cfg(unix)]
            Stream::Unix(s) => s.read(b),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Tcp(s) => s.write(b),
            #[cfg(unix)]
            Stream::Unix(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Tcp(s) => s.flush(),
            #[cfg(unix)]
            Stream::Unix(s) => s.flush(),
        }
    }
}

/// An open connection.
pub struct Conn {
    s: Stream,
}

fn protocol(m: impl Into<String>) -> PgError {
    PgError::Protocol(m.into())
}

/// The message of an ErrorResponse: its fields (code letter, text), shown as "message (code)".
fn error_text(body: &[u8]) -> String {
    let (mut msg, mut code) = (String::new(), String::new());
    for f in body.split(|b| *b == 0).filter(|f| !f.is_empty()) {
        let text = String::from_utf8_lossy(&f[1..]).into_owned();
        match f[0] {
            b'M' => msg = text,
            b'C' => code = text,
            _ => {}
        }
    }
    if code.is_empty() { msg } else { format!("{msg} ({code})") }
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("any key length");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

impl Conn {
    pub fn connect(t: &Target, user: &str, password: Option<&str>, database: &str) -> Result<Conn, PgError> {
        let s = match t {
            Target::Tcp { host, port } => {
                let s = TcpStream::connect((host.as_str(), *port))?;
                s.set_read_timeout(Some(Duration::from_secs(120)))?;
                Stream::Tcp(s)
            }
            #[cfg(unix)]
            Target::Unix(p) => {
                let s = std::os::unix::net::UnixStream::connect(p)?;
                s.set_read_timeout(Some(Duration::from_secs(120)))?;
                Stream::Unix(s)
            }
        };
        let mut c = Conn { s };
        let mut body = 196_608u32.to_be_bytes().to_vec(); // protocol 3.0
        for (k, v) in [("user", user), ("database", database), ("client_encoding", "UTF8"), ("DateStyle", "ISO")] {
            body.extend_from_slice(k.as_bytes());
            body.push(0);
            body.extend_from_slice(v.as_bytes());
            body.push(0);
        }
        body.push(0);
        let mut first = ((body.len() + 4) as u32).to_be_bytes().to_vec();
        first.extend_from_slice(&body);
        c.s.write_all(&first)?;
        c.sign_in(user, password)?;
        Ok(c)
    }

    fn send(&mut self, tag: u8, body: &[u8]) -> Result<(), PgError> {
        let mut m = vec![tag];
        m.extend_from_slice(&((body.len() + 4) as u32).to_be_bytes());
        m.extend_from_slice(body);
        self.s.write_all(&m)?;
        Ok(())
    }

    fn recv(&mut self) -> Result<(u8, Vec<u8>), PgError> {
        let mut head = [0u8; 5];
        self.s.read_exact(&mut head)?;
        let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
        if len < 4 {
            return Err(protocol("a message shorter than its length"));
        }
        let mut body = vec![0u8; len - 4];
        self.s.read_exact(&mut body)?;
        Ok((head[0], body))
    }

    fn sign_in(&mut self, user: &str, password: Option<&str>) -> Result<(), PgError> {
        let need = || PgError::Server("the old database asks for a password".into());
        let mut scram: Option<Scram> = None;
        loop {
            let (tag, body) = self.recv()?;
            match tag {
                b'E' => return Err(PgError::Server(error_text(&body))),
                b'R' => {
                    if body.len() < 4 {
                        return Err(protocol("a short sign-in request"));
                    }
                    let code = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
                    let rest = &body[4..];
                    match code {
                        0 => {}
                        3 => {
                            let mut p = password.ok_or_else(need)?.as_bytes().to_vec();
                            p.push(0);
                            self.send(b'p', &p)?;
                        }
                        5 => {
                            use md5::Md5;
                            let pw = password.ok_or_else(need)?;
                            let inner = hex(&Md5::digest(format!("{pw}{user}").as_bytes()));
                            let mut h = Md5::new();
                            h.update(inner.as_bytes());
                            h.update(rest.get(..4).ok_or_else(|| protocol("no salt"))?);
                            let mut p = format!("md5{}", hex(&h.finalize())).into_bytes();
                            p.push(0);
                            self.send(b'p', &p)?;
                        }
                        10 => {
                            let mechs: Vec<&[u8]> = rest.split(|b| *b == 0).filter(|m| !m.is_empty()).collect();
                            if !mechs.contains(&b"SCRAM-SHA-256".as_slice()) {
                                return Err(PgError::Server("the old database wants a way of signing in that isn't supported".into()));
                            }
                            let pw = password.ok_or_else(need)?;
                            let mut nonce = [0u8; 18];
                            getrandom::fill(&mut nonce).map_err(|e| protocol(e.to_string()))?;
                            let s = Scram { password: pw.to_string(), nonce: STANDARD.encode(nonce), first_bare: String::new(), expect: Vec::new() };
                            let s = Scram { first_bare: format!("n=,r={}", s.nonce), ..s };
                            let first = format!("n,,{}", s.first_bare);
                            let mut p = b"SCRAM-SHA-256\0".to_vec();
                            p.extend_from_slice(&(first.len() as u32).to_be_bytes());
                            p.extend_from_slice(first.as_bytes());
                            self.send(b'p', &p)?;
                            scram = Some(s);
                        }
                        11 => {
                            let s = scram.as_mut().ok_or_else(|| protocol("SCRAM out of turn"))?;
                            let reply = s.answer(&String::from_utf8_lossy(rest))?;
                            self.send(b'p', reply.as_bytes())?;
                        }
                        12 => {
                            let s = scram.as_ref().ok_or_else(|| protocol("SCRAM out of turn"))?;
                            let text = String::from_utf8_lossy(rest);
                            let v = text.strip_prefix("v=").and_then(|v| STANDARD.decode(v.trim()).ok());
                            if v.as_deref() != Some(s.expect.as_slice()) {
                                return Err(protocol("the old database could not prove who it is"));
                            }
                        }
                        n => return Err(PgError::Server(format!("the old database wants a way of signing in that isn't supported ({n})"))),
                    }
                }
                b'Z' => return Ok(()),
                // ParameterStatus, BackendKeyData, notices
                _ => {}
            }
        }
    }

    /// Runs one statement; every row, each column as text (None for NULL).
    pub fn query(&mut self, sql: &str) -> Result<Vec<Vec<Option<String>>>, PgError> {
        let mut q = sql.as_bytes().to_vec();
        q.push(0);
        self.send(b'Q', &q)?;
        let (mut rows, mut failed) = (Vec::new(), None);
        loop {
            let (tag, body) = self.recv()?;
            match tag {
                b'D' => {
                    let n = u16::from_be_bytes([*body.first().unwrap_or(&0), *body.get(1).unwrap_or(&0)]) as usize;
                    let mut at = 2;
                    let mut row = Vec::with_capacity(n);
                    for _ in 0..n {
                        let len = body.get(at..at + 4).ok_or_else(|| protocol("a short row"))?;
                        let len = i32::from_be_bytes([len[0], len[1], len[2], len[3]]);
                        at += 4;
                        if len < 0 {
                            row.push(None);
                        } else {
                            let v = body.get(at..at + len as usize).ok_or_else(|| protocol("a short value"))?;
                            row.push(Some(String::from_utf8(v.to_vec()).map_err(|_| protocol("text that isn't UTF-8"))?));
                            at += len as usize;
                        }
                    }
                    rows.push(row);
                }
                b'E' => failed = Some(error_text(&body)),
                b'Z' => break,
                // RowDescription, CommandComplete, EmptyQueryResponse, notices
                _ => {}
            }
        }
        match failed {
            Some(e) => Err(PgError::Server(e)),
            None => Ok(rows),
        }
    }

    /// Says goodbye.
    pub fn close(mut self) {
        let _ = self.send(b'X', &[]);
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

struct Scram {
    password: String,
    nonce: String,
    first_bare: String,
    /// The server's signature it must send back.
    expect: Vec<u8>,
}

impl Scram {
    /// The client's final message for the server's first one (RFC 5802).
    fn answer(&mut self, server_first: &str) -> Result<String, PgError> {
        let field = |k: &str| server_first.split(',').find_map(|p| p.strip_prefix(k)).map(str::to_string);
        let r = field("r=").ok_or_else(|| protocol("SCRAM without a nonce"))?;
        if !r.starts_with(&self.nonce) {
            return Err(protocol("SCRAM nonce mismatch"));
        }
        let salt = field("s=").and_then(|s| STANDARD.decode(s).ok()).ok_or_else(|| protocol("SCRAM without a salt"))?;
        let rounds: u32 = field("i=").and_then(|i| i.parse().ok()).filter(|i| *i > 0).ok_or_else(|| protocol("SCRAM without rounds"))?;
        let mut salted = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<Sha256>(self.password.as_bytes(), &salt, rounds, &mut salted);
        let client_key = hmac(&salted, b"Client Key");
        let stored = Sha256::digest(&client_key);
        let without_proof = format!("c=biws,r={r}");
        let auth = format!("{},{server_first},{without_proof}", self.first_bare);
        let sig = hmac(&stored, auth.as_bytes());
        let proof: Vec<u8> = client_key.iter().zip(sig).map(|(a, b)| a ^ b).collect();
        self.expect = hmac(&hmac(&salted, b"Server Key"), auth.as_bytes());
        Ok(format!("{without_proof},p={}", STANDARD.encode(proof)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Signing in with SCRAM-SHA-256 over TCP (as 0.12 runs PostgreSQL on Windows), against a real server:
    /// `BREVDUVA_PG_TCP=127.0.0.1:15432 cargo test -p brevduva-migrate -- --ignored` (the test stack's, user ncmail).
    #[test]
    #[ignore]
    fn scram_with_a_real_server() {
        let Ok(at) = std::env::var("BREVDUVA_PG_TCP") else { return };
        let (host, port) = at.rsplit_once(':').unwrap();
        let t = Target::Tcp { host: host.into(), port: port.parse().unwrap() };
        let mut c = Conn::connect(&t, "ncmail", Some("ncmail"), "postgres").unwrap();
        let rows = c.query("select 1 + 1, null::text, 'å'").unwrap();
        assert_eq!(rows, vec![vec![Some("2".into()), None, Some("å".into())]]);
        assert!(matches!(c.query("select nope"), Err(PgError::Server(m)) if m.contains("42703")));
        assert_eq!(c.query("select 3").unwrap(), vec![vec![Some("3".into())]], "usable after an error");
        c.close();
        assert!(matches!(Conn::connect(&t, "ncmail", Some("wrong"), "postgres"), Err(PgError::Server(m)) if m.contains("28P01")));
    }

    /// RFC 7677's example exchange.
    #[test]
    fn scram_as_rfc_7677() {
        let mut s = Scram { password: "pencil".into(), nonce: "rOprNGfwEbeRWgbNEkqO".into(), first_bare: "n=user,r=rOprNGfwEbeRWgbNEkqO".into(), expect: Vec::new() };
        let out = s.answer("r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096").unwrap();
        assert_eq!(out, "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=");
        assert_eq!(STANDARD.encode(&s.expect), "6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=");
    }
}
