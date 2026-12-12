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
        .map(|p| format!("\"{}\"", utf7::encode(p).replace('\\', "\\\\").replace('"', "\\\"")))
        .collect();
    (!names.is_empty()).then(|| format!("(subtree ({}) (MessageNew MessageExpunge FlagChange))", names.join(" ")))
}

/// The other users' and shared namespaces' prefixes in a NAMESPACE answer
/// (`* NAMESPACE (("" "/")) (("Shared/" "/")) (("Public/" "/"))`; NIL where there are none).
fn shared_prefixes(line: &str) -> Vec<String> {
    let Some(rest) = line.get(12..).filter(|_| line.get(..12).is_some_and(|h| h.eq_ignore_ascii_case("* NAMESPACE "))) else { return Vec::new() };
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
            Some(Change::Folder(if name.eq_ignore_ascii_case("INBOX") { "INBOX".into() } else { utf7::decode(name) }))
        }
        Some("LIST") | Some("LSUB") => Some(Change::Folders),
        _ => None,
    }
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
        let caps: Vec<String> = s
            .run(&["CAPABILITY"])
            .await?
            .iter()
            .filter(|l| l.0.to_ascii_uppercase().starts_with("* CAPABILITY "))
            .flat_map(|l| l.0.split_whitespace().skip(2).map(str::to_ascii_uppercase).collect::<Vec<_>>())
            .collect();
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
                Ok(_) => return Ok(Some(Notifier { s, filter })),
                Err(ImapError::Refused(_)) => continue,
                Err(e) => return Err(e),
            }
        }
        s.logout().await;
        Ok(None)
    }

    /// Sets NOTIFY again: folders made since the last time are watched too.
    pub async fn refresh(&mut self) -> Result<(), ImapError> {
        self.s.run(&[&self.filter]).await.map(|_| ())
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
        assert_eq!(change_of("* STATUS Archive (MESSAGES 1 UIDNEXT 2 UNSEEN 1 HIGHESTMODSEQ 2)"), Some(Change::Folder("Archive".into())));
        assert_eq!(change_of("* STATUS Archive (UNSEEN 0 HIGHESTMODSEQ 3)"), Some(Change::Folder("Archive".into())));
        assert_eq!(change_of("* STATUS INBOX (MESSAGES 1 UIDNEXT 4 UNSEEN 1 HIGHESTMODSEQ 8)"), Some(Change::Folder("INBOX".into())));
        assert_eq!(change_of("* STATUS inbox (MESSAGES 1)"), Some(Change::Folder("INBOX".into())));
        assert_eq!(change_of("* STATUS \"Lists/Rust users\" (MESSAGES 3)"), Some(Change::Folder("Lists/Rust users".into())));
        assert_eq!(change_of("* STATUS Kvitton/R&AOQ-kningar (MESSAGES 3)"), Some(Change::Folder("Kvitton/Räkningar".into())));
        assert_eq!(change_of("* LIST () \"/\" NewFolder"), Some(Change::Folders));
        assert_eq!(change_of("* OK Still here"), None);
        assert_eq!(change_of("* 3 EXISTS"), None);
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
    }

    /// The test stack's Dovecot: NOTIFY with the shared namespaces is accepted.
    #[tokio::test]
    #[ignore = "needs the test stack's Dovecot"]
    async fn dovecot_takes_the_shared_namespaces() {
        let server = Server { host: "127.0.0.1".into(), port: 11143, security: crate::Security::None, username: "u47@example.test".into(), password: "test".into() };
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
