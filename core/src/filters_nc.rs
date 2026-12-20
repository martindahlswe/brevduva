//! Filters through Nextcloud Mail, for a network that doesn't let the app reach the mail server's ManageSieve port but
//! lets Nextcloud do it. Nextcloud Mail reads and writes the mailbox's *active* Sieve script for its own web pages
//! (`/index.php/apps/mail/api/sieve/active/{id}`); the app uses those pages with its Nextcloud connection.
//!
//! These are Nextcloud Mail's internal routes, not a published API: every answer is checked, and anything unexpected is
//! said in words rather than guessed at. They accept the app password with `OCS-APIRequest: true` (that header passes
//! Nextcloud's CSRF check).
//!
//! The active script is shared with Nextcloud Mail: its own filters and out-of-office reply sit in sections between
//! `### Nextcloud Mail: … ###` lines, and it keeps any other text as it is. The app's filters are that other text; its
//! writes keep Nextcloud Mail's sections exactly where they are.

use std::time::Duration;

use serde_json::{Value, json};

use crate::cloud::NO_NEXTCLOUD_FOR_ACCOUNT;
use crate::nextcloud::link::{self, Answer, Ask, Link};
use crate::sieve::managesieve::SieveError;
use crate::sieve::script::SCRIPT_NAME;
use crate::store::rusqlite::OptionalExtension;
use crate::{Core, Error, Refusal};

/// The start of the lines that open and close Nextcloud Mail's sections.
const MARK: &str = "### Nextcloud Mail:";
/// In the app's part of a shared script: the filters are kept but switched off (there is no "no active script" through
/// Nextcloud Mail).
pub(crate) const OFF: &str = "# ncmail:off";
/// How long a call to Nextcloud may take: it connects to the Sieve service itself, with a 5 s timeout of its own.
const WAIT: Duration = Duration::from_secs(20);

/// How the app reaches an account's filters: "auto" (directly, through Nextcloud when that fails), "direct" or
/// "nextcloud".
pub(crate) fn route_key(account_id: &str) -> String {
    format!("sieve-route:{account_id}")
}
/// The Nextcloud Mail account that is this account, once found.
pub(crate) fn nc_account_key(account_id: &str) -> String {
    format!("sieve-nc:{account_id}")
}

/// An account's filters in Nextcloud Mail.
#[derive(Debug, Clone)]
pub(crate) struct NcSieve {
    pub link: Link,
    pub id: i64,
}

/// What Nextcloud can do for an account's filters.
#[derive(Debug, Clone)]
pub(crate) enum NcFound {
    Ready(NcSieve),
    /// No Nextcloud connection.
    NotConnected,
    /// The mail account is set to use no Nextcloud (Settings > the account > Account and servers): no fallback.
    NoneChosen,
    /// The account's Nextcloud no longer takes the app's sign-in (it was signed out there, or the app password removed).
    Revoked,
    /// The Nextcloud has no Mail app (or one too old for this).
    NoMailApp,
    /// Nextcloud Mail doesn't have this account.
    NoAccount,
    /// Nextcloud Mail has it, but Sieve is switched off for it there (`provisioned`: the admin sets it).
    SieveOff {
        nc: NcSieve,
        provisioned: bool,
    },
    /// Nextcloud didn't answer, or answered something unexpected.
    Failed(String),
}

impl NcFound {
    pub(crate) fn state(&self) -> &'static str {
        match self {
            NcFound::Ready(_) => "ok",
            NcFound::NotConnected => "not-connected",
            NcFound::NoneChosen => "none-chosen",
            NcFound::Revoked => "revoked",
            NcFound::NoMailApp => "no-mail-app",
            NcFound::NoAccount => "no-account",
            NcFound::SieveOff { .. } => "sieve-off",
            NcFound::Failed(_) => "failed",
        }
    }
}

fn app_url(l: &Link, path: &str) -> String {
    format!("{}/index.php/apps/mail{path}", l.base)
}

/// Nextcloud Mail's own words for a refusal (`{"message"}` or `{"data": {"message"}}`), if any.
fn said(a: &Answer) -> Option<String> {
    let j = a.json()?;
    [&j["message"], &j["data"]["message"]]
        .iter()
        .find_map(|m| m.as_str().map(str::trim).filter(|m| !m.is_empty()).map(str::to_string))
}

