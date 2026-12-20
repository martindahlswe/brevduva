//! The account's "mail server name": the name its own receiving server writes when it checks a sender (SPF, DKIM,
//! DMARC) in an Authentication-Results header (its authserv-id, RFC 8601). Only results under that name are believed,
//! as anyone can write such a header into a message. By default it is the mail server's host name; a server that
//! writes another name (Gmail's writes mx.google.com) is set here, and a name seen on most recent Inbox mail is offered
//! for the person to confirm, never believed by itself.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::mail::auth::{self, Received};
use crate::mail::body::HEADERS_VERSION;
use crate::store::rusqlite::{OptionalExtension, params};
use crate::{Core, Error, Issue, Refusal, blocking};

/// How many of the newest Inbox messages (those whose parsed body is kept) the suggestion looks at.
const SAMPLE: i64 = 50;

/// The setting as the page shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Authserv {
    /// The names set for the account; empty when none is set.
    pub ids: Vec<String>,
    /// The mail server's host name, believed when no name is set.
    pub host: String,
    /// Names set in the environment (BREVDUVA_AUTHSERV_ID): when there are any, they decide.
    pub environment: Vec<String>,
    /// A name seen on most recent Inbox mail, offered when none is set and it isn't believed already. Only shown:
    /// it is believed once the person saves it.
    pub suggestion: Option<String>,
    /// The names believed now.
    pub trusted: Vec<String>,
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
        let trusted = auth::trusted_authserv_ids(&environment, &ids, &host);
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

    /// The name a suggestion offers, from the Authentication-Results of the newest Inbox messages already kept here
    /// (nothing is fetched from the server for it).
    async fn authserv_suggestion(&self, account_id: &str) -> Result<Option<String>, Error> {
        let a = account_id.to_string();
        let rows: Vec<(i64, String, String)> = self
            .read(move |c| {
                c.prepare(
                    "select m.id, m.from_addr, b.sealed from messages m
                       join folders f on f.id = m.folder_id
                       join message_bodies b on b.message_id = m.id
                     where f.account_id = ?1 and f.special_use = '\\Inbox' and b.v = ?2
                     order by m.date desc, m.id desc limit ?3",
                )?
                .query_map(params![a, HEADERS_VERSION, SAMPLE], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
            })
            .await?;
        let secrets = self.secrets.clone();
        let recent: Vec<Received> = blocking(move || {
            rows.into_iter()
                .filter_map(|(id, from, sealed)| {
                    let json = secrets.open_bound(&sealed, &crate::reading::bound(id)).ok()?;
                    let kept: KeptHeaders = serde_json::from_str(&json).ok()?;
                    let from_domain = from.rsplit_once('@').map(|(_, d)| d.to_string()).unwrap_or_default();
                    Some(Received { auth_results: kept.headers.auth_results, from_domain })
                })
                .collect()
        })
        .await?;
        Ok(auth::suggest_authserv_id(&recent))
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
        assert_eq!((s.ids.clone(), s.trusted.clone()), (Vec::<String>::new(), vec!["imap.gmail.com".to_string()]));
        assert!(
            !verdict(&core, "mx.google.com; dmarc=pass header.from=bank.test").await,
            "not believed before it's saved"
        );
        assert!(verdict(&core, "imap.gmail.com; dmarc=pass header.from=bank.test").await);

        let s = core.set_authserv("a", serde_json::json!({ "ids": "MX.google.com" })).await.unwrap();
        assert_eq!((s.ids, s.suggestion), (vec!["mx.google.com".to_string()], None));
        assert!(verdict(&core, "mx.google.com; dmarc=pass header.from=bank.test").await);
        assert!(!verdict(&core, "imap.gmail.com; dmarc=pass header.from=bank.test").await, "only the name set");

        // cleared: the host name again
        core.set_authserv("a", serde_json::json!({ "ids": "" })).await.unwrap();
        assert!(!verdict(&core, "mx.google.com; dmarc=pass header.from=bank.test").await);
        assert!(verdict(&core, "imap.gmail.com; dmarc=pass header.from=bank.test").await);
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
