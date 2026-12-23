//! The account's "mail server name": the name its own receiving server writes when it checks a sender (SPF, DKIM,
//! DMARC) in an Authentication-Results header (its authserv-id, RFC 8601). Only results under that name are believed,
//! as anyone can write such a header into a message. By default it is the mail server's host name, once recent Inbox
//! mail shows that the server writes it (nearly every message has it topmost, whoever sent it: [`seen_key`]); before
//! that a result under it is not known to be the server's. A server that writes another name (Gmail's writes
//! mx.google.com) is set here, and a name seen on most recent Inbox mail is offered for the person to confirm, never
//! believed by itself.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::mail::auth::{self, Received};
use crate::mail::body::HEADERS_VERSION;
use crate::store::rusqlite::{self, Connection, OptionalExtension, params};
use crate::{Core, Error, Issue, Refusal, blocking};

/// How many of the newest Inbox messages (those whose parsed body is kept) the suggestion looks at.
const SAMPLE: i64 = 50;

/// The setting as the page shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Authserv {
    /// The names set for the account; empty when none is set.
    pub ids: Vec<String>,
    /// The mail server's host name, believed when no name is set and recent mail shows that the server writes it.
    pub host: String,
    /// Names set in the environment (BREVDUVA_AUTHSERV_ID): when there are any, they decide.
    pub environment: Vec<String>,
    /// A name seen on most recent Inbox mail, offered when none is set and it isn't believed already. Only shown:
    /// it is believed once the person saves it.
    pub suggestion: Option<String>,
    /// The names believed now.
    pub trusted: Vec<String>,
}

/// The setting that holds which authserv-id the newest Inbox messages of an account had topmost: [`Seen`], by date.
pub(crate) fn seen_key(account_id: &str) -> String {
    format!("authserv-seen:{account_id}")
}

/// When a message was received (milliseconds), its topmost authserv-id ("" for none) and its sender's domain.
pub(crate) type Seen = (i64, String, String);

fn domain_of(addr: &str) -> String {
    addr.trim().rsplit_once('@').map(|(_, d)| d.trim_end_matches('.').to_ascii_lowercase()).unwrap_or_default()
}

/// What is known of the newest messages, with `new` ones: the newest [`SAMPLE`] of them.
pub(crate) fn newest(mut seen: Vec<Seen>, new: impl IntoIterator<Item = Seen>) -> Vec<Seen> {
    seen.extend(new);
    seen.sort();
    seen.dedup();
    seen.split_off(seen.len().saturating_sub(SAMPLE as usize))
}

/// One received message for [`newest`]. None for one without results from a domain of the account's own
/// (`own_domains`): a server often doesn't check mail between its own users.
pub(crate) fn seen_of(at: i64, results: &[String], from: &str, own_domains: &HashSet<String>) -> Option<Seen> {
    let (id, domain) = (auth::topmost_authserv_id(results), domain_of(from));
    (!id.is_empty() || !own_domains.contains(&domain)).then_some((at, id, domain))
}

/// Whether what was seen shows that the account's server writes its results under its host name.
pub(crate) fn writes_host(seen: &[Seen], host: &str) -> bool {
    let recent: Vec<(String, String)> = seen.iter().map(|(_, id, domain)| (id.clone(), domain.clone())).collect();
    auth::writes_results(&recent, host)
}

/// The domains of the account's own addresses.
pub(crate) fn own_domains(c: &Connection, account_id: &str) -> rusqlite::Result<HashSet<String>> {
    c.prepare("select lower(email) from identities where account_id = ?1 union select lower(email) from accounts where id = ?1")?
        .query_map([account_id], |r| r.get::<_, String>(0))?
        .map(|e| e.map(|e| domain_of(&e)))
        .collect()
}