async fn call(l: &Link, method: &str, path: &str, body: Option<&Value>) -> Result<Answer, Error> {
    let mut ask =
        Ask { timeout: WAIT, ..Ask::new(method) }.header("OCS-APIRequest", "true").header("accept", "application/json");
    if let Some(b) = body {
        ask = ask.header("content-type", "application/json").body(b.to_string());
    }
    link::fetch(l, &app_url(l, path), ask).await.map_err(|e| {
        if e.revoked {
            Error::Refused(Refusal::Forbidden, REVOKED.into())
        } else if e.status == 400 {
            Error::Refused(Refusal::BadInput, e.message)
        } else {
            Error::Refused(Refusal::Unavailable, format!("Could not reach Nextcloud: {}", e.message))
        }
    })
}

fn unexpected(a: &Answer) -> Error {
    let why = said(a).map(|m| format!(" ({m})")).unwrap_or_default();
    Error::Refused(Refusal::Unavailable, format!("Nextcloud Mail answered {}{why}.", a.status))
}

/// The Nextcloud Mail account that is ours: the same address or IMAP user name; where several are, the one on the same
/// IMAP server too. (Nextcloud may reach the mail server by another name from inside the network, so the server alone
/// doesn't decide.)
pub(crate) fn pick_account(list: &[Value], email: &str, imap_user: &str, imap_host: &str) -> Option<Value> {
    let same = |v: &Value, k: &str, x: &str| {
        v[k].as_str().is_some_and(|s| !x.is_empty() && s.trim().eq_ignore_ascii_case(x.trim()))
    };
    let both: Vec<&Value> =
        list.iter().filter(|v| same(v, "emailAddress", email) && same(v, "imapUser", imap_user)).collect();
    let either: Vec<&Value> =
        list.iter().filter(|v| same(v, "emailAddress", email) || same(v, "imapUser", imap_user)).collect();
    for set in [both, either] {
        match set.as_slice() {
            [] => continue,
            [one] => return Some((*one).clone()),
            many => {
                let on_host: Vec<&&Value> = many.iter().filter(|v| same(v, "imapHost", imap_host)).collect();
                return (on_host.len() == 1).then(|| (**on_host[0]).clone());
            }
        }
    }
    None
}

/// The app's part of a shared script, and Nextcloud Mail's sections around it.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Parts {
    /// Nextcloud Mail's sections before the app's part (its `require` lines).
    pub head: String,
    /// Everything outside Nextcloud Mail's sections.
    pub own: String,
    /// Nextcloud Mail's sections after the app's part (its filters and out-of-office reply).
    pub tail: String,
}

/// Splits a script at Nextcloud Mail's section lines. A section runs from a `### Nextcloud Mail: … ###` line to the
/// next line that is the same; one left open runs to the end (kept, never dropped).
pub(crate) fn split(script: &str) -> Parts {
    let mut p = Parts::default();
    let mut open: Option<String> = None;
    let mut seen_own = false;
    let mut section = String::new();
    for line in script.split_inclusive('\n') {
        let key = line.trim_end();
        match &open {
            Some(m) => {
                section.push_str(line);
                if key == m {
                    open = None;
                    let to = if seen_own { &mut p.tail } else { &mut p.head };
                    push_line(to, &section);
                    section.clear();
                }
            }
            None if key.starts_with(MARK) => {
                open = Some(key.to_string());
                section.push_str(line);
            }
            None => {
                if !key.is_empty() {
                    seen_own = true;
                }
                if seen_own {
                    p.own.push_str(line);
                }
            }
        }
    }
    if !section.is_empty() {
        let to = if seen_own { &mut p.tail } else { &mut p.head };
        push_line(to, &section);
    }
    p.own = p.own.trim_end().to_string();
    p
}

/// Adds a block of lines, starting it on a line of its own.
fn push_line(to: &mut String, block: &str) {
    if !to.is_empty() && !to.ends_with('\n') {
        to.push_str("\r\n");
    }
    to.push_str(block);
}

