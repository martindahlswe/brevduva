//! IMAP NOTIFY (RFC 5465): one connection that hears about changes in every folder, not only the one it has open.
//! After `NOTIFY SET`, a server sends `* STATUS <folder> (...)` whenever mail arrives in, leaves or changes flags in a
//! folder, and `* LIST ...` when folders are made, renamed or deleted. They come while the connection waits in IDLE.
//!
//! imap-next doesn't know the NOTIFY command, so this runs on the plain line client of [`crate::acl`], like the ACL
//! commands. Nothing is selected: every folder's news comes as STATUS.

use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use crate::acl::{AclSession, words};
use crate::imap::ImapError;
use crate::{Server, utf7};

const WHAT: &str = "mail server";

/// What to ask for, best first: a server that refuses one is asked for the next. All personal folders (the app mirrors
/// every folder, subscribed or not), and folder changes; then without those; then subscribed folders only. Where the
/// server has folders shared with you (other users' and public namespaces), the first two are asked with those
/// namespaces' folders too ([`with_shared`]) before without.
const FILTERS: &[&str] = &[
    "NOTIFY SET (personal (MessageNew MessageExpunge FlagChange MailboxName SubscriptionChange))",
    "NOTIFY SET (personal (MessageNew MessageExpunge FlagChange))",
    "NOTIFY SET (subscribed (MessageNew MessageExpunge FlagChange))",
    "NOTIFY SET (subscribed (MessageNew MessageExpunge))",
];

/// The filters to try in order, given the shared namespaces' prefixes ("Shared/", "Public/").
fn filters(shared: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(extra) = with_shared(shared) {
        out.extend(FILTERS[..2].iter().map(|f| format!("{f} {extra}")));
    }
    out.extend(FILTERS.iter().map(|f| f.to_string()));
    out
}

/// The event group for the folders under the shared namespaces: `(subtree ("Shared" "Public") (...))`.
fn with_shared(prefixes: &[String]) -> Option<String> {
    let names: Vec<String> = prefixes
        .iter()
        .map(|p| p.trim_end_matches(['/', '.']))
        .filter(|p| !p.is_empty())
        // as the server sent them in NAMESPACE: already in modified UTF-7, so only quoted
        .map(|p| format!("\"{}\"", p.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect();
    (!names.is_empty()).then(|| format!("(subtree ({}) (MessageNew MessageExpunge FlagChange))", names.join(" ")))
}

/// The other users' and shared namespaces' prefixes in a NAMESPACE answer
/// (`* NAMESPACE (("" "/")) (("Shared/" "/")) (("Public/" "/"))`; NIL where there are none).
fn shared_prefixes(line: &str) -> Vec<String> {
    let Some(rest) = line.get(12..).filter(|_| line.get(..12).is_some_and(|h| h.eq_ignore_ascii_case("* NAMESPACE ")))
    else {
        return Vec::new();
    };
    let (mut group, mut depth, mut want, mut out) = (0, 0, false, Vec::new());
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '(' => {
                depth += 1;
                want = depth == 2;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    group += 1;
                }
            }
            '"' => {
                let mut w = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => w.extend(chars.next()),
                        '"' => break,
                        c => w.push(c),
                    }
                }
                if depth == 2 && want {
                    want = false;
                    if group >= 1 {
                        out.push(w);
                    }
                }
            }
            'N' | 'n' if depth == 0 => {
                // NIL
                chars.next();
                chars.next();
                group += 1;
            }
            _ => {}
        }
    }
    out
}

/// A change the server announced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Something in this folder (its path, decoded).
    Folder(String),
    /// The folder list: a folder made, renamed, deleted or (un)subscribed.
    Folders,
    /// The server had more changes than it could announce and has stopped announcing (RFC 5465 §5.8,
    /// NOTIFICATIONOVERFLOW): any folder may have changed, and NOTIFY must be set again.
    Overflow,
}

/// What ended a wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waited {
    /// Changes, in the order announced (each folder once).
    Changed(Vec<Change>),
    /// Nothing within the time asked for.
    Quiet,
    /// Asked to stop.
    Stopped,
}

