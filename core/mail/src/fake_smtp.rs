//! For tests: an SMTP server on 127.0.0.1 at a port of its own, which keeps what it took (the envelope and the message
//! as it arrived, dot-stuffing undone) and can be told to answer a step otherwise or to hang up there. Here and in
//! other crates' tests (the `test-support` feature), never in the app.

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::{Security, Server};

/// A message the server took: its envelope and its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    pub from: String,
    pub to: Vec<String>,
    pub data: Vec<u8>,
}

/// What the server does at a step, instead of its usual answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// These reply lines (several joined by "\r\n"; the last line's ending added).
    Say(String),
    /// Closes the connection without answering.
    HangUp,
}

struct Rule {
    at: String,
    reply: Reply,
    once: bool,
}

#[derive(Default)]
struct State {
    taken: Vec<Taken>,
    commands: Vec<String>,
    rules: Vec<Rule>,
    connections: usize,
}

/// The server. Clones share it.
#[derive(Clone)]
pub struct FakeSmtp {
    pub port: u16,
    state: Arc<Mutex<State>>,
}

impl FakeSmtp {
    /// A server that offers 8BITMIME and no sign-in, and takes every message.
    pub async fn start() -> FakeSmtp {
        Self::with_extensions(&["8BITMIME"]).await
    }

    /// A server whose EHLO lists these extensions (such as "AUTH PLAIN", "SMTPUTF8").
    pub async fn with_extensions(extensions: &[&str]) -> FakeSmtp {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let fake = FakeSmtp { port, state: Arc::default() };
        let ehlo: Vec<String> =
            std::iter::once("fake.test".to_string()).chain(extensions.iter().map(|e| e.to_string())).collect();
        let server = fake.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                server.lock().connections += 1;
                tokio::spawn(server.clone().serve(tcp, ehlo.clone()));
            }
        });
        fake
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The server to send through it with: no encryption, user "u", password "p".
    pub fn server(&self) -> Server {
        Server {
            host: "127.0.0.1".into(),
            port: self.port,
            security: Security::None,
            username: "u".into(),
            password: "p".into(),
        }
    }

    /// From now on, `reply` at the step `at`: "CONNECT" (the greeting), a command ("EHLO", "AUTH", "MAIL", "DATA",
    /// "RCPT", or "RCPT bo@example.test" for one recipient) or "." (the end of the message).
    pub fn on(&self, at: &str, reply: Reply) {
        self.lock().rules.push(Rule { at: at.to_string(), reply, once: false });
    }

    /// [`FakeSmtp::on`], the next time only.
    pub fn once(&self, at: &str, reply: Reply) {
        self.lock().rules.push(Rule { at: at.to_string(), reply, once: true });
    }

    /// The messages it took, in order.
    pub fn taken(&self) -> Vec<Taken> {
        self.lock().taken.clone()
    }

    /// Every command it got (and "." for each message's end), oldest first.
    pub fn commands(&self) -> Vec<String> {
        self.lock().commands.clone()
    }

    /// How many connections were made to it.
    pub fn connections(&self) -> usize {
        self.lock().connections
    }

    /// The reply set for this step, if any (a one-time one is used up).
    fn rule(&self, key: &str) -> Option<Reply> {
        let mut st = self.lock();
        let i = st.rules.iter().position(|r| key == r.at || key.starts_with(&format!("{} ", r.at)))?;
        let reply = st.rules[i].reply.clone();
        if st.rules[i].once {
            st.rules.remove(i);
        }
        Some(reply)
    }

    async fn serve(self, tcp: tokio::net::TcpStream, ehlo: Vec<String>) {
        let (r, mut w) = tcp.into_split();
        let mut r = BufReader::new(r);
        let say = |text: &str| format!("{text}\r\n").into_bytes();
        match self.rule("CONNECT") {
            Some(Reply::HangUp) => return,
            Some(Reply::Say(t)) => {
                let _ = w.write_all(&say(&t)).await;
                if !t.starts_with("220") {
                    return;
                }
            }
            None => {
                if w.write_all(b"220 fake.test ESMTP\r\n").await.is_err() {
                    return;
                }
            }
        }
        let (mut from, mut to) = (String::new(), Vec::new());
        let mut line = Vec::new();
        loop {
            line.clear();
            if !matches!(r.read_until(b'\n', &mut line).await, Ok(n) if n > 0) {
                return;
            }
            let text = String::from_utf8_lossy(&line).trim_end().to_string();
            let verb = text.split(' ').next().unwrap_or("").to_ascii_uppercase();
            let address = || text.split(['<', '>']).nth(1).unwrap_or("").to_string();
            let key = match verb.as_str() {
                "MAIL" | "RCPT" => format!("{verb} {}", address()),
                _ => verb.clone(),
            };
            self.lock().commands.push(text.clone());
            let usual = match verb.as_str() {
                "EHLO" => ehlo
                    .iter()
                    .enumerate()
                    .map(|(i, e)| format!("250{}{e}", if i + 1 < ehlo.len() { "-" } else { " " }))
                    .collect::<Vec<_>>()
                    .join("\r\n"),
                "AUTH" => "235 2.7.0 signed in".into(),
                "MAIL" => "250 2.1.0 ok".into(),
                "RCPT" => "250 2.1.5 ok".into(),
                "DATA" => "354 go on".into(),
                "RSET" => "250 2.0.0 reset".into(),
                "QUIT" => "221 2.0.0 bye".into(),
                _ => "250 ok".into(),
            };
            let reply = match self.rule(&key) {
                Some(Reply::HangUp) => return,
                Some(Reply::Say(t)) => t,
                None => usual,
            };
            match (verb.as_str(), reply.starts_with('2') || reply.starts_with('3')) {
                ("MAIL", true) => {
                    from = address();
                    to.clear();
                }
                ("RCPT", true) => to.push(address()),
                ("RSET", _) => {
                    from.clear();
                    to.clear();
                }
                _ => {}
            }
            if w.write_all(&say(&reply)).await.is_err() {
                return;
            }
            if verb == "QUIT" {
                return;
            }
            if verb != "DATA" || !reply.starts_with("354") {
                continue;
            }
            // the message, up to the line with a single dot
            let mut data = Vec::new();
            loop {
                line.clear();
                if !matches!(r.read_until(b'\n', &mut line).await, Ok(n) if n > 0) {
                    return;
                }
                if line == b".\r\n" {
                    break;
                }
                data.extend_from_slice(if line.starts_with(b"..") { &line[1..] } else { &line });
            }
            self.lock().commands.push(".".into());
            let reply = match self.rule(".") {
                Some(Reply::HangUp) => return,
                Some(Reply::Say(t)) => t,
                None => "250 2.0.0 queued".into(),
            };
            if reply.starts_with('2') {
                self.lock().taken.push(Taken { from: from.clone(), to: std::mem::take(&mut to), data });
            }
            if w.write_all(&say(&reply)).await.is_err() {
                return;
            }
        }
    }
}
