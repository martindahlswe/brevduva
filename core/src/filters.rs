//! Filters and the out-of-office reply, kept as a Sieve script on the mail server so they work while the app is closed
//! (NCMail's sieve/routes.ts). The script is reached over ManageSieve with the account's IMAP login, or a separate
//! login saved for it (`sieve_settings`); where the mail server's Sieve service can't be reached from here, through
//! Nextcloud Mail ([`crate::filters_nc`]).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::compose::In;
use crate::contacts::refuse;
use crate::filters_nc::{self, NcFound, NcSession};
use crate::mail::Security;
use crate::sieve::managesieve::{ManageSieve, SieveConn, SieveError};
use crate::sieve::script::{self, Config, MAX_ACTION_VALUE, SCRIPT_NAME};
use crate::store::rusqlite::{OptionalExtension, params};
use crate::{Core, Error, Issue, Refusal};

/// Folder changes wait at most this long for the filters to follow (the Sieve service may be slow or missing).
const FILTER_WAIT: Duration = Duration::from_secs(3);

/// One lock per name ("sieve:<account>", "account:<account>"): changes that read, change and write the same thing go
/// one at a time.
#[derive(Default)]
pub(crate) struct Locks(std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

impl Locks {
    pub(crate) async fn hold(&self, key: String) -> tokio::sync::OwnedMutexGuard<()> {
        let m = {
            let mut all = self.0.lock().unwrap_or_else(|p| p.into_inner());
            all.retain(|_, m| Arc::strong_count(m) > 1);
            all.entry(key).or_default().clone()
        };
        m.lock_owned().await
    }
}

struct Conn {
    c: SieveConn,
    separate: bool,
}

fn sieve_error(e: SieveError) -> Error {
    Error::Refused(
        match e.status {
            400 => Refusal::BadInput,
            409 => Refusal::Conflict,
            _ => Refusal::Unavailable,
        },
        e.message,
    )
}

/// After filters went through Nextcloud because the Sieve service couldn't be reached, they go that way for this long
/// before the direct way is tried again (each try may wait out a connection timeout).
const FALLBACK_FOR: Duration = Duration::from_secs(6 * 3600);

/// The Sieve service couldn't be reached at all (as a blocked port looks), as opposed to refusing the login or a script.
fn unreachable(e: &SieveError) -> bool {
    [
        "Could not reach the Sieve server",
        "Timed out connecting",
        "Could not secure the connection",
        "Lost the connection",
        "did not answer",
        "took too long",
    ]
    .iter()
    .any(|w| e.message.contains(w))
}

/// The filters' script, reached directly or through Nextcloud Mail; the same few things either way.
pub(crate) enum Sieve {
    Direct(ManageSieve),
    Nextcloud(NcSession),
}

impl Sieve {
    fn extensions(&self) -> &[String] {
        match self {
            Sieve::Direct(s) => s.extensions(),
            Sieve::Nextcloud(_) => &[],
        }
    }
    async fn list(&mut self) -> Result<Vec<(String, bool)>, SieveError> {
        match self {
            Sieve::Direct(s) => s.list().await,
            Sieve::Nextcloud(n) => Ok(n.list()),
        }
    }
    async fn get(&mut self, name: &str) -> Result<Option<String>, SieveError> {
        match self {
            Sieve::Direct(s) => s.get(name).await,
            Sieve::Nextcloud(n) => Ok(n.get(name)),
        }
    }
    /// Through Nextcloud there is no separate check: the mail server checks the script when it is saved.
    async fn check(&mut self, script: &str) -> Result<Option<String>, SieveError> {
        match self {
            Sieve::Direct(s) => s.check(script).await,
            Sieve::Nextcloud(_) => Ok(None),
        }
    }
    async fn put(&mut self, name: &str, script: &str) -> Result<Option<String>, SieveError> {
        match self {
            Sieve::Direct(s) => s.put(name, script).await,
            Sieve::Nextcloud(n) => n.put(name, script).await,
        }
    }
    async fn set_active(&mut self, name: &str) -> Result<(), SieveError> {
        match self {
            Sieve::Direct(s) => s.set_active(name).await,
            Sieve::Nextcloud(n) => n.set_active(name).await,
        }
    }
    async fn close(self) {
        if let Sieve::Direct(s) = self {
            s.close().await;
        }
    }
}

/// How the filters were reached, and what Nextcloud could do when they weren't, for the filter settings.
struct Reached {
    sieve: Option<Sieve>,
    /// Why the direct way failed (None: it wasn't tried, or worked).
    direct_error: Option<String>,
    /// What Nextcloud said, when it was asked.
    nc: Option<NcFound>,
}

/// How filter changes went, for a folder that was renamed or moved.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FilterUpdate {
    pub updated: usize,
    pub skipped: usize,
    pub failed: bool,
    pub pending: bool,
}