/// A signed-in connection with NOTIFY set.
pub struct Notifier {
    s: AclSession,
    filter: String,
    /// Where it signed in: [`Notifier::refresh`] signs in again.
    server: Server,
}

/// The change a line announces, if any.
pub fn change_of(line: &str) -> Option<Change> {
    let w = words(line);
    if w.first().map(String::as_str) != Some("*") {
        return None;
    }
    match w.get(1).map(|x| x.to_ascii_uppercase()).as_deref() {
        Some("STATUS") => {
            let name = w.get(2)?;
            // Dovecot 2.3 names a folder with letters such as å, ä, ö in its plain UTF-8 here (a literal), not in the
            // modified UTF-7 that LIST uses: that is already the name Brevduva keeps
            Some(Change::Folder(if name.eq_ignore_ascii_case("INBOX") {
                "INBOX".into()
            } else if name.is_ascii() {
                utf7::decode(name)
            } else {
                name.clone()
            }))
        }
        Some("LIST") | Some("LSUB") => Some(Change::Folders),
        Some("OK") | Some("NO") if w.get(2).is_some_and(|c| c.eq_ignore_ascii_case("[NOTIFICATIONOVERFLOW]")) => {
            Some(Change::Overflow)
        }
        _ => None,
    }
}

/// Whether a folder Brevduva keeps as `path` is the one a STATUS announcement named. A name with letters such as å
/// comes in plain UTF-8 there, while a folder the server listed in raw UTF-8 is kept with private marks: compared
/// without them.
pub fn is_announced(path: &str, announced: &str) -> bool {
    path == announced || utf7::display(path) == utf7::display(announced)
}

fn push(changes: &mut Vec<Change>, c: Change) {
    if !changes.contains(&c) {
        changes.push(c);
    }
}

impl Notifier {
    /// Signs in and sets NOTIFY. `Ok(None)` when the server has no NOTIFY, or refuses every way of asking: then the
    /// caller waits in IDLE on single folders instead.
    pub async fn open(server: &Server) -> Result<Option<Notifier>, ImapError> {
        let mut s = AclSession::open(server).await?;
        let caps = s.capabilities().await?;
        let has = |c: &str| caps.iter().any(|x| x == c);
        if !has("NOTIFY") || !has("IDLE") {
            s.logout().await;
            return Ok(None);
        }
        // with CONDSTORE on, a flag change that leaves the unread count as it was is still announced (HIGHESTMODSEQ)
        if has("CONDSTORE") || has("QRESYNC") {
            let _ = s.run(&["ENABLE CONDSTORE"]).await;
        }
        // the folders shared with you are mirrored too: their news asked for where the server has some
        let mut shared = Vec::new();
        if has("NAMESPACE")
            && let Ok(lines) = s.run(&["NAMESPACE"]).await
        {
            for l in lines {
                shared.extend(shared_prefixes(&l.0));
            }
        }
        for filter in filters(&shared) {
            match s.run(&[&filter]).await {
                Ok(_) => return Ok(Some(Notifier { s, filter, server: server.clone() })),
                Err(ImapError::Refused(_)) => continue,
                Err(e) => return Err(e),
            }
        }
        s.logout().await;
        Ok(None)
    }

    /// Sets NOTIFY again, on a new connection: folders made since the last time are watched too. Not on this one:
    /// Dovecot 2.3 takes a second NOTIFY SET on a connection, but from then on tells of new mail only at its own
    /// 30-second check, not at once.
    pub async fn refresh(&mut self) -> Result<(), ImapError> {
        match Notifier::open(&self.server).await? {
            Some(n) => {
                std::mem::replace(self, n).logout().await;
                Ok(())
            }
            None => Err(ImapError::Refused(format!("The {WHAT} no longer announces changes (NOTIFY)."))),
        }
    }