/// The script with `own` in place of the app's part, Nextcloud Mail's sections as they were.
pub(crate) fn join(p: &Parts, own: &str) -> String {
    let mut out = String::new();
    push_line(&mut out, &p.head);
    let own = own.trim_end();
    if !own.is_empty() {
        push_line(&mut out, own);
        out.push_str("\r\n");
    }
    push_line(&mut out, &p.tail);
    let out = out.trim_end().to_string();
    if out.is_empty() { out } else { out + "\r\n" }
}

/// Whether the app's part holds its filters (written here or by NCMail).
pub(crate) fn has_ours(own: &str) -> bool {
    own.lines().any(|l| l.starts_with("# ncmail:config:"))
}

/// Whether the app's filters are switched off in that part.
pub(crate) fn is_off(own: &str) -> bool {
    own.lines().any(|l| l.trim_end() == OFF)
}

/// The app's part with the filters kept but switched off: its comments only (the saved settings), no Sieve commands.
pub(crate) fn switched_off(built: &str) -> String {
    let mut lines: Vec<&str> = built.lines().take_while(|l| l.starts_with('#')).collect();
    lines.push(OFF);
    lines.join("\r\n")
}

/// What Nextcloud Mail has of its own in the script: how many filters, and whether its out-of-office reply is on.
pub(crate) fn nc_own(p: &Parts) -> (usize, bool) {
    let mut filters = 0;
    let mut vacation = false;
    for l in p.head.lines().chain(p.tail.lines()) {
        if let Some(j) = l.strip_prefix("# FILTER: ") {
            filters +=
                serde_json::from_str::<Value>(j.trim()).ok().and_then(|v| v.as_array().map(Vec::len)).unwrap_or(0);
        } else if let Some(j) = l.strip_prefix("# DATA: ") {
            vacation |= serde_json::from_str::<Value>(j.trim()).ok().is_some_and(|v| v["enabled"] == true);
        }
    }
    (filters, vacation)
}

/// A short fingerprint of a script, to tell whether it changed since it was read.
pub(crate) fn version(script: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    script.replace("\r\n", "\n").trim_end().hash(&mut h);
    format!("{:016x}", h.finish())
}

impl NcSieve {
    /// The active script's name and text ("" when no script is active).
    pub(crate) async fn active(&self) -> Result<(String, String), Error> {
        let a = call(&self.link, "GET", &format!("/api/sieve/active/{}", self.id), None).await?;
        if !a.ok() {
            return Err(unexpected(&a));
        }
        let j = a.json().filter(|j| j.get("script").is_some()).ok_or_else(|| unexpected(&a))?;
        Ok((
            j["scriptName"].as_str().unwrap_or_default().to_string(),
            j["script"].as_str().unwrap_or_default().to_string(),
        ))
    }

    /// Saves the active script (Nextcloud Mail makes and switches on one called "nextcloud" when none is active). The
    /// mail server checks it: its refusal is passed on as the user's mistake.
    pub(crate) async fn put(&self, script: &str) -> Result<(), Error> {
        let a = call(&self.link, "PUT", &format!("/api/sieve/active/{}", self.id), Some(&json!({ "script": script })))
            .await?;
        match a.status {
            200..=299 => Ok(()),
            422 => Err(Error::Refused(
                Refusal::BadInput,
                said(&a).unwrap_or_else(|| "The mail server did not accept the filters.".into()),
            )),
            _ => Err(unexpected(&a)),
        }
    }
}

fn sieve_err(e: Error) -> SieveError {
    match e {
        Error::Refused(Refusal::BadInput, m) => SieveError { status: 400, message: m },
        Error::Refused(Refusal::Conflict, m) => SieveError { status: 409, message: m },
        other => SieveError { status: 502, message: other.to_string() },
    }
}

/// The active script through Nextcloud Mail, as ManageSieve would show the app's own script in it: "ncmail" (active
/// unless switched off) when the app's part holds its filters, and the script's own name when other text is there.
/// Each change is saved at once, and only if nobody changed the script since it was read.
pub(crate) struct NcSession {
    nc: NcSieve,
    name: String,
    script: String,
    parts: Parts,
    /// The app's script as last given to `put`, for `set_active`.
    pending: Option<String>,
}

