//! Signed-in IMAP connections kept for the next job. Each sync, prefetch, move or flag used to sign in on a
//! connection of its own and sign out after: about 50 sign-ins an hour for an account nobody used, each one a TLS
//! handshake and a password check on the server. Now a job takes a connection that is already signed in (to the same
//! server, as the same user, with the same password) and gives it back after; at most [`KEEP`] wait per server, each
//! for at most [`IDLE_FOR`]. The live connection that hears about new mail (background.rs) is not one of these.
//!
//! A connection is given back only when nothing is half done on it and it didn't break; one that waited a while is
//! asked a NOOP before it is used again. BREVDUVA_IMAP_POOL=off signs in afresh for every job, as before.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::Core;
use crate::mail::Server;
use crate::mail::imap::{ImapError, Session};

/// Connections kept waiting per server and user, at most.
const KEEP: usize = 2;
/// How long a connection waits for its next job before it is signed out.
pub(crate) const IDLE_FOR: Duration = Duration::from_secs(5 * 60);
/// A connection that waited longer than this is asked whether it is still there before it is used.
const CHECK_AFTER: Duration = Duration::from_secs(20);
/// How long that check, and leaving the open folder, may take.
const QUICK: Duration = Duration::from_secs(5);

/// The connections waiting, by server and user.
#[derive(Default)]
pub(crate) struct Pool {
    waiting: Mutex<HashMap<u64, Vec<(Session, Instant)>>>,
}

/// One server and user: host, port, security, user name and password (only as a hash, and only in memory).
fn key(server: &Server) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&server.host, server.port, format!("{:?}", server.security), &server.username, &server.password).hash(&mut h);
    h.finish()
}

fn enabled() -> bool {
    std::env::var("BREVDUVA_IMAP_POOL").map_or(true, |v| v != "off")
}

impl Core {
    /// A signed-in connection to `server`: one kept from an earlier job when there is one that still answers, else a
    /// new one. Give it back with [`Core::imap_done`].
    pub(crate) async fn imap_session(&self, server: &Server) -> Result<Session, ImapError> {
        self.take_session(server, CHECK_AFTER).await
    }

    /// A connection for saving a message (APPEND: a draft, a copy in Sent), as [`Core::imap_session`] but a kept
    /// connection is always asked first whether it is still there, even after a short wait. An APPEND that breaks off
    /// once it was sent can't be tried again safely (the server may have saved it), so a connection the server closed
    /// meanwhile is found out before, with a NOOP.
    pub(crate) async fn imap_session_to_save(&self, server: &Server) -> Result<Session, ImapError> {
        self.take_session(server, Duration::ZERO).await
    }

    /// Saves a message in `path` on `s` (APPEND). When the connection broke before the message was all sent, the
    /// server can't have it, so it is sent once more on a new connection (which then takes the place of `s`): a
    /// connection closed by the server or the network as the save began costs the user nothing. One that broke later
    /// is not tried again, so that no copy is saved twice.
    pub(crate) async fn imap_append(
        &self,
        server: &Server,
        s: &mut Session,
        path: &str,
        flags: &[&str],
        raw: &[u8],
    ) -> Result<Option<u32>, ImapError> {
        match s.append(path, flags, raw).await {
            Err(ImapError::Lost(e)) if s.broke_before_sent() => {
                crate::note!(
                    "saving a message broke off before it was sent ({e}); trying once more on a new connection"
                );
                *s = Session::open(server).await?;
                s.append(path, flags, raw).await
            }
            r => r,
        }
    }

    async fn take_session(&self, server: &Server, check_after: Duration) -> Result<Session, ImapError> {
        if enabled() {
            let k = key(server);
            loop {
                let found = self.pool.waiting.lock().unwrap_or_else(|p| p.into_inner()).get_mut(&k).and_then(Vec::pop);
                let Some((mut s, since)) = found else { break };
                if since.elapsed() > IDLE_FOR {
                    tokio::spawn(s.logout());
                    continue;
                }
                if since.elapsed() < check_after || tokio::time::timeout(QUICK, s.alive()).await.unwrap_or(false) {
                    return Ok(s);
                }
            }
        }
        Session::open(server).await
    }