/// Just the Authentication-Results of a kept body (the rest of it isn't read).
#[derive(Deserialize)]
struct KeptHeaders {
    headers: KeptAuth,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeptAuth {
    #[serde(default)]
    auth_results: Vec<String>,
}

impl Core {
    /// The account's mail server host name and the names set for it; `None` for an unknown account.
    pub(crate) async fn authserv_of(&self, account_id: &str) -> Result<Option<(String, Vec<String>)>, Error> {
        let a = account_id.to_string();
        let row: Option<(String, Option<String>)> = self
            .read(move |c| {
                c.query_row("select imap_host, authserv_ids from accounts where id = ?1", [a], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()
            })
            .await?;
        Ok(row.map(|(host, saved)| {
            let saved = saved.unwrap_or_default().split(',').map(str::to_string).filter(|s| !s.is_empty()).collect();
            (host, saved)
        }))
    }

    /// The account's mail server name: what is set, what is believed, and a suggestion when nothing is set.
    pub async fn authserv(&self, account_id: &str) -> Result<Authserv, Error> {
        let Some((host, ids)) = self.authserv_of(account_id).await? else {
            return Err(Error::Refused(Refusal::NotFound, "Account not found".into()));
        };
        let environment = auth::configured_authserv_ids();
        let writes_host = writes_host(&self.authserv_seen(account_id).await?, &host);
        // (the host name without its mark, and only when it is believed)
        let trusted: Vec<String> = auth::trusted_authserv_ids(&environment, &ids, &host, writes_host)
            .into_iter()
            .filter(|t| !t.starts_with(auth::FAILURES_ONLY))
            .map(|t| t.trim_start_matches(auth::TOP_ONLY).to_string())
            .collect();
        let suggestion = if ids.is_empty() && environment.is_empty() {
            self.authserv_suggestion(account_id).await?.filter(|s| !trusted.contains(s))
        } else {
            None
        };
        Ok(Authserv { ids, host: host.trim().to_ascii_lowercase(), environment, suggestion, trusted })
    }

    /// Sets the account's mail server names (`{ "ids": "mx.example.com" }`, several separated by commas; blank: none,
    /// the host name is believed again). Messages are judged again as they are opened, so it holds for mail read before.
    pub async fn set_authserv(&self, account_id: &str, input: Value) -> Result<Authserv, Error> {
        let issue = |message: String| Error::Invalid(vec![Issue { path: vec!["ids".into()], message }]);
        let typed = match input.get("ids") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) => String::new(),
            None => return Err(issue("Required".into())),
            Some(v) => return Err(issue(format!("Expected string, received {}", crate::reading::js_type(v)))),
        };
        let ids = auth::parse_authserv_ids(&typed).map_err(|e| Error::Refused(Refusal::BadInput, e.into()))?;
        let stored = (!ids.is_empty()).then(|| ids.join(","));
        let id = account_id.to_string();
        let changed = self
            .read(move |c| c.execute("update accounts set authserv_ids = ?2 where id = ?1", params![id, stored]))
            .await?;
        if changed == 0 {
            return Err(Error::Refused(Refusal::NotFound, "Account not found".into()));
        }
        self.authserv(account_id).await
    }

    /// Which names the newest Inbox messages had topmost. Kept up to date as mail is mirrored (senders.rs); for an
    /// account mirrored before that was kept, it starts with the messages whose bodies are kept here.
    pub(crate) async fn authserv_seen(&self, account_id: &str) -> Result<Vec<Seen>, Error> {
        if let Some(kept) = self.setting(&seen_key(account_id)).await? {
            return Ok(serde_json::from_str(&kept).unwrap_or_default());
        }
        let a = account_id.to_string();
        let own = self.read(move |c| own_domains(c, &a)).await?;
        let kept = self.kept_results(account_id).await?;
        let seen = newest(Vec::new(), kept.iter().filter_map(|(at, from, r)| seen_of(*at, r, from, &own)));
        if !seen.is_empty() {
            let value = serde_json::to_string(&seen).unwrap_or_default();
            self.set_setting(&seen_key(account_id), Some(&value)).await?;
        }
        Ok(seen)
    }