impl NcSession {
    /// Reads the script; with `expect`, only when it is still the one the person saw (else a 409).
    pub(crate) async fn open(nc: NcSieve, expect: Option<&str>) -> Result<NcSession, SieveError> {
        let (name, script) = nc.active().await.map_err(sieve_err)?;
        if expect.is_some_and(|v| v != version(&script)) {
            return Err(SieveError { status: 409, message: CHANGED.into() });
        }
        let parts = split(&script);
        Ok(NcSession { nc, name, script, parts, pending: None })
    }

    pub(crate) fn version(&self) -> String {
        version(&self.script)
    }
    pub(crate) fn nc_own(&self) -> (usize, bool) {
        nc_own(&self.parts)
    }
    fn ours(&self) -> bool {
        has_ours(&self.parts.own)
    }

    pub(crate) fn list(&self) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        if self.ours() {
            out.push((SCRIPT_NAME.to_string(), !is_off(&self.parts.own)));
        } else if !self.parts.own.trim().is_empty() {
            out.push((if self.name.is_empty() { "nextcloud".to_string() } else { self.name.clone() }, true));
        }
        out
    }

    pub(crate) fn get(&self, name: &str) -> Option<String> {
        (name == SCRIPT_NAME && self.ours()).then(|| self.parts.own.clone())
    }

    async fn write(&mut self, own: &str) -> Result<(), SieveError> {
        let (_, now) = self.nc.active().await.map_err(sieve_err)?;
        if version(&now) != version(&self.script) {
            return Err(SieveError { status: 409, message: CHANGED.into() });
        }
        let next = join(&self.parts, own);
        self.nc.put(&next).await.map_err(sieve_err)?;
        self.parts = split(&next);
        self.script = next;
        Ok(())
    }

    /// Saves the app's script: at once where it is already in the shared script (switched off stays off), otherwise
    /// with `set_active` (putting it there replaces what else is there).
    pub(crate) async fn put(&mut self, name: &str, text: &str) -> Result<Option<String>, SieveError> {
        if name != SCRIPT_NAME {
            return Err(SieveError {
                status: 400,
                message: "Only the app's own filters can be saved through Nextcloud.".into(),
            });
        }
        self.pending = Some(text.to_string());
        if self.ours() {
            let own = if is_off(&self.parts.own) { switched_off(text) } else { text.to_string() };
            self.write(&own).await?;
        }
        Ok(None)
    }

    /// "ncmail": the app's filters run; "": they are kept but switched off.
    pub(crate) async fn set_active(&mut self, name: &str) -> Result<(), SieveError> {
        if name.is_empty() {
            if self.ours() && !is_off(&self.parts.own) {
                let own = switched_off(&self.parts.own);
                return self.write(&own).await;
            }
            return Ok(());
        }
        let text = match self.pending.clone() {
            Some(t) => t,
            None if self.ours() && !is_off(&self.parts.own) => return Ok(()),
            None => return Err(SieveError { status: 400, message: "Save the filters to switch them on.".into() }),
        };
        if self.parts.own.trim_end() == text.trim_end() {
            return Ok(());
        }
        self.write(&text).await
    }
}

const CHANGED: &str = "Your filters were changed in Nextcloud Mail after you opened them here.";
/// When the account's Nextcloud refuses the app password.
pub(crate) const REVOKED: &str =
    "Your Nextcloud no longer accepts Brevduva's sign-in. Sign in to it again under Settings > Nextcloud.";