/// True when `value` is the folder `path` or one inside it.
pub(crate) fn within(value: &str, path: &str, delim: &str) -> bool {
    value == path || (!delim.is_empty() && value.starts_with(&format!("{path}{delim}")))
}

impl Core {
    async fn sieve_conn(&self, account_id: &str) -> Result<Conn, Error> {
        let (imap, _) = self.account_servers(account_id).await?;
        let a = account_id.to_string();
        let row: Option<(String, i64, String, String, Option<String>)> = self
            .read(move |c| {
                c.query_row(
                    "select host, port, security, username, password_enc from sieve_settings where account_id = ?1",
                    [&a],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
            })
            .await?;
        let separate = row.as_ref().is_some_and(|s| !s.3.is_empty() && s.4.is_some());
        let (username, password) = match &row {
            Some((_, _, _, u, Some(enc))) if separate => (u.clone(), self.secrets.open(enc)?),
            _ => (imap.username.clone(), imap.password.clone()),
        };
        // the mail password goes only to the mail server it is saved for: a host kept from before the account moved to
        // another server is not used with it (a separate login keeps the host it was saved with)
        let host = row
            .as_ref()
            .map(|s| s.0.clone())
            .filter(|h| !h.is_empty() && (separate || h.trim().eq_ignore_ascii_case(imap.host.trim())))
            .unwrap_or_else(|| imap.host.clone());
        let port = row.as_ref().map(|s| s.1).unwrap_or(4190);
        let security = match &row {
            Some(s) => Security::parse(&s.2).unwrap_or(Security::Starttls),
            None if imap.security == Security::None => Security::None,
            None => Security::Starttls,
        };
        Ok(Conn {
            c: SieveConn { host, port: u16::try_from(port).unwrap_or(4190), security, username, password },
            separate,
        })
    }

    async fn identity_emails(&self, account_id: &str) -> Result<Vec<String>, Error> {
        let a = account_id.to_string();
        self.read(move |c| {
            c.prepare("select email from identities where account_id = ?1 order by rowid")?
                .query_map([&a], |r| r.get(0))?
                .collect()
        })
        .await
    }

    /// The filters and out-of-office reply as stored on the server, and which script is active; and which way they were
    /// reached ("direct" or "nextcloud") or, when neither works, what Nextcloud could do ("nc").
    pub async fn sieve(&self, account_id: &str) -> Result<Value, Error> {
        let c = self.sieve_conn(account_id).await?;
        let route = self.sieve_route(account_id).await?;
        let connection = json!({
            "host": c.c.host, "port": c.c.port, "security": c.c.security.as_str(), "separate": c.separate,
            "username": if c.separate { c.c.username.clone() } else { String::new() },
        });
        // the Nextcloud this mail account uses (its own, or the main one), named as under Settings > Nextcloud
        let conn = self.conn_for_account(account_id).await.ok().flatten();
        let base = conn.as_ref().map(|c| c.link.base.trim_end_matches('/').to_string()).unwrap_or_default();
        let host = url::Url::parse(&base).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        let name = conn.as_ref().map(|c| c.label.clone()).filter(|l| !l.is_empty()).unwrap_or_else(|| host.clone());
        let main = conn.as_ref().is_none_or(|c| c.main);
        let reached = self.reach_sieve(account_id, &c, &route, None, true).await;
        let nc_info = |r: &Reached, extra: Value| {
            let mut v = json!({ "host": host, "url": base, "name": name, "main": main, "state": r.nc.as_ref().map(NcFound::state).unwrap_or("unknown") });
            if let Some(NcFound::Failed(m)) = &r.nc {
                v["error"] = json!(m);
            }
            if let Some(NcFound::SieveOff { provisioned, .. }) = &r.nc {
                v["provisioned"] = json!(provisioned);
            }
            if let Some(d) = &r.direct_error {
                v["directError"] = json!(d);
            }
            if let (Some(o), Value::Object(e)) = (v.as_object_mut(), extra) {
                o.extend(e);
            }
            v
        };
        let Reached { sieve, direct_error, nc } = reached;
        let mut s = match sieve {
            Some(s) => s,
            None => {
                let r = Reached { sieve: None, direct_error: direct_error.clone(), nc };
                let error = direct_error.clone().or_else(|| match &r.nc {
                    Some(NcFound::Failed(m)) => Some(m.clone()),
                    _ => None,
                });
                return Ok(
                    json!({ "available": false, "error": error.unwrap_or_default(), "connection": connection, "route": route, "via": "none", "nc": nc_info(&r, json!({})) }),
                );
            }
        };
        let found = async {
            let scripts = s.list().await?;
            let ours = scripts.iter().any(|(n, _)| n == SCRIPT_NAME);
            let active = scripts.iter().find(|(_, a)| *a).map(|(n, _)| n.clone()).unwrap_or_default();
            let stored = if ours { script::read_config(s.get(SCRIPT_NAME).await?.as_deref()) } else { None };
            Ok::<_, SieveError>((ours, active, stored, s.extensions().to_vec()))
        }
        .await;
        let (via, extra) = match &s {
            Sieve::Direct(_) => ("direct", json!({})),
            Sieve::Nextcloud(n) => {
                let (filters, vacation) = n.nc_own();
                ("nextcloud", json!({ "version": n.version(), "ncFilters": filters, "ncVacation": vacation }))
            }
        };
        s.close().await;
        let r = Reached { sieve: None, direct_error, nc: None };
        match found {
            Ok((ours, active, stored, extensions)) => Ok(json!({
                "extensions": extensions, "body": via == "nextcloud" || extensions.iter().any(|x| x == "body"),
                "available": true, "connection": connection, "config": stored.unwrap_or_default(),
                "active": active, "oursActive": active == SCRIPT_NAME, "hasOurs": ours,
                "otherActive": if !active.is_empty() && active != SCRIPT_NAME { active.clone() } else { String::new() },
                "ownAddresses": self.identity_emails(account_id).await?,
                "route": route, "via": via, "nc": if via == "nextcloud" { nc_info(&r, extra) } else { json!({ "host": host, "url": base, "name": name, "main": main }) },
            })),
            Err(e) => Ok(
                json!({ "available": false, "error": e.message, "connection": connection, "route": route, "via": "none", "nc": nc_info(&r, json!({})) }),
            ),
        }
    }

    /// How this account's filters are reached: "auto" (the default), "direct" or "nextcloud".
    async fn sieve_route(&self, account_id: &str) -> Result<String, Error> {
        let key = filters_nc::route_key(account_id);
        let v: Option<String> = self
            .read(move |c| c.query_row("select value from settings where key = ?1", [&key], |r| r.get(0)).optional())
            .await?;
        Ok(v.filter(|v| v == "direct" || v == "nextcloud").unwrap_or_else(|| "auto".into()))
    }

    /// `PUT /api/accounts/:id/sieve/route` `{"route": "auto" | "direct" | "nextcloud"}`
    pub async fn set_sieve_route(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        self.account_servers(account_id).await?;
        let route = match input.get("route").and_then(Value::as_str) {
            Some(r @ ("auto" | "direct" | "nextcloud")) => r.to_string(),
            _ => {
                return Err(Error::Invalid(vec![Issue {
                    path: vec!["route".into()],
                    message: "Invalid option: expected one of \"auto\"|\"direct\"|\"nextcloud\"".into(),
                }]));
            }
        };
        let (key, via) = (filters_nc::route_key(account_id), fallback_key(account_id));
        self.read(move |c| {
            c.execute("delete from settings where key = ?1", [&via])?;
            if route == "auto" {
                c.execute("delete from settings where key = ?1", [&key])
            } else {
                c.execute("insert into settings (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value", [&key, &route])
            }
        })
        .await?;
        Ok(json!({ "ok": true }))
    }

    /// Opens the filters' script the way the route says. "auto": directly; through Nextcloud when the Sieve service
    /// can't be reached and Nextcloud Mail can do it (and for a while after that, without trying directly first). With
    /// `explain`, what Nextcloud could do is asked even when nothing works, for the settings to say.
    async fn reach_sieve(
        &self,
        account_id: &str,
        c: &Conn,
        route: &str,
        expect: Option<&str>,
        explain: bool,
    ) -> Reached {
        let fell_back = route == "auto" && self.fell_back_recently(account_id).await;
        let mut direct_error = None;
        if route != "nextcloud" && !fell_back {
            match ManageSieve::open(&c.c).await {
                Ok(s) => return Reached { sieve: Some(Sieve::Direct(s)), direct_error: None, nc: None },
                Err(e) if route == "auto" && unreachable(&e) => direct_error = Some(e.message),
                // "only directly": what Nextcloud could do is only said, for the settings
                Err(e) if explain && unreachable(&e) => {
                    return Reached {
                        sieve: None,
                        direct_error: Some(e.message),
                        nc: Some(self.nc_sieve(account_id).await),
                    };
                }
                Err(e) => return Reached { sieve: None, direct_error: Some(e.message), nc: None },
            }
        }
        let nc = self.nc_sieve(account_id).await;
        match nc {
            NcFound::Ready(n) => match NcSession::open(n, expect).await {
                Ok(s) => {
                    if direct_error.is_some() {
                        self.remember_fallback(account_id).await;
                    }
                    Reached { sieve: Some(Sieve::Nextcloud(s)), direct_error, nc: None }
                }
                Err(e) if e.status == 409 => {
                    Reached { sieve: None, direct_error: Some(e.message), nc: Some(NcFound::Failed(String::new())) }
                }
                Err(e) => Reached { sieve: None, direct_error, nc: Some(NcFound::Failed(e.message)) },
            },
            // remembered, but Nextcloud can't do it now: the direct way after all
            other if fell_back => match ManageSieve::open(&c.c).await {
                Ok(s) => {
                    self.forget_fallback(account_id).await;
                    Reached { sieve: Some(Sieve::Direct(s)), direct_error: None, nc: None }
                }
                Err(e) => Reached { sieve: None, direct_error: Some(e.message), nc: Some(other) },
            },
            other => Reached { sieve: None, direct_error, nc: Some(other) },
        }
    }

    pub(crate) async fn fell_back_recently(&self, account_id: &str) -> bool {
        let key = fallback_key(account_id);
        let at: Option<String> = self
            .read(move |c| c.query_row("select value from settings where key = ?1", [&key], |r| r.get(0)).optional())
            .await
            .ok()
            .flatten();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        at.and_then(|a| a.parse::<u64>().ok()).is_some_and(|a| now.saturating_sub(a) < FALLBACK_FOR.as_secs())
    }

    async fn remember_fallback(&self, account_id: &str) {
        let key = fallback_key(account_id);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .to_string();
        let _ = self.read(move |c| c.execute("insert into settings (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value", [key, now])).await;
    }

    pub(crate) async fn forget_fallback(&self, account_id: &str) {
        let key = fallback_key(account_id);
        let _ = self.read(move |c| c.execute("delete from settings where key = ?1", [key])).await;
    }

    /// Uploads the filters and switches them on. The server checks the script first, so a mistake is reported
    /// instead of quietly breaking delivery.
    pub async fn set_sieve(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let cfg = script::parse_config(&input).map_err(|issues| {
            Error::Invalid(issues.into_iter().map(|(path, message)| Issue { path, message }).collect())
        })?;
        let text = script::build_script(&cfg, &self.identity_emails(account_id).await?);
        // through Nextcloud: saved only over the filters the person opened (unless they chose to save over changes)
        let expect = input.get("version").and_then(Value::as_str).map(str::to_string);
        let _turn = self.locks.hold(format!("sieve:{account_id}")).await;
        let warnings = self
            .with_sieve(account_id, expect.as_deref(), async |s| {
                // a missing extension said in plain words, before the server answers with its own error
                if let Some(message) = script::unsupported(&text, s.extensions()) {
                    return Err(SieveError { status: 400, message });
                }
                // the server's warnings (the script is saved, but may not do all it seems to), each said once
                let mut warnings = Vec::new();
                for w in [s.check(&text).await?, s.put(SCRIPT_NAME, &text).await?].into_iter().flatten() {
                    if !warnings.contains(&w) {
                        warnings.push(w);
                    }
                }
                s.set_active(SCRIPT_NAME).await?;
                Ok(warnings)
            })
            .await?;
        // the warnings only when there are some: the answer is otherwise as it always was
        let mut out = json!({ "ok": true, "script": text });
        if !warnings.is_empty() {
            out["warnings"] = json!(warnings);
        }
        Ok(out)
    }

    pub async fn disable_sieve(&self, account_id: &str) -> Result<Value, Error> {
        let _turn = self.locks.hold(format!("sieve:{account_id}")).await;
        self.with_sieve(account_id, None, async |s| s.set_active("").await).await?;
        Ok(json!({ "ok": true }))
    }

    /// The script the filters make, as the server would get it now.
    pub async fn sieve_script(&self, account_id: &str) -> Result<Value, Error> {
        let stored = self.with_sieve(account_id, None, async |s| s.get(SCRIPT_NAME).await).await?;
        let text = match script::read_config(stored.as_deref()) {
            Some(cfg) => script::build_script(&cfg, &self.identity_emails(account_id).await?),
            None => String::new(),
        };
        Ok(json!({ "script": text }))
    }

    /// Where the Sieve service is, and whether it takes the IMAP login or one of its own.
    pub async fn set_sieve_connection(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let host = zod_string(&mut i, "host").unwrap_or_default();
        let port = match input.get("port") {
            None => {
                i.issue(&["port"], "Invalid input: expected number, received undefined");
                0
            }
            Some(Value::Number(n)) => match n.as_f64() {
                Some(f) if f.fract() != 0.0 => {
                    i.issue(&["port"], "Invalid input: expected int, received number");
                    0
                }
                Some(f) if f < 1.0 => {
                    i.issue(&["port"], "Too small: expected number to be >=1");
                    0
                }
                Some(f) if f > 65535.0 => {
                    i.issue(&["port"], "Too big: expected number to be <=65535");
                    0
                }
                Some(f) => f as i64,
                None => 0,
            },
            Some(v) => {
                i.issue(&["port"], &format!("Invalid input: expected number, received {}", crate::reading::js_type(v)));
                0
            }
        };
        let security = match input.get("security").and_then(Value::as_str).and_then(Security::parse) {
            Some(s) => s,
            None => {
                i.issue(&["security"], "Invalid option: expected one of \"none\"|\"starttls\"|\"tls\"");
                Security::None
            }
        };
        let use_imap_login = match input.get("useImapLogin") {
            None => true,
            Some(Value::Bool(b)) => *b,
            Some(v) => {
                i.issue(
                    &["useImapLogin"],
                    &format!("Invalid input: expected boolean, received {}", crate::reading::js_type(v)),
                );
                true
            }
        };
        let username = zod_string(&mut i, "username").unwrap_or_default();
        let password = zod_string(&mut i, "password");
        i.done()?;

        let a = account_id.to_string();
        let old: Option<(String, i64, String, Option<String>)> = self
            .read(move |c| {
                c.query_row(
                    "select host, port, username, password_enc from sieve_settings where account_id = ?1",
                    [&a],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
            })
            .await?;
        let (imap, _) = self.account_servers(account_id).await?;
        // a login of its own is kept with the server it is for: left blank, that is the mail server as it is now, and
        // it doesn't follow the account to another one later
        let host = if !use_imap_login && host.trim().is_empty() { imap.host.clone() } else { host };
        let wanted = host.trim().to_lowercase();
        let (mut user, mut pw) = (String::new(), None);
        if use_imap_login {
            // the mail password goes only to the mail server itself; any other server gets a login of its own
            if !wanted.is_empty() && wanted != imap.host.to_lowercase() {
                return Err(refuse(
                    Refusal::BadInput,
                    "To use another server for filters, enter its own user name and password.",
                ));
            }
        } else {
            if username.trim().is_empty() {
                return Err(refuse(Refusal::BadInput, "Enter the user name for the Sieve service."));
            }
            user = username.trim().to_string();
            // a blank password keeps the saved one only for the same server, port and login
            let same = old.as_ref().is_some_and(|o| o.2 == user && o.0.to_lowercase() == wanted && o.1 == port);
            pw = match password.filter(|p| !p.is_empty()) {
                Some(p) => Some(self.secrets.seal(&p)?),
                None if same => old.and_then(|o| o.3),
                None => None,
            };
            if pw.is_none() {
                return Err(refuse(Refusal::BadInput, "Enter the password for the Sieve service."));
            }
        }
        let a = account_id.to_string();
        self.read(move |c| {
            c.execute(
                "insert into sieve_settings (account_id, host, port, security, username, password_enc) values (?1, ?2, ?3, ?4, ?5, ?6)
                 on conflict (account_id) do update set host = excluded.host, port = excluded.port, security = excluded.security,
                   username = excluded.username, password_enc = excluded.password_enc",
                params![a, host, port, security.as_str(), user, pw],
            )
        })
        .await?;
        Ok(json!({ "ok": true }))
    }

    /// Runs `f` on the filters' script, reached the way the account's route says. With `expect`, only when the script
    /// is still the one the person saw (through Nextcloud; else a conflict).
    async fn with_sieve<T>(
        &self,
        account_id: &str,
        expect: Option<&str>,
        f: impl AsyncFnOnce(&mut Sieve) -> Result<T, SieveError>,
    ) -> Result<T, Error> {
        let c = self.sieve_conn(account_id).await?;
        let route = self.sieve_route(account_id).await?;
        let r = self.reach_sieve(account_id, &c, &route, expect, false).await;
        let mut s = match r.sieve {
            Some(s) => s,
            None => {
                let why = match (r.direct_error, r.nc) {
                    (Some(d), Some(NcFound::Failed(m))) if m.is_empty() => d,
                    (_, Some(NcFound::Failed(m))) => m,
                    // the way that was meant to work no longer takes the sign-in: that, not that the other way failed
                    (_, Some(NcFound::Revoked)) => filters_nc::REVOKED.into(),
                    (Some(d), _) => d,
                    (None, Some(NcFound::NotConnected)) => {
                        "Filters go through Nextcloud, but Nextcloud is not connected.".into()
                    }
                    (None, Some(NcFound::NoneChosen)) => {
                        "Filters go through Nextcloud, but this mail account uses no Nextcloud.".into()
                    }
                    (None, Some(_)) => "Nextcloud Mail can't manage filters for this account.".into(),
                    (None, None) => "Could not reach the Sieve server".into(),
                };
                let conflict = why.contains("changed in Nextcloud Mail");
                return Err(Error::Refused(if conflict { Refusal::Conflict } else { Refusal::Unavailable }, why));
            }
        };
        let r = f(&mut s).await;
        s.close().await;
        r.map_err(sieve_error)
    }

    /// After a folder was renamed or moved, points the filters that file mail into it (or into its subfolders) at the
    /// new place: filters use `fileinto :create`, so a stale one would quietly bring the old folder back. Waits at
    /// most [`FILTER_WAIT`]; after that the change goes on in the background and the answer says "pending".
    pub(crate) async fn rename_in_filters(&self, account_id: &str, from: &str, to: &str, delim: &str) -> FilterUpdate {
        let me = self.clone();
        let (a, from, to, delim) = (account_id.to_string(), from.to_string(), to.to_string(), delim.to_string());
        let task = tokio::spawn(async move { me.rename_in_filters_now(&a, &from, &to, &delim).await });
        match tokio::time::timeout(FILTER_WAIT, task).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => FilterUpdate { failed: true, ..Default::default() },
            Err(_) => FilterUpdate { pending: true, ..Default::default() },
        }
    }

    async fn rename_in_filters_now(&self, account_id: &str, from: &str, to: &str, delim: &str) -> FilterUpdate {
        let attempt = async || -> Result<FilterUpdate, Error> {
            let own = self.identity_emails(account_id).await?;
            let _turn = self.locks.hold(format!("sieve:{account_id}")).await;
            self.with_sieve(account_id, None, async |s| {
                if !s.list().await?.iter().any(|(n, _)| n == SCRIPT_NAME) {
                    return Ok(FilterUpdate::default());
                }
                let Some(mut cfg) = script::read_config(s.get(SCRIPT_NAME).await?.as_deref()) else {
                    return Ok(FilterUpdate::default());
                };
                let mut out = FilterUpdate::default();
                for a in cfg.rules.iter_mut().flat_map(|r| r.actions.iter_mut()) {
                    if !(a.kind == "move" || a.kind == "copy") || !within(&a.value, from, delim) {
                        continue;
                    }
                    let next = format!("{to}{}", &a.value[from.len()..]);
                    // a path longer than a filter may hold would make the saved filters unreadable: left as it is
                    if next.encode_utf16().count() > MAX_ACTION_VALUE {
                        out.skipped += 1;
                        continue;
                    }
                    a.value = next;
                    out.updated += 1;
                }
                if out.updated > 0 {
                    let text = script::build_script(&cfg, &own);
                    s.check(&text).await?;
                    s.put(SCRIPT_NAME, &text).await?;
                }
                Ok(out)
            })
            .await
        };
        // a Sieve server that doesn't answer once (busy, a dropped connection) gets a second try
        if let Ok(r) = attempt().await {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        match attempt().await {
            Ok(r) => r,
            // no Sieve server for this account (nothing answers, or it doesn't take this login): no filters to update
            Err(Error::Refused(_, m))
                if [
                    "Could not reach the Sieve server",
                    "Timed out connecting",
                    "Could not secure the connection",
                    "did not accept the login",
                ]
                .iter()
                .any(|w| m.contains(w)) =>
            {
                FilterUpdate::default()
            }
            Err(_) => FilterUpdate { failed: true, ..Default::default() },
        }
    }

    /// Changes the app's filters with `change` (which says whether it changed anything) and saves them. Only where they
    /// are what the server uses, or where no filters are switched on and the app has none yet (then they're made and
    /// switched on): filters switched off, or another script in use, are left as they are. True when saved.
    pub(crate) async fn change_filters(
        &self,
        account_id: &str,
        change: impl FnOnce(&mut Config) -> bool + Send,
    ) -> Result<bool, Error> {
        let own = self.identity_emails(account_id).await?;
        let _turn = self.locks.hold(format!("sieve:{account_id}")).await;
        self.with_sieve(account_id, None, async |s| {
            let scripts = s.list().await?;
            let ours = scripts.iter().any(|(n, _)| n == SCRIPT_NAME);
            let active = scripts.iter().find(|(_, a)| *a).map(|(n, _)| n.clone()).unwrap_or_default();
            let mut cfg = match (ours, active.as_str()) {
                (true, SCRIPT_NAME) => match script::read_config(s.get(SCRIPT_NAME).await?.as_deref()) {
                    Some(cfg) => cfg,
                    None => return Ok(false),
                },
                (false, "") => Config::default(),
                _ => return Ok(false),
            };
            if !change(&mut cfg) {
                return Ok(false);
            }
            let text = script::build_script(&cfg, &own);
            s.check(&text).await?;
            s.put(SCRIPT_NAME, &text).await?;
            if active.is_empty() {
                s.set_active(SCRIPT_NAME).await?;
            }
            Ok(true)
        })
        .await
    }

    /// How many filter rules file mail into `path` or a folder inside it (0 when the Sieve service can't be reached
    /// within [`FILTER_WAIT`]).
    pub(crate) async fn filters_using(&self, account_id: &str, path: &str, delim: &str) -> usize {
        let count = async {
            self.with_sieve(account_id, None, async |s| {
                if !s.list().await?.iter().any(|(n, _)| n == SCRIPT_NAME) {
                    return Ok(0);
                }
                let cfg: Option<Config> = script::read_config(s.get(SCRIPT_NAME).await?.as_deref());
                Ok(cfg.map_or(0, |cfg| {
                    cfg.rules
                        .iter()
                        .filter(|r| {
                            r.enabled
                                && r.actions
                                    .iter()
                                    .any(|a| (a.kind == "move" || a.kind == "copy") && within(&a.value, path, delim))
                        })
                        .count()
                }))
            })
            .await
        };
        tokio::time::timeout(FILTER_WAIT, count).await.ok().and_then(Result::ok).unwrap_or(0)
    }
}

fn fallback_key(account_id: &str) -> String {
    format!("sieve-via:{account_id}")
}

/// A List-Id header's identifier: "Rust users <rust-users.lists.example.org>" is "rust-users.lists.example.org".
fn list_id_of(v: &str) -> Option<String> {
    let id = match (v.rfind('<'), v.rfind('>')) {
        (Some(a), Some(b)) if a < b => &v[a + 1..b],
        _ => v,
    };
    let id = id.trim();
    (!id.is_empty() && id.chars().count() <= 200).then(|| id.to_string())
}

impl Core {
    /// `GET /api/messages/:id/filter`: what a filter made from this message can test (the editor offers each to tick).
    /// The mailing list comes from the message's own headers; without the mail server it is left out.
    pub async fn filter_hints(&self, id: &str) -> Result<Value, Error> {
        let m = self.load_message(id).await?;
        let list_id = match self.message_source(id).await {
            Ok(s) => s
                .headers
                .iter()
                .find(|h| h.name.trim().eq_ignore_ascii_case("list-id"))
                .and_then(|h| list_id_of(&h.value)),
            Err(_) => None,
        };
        Ok(
            json!({ "accountId": m.account_id, "from": m.from_addr, "fromName": m.from_name, "to": m.to, "subject": m.subject, "listId": list_id }),
        )
    }
}

/// A string field as zod 4 words it: absent is None, anything but a string an issue.
fn zod_string(i: &mut In<'_>, k: &str) -> Option<String> {
    let before = i.issues.len();
    let v = i.string(k);
    if i.issues.len() > before
        && let Some(last) = i.issues.last_mut()
        && let Some(rest) = last.message.strip_prefix("Expected ")
    {
        last.message = format!("Invalid input: expected {rest}");
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{AccountInput, AccountUpdate, ServerInput};

    fn server(host: &str) -> ServerInput {
        ServerInput {
            host: host.into(),
            port: 993,
            security: "tls".into(),
            username: "me".into(),
            password: "imap-pw".into(),
        }
    }

    #[tokio::test]
    async fn the_mail_password_goes_only_to_the_mail_server_it_is_saved_for() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let input = AccountInput {
            name: "W".into(),
            sender_name: Some("Me".into()),
            email: "me@example.com".into(),
            imap: server("imap.new.example"),
            smtp: server("smtp.new.example"),
            sync_months: None,
        };
        let a = core.add_account(input).await.unwrap().id;
        // "my mail login", saved while the account was on another server
        let id = a.clone();
        core.read(move |c| c.execute("insert into sieve_settings (account_id, host, port, security, username, password_enc) values (?1, 'imap.old.example', 4190, 'starttls', '', null)", [id]))
            .await
            .unwrap();
        let c = core.sieve_conn(&a).await.unwrap();
        assert_eq!(
            (c.c.host.as_str(), c.c.username.as_str(), c.c.password.as_str(), c.separate),
            ("imap.new.example", "me", "imap-pw", false)
        );
        // the mail server's own name, in other letters, is kept as saved
        let id = a.clone();
        core.read(move |c| {
            c.execute("update sieve_settings set host = 'IMAP.new.example' where account_id = ?1", [id])
        })
        .await
        .unwrap();
        assert_eq!(core.sieve_conn(&a).await.unwrap().c.host, "IMAP.new.example");

        // a login of its own, saved with the server left blank: kept with the mail server as it is now
        let own = json!({ "host": "", "port": 4190, "security": "starttls", "useImapLogin": false, "username": "sieve-user", "password": "sieve-pw" });
        core.set_sieve_connection(&a, own).await.unwrap();
        let c = core.sieve_conn(&a).await.unwrap();
        assert_eq!((c.c.host.as_str(), c.c.password.as_str(), c.separate), ("imap.new.example", "sieve-pw", true));
        let id = a.clone();
        let kept: String = core
            .read(move |c| c.query_row("select host from sieve_settings where account_id = ?1", [id], |r| r.get(0)))
            .await
            .unwrap();
        assert_eq!(kept, "imap.new.example");
        // ... and it doesn't follow the account to another server (also for one saved blank by an older version)
        let id = a.clone();
        core.read(move |c| c.execute("update sieve_settings set host = '' where account_id = ?1", [id])).await.unwrap();
        let mut up = AccountUpdate {
            name: "W".into(),
            email: "me@example.com".into(),
            imap: server("imap.third.example"),
            smtp: server("smtp.new.example"),
        };
        up.smtp.password.clear();
        core.update_account(&a, up).await.unwrap();
        let c = core.sieve_conn(&a).await.unwrap();
        assert_eq!((c.c.host.as_str(), c.c.password.as_str()), ("imap.new.example", "sieve-pw"));
    }

    #[test]
    fn list_ids() {
        assert_eq!(
            list_id_of("Rust users <rust-users.lists.example.org>").as_deref(),
            Some("rust-users.lists.example.org")
        );
        assert_eq!(list_id_of(" plain.list.example ").as_deref(), Some("plain.list.example"));
        assert_eq!(list_id_of("<>"), None);
        assert!(within("A/B", "A", "/") && !within("AB", "A", "/"));
    }
}
