//! For tests: a core in a temporary folder with one account ("a", me@example.test) on test mail servers on 127.0.0.1
//! (brevduva_mail's fake_imap and fake_smtp), whose mailbox a test can change "elsewhere" between syncs.

use crate::Core;
use crate::mail::fake_imap::FakeImap;
use crate::mail::fake_smtp::FakeSmtp;
use crate::store::rusqlite::{self, params};

/// The account's address.
pub(crate) const ME: &str = "me@example.test";

pub(crate) struct Kit {
    pub core: Core,
    pub imap: FakeImap,
    pub smtp: FakeSmtp,
    _dir: tempfile::TempDir,
}

/// A message from `from` with this subject (and a Message-ID made from it). Dated long ago, so that no sync fetches
/// its body ahead for reading offline (on a connection of its own, which would make the server's log and its hang-ups
/// depend on timing).
pub(crate) fn mail(from: &str, subject: &str) -> Vec<u8> {
    let id = subject.to_lowercase().replace(' ', "-");
    format!("From: {from}\r\nTo: {ME}\r\nSubject: {subject}\r\nDate: Mon, 1 Jan 2001 10:00:00 +0000\r\nMessage-ID: <{id}@example.test>\r\n\r\n{subject}.\r\n").into_bytes()
}

/// An account on a fresh IMAP server (INBOX, Sent, Drafts, Trash and Junk) offering `caps`, and an SMTP server; the
/// folders are not known to the core yet (a first [`Core::sync_account`] lists them).
pub(crate) async fn kit_with(caps: &[&str]) -> Kit {
    let imap = FakeImap::with_capabilities(caps).await;
    for (path, role, uv) in
        [("Sent", "\\Sent", 2), ("Drafts", "\\Drafts", 3), ("Trash", "\\Trash", 4), ("Junk", "\\Junk", 5)]
    {
        imap.add_folder(path, Some(role), uv);
    }
    let smtp = FakeSmtp::start().await;
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path(), [7; 32]).await.unwrap();
    let pw = core.secrets.seal("pw").unwrap();
    let (ip, sp) = (imap.port, smtp.port);
    core.read(move |c| {
        c.execute(
            "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
               smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
             values ('a', 'Me', ?1, '127.0.0.1', ?2, 'none', 'u', ?4, '127.0.0.1', ?3, 'none', 'u', ?4, 0)",
            params![ME, ip, sp, pw],
        )?;
        c.execute("insert into identities (id, account_id, name, email, is_default, created_at) values ('i', 'a', 'Me', ?1, 1, 0)", [ME])
    })
    .await
    .unwrap();
    Kit { core, imap, smtp, _dir: dir }
}

/// [`kit_with`] the test server's usual capabilities (QRESYNC and CONDSTORE among them).
pub(crate) async fn kit() -> Kit {
    kit_with(crate::mail::fake_imap::CAPABILITIES).await
}

impl Kit {
    /// The id of the mirrored folder at `path`.
    pub async fn folder(&self, path: &str) -> i64 {
        let path = path.to_string();
        self.core
            .read(move |c| {
                c.query_row("select id from folders where account_id = 'a' and path = ?1", [&path], |r| r.get(0))
            })
            .await
            .unwrap()
    }

    /// The mirror of a folder: each message's UID, subject and flags, by UID.
    pub async fn mirror(&self, path: &str) -> Vec<(i64, String, Vec<String>)> {
        let fid = self.folder(path).await;
        self.core
            .read(move |c| {
                c.prepare("select uid, coalesce(subject, ''), flags from messages where folder_id = ?1 order by uid")?
                    .query_map([fid], |r| {
                        Ok((r.get(0)?, r.get(1)?, serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default()))
                    })?
                    .collect()
            })
            .await
            .unwrap()
    }

    /// The mirror of a folder once it holds `count` messages: sending and saving a draft bring the folder in behind the
    /// answer, which takes longer on a busy machine. After ten seconds, whatever is there.
    pub async fn mirror_of(&self, path: &str, count: usize) -> Vec<(i64, String, Vec<String>)> {
        for _ in 0..1000 {
            let mirror = self.mirror(path).await;
            if mirror.len() >= count {
                return mirror;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        self.mirror(path).await
    }

    /// One number from the database.
    pub async fn number(&self, sql: &'static str) -> i64 {
        self.core.read(move |c| c.query_row(sql, [], |r| r.get(0))).await.unwrap()
    }

    /// Runs SQL on the database.
    pub async fn sql(&self, sql: &'static str) {
        self.core.read(move |c| c.execute_batch(sql)).await.unwrap();
    }

    /// Points the account's IMAP at a port nothing listens on (the server can't be reached) or back at the server.
    pub async fn imap_reachable(&self, yes: bool) {
        let port = if yes { self.imap.port } else { dead_port().await };
        self.core.read(move |c| c.execute("update accounts set imap_port = ?1 where id = 'a'", [port])).await.unwrap();
        self.core.imap_forget_all();
    }

    /// Runs a closure on the database.
    pub async fn with<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut rusqlite::Connection) -> rusqlite::Result<R> + Send + 'static,
    ) -> R {
        self.core.read(f).await.unwrap()
    }
}

/// A port on 127.0.0.1 that nothing listens on: connecting is refused at once.
pub(crate) async fn dead_port() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}