impl Core {
    /// What Nextcloud can do for this account's filters: the Nextcloud this mail account uses (its own, or the main one;
    /// none when it is set to none). The Nextcloud Mail account found is remembered.
    pub(crate) async fn nc_sieve(&self, account_id: &str) -> NcFound {
        let link = match self.conn_for_account(account_id).await {
            Ok(Some(c)) => c.link,
            Ok(None) => {
                return match self.account_nc(account_id).await {
                    Ok(Some(n)) if n == NO_NEXTCLOUD_FOR_ACCOUNT => NcFound::NoneChosen,
                    _ => NcFound::NotConnected,
                };
            }
            Err(e) => return NcFound::Failed(e.to_string()),
        };
        let a = match call(&link, "GET", "/api/accounts", None).await {
            Ok(a) => a,
            Err(Error::Refused(Refusal::Forbidden, m)) if m == REVOKED => return NcFound::Revoked,
            Err(e) => return NcFound::Failed(e.to_string()),
        };
        if a.status == 404 {
            return NcFound::NoMailApp;
        }
        let Some(list) = a.json().and_then(|j| j.as_array().cloned()).filter(|_| a.ok()) else {
            return NcFound::Failed(unexpected(&a).to_string());
        };
        let (imap, _) = match self.account_servers(account_id).await {
            Ok(s) => s,
            Err(e) => return NcFound::Failed(e.to_string()),
        };
        let a2 = account_id.to_string();
        let email: String = self
            .read(move |c| c.query_row("select email from accounts where id = ?1", [&a2], |r| r.get(0)).optional())
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        let Some(found) = pick_account(&list, &email, &imap.username, &imap.host) else { return NcFound::NoAccount };
        let Some(id) = found["id"].as_i64() else {
            return NcFound::Failed("Nextcloud Mail listed an account without an id.".into());
        };
        let (key, value) = (nc_account_key(account_id), id.to_string());
        let _ = self.read(move |c| c.execute("insert into settings (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value", [key, value])).await;
        let nc = NcSieve { link, id };
        if found["sieveEnabled"] == true {
            NcFound::Ready(nc)
        } else {
            NcFound::SieveOff { nc, provisioned: !found["provisioningId"].is_null() }
        }
    }