    /// Gives a connection back for the next job (or signs it out, when it can't be used again or enough wait).
    pub(crate) async fn imap_done(&self, server: &Server, mut s: Session) {
        if !enabled() || !tokio::time::timeout(QUICK, s.reset()).await.unwrap_or(false) {
            if s.reusable() {
                s.logout().await;
            }
            return;
        }
        let extra = {
            let mut w = self.pool.waiting.lock().unwrap_or_else(|p| p.into_inner());
            let list = w.entry(key(server)).or_default();
            list.push((s, Instant::now()));
            if list.len() > KEEP { Some(list.remove(0).0) } else { None }
        };
        if let Some(old) = extra {
            old.logout().await;
        }
    }

    /// Signs out the connections that waited longer than [`IDLE_FOR`] (from the background cycle).
    pub(crate) async fn imap_sweep(&self) {
        let old: Vec<Session> = {
            let mut w = self.pool.waiting.lock().unwrap_or_else(|p| p.into_inner());
            let mut out = Vec::new();
            for list in w.values_mut() {
                let (keep, go): (Vec<_>, Vec<_>) =
                    std::mem::take(list).into_iter().partition(|(_, t)| t.elapsed() <= IDLE_FOR);
                *list = keep;
                out.extend(go.into_iter().map(|(s, _)| s));
            }
            w.retain(|_, l| !l.is_empty());
            out
        };
        for s in old {
            s.logout().await;
        }
    }

    /// Drops every waiting connection without a word to the server (after the computer slept they are likely dead).
    pub(crate) fn imap_forget_all(&self) {
        self.pool.waiting.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }

    /// How many connections wait now.
    #[cfg(test)]
    pub(crate) fn imap_waiting(&self) -> usize {
        self.pool.waiting.lock().unwrap_or_else(|p| p.into_inner()).values().map(Vec::len).sum()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mail::Security;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// What [`saving_server`] counts: sign-ins, messages saved, and the commands it was sent (their names).
    #[derive(Default)]
    pub(crate) struct Saved {
        pub(crate) logins: AtomicUsize,
        pub(crate) appends: AtomicUsize,
        pub(crate) commands: Mutex<Vec<String>>,
    }

    /// How [`saving_server`] treats saving.
    #[derive(Clone, Copy, Default)]
    pub(crate) struct SaveScript {
        /// The first this many APPENDs: the connection is closed instead of the go-ahead for the message (no
        /// LITERAL+, so the message is never sent).
        pub(crate) hang_up_on_append: usize,
        /// Every APPEND is refused (after the message was read).
        pub(crate) refuse_append: bool,
    }

    /// A scripted IMAP server that takes APPEND with its message (a synchronizing literal: "+" first), answers
    /// everything else with OK, and closes every open connection (with a BYE, as Dovecot after inactivity) when
    /// `hang_up` is notified.
    pub(crate) async fn saving_server(script: SaveScript) -> (u16, Arc<Saved>, Arc<tokio::sync::Notify>) {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (saved, hang_up) = (Arc::new(Saved::default()), Arc::new(tokio::sync::Notify::new()));
        let hung_up_on = Arc::new(AtomicUsize::new(0));
        let (sv, hu) = (saved.clone(), hang_up.clone());
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else { return };
                let (saved, hang_up, hung_up_on) = (sv.clone(), hu.clone(), hung_up_on.clone());
                tokio::spawn(async move {
                    let mut io = BufReader::new(tcp);
                    io.get_mut()
                        .write_all(b"* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN UIDPLUS UNSELECT] ready\r\n")
                        .await
                        .unwrap();
                    loop {
                        let mut line = String::new();
                        let n = tokio::select! {
                            n = io.read_line(&mut line) => n.unwrap_or(0),
                            _ = hang_up.notified() => {
                                let _ = io.get_mut().write_all(b"* BYE Disconnected for inactivity\r\n").await;
                                return;
                            }
                        };
                        if n == 0 {
                            return;
                        }
                        let tag = line.split(' ').next().unwrap_or("*").to_string();
                        let up = line.to_uppercase();
                        let name = up.split(' ').nth(1).unwrap_or("").trim().to_string();
                        saved.commands.lock().unwrap().push(name.clone());
                        let answer = if name == "AUTHENTICATE" || name == "LOGIN" {
                            saved.logins.fetch_add(1, SeqCst);
                            format!("{tag} OK [CAPABILITY IMAP4rev1 UIDPLUS UNSELECT] in\r\n")
                        } else if name == "APPEND" {
                            if hung_up_on.fetch_add(1, SeqCst) < script.hang_up_on_append {
                                return; // closed before the go-ahead: the message never comes
                            }
                            let size: usize = line
                                .trim_end()
                                .rsplit('{')
                                .next()
                                .and_then(|n| n.trim_end_matches('}').parse().ok())
                                .unwrap_or(0);
                            io.get_mut().write_all(b"+ go ahead\r\n").await.unwrap();
                            let mut message = vec![0; size];
                            io.read_exact(&mut message).await.unwrap();
                            let mut end = String::new();
                            io.read_line(&mut end).await.unwrap();
                            if script.refuse_append {
                                format!("{tag} NO [SERVERBUG] could not save\r\n")
                            } else {
                                let uid = saved.appends.fetch_add(1, SeqCst) + 1;
                                format!("{tag} OK [APPENDUID 1 {uid}] saved\r\n")
                            }
                        } else if name == "SELECT" || name == "EXAMINE" {
                            format!("* 0 EXISTS\r\n* OK [UIDVALIDITY 1] ok\r\n{tag} OK done\r\n")
                        } else if name == "LOGOUT" {
                            let _ = io.get_mut().write_all(format!("* BYE bye\r\n{tag} OK out\r\n").as_bytes()).await;
                            return;
                        } else {
                            format!("{tag} OK done\r\n")
                        };
                        if io.get_mut().write_all(answer.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (port, saved, hang_up)
    }

    /// The connection went as a draft was being saved, before the message was sent (the server closed it, the network
    /// changed): saved on a new connection, once, instead of the "connection was lost" error.
    #[tokio::test]
    async fn a_save_cut_off_before_the_message_went_is_tried_once_more() {
        let (port, saved, _) = saving_server(SaveScript { hang_up_on_append: 1, ..Default::default() }).await;
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let srv = server(port);
        let uid = core.append_now(&srv, "Drafts", &["\\Draft"], b"Subject: Hi\r\n\r\nHello\r\n").await.unwrap();
        assert_eq!(uid, Some(1));
        assert_eq!((saved.logins.load(SeqCst), saved.appends.load(SeqCst)), (2, 1));
        // the new connection is kept for the next job; the broken one is not
        assert_eq!(core.imap_waiting(), 1);
        // cut off twice: one more try only, and the error says the connection went
        let (port, saved, _) = saving_server(SaveScript { hang_up_on_append: 2, ..Default::default() }).await;
        let e = core.append_now(&server(port), "Drafts", &[], b"Subject: Hi\r\n\r\nHello\r\n").await.unwrap_err();
        assert!(matches!(e, ImapError::Lost(_)), "{e}");
        assert_eq!((saved.logins.load(SeqCst), saved.appends.load(SeqCst)), (2, 0));
    }

    /// A refused save is not tried again (the server answered: nothing was cut off).
    #[tokio::test]
    async fn a_refused_save_is_not_tried_again() {
        let (port, saved, _) = saving_server(SaveScript { refuse_append: true, ..Default::default() }).await;
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let e = core.append_now(&server(port), "Sent", &[], b"Subject: Hi\r\n\r\nHello\r\n").await.unwrap_err();
        assert!(matches!(e, ImapError::Refused(_)), "{e}");
        let appends = saved.commands.lock().unwrap().iter().filter(|c| *c == "APPEND").count();
        assert_eq!((saved.logins.load(SeqCst), appends), (1, 1));
    }

    /// A kept connection the server closed a moment ago (a Dovecot idle timeout, a restart) is found out before a save,
    /// even within the 20 seconds a kept connection is otherwise used unasked: a save is never begun on it.
    #[tokio::test]
    async fn a_kept_connection_the_server_closed_is_found_out_before_a_save() {
        let (port, saved, hang_up) = saving_server(SaveScript::default()).await;
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let srv = server(port);
        let s = core.imap_session(&srv).await.unwrap();
        core.imap_done(&srv, s).await;
        assert_eq!(core.imap_waiting(), 1);
        hang_up.notify_waiters();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let raw = vec![b'A'; 300_000];
        assert_eq!(core.append_now(&srv, "Sent", &["\\Seen"], &raw).await.unwrap(), Some(1));
        assert_eq!((saved.logins.load(SeqCst), saved.appends.load(SeqCst)), (2, 1));
        let commands = saved.commands.lock().unwrap().clone();
        assert_eq!(commands.iter().filter(|c| *c == "APPEND").count(), 1, "{commands:?}");
    }

    fn server(port: u16) -> Server {
        Server {
            host: "127.0.0.1".into(),
            port,
            security: Security::None,
            username: "me".into(),
            password: "pw".into(),
        }
    }

    /// A scripted IMAP server that counts sign-ins and answers everything else with OK.
    async fn counting_server() -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let logins = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let l = logins.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else { return };
                let l = l.clone();
                tokio::spawn(async move {
                    let mut io = BufReader::new(tcp);
                    io.get_mut().write_all(b"* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN UNSELECT] ready\r\n").await.unwrap();
                    let mut line = String::new();
                    while io.read_line(&mut line).await.unwrap_or(0) > 0 {
                        let tag = line.split(' ').next().unwrap_or("*").to_string();
                        let up = line.to_uppercase();
                        let answer = if up.contains("AUTHENTICATE") || up.contains(" LOGIN ") {
                            l.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            format!("{tag} OK [CAPABILITY IMAP4rev1 UNSELECT IDLE] in\r\n")
                        } else if up.contains("EXAMINE") || up.contains("SELECT") && !up.contains("UNSELECT") {
                            format!("* 0 EXISTS\r\n* OK [UIDVALIDITY 1] ok\r\n{tag} OK done\r\n")
                        } else if up.contains("LOGOUT") {
                            let _ = io.get_mut().write_all(format!("* BYE bye\r\n{tag} OK out\r\n").as_bytes()).await;
                            return;
                        } else {
                            format!("{tag} OK done\r\n")
                        };
                        if io.get_mut().write_all(answer.as_bytes()).await.is_err() {
                            return;
                        }
                        line.clear();
                    }
                });
            }
        });
        (port, logins)
    }

    #[tokio::test]
    async fn a_connection_is_used_again() {
        let (port, logins) = counting_server().await;
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let srv = server(port);
        for _ in 0..5 {
            let mut s = core.imap_session(&srv).await.unwrap();
            s.examine("INBOX").await.unwrap();
            core.imap_done(&srv, s).await;
        }
        assert_eq!(logins.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(core.imap_waiting(), 1);
        // two at once: two connections, both kept
        let a = core.imap_session(&srv).await.unwrap();
        let b = core.imap_session(&srv).await.unwrap();
        core.imap_done(&srv, a).await;
        core.imap_done(&srv, b).await;
        assert_eq!(logins.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(core.imap_waiting(), 2);
        // another password is another key: never handed a connection signed in with the old one
        let other = Server { password: "new".into(), ..server(port) };
        let s = core.imap_session(&other).await.unwrap();
        core.imap_done(&other, s).await;
        assert_eq!(logins.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

    /// A job whose command was cut off (a timeout dropped the wait) leaves the connection out of the pool.
    #[tokio::test]
    async fn a_half_done_connection_is_not_kept() {
        let (port, logins) = counting_server().await;
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let srv = server(port);
        let mut s = core.imap_session(&srv).await.unwrap();
        // the wait for IDLE's end is dropped at once: IDLE is still running on the server
        let stop = tokio::sync::Notify::new();
        let _ = tokio::time::timeout(Duration::from_millis(50), s.idle(Duration::from_secs(30), &stop)).await;
        assert!(!s.reusable());
        core.imap_done(&srv, s).await;
        assert_eq!(core.imap_waiting(), 0);
        let s = core.imap_session(&srv).await.unwrap();
        core.imap_done(&srv, s).await;
        assert_eq!(logins.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
}