    /// The name a suggestion offers, from the Authentication-Results of the newest Inbox messages already kept here
    /// (nothing is fetched from the server for it).
    async fn authserv_suggestion(&self, account_id: &str) -> Result<Option<String>, Error> {
        let recent: Vec<Received> = self
            .kept_results(account_id)
            .await?
            .into_iter()
            .map(|(_, from, auth_results)| Received { auth_results, from_domain: domain_of(&from) })
            .collect();
        Ok(auth::suggest_authserv_id(&recent))
    }

    /// The date, sender and Authentication-Results of the newest Inbox messages whose bodies are kept.
    async fn kept_results(&self, account_id: &str) -> Result<Vec<(i64, String, Vec<String>)>, Error> {
        let a = account_id.to_string();
        let rows: Vec<(i64, i64, String, String)> = self
            .read(move |c| {
                c.prepare(
                    "select m.id, m.date, m.from_addr, b.sealed from messages m
                       join folders f on f.id = m.folder_id
                       join message_bodies b on b.message_id = m.id
                     where f.account_id = ?1 and f.special_use = '\\Inbox' and b.v = ?2
                     order by m.date desc, m.id desc limit ?3",
                )?
                .query_map(params![a, HEADERS_VERSION, SAMPLE], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect()
            })
            .await?;
        let secrets = self.secrets.clone();
        blocking(move || {
            rows.into_iter()
                .filter_map(|(id, at, from, sealed)| {
                    let json = secrets.open_bound(&sealed, &crate::reading::bound(id)).ok()?;
                    let kept: KeptHeaders = serde_json::from_str(&json).ok()?;
                    Some((at, from, kept.headers.auth_results))
                })
                .collect()
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::body;
    use crate::reading::Cached;

    /// A core with account "a" (its mail server imap.gmail.com) and its Inbox (1).
    async fn core() -> (tempfile::TempDir, Core) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let pw = core.secrets.seal("pw").unwrap();
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@gmail.test', 'imap.gmail.com', 993, 'tls', 'u', ?1, 'smtp.gmail.com', 465, 'tls', 'u', ?1, 0)",
                [pw],
            )?;
            c.execute_batch("insert into folders (id, account_id, path, name, special_use) values (1, 'a', 'INBOX', 'INBOX', '\\Inbox');")
        })
        .await
        .unwrap();
        (dir, core)
    }

    /// Puts a message with these Authentication-Results in the Inbox, its parsed body kept as reading keeps it.
    async fn received(core: &Core, uid: i64, from: &str, results: &[&str]) {
        let from2 = from.to_string();
        let id: i64 = core
            .read(move |c| {
                c.execute(
                    "insert into messages (folder_id, uid, from_addr, date) values (1, ?1, ?2, ?1)",
                    params![uid, from2],
                )?;
                Ok(c.last_insert_rowid())
            })
            .await
            .unwrap();
        let headers: String = results.iter().map(|r| format!("Authentication-Results: {r}\r\n")).collect();
        let raw = format!("{headers}From: {from}\r\nSubject: hi\r\n\r\nhello\r\n");
        core.store_body(id, Cached { body: body::parse(raw.as_bytes()), safe: None }).await.unwrap();
    }

    async fn verdict(core: &Core, ar: &str) -> bool {
        let raw = format!("Authentication-Results: {ar}\r\nFrom: a@bank.test\r\nSubject: hi\r\n\r\nhello\r\n");
        let h = body::parse(raw.as_bytes()).headers;
        auth::sender_authenticated(&core.auth_of("a", &h).await.unwrap(), "bank.test")
    }