    /// How changes are being asked for (for the status line): "personal" or "subscribed".
    pub fn scope(&self) -> &'static str {
        if self.filter.contains("(personal") { "personal" } else { "subscribed" }
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), ImapError> {
        let io = self.s.io.get_mut();
        io.write_all(bytes).await.map_err(lost)?;
        io.flush().await.map_err(lost)
    }

    /// Waits in IDLE until the server announces a change, `max` passes or `stop` is notified; then ends IDLE (DONE)
    /// and waits for the server's OK, gathering whatever else was announced meanwhile.
    pub async fn wait(&mut self, max: Duration, stop: &tokio::sync::Notify) -> Result<Waited, ImapError> {
        let tag = format!("N{}", self.s.next_tag);
        self.s.next_tag += 1;
        self.write(format!("{tag} IDLE\r\n").as_bytes()).await?;
        let mut changes = Vec::new();
        loop {
            let l = self.s.line().await?;
            if l.0.starts_with('+') {
                break;
            }
            if let Some(rest) = l.0.strip_prefix(&format!("{tag} ")) {
                return Err(ImapError::Refused(format!("The {WHAT} refused to wait for new mail: {rest}")));
            }
            bye(&l.0)?;
            if let Some(c) = change_of(&l.0) {
                push(&mut changes, c);
            }
        }
        let deadline = tokio::time::sleep(max);
        tokio::pin!(deadline);
        let mut stopped = false;
        while changes.is_empty() {
            tokio::select! {
                // only waits for bytes (cancel-safe); the line is read whole below
                r = self.s.io.fill_buf() => {
                    match r {
                        Ok([]) => return Err(ImapError::Lost(format!("The {WHAT} closed the connection."))),
                        Ok(_) => {}
                        Err(e) => return Err(lost(e)),
                    }
                    let l = self.s.line().await?;
                    bye(&l.0)?;
                    if let Some(c) = change_of(&l.0) {
                        push(&mut changes, c);
                    }
                }
                _ = &mut deadline => break,
                _ = stop.notified() => { stopped = true; break; }
            }
        }
        self.write(b"DONE\r\n").await?;
        loop {
            let l = self.s.line().await?;
            if let Some(rest) = l.0.strip_prefix(&format!("{tag} ")) {
                if !rest.to_ascii_uppercase().starts_with("OK") {
                    return Err(ImapError::Refused(format!("The {WHAT} refused to wait for new mail: {rest}")));
                }
                break;
            }
            bye(&l.0)?;
            if let Some(c) = change_of(&l.0) {
                push(&mut changes, c);
            }
        }
        Ok(if !changes.is_empty() {
            Waited::Changed(changes)
        } else if stopped {
            Waited::Stopped
        } else {
            Waited::Quiet
        })
    }

    pub async fn logout(self) {
        self.s.logout().await;
    }
}

fn bye(line: &str) -> Result<(), ImapError> {
    if line.to_ascii_uppercase().starts_with("* BYE") {
        return Err(ImapError::Lost(format!("The {WHAT} closed the connection.")));
    }
    Ok(())
}