    /// `POST /api/accounts/:id/sieve/nextcloud`: switches Sieve on for this account in Nextcloud Mail, on the server and
    /// with the login Nextcloud Mail already has for it. The app's own mail password is never sent to Nextcloud.
    pub async fn enable_nc_sieve(&self, account_id: &str) -> Result<Value, Error> {
        let nc = match self.nc_sieve(account_id).await {
            NcFound::Ready(_) => return Ok(json!({ "ok": true })),
            NcFound::SieveOff { provisioned: true, .. } => {
                return Err(Error::Refused(
                    Refusal::Forbidden,
                    "Your Nextcloud's administrator sets up filters for this account. Ask them to switch Sieve on."
                        .into(),
                ));
            }
            NcFound::SieveOff { nc, .. } => nc,
            NcFound::Failed(m) => return Err(Error::Refused(Refusal::Unavailable, m)),
            NcFound::Revoked => return Err(Error::Refused(Refusal::Forbidden, REVOKED.into())),
            NcFound::NotConnected | NcFound::NoneChosen => {
                return Err(Error::Refused(Refusal::BadInput, "This mail account uses no Nextcloud.".into()));
            }
            _ => return Err(Error::Refused(Refusal::BadInput, "Nextcloud Mail doesn't have this account.".into())),
        };
        let a = call(&nc.link, "GET", "/api/accounts", None).await?;
        let list = a.json().and_then(|j| j.as_array().cloned()).unwrap_or_default();
        let Some(mine) = list.iter().find(|v| v["id"].as_i64() == Some(nc.id)) else { return Err(unexpected(&a)) };
        // the server Nextcloud Mail reads mail from (by the name it knows it by), the usual Sieve port, and its own
        // login; the connection is secured as its mail connection is
        let ssl = match mine["imapSslMode"].as_str() {
            Some("ssl") | Some("tls") | Some("starttls") => "tls",
            _ => "none",
        };
        let body = json!({
            "sieveEnabled": true, "sieveHost": mine["imapHost"].as_str().unwrap_or_default(), "sievePort": 4190,
            "sieveUser": "", "sievePassword": "", "sieveSslMode": ssl,
        });
        let r = call(&nc.link, "PUT", &format!("/api/sieve/account/{}", nc.id), Some(&body)).await?;
        if !r.ok() {
            // Nextcloud Mail says only "Server error" when its test connection fails (no answer, or the login refused)
            return Err(Error::Refused(
                Refusal::Unavailable,
                match said(&r).filter(|m| m != "Server error") {
                    Some(why) => format!("Nextcloud Mail could not switch on filters: {why}. Set it up in Nextcloud Mail: the account's settings › Sieve filter server."),
                    None => "Nextcloud Mail could not connect to the mail server's Sieve service. Set it up in Nextcloud Mail: the account's settings › Sieve filter server.".into(),
                },
            ));
        }
        Ok(json!({ "ok": true }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // as Nextcloud Mail 5.13 left it, after its out-of-office reply and a filter were saved around the app's script
    const SHARED: &str = "### Nextcloud Mail: Vacation Responder ### DON'T EDIT ###\r\nrequire \"date\";\r\nrequire \"vacation\";\r\n### Nextcloud Mail: Vacation Responder ### DON'T EDIT ###\r\n### Nextcloud Mail: Filters ### DON'T EDIT ###\r\nrequire [\"imap4flags\"];\r\n### Nextcloud Mail: Filters ### DON'T EDIT ###\r\n# Managed by Mail.\r\n# ncmail:config:e30=\r\nrequire [\"fileinto\"];\r\nif true {\r\n  stop;\r\n}\r\n### Nextcloud Mail: Filters ### DON'T EDIT ###\r\n# FILTER: [{\"name\":\"a\"},{\"name\":\"b\"}]\r\n### Nextcloud Mail: Filters ### DON'T EDIT ###\r\n### Nextcloud Mail: Vacation Responder ### DON'T EDIT ###\r\n# DATA: {\"version\":1,\"enabled\":true}\r\nvacation \"x\";\r\n### Nextcloud Mail: Vacation Responder ### DON'T EDIT ###";

    #[test]
    fn the_apps_part_is_replaced_and_nextcloud_mails_sections_stay() {
        let p = split(SHARED);
        assert!(p.head.contains("require \"vacation\"") && p.head.contains("require [\"imap4flags\"]"));
        assert_eq!(
            p.own,
            "# Managed by Mail.\r\n# ncmail:config:e30=\r\nrequire [\"fileinto\"];\r\nif true {\r\n  stop;\r\n}"
        );
        assert!(p.tail.starts_with("### Nextcloud Mail: Filters") && p.tail.contains("vacation \"x\";"));
        assert!(has_ours(&p.own) && !is_off(&p.own));
        assert_eq!(nc_own(&p), (2, true));
        // the same text back gives the same script
        assert_eq!(join(&p, &p.own), format!("{SHARED}\r\n"));
        let next = join(&p, "# ncmail:config:e30=\r\nrequire [\"body\"];\r\n");
        assert_eq!(split(&next).own, "# ncmail:config:e30=\r\nrequire [\"body\"];");
        let again = split(&next);
        assert_eq!((again.head.as_str(), again.tail.trim_end()), (p.head.as_str(), p.tail.trim_end()));
    }

    #[test]
    fn scripts_without_sections_and_odd_ones() {
        assert_eq!(split(""), Parts::default());
        assert_eq!(join(&Parts::default(), ""), "");
        let p = split("require \"fileinto\";\nif true { stop; }\n");
        assert_eq!(
            (p.head.as_str(), p.own.as_str(), p.tail.as_str()),
            ("", "require \"fileinto\";\nif true { stop; }", "")
        );
        assert_eq!(join(&p, "x"), "x\r\n");
        // a section left open is kept, never dropped
        let p = split("# mine\r\n### Nextcloud Mail: Filters ### DON'T EDIT ###\r\n# FILTER: []\r\n");
        assert_eq!(p.own, "# mine");
        assert!(p.tail.contains("# FILTER: []"));
        // only Nextcloud Mail's sections: the app's part goes between them
        let p = split(
            "### Nextcloud Mail: Filters ### DON'T EDIT ###\r\nrequire [\"x\"];\r\n### Nextcloud Mail: Filters ### DON'T EDIT ###\r\n",
        );
        assert_eq!(p.own, "");
        assert!(join(&p, "# mine").ends_with("### DON'T EDIT ###\r\n# mine\r\n"));
    }

    #[test]
    fn switched_off_keeps_the_settings_only() {
        let built =
            "# Managed by Mail.\r\n# ncmail:config:abc=\r\nrequire [\"fileinto\"];\r\nif true {\r\n  stop;\r\n}\r\n";
        let off = switched_off(built);
        assert_eq!(off, "# Managed by Mail.\r\n# ncmail:config:abc=\r\n# ncmail:off");
        assert!(has_ours(&off) && is_off(&off));
    }

    #[test]
    fn the_nextcloud_mail_account_is_matched_by_address_and_login() {
        let list = vec![
            json!({ "id": 1, "emailAddress": "me@work.example", "imapUser": "me", "imapHost": "imap.internal" }),
            json!({ "id": 2, "emailAddress": "other@work.example", "imapUser": "other", "imapHost": "imap.internal" }),
        ];
        assert_eq!(pick_account(&list, "Me@Work.example", "me", "mail.work.example").unwrap()["id"], 1);
        assert_eq!(pick_account(&list, "me@work.example", "someone", "x").unwrap()["id"], 1);
        assert!(pick_account(&list, "nobody@x", "nobody", "x").is_none());
        // two with the same address: the one on our server, or none rather than a guess
        let twice = vec![
            json!({ "id": 3, "emailAddress": "a@x", "imapUser": "a", "imapHost": "h1" }),
            json!({ "id": 4, "emailAddress": "a@x", "imapUser": "a", "imapHost": "h2" }),
        ];
        assert_eq!(pick_account(&twice, "a@x", "a", "H2").unwrap()["id"], 4);
        assert!(pick_account(&twice, "a@x", "a", "h3").is_none());
    }

    #[test]
    fn versions_ignore_line_endings() {
        assert_eq!(version("a\r\nb\r\n"), version("a\nb"));
        assert_ne!(version("a"), version("b"));
    }

    /// Against a real Nextcloud with Mail and the test stack's Dovecot: `BREVDUVA_NC_LIVE="<base>|<user>|<app password>"`,
    /// with a Nextcloud Mail account for `BREVDUVA_NC_LIVE_USER` (a test stack user) that has Sieve switched on there.
    /// The app's own way to the Sieve service is a closed port, as on a network that blocks it.
    /// `cargo test -p brevduva-core --lib filters_nc::tests::live -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn live_filters_through_nextcloud() {
        use crate::accounts::{AccountInput, ServerInput};
        use crate::store::rusqlite::params;
        let Ok(spec) = std::env::var("BREVDUVA_NC_LIVE") else {
            eprintln!("skipped: BREVDUVA_NC_LIVE is not set");
            return;
        };
        let user = std::env::var("BREVDUVA_NC_LIVE_USER").unwrap_or_else(|_| "u38@example.test".into());
        let [base, nc_user, nc_pw] = spec.splitn(3, '|').map(str::to_string).collect::<Vec<_>>().try_into().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let s = |port| ServerInput {
            host: "127.0.0.1".into(),
            port,
            security: "none".into(),
            username: user.clone(),
            password: "test".into(),
        };
        let a = core
            .add_account(AccountInput {
                name: "Live".into(),
                sender_name: Some("Live".into()),
                email: user.clone(),
                imap: s(11143),
                smtp: s(11025),
                sync_months: None,
            })
            .await
            .unwrap()
            .id;
        let id = a.clone();
        core.read(move |c| c.execute("insert into sieve_settings (account_id, host, port, security, username, password_enc) values (?1, '127.0.0.1', 1, 'none', '', null)", [id])).await.unwrap();
        // the main Nextcloud is one that doesn't answer; the mail account uses a second one, the real one
        let dead = "http://127.0.0.1:1";
        core.set_setting(crate::settings::NEXTCLOUD_URL, Some(dead)).await.unwrap();
        let (b, u, enc) = (base.clone(), nc_user.clone(), core.secrets.seal(&nc_pw).unwrap());
        let enc2 = enc.clone();
        core.read(move |c| {
            c.execute("insert into nextcloud_links (id, base_url, username, password_enc) values ('main', ?1, 'x', ?2)", params![dead, enc2])?;
            c.execute("insert into nextcloud_links (id, base_url, username, password_enc, label, created_at) values ('live', ?1, ?2, ?3, 'Work cloud', 1)", params![b, u, enc])
        })
        .await
        .unwrap();
        core.set_account_nextcloud(&a, json!({ "nextcloud": "live" })).await.unwrap();
        let NcFound::Ready(nc) = core.nc_sieve(&a).await else {
            panic!("Nextcloud Mail has the account, with Sieve on")
        };
        let (_, before) = nc.active().await.unwrap();
        let theirs = split(&before);

        // the closed port: through the account's own Nextcloud, and remembered
        let st = core.sieve(&a).await.unwrap();
        assert_eq!((st["available"].as_bool(), st["via"].as_str()), (Some(true), Some("nextcloud")), "{st}");
        assert_eq!((st["nc"]["name"].as_str(), st["nc"]["main"].as_bool()), (Some("Work cloud"), Some(false)), "{st}");
        assert!(core.fell_back_recently(&a).await);
        let rule = json!({ "vacation": { "enabled": false, "subject": "", "body": "", "days": 7 }, "rules": [
            { "id": "r1", "name": "Live NC", "enabled": true, "match": "all", "conditions": [{ "field": "subject", "op": "contains", "value": "nc-live" }], "actions": [{ "type": "move", "value": "Live NC" }] }
        ], "version": st["nc"]["version"] });
        core.set_sieve(&a, rule.clone()).await.unwrap();
        let (_, now) = nc.active().await.unwrap();
        let p = split(&now);
        assert!(has_ours(&p.own) && p.own.contains("fileinto :create \"Live NC\";"), "{now}");
        assert_eq!(
            (p.head.trim_end(), p.tail.trim_end()),
            (theirs.head.trim_end(), theirs.tail.trim_end()),
            "Nextcloud Mail's sections kept"
        );
        let st = core.sieve(&a).await.unwrap();
        assert_eq!(
            (st["oursActive"].as_bool(), st["config"]["rules"][0]["name"].as_str()),
            (Some(true), Some("Live NC"))
        );

        // saving over filters that changed since they were shown: refused as a conflict
        let mut stale = rule.clone();
        stale["version"] = json!("0000000000000000");
        assert!(matches!(core.set_sieve(&a, stale).await, Err(Error::Refused(Refusal::Conflict, _))));

        // a folder renamed: the filter follows it, through Nextcloud too
        let u = core.rename_in_filters(&a, "Live NC", "Live NC 2", "/").await;
        assert_eq!(u.updated, 1, "{u:?}");
        assert_eq!(core.filters_using(&a, "Live NC 2", "/").await, 1);

        // switched off: kept, but no Sieve commands of ours; on again
        core.disable_sieve(&a).await.unwrap();
        let st = core.sieve(&a).await.unwrap();
        assert_eq!((st["oursActive"].as_bool(), st["hasOurs"].as_bool()), (Some(false), Some(true)), "{st}");
        assert!(!split(&nc.active().await.unwrap().1).own.contains("fileinto"));
        let mut again = rule.clone();
        again.as_object_mut().unwrap().remove("version");
        core.set_sieve(&a, again).await.unwrap();
        assert_eq!(core.sieve(&a).await.unwrap()["oursActive"].as_bool(), Some(true));

        // "only directly": the closed port says so, and what Nextcloud could do is told
        core.set_sieve_route(&a, json!({ "route": "direct" })).await.unwrap();
        let st = core.sieve(&a).await.unwrap();
        assert_eq!((st["available"].as_bool(), st["nc"]["state"].as_str()), (Some(false), Some("ok")), "{st}");
        core.set_sieve_route(&a, json!({ "route": "auto" })).await.unwrap();

        // set to no Nextcloud: no way through one, and no fallback
        core.set_account_nextcloud(&a, json!({ "nextcloud": "none" })).await.unwrap();
        core.forget_fallback(&a).await;
        let st = core.sieve(&a).await.unwrap();
        assert_eq!(
            (st["available"].as_bool(), st["via"].as_str(), st["nc"]["state"].as_str()),
            (Some(false), Some("none"), Some("none-chosen")),
            "{st}"
        );
        core.set_account_nextcloud(&a, json!({ "nextcloud": "live" })).await.unwrap();

        // its app password no longer taken there: said plainly
        let wrong = core.secrets.seal("not-the-app-password").unwrap();
        core.read(move |c| c.execute("update nextcloud_links set password_enc = ?1 where id = 'live'", [wrong]))
            .await
            .unwrap();
        let st = core.sieve(&a).await.unwrap();
        assert_eq!((st["available"].as_bool(), st["nc"]["state"].as_str()), (Some(false), Some("revoked")), "{st}");
        assert!(matches!(core.set_sieve(&a, rule.clone()).await, Err(Error::Refused(_, m)) if m == REVOKED));

        // the script as it was
        nc.put(&before).await.unwrap();
    }
}