    /// A name seen on most recent Inbox mail is offered, but believed only once it's saved; then it holds for any
    /// message as it is read (judged again each time), and the host name no longer does.
    #[tokio::test]
    async fn a_suggested_name_is_believed_only_once_saved() {
        let (_dir, core) = core().await;
        for (i, from) in ["x@a.test", "x@b.test", "x@c.test", "y@a.test", "x@d.test"].into_iter().enumerate() {
            received(&core, i as i64 + 1, from, &["mx.google.com; spf=pass", "forged.test; dmarc=pass"]).await;
        }
        let s = core.authserv("a").await.unwrap();
        assert_eq!(s.suggestion.as_deref(), Some("mx.google.com"));
        assert_eq!((s.ids.clone(), s.trusted.clone()), (Vec::<String>::new(), Vec::<String>::new()));
        assert!(
            !verdict(&core, "mx.google.com; dmarc=pass header.from=bank.test").await,
            "not believed before it's saved"
        );
        assert!(
            !verdict(&core, "imap.gmail.com; dmarc=pass header.from=bank.test").await,
            "nor the host name: this server writes another"
        );

        let s = core.set_authserv("a", serde_json::json!({ "ids": "MX.google.com" })).await.unwrap();
        assert_eq!((s.ids, s.suggestion), (vec!["mx.google.com".to_string()], None));
        assert!(verdict(&core, "mx.google.com; dmarc=pass header.from=bank.test").await);
        assert!(!verdict(&core, "imap.gmail.com; dmarc=pass header.from=bank.test").await, "only the name set");

        // cleared: as before
        core.set_authserv("a", serde_json::json!({ "ids": "" })).await.unwrap();
        assert!(!verdict(&core, "mx.google.com; dmarc=pass header.from=bank.test").await);
    }

    /// Without a name set, the host name is believed when recent mail from many senders has it topmost, and then only
    /// there; mail kept from before counts for that too.
    #[tokio::test]
    async fn the_host_name_is_believed_once_mail_shows_it() {
        let (_dir, core) = core().await;
        let pass = "imap.gmail.com; dmarc=pass header.from=bank.test";
        for i in 0..12 {
            let from = format!("x@d{}.test", i % 6);
            received(&core, i + 1, &from, &["imap.gmail.com; spf=pass", "forged.test; dmarc=pass"]).await;
        }
        assert!(verdict(&core, pass).await);
        assert_eq!(core.authserv("a").await.unwrap().trusted, ["imap.gmail.com"]);
        assert!(!verdict(&core, &format!("other.test; spf=pass\r\nAuthentication-Results: {pass}")).await);
    }

    /// A server that writes no results leaves every one there is unknown, however often the same sender writes them.
    #[tokio::test]
    async fn results_only_some_senders_have_are_not_known() {
        let (_dir, core) = core().await;
        for i in 0..12 {
            let own = [["imap.gmail.com; dmarc=pass"].as_slice(), &[]][i as usize % 2];
            received(&core, i + 1, &format!("x@d{}.test", i % 6), own).await;
        }
        assert!(!verdict(&core, "imap.gmail.com; dmarc=pass header.from=bank.test").await);
        assert_eq!(core.authserv("a").await.unwrap().trusted, Vec::<String>::new());
        // a failed check warns all the same
        let raw = b"Authentication-Results: imap.gmail.com; dmarc=fail\r\nFrom: a@bank.test\r\n\r\nx\r\n";
        let a = core.auth_of("a", &body::parse(raw).headers).await.unwrap();
        assert_eq!(auth::auth_warnings(&a, "bank.test").len(), 1);
    }

    /// Too little mail, or a name only one sender writes, offers nothing; a name that isn't one is refused.
    #[tokio::test]
    async fn rare_or_bad_names_are_not_taken() {
        let (_dir, core) = core().await;
        for i in 1..=8 {
            received(&core, i, "spam@one.test", &["forged.test; dmarc=pass"]).await;
        }
        received(&core, 9, "x@b.test", &["mx.google.com; spf=pass"]).await;
        assert_eq!(core.authserv("a").await.unwrap().suggestion, None);
        let e = core.set_authserv("a", serde_json::json!({ "ids": "mx.google.com\r\nX: y" })).await.unwrap_err();
        assert!(matches!(e, Error::Refused(Refusal::BadInput, _)));
        assert!(matches!(core.set_authserv("a", serde_json::json!({})).await, Err(Error::Invalid(_))));
        assert!(matches!(
            core.set_authserv("nope", serde_json::json!({ "ids": "mx.test" })).await,
            Err(Error::Refused(Refusal::NotFound, _))
        ));
        assert!(matches!(core.authserv("nope").await, Err(Error::Refused(Refusal::NotFound, _))));
    }
}