fn lost(e: std::io::Error) -> ImapError {
    ImapError::Lost(format!("The connection to the {WHAT} was lost ({e})."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scripted::{scripted, server};

    #[test]
    fn announcements_recorded_from_dovecot() {
        // as Dovecot 2.3 sent them after NOTIFY SET (personal ...) while in IDLE
        assert_eq!(
            change_of("* STATUS Archive (MESSAGES 1 UIDNEXT 2 UNSEEN 1 HIGHESTMODSEQ 2)"),
            Some(Change::Folder("Archive".into()))
        );
        assert_eq!(change_of("* STATUS Archive (UNSEEN 0 HIGHESTMODSEQ 3)"), Some(Change::Folder("Archive".into())));
        assert_eq!(
            change_of("* STATUS INBOX (MESSAGES 1 UIDNEXT 4 UNSEEN 1 HIGHESTMODSEQ 8)"),
            Some(Change::Folder("INBOX".into()))
        );
        assert_eq!(change_of("* STATUS inbox (MESSAGES 1)"), Some(Change::Folder("INBOX".into())));
        assert_eq!(
            change_of("* STATUS \"Lists/Rust users\" (MESSAGES 3)"),
            Some(Change::Folder("Lists/Rust users".into()))
        );
        assert_eq!(
            change_of("* STATUS Kvitton/R&AOQ-kningar (MESSAGES 3)"),
            Some(Change::Folder("Kvitton/Räkningar".into()))
        );
        // Dovecot 2.3 sends a name with å, ä, ö as a literal in plain UTF-8 (`* STATUS {19}`), which the line client
        // puts in the line: it is the folder's name as kept, not decoded again
        assert_eq!(
            change_of("* STATUS \"INBOX.Kunder åäö\" (MESSAGES 1 UIDNEXT 2 UNSEEN 1)"),
            Some(Change::Folder("INBOX.Kunder åäö".into()))
        );
        assert_eq!(change_of("* LIST () \"/\" NewFolder"), Some(Change::Folders));
        assert_eq!(change_of("* OK Still here"), None);
        // the server had too many changes to announce and stopped (RFC 5465 §5.8)
        assert_eq!(change_of("* OK [NOTIFICATIONOVERFLOW] Too many events"), Some(Change::Overflow));
        assert_eq!(change_of("* OK [notificationoverflow]"), Some(Change::Overflow));
        // a name some other program wrote oddly stays as the server sent it, for the folder to be found
        assert_eq!(
            change_of("* STATUS Foo&bar (MESSAGES 1)").map(|c| match c {
                Change::Folder(p) => utf7::encode(&p),
                _ => String::new(),
            }),
            Some("Foo&bar".into())
        );
        assert_eq!(change_of("* 3 EXISTS"), None);
        // a folder listed in raw UTF-8 is kept with marks; its STATUS name in plain UTF-8 still finds it
        let Some(Change::Folder(raw)) = change_of("* STATUS \"R\u{e4}kningar\" (MESSAGES 1)") else { panic!() };
        assert!(is_announced(&utf7::decode("R\u{e4}kningar"), &raw));
        assert!(is_announced(&utf7::decode("R&AOQ-kningar"), &raw));
        assert!(!is_announced(&utf7::decode("Rakningar"), &raw));
        assert_eq!(change_of("+ idling"), None);
    }

    #[test]
    fn shared_namespaces_are_asked_for_too() {
        let ns = shared_prefixes(r#"* NAMESPACE (("" "/")) (("Shared/" "/")) (("Public/" "/"))"#);
        assert_eq!(ns, vec!["Shared/", "Public/"]);
        assert_eq!(shared_prefixes(r#"* NAMESPACE (("" "/")) NIL (("Public." "."))"#), vec!["Public."]);
        assert_eq!(shared_prefixes(r#"* NAMESPACE (("INBOX." ".")) NIL NIL"#), Vec::<String>::new());
        let f = filters(&ns);
        assert_eq!(f.len(), 6);
        assert_eq!(
            f[0],
            "NOTIFY SET (personal (MessageNew MessageExpunge FlagChange MailboxName SubscriptionChange)) (subtree (\"Shared\" \"Public\") (MessageNew MessageExpunge FlagChange))"
        );
        assert_eq!(filters(&[]), FILTERS.to_vec());
        // a prefix with non-ASCII letters is sent as the server wrote it, not encoded a second time
        let ns = shared_prefixes(r#"* NAMESPACE (("" "/")) NIL (("Delade mappar &AOQ-/" "/"))"#);
        assert_eq!(ns, vec!["Delade mappar &AOQ-/"]);
        assert!(
            filters(&ns)[0].ends_with(r#"(subtree ("Delade mappar &AOQ-") (MessageNew MessageExpunge FlagChange))"#),
            "{}",
            filters(&ns)[0]
        );
    }

    /// After an overflow the wait reports it, so every folder is caught up and NOTIFY set again: on a new connection
    /// (Dovecot 2.3 announces late after a second NOTIFY SET on one), the old one signed out.
    #[tokio::test]
    async fn an_overflow_is_reported_and_notify_set_on_a_new_connection() {
        let first = vec![
            ("LOGIN", vec!["{tag} OK in"]),
            ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1 IDLE NOTIFY", "{tag} OK done"]),
            ("NOTIFY SET (personal (MessageNew MessageExpunge FlagChange MailboxName", vec!["{tag} OK set"]),
            ("IDLE", vec!["+ idling", "* STATUS Archive (MESSAGES 2)", "* OK [NOTIFICATIONOVERFLOW] Too many events"]),
            ("DONE", vec!["{tag} OK Idle completed"]),
            ("LOGOUT", vec!["* BYE", "{tag} OK"]),
        ];
        let second = vec![
            ("LOGIN", vec!["{tag} OK in"]),
            ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1 IDLE NOTIFY", "{tag} OK done"]),
            ("NOTIFY SET (personal (MessageNew MessageExpunge FlagChange MailboxName", vec!["{tag} OK set"]),
            ("IDLE", vec!["+ idling", "* STATUS Projects (MESSAGES 1)"]),
            ("DONE", vec!["{tag} OK Idle completed"]),
        ];
        let port = crate::scripted::scripted_each("* OK [CAPABILITY IMAP4rev1] ready", vec![first, second]).await;
        let mut n = Notifier::open(&server(port)).await.unwrap().expect("NOTIFY");
        let stop = tokio::sync::Notify::new();
        let w = n.wait(Duration::from_secs(5), &stop).await.unwrap();
        assert!(matches!(&w, Waited::Changed(c) if c.contains(&Change::Overflow)), "{w:?}");
        n.refresh().await.unwrap();
        let w = n.wait(Duration::from_secs(5), &stop).await.unwrap();
        assert_eq!(w, Waited::Changed(vec![Change::Folder("Projects".into())]));
    }

    /// The test stack's Dovecot: NOTIFY with the shared namespaces is accepted.
    #[tokio::test]
    #[ignore = "needs the test stack's Dovecot"]
    async fn dovecot_takes_the_shared_namespaces() {
        let server = Server {
            host: "127.0.0.1".into(),
            port: 11143,
            security: crate::Security::None,
            username: "u47@example.test".into(),
            password: "test".into(),
        };
        let n = Notifier::open(&server).await.unwrap().expect("NOTIFY");
        assert!(n.filter.contains("(subtree (\"Shared\" \"Public\")"), "{}", n.filter);
        n.logout().await;
    }

    #[tokio::test]
    async fn falls_back_to_a_narrower_filter_then_hears_changes() {
        let port = scripted(vec![
            ("LOGIN", vec!["{tag} OK in"]),
            ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1 IDLE NOTIFY CONDSTORE", "{tag} OK done"]),
            ("ENABLE CONDSTORE", vec!["* ENABLED CONDSTORE", "{tag} OK"]),
            ("NOTIFY SET (personal (MessageNew MessageExpunge FlagChange MailboxName", vec!["{tag} BAD no"]),
            ("NOTIFY SET (personal (MessageNew MessageExpunge FlagChange))", vec!["{tag} OK set"]),
            ("IDLE", vec!["+ idling", "* STATUS Archive (MESSAGES 1 UIDNEXT 2)"]),
            ("DONE", vec!["* STATUS INBOX (UNSEEN 0)", "* STATUS Archive (UNSEEN 0)", "{tag} OK Idle completed"]),
            ("IDLE", vec!["+ idling"]),
            ("DONE", vec!["{tag} OK Idle completed"]),
        ])
        .await;
        let mut n = Notifier::open(&server(port)).await.unwrap().expect("NOTIFY");
        assert_eq!(n.scope(), "personal");
        let stop = tokio::sync::Notify::new();
        let w = n.wait(Duration::from_secs(5), &stop).await.unwrap();
        assert_eq!(w, Waited::Changed(vec![Change::Folder("Archive".into()), Change::Folder("INBOX".into())]));
        let w = n.wait(Duration::from_millis(50), &stop).await.unwrap();
        assert_eq!(w, Waited::Quiet);
    }

    #[tokio::test]
    async fn no_notify_means_none() {
        let port = scripted(vec![
            ("LOGIN", vec!["{tag} OK in"]),
            ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1 IDLE", "{tag} OK done"]),
            ("LOGOUT", vec!["* BYE", "{tag} OK"]),
        ])
        .await;
        assert!(Notifier::open(&server(port)).await.unwrap().is_none());
    }
}

/// Against the test stack's Dovecot (127.0.0.1:11143), through a relay that records what the app sends: the main
/// connection signs in with AUTHENTICATE PLAIN in one go (SASL-IR) and says who it is (ID); the NOTIFY connection
/// signs in the same way and hears of a message added to the Inbox.
#[cfg(test)]
mod live {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    /// A relay to Dovecot on a free port; every line the client sends is kept (passwords included: test ones).
    async fn relay() -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                let log = log.clone();
                tokio::spawn(async move {
                    let server = tokio::net::TcpStream::connect("127.0.0.1:11143").await.unwrap();
                    let (cr, mut cw) = client.into_split();
                    let (mut sr, mut sw) = server.into_split();
                    tokio::spawn(async move {
                        let mut buf = [0u8; 8192];
                        while let Ok(n) = sr.read(&mut buf).await {
                            if n == 0 || cw.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    });
                    let mut cr = BufReader::new(cr);
                    let mut line = Vec::new();
                    while cr.read_until(b'\n', &mut line).await.unwrap_or(0) > 0 {
                        log.lock().unwrap().push(String::from_utf8_lossy(&line).trim_end().to_string());
                        if sw.write_all(&line).await.is_err() {
                            break;
                        }
                        line.clear();
                    }
                });
            }
        });
        (port, sent)
    }

    #[tokio::test]
    #[ignore = "needs the test stack's Dovecot"]
    async fn plain_sign_in_id_and_notify_against_dovecot() {
        let (port, sent) = relay().await;
        let user = "u52@example.test";
        let server = Server {
            host: "127.0.0.1".into(),
            port,
            security: crate::Security::None,
            username: user.into(),
            password: "test".into(),
        };
        let s = crate::imap::Session::open(&server).await.expect("signed in");
        s.logout().await;
        {
            let sent = sent.lock().unwrap();
            println!(
                "main connection sent: {:?}",
                sent.iter()
                    .map(|l| if l.contains("AUTHENTICATE") { "AUTHENTICATE PLAIN <credentials>" } else { l.as_str() })
                    .collect::<Vec<_>>()
            );
            assert!(sent.iter().any(|l| l.contains(" AUTHENTICATE PLAIN ")), "{sent:?}");
            assert!(!sent.iter().any(|l| l.contains(" LOGIN ")), "{sent:?}");
            let id = format!(" ID (\"name\" \"Brevduva\" \"version\" \"{}\")", crate::imap::app_version());
            assert!(sent.iter().any(|l| l.ends_with(&id)), "{sent:?}");
        }
        sent.lock().unwrap().clear();

        let mut n = Notifier::open(&server).await.unwrap().expect("NOTIFY");
        assert!(sent.lock().unwrap().iter().any(|l| l.contains(" AUTHENTICATE PLAIN ")));
        println!("NOTIFY set with: {}", n.filter);
        let stop = tokio::sync::Notify::new();
        let add = || async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let mut a = crate::imap::Session::open(&server).await.unwrap();
            let msg = b"From: a@example.test\r\nTo: u52@example.test\r\nSubject: notify check\r\nMessage-ID: <notify-check@example.test>\r\n\r\nhello\r\n";
            a.append("INBOX", &[], msg).await.unwrap();
            a.logout().await;
        };
        let (w, ()) = tokio::join!(n.wait(Duration::from_secs(10), &stop), add());
        let w = w.unwrap();
        println!("heard: {w:?}");
        assert!(matches!(&w, Waited::Changed(c) if c.contains(&Change::Folder("INBOX".into()))), "{w:?}");
        // NOTIFY set again (as after a folder is made): the next message is still heard at once, not at Dovecot's
        // 30-second check
        n.refresh().await.unwrap();
        let (w, ()) = tokio::join!(n.wait(Duration::from_secs(5), &stop), add());
        assert!(matches!(&w.unwrap(), Waited::Changed(c) if c.contains(&Change::Folder("INBOX".into()))));
        n.logout().await;
    }
}
