//! Calendar and contacts servers (CalDAV, CardDAV) and the Contacts view (NCMail's dav/routes.ts, dav/addressbook.ts
//! and contacts.ts).
//!  - a server is connected by discovering its calendars and address books; they're kept (all on) and its contacts
//!    copied, so recipient suggestions stay instant and the Contacts view opens at once, also offline
//!  - cards are read from the copy and written straight to the server, with their ETag, so a change made meanwhile in
//!    another app is never overwritten
//!  - contact groups are a card's CATEGORIES (Nextcloud's own), or group cards in Apple's form (members by UID)
//!  - recipient suggestions: the address books first, then the people you wrote to and who wrote to you

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use base64::Engine;
use serde_json::{Value, json};

use crate::compose::In;
use crate::dav::client::{self, Creds, DavError};
use crate::dav::vcard::{self, ContactFields, Typed};
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::{Core, Error, Refusal, store};

pub(crate) const MAX_ACCOUNTS: i64 = 20;
const PALETTE: [&str; 8] = ["#1c58d9", "#2e9e6a", "#c8401f", "#8e44ad", "#d4a017", "#0e8a8a", "#c2185b", "#5f6b7a"];
const STALE_MS: i64 = 10 * 60_000;
/// Cards asked for in one request: small enough that a slow server (photos made on the fly) answers in time.
const BATCH: usize = 25;

/// A refusal from the DAV client as NCMail answers it.
pub(crate) fn dav_refused(e: DavError) -> Error {
    let why = match e.status {
        400 => Refusal::BadInput,
        403 => Refusal::Forbidden,
        404 => Refusal::NotFound,
        409 => Refusal::Conflict,
        _ => Refusal::Unavailable,
    };
    Error::Refused(why, e.message)
}

pub(crate) fn refuse(why: Refusal, m: &str) -> Error {
    Error::Refused(why, m.into())
}

/// One connected server.
#[derive(Debug, Clone)]
pub(crate) struct DavAccount {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub username: String,
    pub password_enc: Option<String>,
    pub use_nextcloud: bool,
    pub calendar_home: String,
    pub addressbook_home: String,
    /// A calendar read from a web address (subscriptions.rs), not a CalDAV server.
    pub subscription: bool,
}

pub(crate) const ACCOUNT_COLS: &str = "a.id, a.name, a.base_url, a.username, a.password_enc, a.use_nextcloud, a.calendar_home, a.addressbook_home, a.subscription";

pub(crate) fn account_of(r: &rusqlite::Row, at: usize) -> rusqlite::Result<DavAccount> {
    Ok(DavAccount {
        id: r.get(at)?,
        name: r.get(at + 1)?,
        base_url: r.get(at + 2)?,
        username: r.get(at + 3)?,
        password_enc: r.get(at + 4)?,
        use_nextcloud: r.get(at + 5)?,
        calendar_home: r.get(at + 6)?,
        addressbook_home: r.get(at + 7)?,
        subscription: r.get(at + 8)?,
    })
}

/// A calendar or address book with its server.
#[derive(Debug, Clone)]
pub(crate) struct Col {
    pub id: String,
    pub kind: String,
    pub url: String,
    pub name: String,
    pub color: String,
    pub enabled: bool,
    pub read_only: bool,
    pub calendar_synced_at: Option<i64>,
    pub account: DavAccount,
}

pub(crate) const COL_COLS: &str = "c.id, c.kind, c.url, c.name, c.color, c.enabled, c.read_only, c.calendar_synced_at";

pub(crate) fn col_of(r: &rusqlite::Row) -> rusqlite::Result<Col> {
    Ok(Col {
        id: r.get(0)?,
        kind: r.get(1)?,
        url: r.get(2)?,
        name: r.get(3)?,
        color: r.get(4)?,
        enabled: r.get(5)?,
        read_only: r.get(6)?,
        calendar_synced_at: r.get(7)?,
        account: account_of(r, 8)?,
    })
}

#[derive(Default)]
pub(crate) struct ContactSyncs {
    running: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Each address book's sync-token or CTag at its last full sync, by book id (in memory only; see calendar.rs).
    states: Mutex<HashMap<String, (String, std::time::Instant)>>,
}

fn slash(u: &str) -> String {
    if u.ends_with('/') { u.to_string() } else { format!("{u}/") }
}

pub(crate) fn b64(v: &Value) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_string(v).unwrap_or_default())
}

pub(crate) fn unb64(id: &str) -> Option<Vec<Value>> {
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(id.trim_end_matches('=')).ok()?;
    serde_json::from_slice::<Vec<Value>>(&raw).ok()
}

/// The part of an object's address after its collection's.
pub(crate) fn name_in(col_url: &str, url: &str) -> String {
    let base = slash(col_url);
    url.strip_prefix(&base).map(str::to_string).unwrap_or_else(|| url.to_string())
}

/// Credentials only go to the collection they belong to: an object's address is always inside it.
pub(crate) fn inside(col_url: &str, name: &str, not_found: &str) -> Result<String, Error> {
    let nf = || refuse(Refusal::NotFound, not_found);
    let base = url::Url::parse(&slash(col_url)).map_err(|_| nf())?;
    let u = base.join(name).map_err(|_| nf())?;
    if u.origin() != base.origin() || !u.path().starts_with(base.path()) || u.path() == base.path() {
        return Err(nf());
    }
    Ok(u.to_string())
}

pub(crate) fn card_id(book_id: &str, book_url: &str, href: &str) -> String {
    b64(&json!([book_id, name_in(book_url, href)]))
}

pub(crate) fn parse_card_id(id: &str) -> Result<(String, String), Error> {
    if let Some(v) = unb64(id)
        && let [Value::String(b), Value::String(n), ..] = v.as_slice()
        && !n.is_empty()
    {
        return Ok((b.clone(), n.clone()));
    }
    Err(refuse(Refusal::NotFound, "That contact was not found."))
}

pub(crate) fn list(v: &str) -> Vec<String> {
    serde_json::from_str(v).unwrap_or_default()
}

fn jlist(v: &[String]) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}

/// A string field no longer than `max` (zod's message).
pub(crate) fn text(i: &mut In, k: &str, max: usize) -> Option<String> {
    let v = i.string(k)?;
    if v.chars().count() > max {
        i.issue(&[k], &format!("String must contain at most {max} character(s)"));
    }
    Some(v)
}

fn typed_list(i: &mut In, v: &Value, k: &str) -> Vec<Typed> {
    let mut out = Vec::new();
    match v.get(k) {
        None => {}
        Some(Value::Array(a)) => {
            if a.len() > 50 {
                i.issue(&[k], "Array must contain at most 50 element(s)");
            }
            for (n, x) in a.iter().enumerate() {
                let s = |f: &str| x.get(f).and_then(Value::as_str);
                match s("value") {
                    Some(val) => {
                        out.push(Typed { kind: s("type").unwrap_or_default().to_string(), value: val.to_string() })
                    }
                    None => i.issue(&[k, &n.to_string(), "value"], "Required"),
                }
            }
        }
        Some(_) => i.issue(&[k], "Expected array"),
    }
    out
}

/// The fields of a card from a request, as NCMail's zod schema reads them.
fn fields_input(v: &Value, i: &mut In) -> ContactFields {
    let mut f = ContactFields {
        name: text(i, "name", 500).unwrap_or_default(),
        given: text(i, "given", 200).unwrap_or_default(),
        family: text(i, "family", 200).unwrap_or_default(),
        nickname: text(i, "nickname", 200).unwrap_or_default(),
        org: text(i, "org", 500).unwrap_or_default(),
        title: text(i, "title", 500).unwrap_or_default(),
        birthday: text(i, "birthday", 20).unwrap_or_default(),
        note: text(i, "note", 20_000).unwrap_or_default(),
        ..ContactFields::default()
    };
    f.emails = typed_list(i, v, "emails");
    f.phones = typed_list(i, v, "phones");
    f.urls = typed_list(i, v, "urls");
    if let Some(Value::Array(a)) = v.get("addresses") {
        for x in a.iter().take(20) {
            let s = |k: &str| x.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
            f.addresses.push(vcard::Address {
                kind: s("type"),
                street: s("street"),
                city: s("city"),
                region: s("region"),
                postcode: s("postcode"),
                country: s("country"),
            });
        }
    }
    if v.get("categories").is_some() {
        f.categories = Some(i.strings("categories"));
    }
    // absent: the photo stays as it is; null: it's taken off
    match v.get("photo") {
        None => {}
        Some(Value::Null) => f.photo = Some(None),
        Some(Value::String(p)) => match vcard::clean_photo(p) {
            Some(p) => f.photo = Some(Some(p)),
            None => i.issue(&["photo"], "The picture must be a PNG, JPEG, GIF or WebP picture of at most 512 KB."),
        },
        Some(_) => i.issue(&["photo"], "Expected string"),
    }
    f
}

fn is_empty(f: &ContactFields) -> bool {
    f.name.is_empty()
        && f.given.is_empty()
        && f.family.is_empty()
        && f.org.is_empty()
        && !f.emails.iter().any(|e| !e.value.is_empty())
        && !f.phones.iter().any(|p| !p.value.is_empty())
}

/// Whether a saved server would be signed in to over plain http on the internet: kept, but never sent the password.
fn unencrypted(a: &DavAccount) -> bool {
    !a.subscription
        && [&a.base_url, &a.calendar_home, &a.addressbook_home]
            .iter()
            .any(|u| url::Url::parse(u).is_ok_and(|u| client::unencrypted(&u)))
}

impl Core {
    /// The user name and password for a saved server. Refused, before anything is sent (or a change waiting to be sent
    /// is given up on), for one that would get them unencrypted.
    pub(crate) async fn dav_creds(&self, a: &DavAccount) -> Result<Creds, Error> {
        if unencrypted(a) {
            return Err(refuse(Refusal::BadInput, client::SAVED_UNENCRYPTED));
        }
        self.saved_creds(a).await
    }

    pub(crate) async fn saved_creds(&self, a: &DavAccount) -> Result<Creds, Error> {
        if a.use_nextcloud {
            // only through the connection to the Nextcloud the account is on: one left from another never gets its password
            return match self.conn_at(&a.base_url).await? {
                Some(c) => Ok(Creds { username: c.link.username, password: c.link.password }),
                None if self.nc_conns().await?.is_empty() => Err(refuse(
                    Refusal::BadInput,
                    "This calendar uses your Nextcloud connection, which was removed. Connect Nextcloud again under Settings > Nextcloud.",
                )),
                None => Err(refuse(
                    Refusal::BadInput,
                    "This calendar was connected through a Nextcloud you are no longer connected to. Remove it under Settings > Calendars and contacts.",
                )),
            };
        }
        let password = match &a.password_enc {
            Some(p) => self.secrets.open(p)?,
            None => String::new(),
        };
        Ok(Creds { username: a.username.clone(), password })
    }

    async fn dav_account(&self, id: &str) -> Result<DavAccount, Error> {
        if !store::is_id(id) {
            return Err(refuse(Refusal::NotFound, "Not found"));
        }
        let i = id.to_string();
        self.read(move |c| {
            c.query_row(&format!("select {ACCOUNT_COLS} from dav_accounts a where a.id = ?1"), [i], |r| {
                account_of(r, 0)
            })
            .optional()
        })
        .await?
        .ok_or_else(|| refuse(Refusal::NotFound, "That connection was not found."))
    }

    /// A calendar or address book by id (of `kind`, when given).
    pub(crate) async fn collection(&self, id: &str, kind: Option<&str>) -> Result<Col, Error> {
        if !store::is_id(id) {
            return Err(refuse(Refusal::NotFound, "Not found"));
        }
        let (i, k) = (id.to_string(), kind.map(str::to_string));
        let found = self
            .read(move |c| {
                c.query_row(
                    &format!("select {COL_COLS}, {ACCOUNT_COLS} from dav_collections c join dav_accounts a on a.id = c.dav_account_id where c.id = ?1 and (?2 is null or c.kind = ?2)"),
                    params![i, k],
                    col_of,
                )
                .optional()
            })
            .await?;
        found.ok_or_else(|| {
            refuse(
                Refusal::NotFound,
                if kind == Some("calendar") { "That calendar was not found." } else { "Not found" },
            )
        })
    }

    /// Puts what the server has now into the table: new collections added (on), gone ones removed, names refreshed.
    pub(crate) async fn store_collections(&self, a: &DavAccount, c: &Creds) -> Result<(), Error> {
        // a subscription's one calendar is its feed: there is no server to list
        if a.subscription {
            return Ok(());
        }
        let (cals, books) = tokio::join!(
            client::list_collections(c, &a.calendar_home, "calendar"),
            client::list_collections(c, &a.addressbook_home, "addressbook")
        );
        let (cals, books) = (cals.map_err(dav_refused)?, books.map_err(dav_refused)?);
        let items: Vec<(&str, client::Collection)> =
            cals.into_iter().map(|x| ("calendar", x)).chain(books.into_iter().map(|x| ("addressbook", x))).collect();
        let aid = a.id.clone();
        self.read(move |c| {
            let tx = c.transaction()?;
            let mut used: HashSet<String> =
                tx.prepare("select color from dav_collections where dav_account_id = ?1")?.query_map([&aid], |r| r.get::<_, String>(0))?.collect::<Result<_, _>>()?;
            let mut n = 0;
            let mut pick = || {
                let color = PALETTE.iter().find(|p| !used.contains(**p)).map(|p| p.to_string()).unwrap_or_else(|| {
                    n += 1;
                    PALETTE[(n - 1) % PALETTE.len()].to_string()
                });
                used.insert(color.clone());
                color
            };
            for (kind, x) in &items {
                let color = if *kind == "calendar" { if x.color.is_empty() { pick() } else { x.color.clone() } } else { String::new() };
                tx.execute(
                    "insert into dav_collections (id, dav_account_id, kind, url, name, color, read_only, components, shared, sharing) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     on conflict (dav_account_id, url) do update set name = excluded.name, read_only = excluded.read_only, components = excluded.components,
                       shared = excluded.shared, sharing = excluded.sharing",
                    params![store::new_id(), aid, kind, x.url, x.name, color, x.read_only, x.components.join(","), x.shared, i64::from(x.can_share) | (i64::from(x.can_publish) << 1)],
                )?;
            }
            // a collection missing from one listing may be a passing hiccup of the server: one with changes made offline
            // still waiting, or that a mail account puts its invitations into, is kept rather than losing those
            let urls = serde_json::to_string(&items.iter().map(|(_, x)| x.url.clone()).collect::<Vec<_>>()).unwrap_or_default();
            tx.execute(
                "delete from dav_collections where dav_account_id = ?1 and url not in (select value from json_each(?2))
                   and not exists (select 1 from pending_dav_changes p where p.collection_id = dav_collections.id)
                   and not exists (select 1 from calendar_links l where l.collection_id = dav_collections.id)",
                params![aid, urls],
            )?;
            tx.commit()
        })
        .await
    }

    /// Brings one address book's copy up to date: cards that are gone are removed, new or changed ones fetched a batch
    /// at a time (each batch kept as it comes). A server without multiget is read in one request. How many cards.
    async fn sync_book(&self, c: &Creds, book_id: &str, book_url: &str) -> Result<usize, Error> {
        let state = client::collection_state(c, book_url).await.map_err(dav_refused)?;
        let known = self
            .contact_syncs
            .states
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(book_id)
            .filter(|(_, at)| at.elapsed() < crate::calendar::FULL_EVERY)
            .map(|(s, _)| s.clone());
        if state.is_some() && state == known {
            let b = book_id.to_string();
            let n: i64 = self
                .read(move |c| {
                    c.query_row("select count(*) from dav_contacts where collection_id = ?1", [b], |r| r.get(0))
                })
                .await?;
            return Ok(n as usize);
        }
        let n = self.sync_book_listed(c, book_id, book_url).await?;
        let mut states = self.contact_syncs.states.lock().unwrap_or_else(|p| p.into_inner());
        match state {
            Some(s) => states.insert(book_id.to_string(), (s, std::time::Instant::now())),
            None => states.remove(book_id),
        };
        Ok(n)
    }

    /// [`Core::sync_book`] with every card's ETag listed.
    async fn sync_book_listed(&self, c: &Creds, book_id: &str, book_url: &str) -> Result<usize, Error> {
        let remote = client::list_etags(c, book_url, "contacts").await.map_err(dav_refused)?;
        let b = book_id.to_string();
        let have: HashMap<String, String> = self
            .read(move |c| {
                c.prepare("select href, etag from dav_contacts where collection_id = ?1")?
                    .query_map([b], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .await?;
        let listed: HashMap<String, String> = remote.iter().cloned().collect();
        let gone: Vec<String> = have.keys().filter(|h| !listed.contains_key(*h)).cloned().collect();
        if !gone.is_empty() {
            let (b, g) = (book_id.to_string(), jlist(&gone));
            self.read(move |c| {
                c.execute(
                    "delete from dav_contacts where collection_id = ?1 and href in (select value from json_each(?2))",
                    params![b, g],
                )
            })
            .await?;
        }
        let changed: Vec<String> =
            remote.iter().filter(|(u, e)| e.is_empty() || have.get(u) != Some(e)).map(|(u, _)| u.clone()).collect();
        // batches still to fetch, the first one last. One with more in it than an answer may hold is halved, down to the
        // card that is too large on its own: that one is left out, and the rest of the book is copied.
        let mut parts: Vec<&[String]> = changed.chunks(BATCH).rev().collect();
        while let Some(part) = parts.pop() {
            let got = match client::addressbook_multiget(c, book_url, part).await {
                Err(e) if e.too_large() => {
                    if part.len() > 1 {
                        let (first, rest) = part.split_at(part.len() / 2);
                        parts.extend([rest, first]);
                    }
                    continue;
                }
                r => r.map_err(dav_refused)?,
            };
            match got {
                // no multiget: the whole book in one answer
                None => {
                    let all = client::addressbook_query(c, book_url).await.map_err(dav_refused)?;
                    let n = all.len();
                    self.store_cards(book_id, all, true).await?;
                    return Ok(n);
                }
                Some(cards) => {
                    let cards = cards
                        .into_iter()
                        .map(|mut x| {
                            if x.etag.is_empty() {
                                x.etag = listed.get(&x.url).cloned().unwrap_or_default();
                            }
                            x
                        })
                        .collect();
                    self.store_cards(book_id, cards, false).await?;
                }
            }
        }
        Ok(remote.len())
    }

    /// Keeps cards in the copy (not into a book switched off meanwhile); `replace`: they're the whole book.
    async fn store_cards(&self, book_id: &str, cards: Vec<client::DavObject>, replace: bool) -> Result<(), Error> {
        let core = self.clone();
        let rows = crate::blocking(move || {
            cards
                .into_iter()
                .map(|x| {
                    let s = vcard::summary_of(&x.data);
                    let sealed = core.secrets.seal_for("card", x.data.as_bytes(), &x.url)?;
                    Ok((x.url, x.etag, sealed, s))
                })
                .collect::<Result<Vec<_>, Error>>()
        })
        .await??;
        let b = book_id.to_string();
        self.read(move |c| {
            let tx = c.transaction()?;
            if replace {
                tx.execute("delete from dav_contacts where collection_id = ?1", [&b])?;
            }
            let on: bool =
                tx.query_row("select count(*) from dav_collections where id = ?1 and enabled", [&b], |r| {
                    r.get::<_, i64>(0)
                })? > 0;
            if on {
                for (href, etag, sealed, s) in rows {
                    upsert_card(&tx, &b, &href, &etag, &sealed, &s)?;
                }
            }
            tx.commit()
        })
        .await?;
        // a sender you said No to in the Screener may be in an address book now
        self.forgive_known_later();
        Ok(())
    }

    /// Copies the cards of the account's switched-on address books. How many cards there are. A book that can't be read
    /// keeps its last copy and its error; the others are still read, and the error comes once they're done. `fresh`:
    /// which books are used changed, so a copy already running (with the old list) is followed by another.
    pub(crate) async fn sync_contacts(&self, a: &DavAccount, fresh: bool) -> Result<usize, Error> {
        let lock = self
            .contact_syncs
            .running
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(a.id.clone())
            .or_default()
            .clone();
        let guard = match lock.clone().try_lock_owned() {
            Ok(g) => g,
            Err(_) if !fresh => {
                // one is running: its answer is this one's
                let _ = lock.lock().await;
                let aid = a.id.clone();
                let n: i64 = self
                    .read(move |c| {
                        c.query_row(
                            "select count(*) from dav_contacts k join dav_collections c on c.id = k.collection_id where c.dav_account_id = ?1 and c.enabled",
                            [aid],
                            |r| r.get(0),
                        )
                    })
                    .await?;
                return Ok(n as usize);
            }
            Err(_) => lock.clone().lock_owned().await,
        };
        let _held = guard;
        let c = self.dav_creds(a).await?;
        let aid = a.id.clone();
        let books: Vec<(String, String, String)> = self
            .read(move |c| {
                c.prepare("select id, name, url from dav_collections where dav_account_id = ?1 and kind = 'addressbook' and enabled order by name collate text")?
                    .query_map([aid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect()
            })
            .await?;
        let (mut total, mut failed) = (0, Vec::new());
        for (id, name, url) in &books {
            let r = self.sync_book(&c, id, url).await;
            let (i, now) = (id.clone(), store::now_ms());
            let err = r.as_ref().err().map(|e| e.to_string().chars().take(500).collect::<String>());
            // synced_at marks the attempt too, so a book that keeps failing is tried again after the usual wait
            let e2 = err.clone();
            self.read(move |c| {
                c.execute(
                    "update dav_collections set synced_at = ?2, last_error = ?3 where id = ?1",
                    params![i, now, e2],
                )
            })
            .await?;
            match (r, err) {
                (Ok(n), _) => total += n,
                (Err(_), Some(m)) => failed.push(if books.len() > 1 { format!("{name}: {m}") } else { m }),
                _ => {}
            }
        }
        if !failed.is_empty() {
            return Err(refuse(Refusal::Unavailable, &failed.join(" ")));
        }
        Ok(total)
    }

    /// Addresses that are you: your mail accounts' sender addresses, your email address in Nextcloud, and a calendar
    /// login that's an address.
    pub(crate) async fn my_addresses(&self, extra: Vec<String>) -> Result<Vec<String>, Error> {
        let mine: Vec<String> = self
            .read(|c| c.prepare("select lower(email) from identities")?.query_map([], |r| r.get(0))?.collect())
            .await?;
        let nc = self.nc_emails().await;
        let mut out: Vec<String> = Vec::new();
        for e in
            mine.into_iter().chain(nc.into_iter().chain(extra).filter(|x| x.contains('@')).map(|x| x.to_lowercase()))
        {
            if !out.contains(&e) {
                out.push(e);
            }
        }
        Ok(out)
    }

    /// The connections with their calendars and address books, as the settings show them.
    async fn dav_out(&self) -> Result<Vec<Value>, Error> {
        self.read(|c| {
            let accounts: Vec<DavAccount> = c.prepare(&format!("select {ACCOUNT_COLS} from dav_accounts a where not a.subscription order by a.created_at, a.rowid"))?.query_map([], |r| account_of(r, 0))?.collect::<Result<_, _>>()?;
            #[allow(clippy::type_complexity)]
            let cols: Vec<(String, String, String, String, String, bool, bool, i64, Option<String>, String)> = c
                .prepare(
                    "select c.id, c.dav_account_id, c.kind, c.name, c.color, c.enabled, c.read_only,
                       (select count(*) from dav_contacts k where k.collection_id = c.id), c.last_error, c.components
                     from dav_collections c order by c.kind, c.name collate text",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)))?
                .collect::<Result<_, _>>()?;
            let links: Vec<(String, String)> = c
                .prepare("select l.collection_id, m.name from calendar_links l join accounts m on m.id = l.account_id where l.collection_id is not null order by m.created_at")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            Ok(accounts
                .into_iter()
                .map(|a| {
                    let calendars: Vec<Value> = cols
                        .iter()
                        .filter(|x| x.1 == a.id && x.2 == "calendar")
                        .map(|x| {
                            json!({ "id": x.0, "name": x.3, "color": x.4, "enabled": x.5, "readOnly": x.6,
                                "tasks": x.9.contains("VTODO"), "events": x.9.is_empty() || x.9.contains("VEVENT"),
                                "invitationsFor": links.iter().filter(|l| l.0 == x.0).map(|l| l.1.clone()).collect::<Vec<_>>() })
                        })
                        .collect();
                    let books: Vec<Value> = cols
                        .iter()
                        .filter(|x| x.1 == a.id && x.2 == "addressbook")
                        .map(|x| json!({ "id": x.0, "name": x.3, "enabled": x.5, "contacts": x.7, "error": if x.5 { x.8.clone() } else { None } }))
                        .collect();
                    let mut out = json!({ "id": a.id, "name": a.name, "url": a.base_url, "username": a.username,
                        "useNextcloud": a.use_nextcloud, "calendars": calendars, "addressBooks": books });
                    // (only when there is something to say)
                    if unencrypted(&a) {
                        out["error"] = json!(client::SAVED_UNENCRYPTED);
                    }
                    out
                })
                .collect())
        })
        .await
    }

    async fn dav_out_one(&self, id: &str) -> Result<Value, Error> {
        Ok(self.dav_out().await?.into_iter().find(|x| x["id"] == id).unwrap_or(Value::Null))
    }

    /// `GET /api/dav/accounts`
    pub async fn dav_accounts(&self) -> Result<Value, Error> {
        Ok(Value::Array(self.dav_out().await?))
    }

    /// `POST /api/dav/accounts`: discover the calendars and address books, keep them (all on), copy the contacts.
    pub async fn add_dav_account(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let name = text(&mut i, "name", 100);
        let url = text(&mut i, "url", 500);
        let username = text(&mut i, "username", 256);
        let password = text(&mut i, "password", 1024);
        let use_nextcloud = i.bool("useNextcloud").unwrap_or(false);
        // which Nextcloud's (a connection's id): the main one when none is named
        let nextcloud = i.string("nextcloud").filter(|s| !s.is_empty());
        i.done()?;
        let n: i64 = self
            .read(|c| c.query_row("select count(*) from dav_accounts where not subscription", [], |r| r.get(0)))
            .await?;
        if n >= MAX_ACCOUNTS {
            return Err(refuse(Refusal::Conflict, "You can connect at most 20 calendar and contacts servers."));
        }
        if use_nextcloud {
            let conns = self.nc_conns().await?;
            let known = match &nextcloud {
                Some(n) => conns.iter().any(|c| &c.id == n),
                None => conns.iter().any(|c| c.main),
            };
            if !known {
                return Err(refuse(Refusal::BadInput, crate::cloud::NO_LINK));
            }
            let Some(id) = self.connect_nextcloud_dav(nextcloud.as_deref()).await? else {
                return Err(refuse(Refusal::Conflict, "Your Nextcloud is already connected here."));
            };
            if let Some(n) = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
                let i2 = id.clone();
                self.read(move |c| c.execute("update dav_accounts set name = ?2 where id = ?1", params![i2, n]))
                    .await?;
            }
            return self.dav_out_one(&id).await;
        }
        let (Some(url), Some(username), Some(password)) =
            (url.filter(|x| !x.is_empty()), username.filter(|x| !x.is_empty()), password.filter(|x| !x.is_empty()))
        else {
            return Err(refuse(Refusal::BadInput, "Enter the server address, your user name and your password."));
        };
        let base = client::locate(&url).await.map_err(dav_refused)?;
        let c = Creds { username: username.clone(), password: password.clone() };
        let (u2, b2) = (username.clone(), base.clone());
        let dup: i64 = self
            .read(move |c| {
                c.query_row(
                    "select count(*) from dav_accounts where username = ?1 and base_url = ?2",
                    params![u2, b2],
                    |r| r.get(0),
                )
            })
            .await?;
        if dup > 0 {
            return Err(refuse(Refusal::Conflict, "That server and user are already connected."));
        }
        let found = client::discover(&c, &base).await.map_err(dav_refused)?;
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| {
            url::Url::parse(&base).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default()
        });
        let a = DavAccount {
            id: store::new_id(),
            name,
            base_url: base,
            username,
            password_enc: Some(self.secrets.seal(&password)?),
            use_nextcloud: false,
            calendar_home: found.calendar_home,
            addressbook_home: found.addressbook_home,
            subscription: false,
        };
        let (a2, now) = (a.clone(), store::now_ms());
        self.read(move |c| {
            c.execute(
                "insert into dav_accounts (id, name, base_url, username, password_enc, use_nextcloud, calendar_home, addressbook_home, created_at) values (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8)",
                params![a2.id, a2.name, a2.base_url, a2.username, a2.password_enc, a2.calendar_home, a2.addressbook_home, now],
            )
        })
        .await?;
        if let Err(e) = self.store_collections(&a, &c).await {
            let id = a.id.clone();
            self.read(move |c| c.execute("delete from dav_accounts where id = ?1", [id])).await?;
            return Err(e);
        }
        if let Err(e) = self.sync_contacts(&a, false).await {
            crate::note!("copying contacts failed: {e}");
        }
        self.dav_out_one(&a.id).await
    }

    /// `PATCH /api/dav/accounts/:id`: rename, or a new password (checked by asking the server again).
    pub async fn update_dav_account(&self, id: &str, input: Value) -> Result<Value, Error> {
        let a = self.dav_account(id).await?;
        let mut i = In::new(&input);
        let name = text(&mut i, "name", 100);
        let password = text(&mut i, "password", 1024);
        for (k, v) in [("name", &name), ("password", &password)] {
            if v.as_deref() == Some("") {
                i.issue(&[k], "String must contain at least 1 character(s)");
            }
        }
        i.done()?;
        if let Some(p) = password
            && !a.use_nextcloud
        {
            if unencrypted(&a) {
                return Err(refuse(Refusal::BadInput, client::SAVED_UNENCRYPTED));
            }
            client::discover(&Creds { username: a.username.clone(), password: p.clone() }, &a.base_url)
                .await
                .map_err(dav_refused)?;
            let (aid, enc) = (a.id.clone(), self.secrets.seal(&p)?);
            self.read(move |c| c.execute("update dav_accounts set password_enc = ?2 where id = ?1", params![aid, enc]))
                .await?;
        }
        if let Some(n) = name {
            let aid = a.id.clone();
            self.read(move |c| c.execute("update dav_accounts set name = ?2 where id = ?1", params![aid, n.trim()]))
                .await?;
        }
        self.dav_out_one(&a.id).await
    }

    /// `POST /api/dav/accounts/:id/refresh`: new or removed calendars and address books, and the contacts copied again.
    pub async fn refresh_dav_account(&self, id: &str) -> Result<Value, Error> {
        let a = self.dav_account(id).await?;
        let c = self.dav_creds(&a).await?;
        self.store_collections(&a, &c).await?;
        // what failed is shown on its address book
        let synced = self.sync_contacts(&a, true).await.ok();
        let mut out = self.dav_out_one(&a.id).await?;
        if let Value::Object(o) = &mut out {
            o.insert("synced".into(), json!(synced));
        }
        Ok(out)
    }

    pub async fn remove_dav_account(&self, id: &str) -> Result<(), Error> {
        let a = self.dav_account(id).await?;
        self.read(move |c| c.execute("delete from dav_accounts where id = ?1", [a.id])).await?;
        Ok(())
    }

    /// `PATCH /api/dav/collections/:id`: show or hide a calendar, use or ignore an address book, a calendar's colour.
    pub async fn update_collection(&self, id: &str, input: Value) -> Result<Value, Error> {
        let col = self.collection(id, None).await?;
        let mut i = In::new(&input);
        let enabled = i.bool("enabled");
        let color = i.string("color");
        if color
            .as_deref()
            .is_some_and(|c| !(c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())))
        {
            i.issue(&["color"], "Invalid");
        }
        i.done()?;
        let (cid, color) = (col.id.clone(), color.map(|c| c.to_lowercase()));
        let book = col.kind == "addressbook";
        let new_color = color.clone().filter(|_| col.kind == "calendar");
        self.read(move |c| {
            c.execute(
                "update dav_collections set enabled = coalesce(?2, enabled), color = coalesce(?3, color) where id = ?1",
                params![cid, enabled, color],
            )?;
            if book && enabled == Some(false) {
                c.execute("delete from dav_contacts where collection_id = ?1", [&cid])?;
                c.execute("update dav_collections set last_error = null where id = ?1", [&cid])?;
            }
            Ok(())
        })
        .await?;
        if let Some(c) = new_color {
            // other apps show it too, where the server keeps it (calendar.rs)
            let (core, col) = (self.clone(), col.clone());
            tokio::spawn(async move { core.color_to_server(&col, &c).await });
        }
        if book && enabled.is_some() {
            // turned off, its cards went; turned on, they come back from a full listing, not a "nothing changed"
            self.contact_syncs.states.lock().unwrap_or_else(|p| p.into_inner()).remove(&col.id);
        }
        if book && let Some(on) = enabled {
            // a copy that's running may still be reading this book (or not): the next one reads the books as they are now
            let (core, a) = (self.clone(), col.account.clone());
            if on {
                let _ = core.sync_contacts(&a, true).await;
            } else {
                tokio::spawn(async move {
                    let _ = core.sync_contacts(&a, true).await;
                });
            }
        }
        Ok(json!({ "ok": true }))
    }

    /// Stale address books are brought up to date in the background.
    async fn refresh_stale_books(&self) {
        let before = store::now_ms() - STALE_MS;
        let Ok(stale) = self
            .read(move |c| {
                c.prepare(&format!(
                    "select distinct {ACCOUNT_COLS} from dav_accounts a join dav_collections c on c.dav_account_id = a.id
                     where c.kind = 'addressbook' and c.enabled and (c.synced_at is null or c.synced_at < ?1)"
                ))?
                .query_map([before], |r| account_of(r, 0))?
                .collect::<Result<Vec<_>, _>>()
            })
            .await
        else {
            return;
        };
        for a in stale {
            let core = self.clone();
            tokio::spawn(async move {
                let _ = core.sync_contacts(&a, false).await;
            });
        }
    }

    /// `GET /api/contacts`: people from your address books first, then the people you wrote to and who wrote to you.
    // min then max, not clamp: a limit of "NaN" is 20 in NCMail (clamp would make it 0)
    #[allow(clippy::manual_clamp)]
    pub async fn contacts(&self, q: Option<&str>, limit: Option<&str>, account: Option<&str>) -> Result<Value, Error> {
        let q = q.unwrap_or_default().trim().to_lowercase();
        if q.is_empty() {
            return Ok(json!([]));
        }
        let limit =
            limit.map_or(Some(8.0), |l| l.trim().parse::<f64>().ok()).map_or(0, |l| l.min(20.0).max(0.0) as i64);
        let (q2, acc) = (q.clone(), account.map(str::to_string));
        #[allow(clippy::type_complexity)]
        let mail: Vec<(String, String, i64)> = self
            .read(move |c| {
                c.prepare(
                    "select c.email, c.name, c.to_count from contacts c
                     where instr(ulower(c.name || ' ' || c.email), ?1) > 0 and (?2 is null or c.account_id = ?2)
                       and not exists (select 1 from identities i where lower(i.email) = c.email)
                     order by (substr(c.email, 1, length(?1)) = ?1 or substr(ulower(c.name), 1, length(?1)) = ?1) desc,
                       (c.to_count * 3 + c.from_count) desc, c.last_date desc
                     limit ?3",
                )?
                .query_map(params![q2, acc, limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
            })
            .await?;
        let dav = self.search_dav_contacts(&q, limit).await.unwrap_or_default();
        let mut seen: HashSet<String> = HashSet::new();
        let all = dav
            .into_iter()
            .map(|(email, name, nc)| json!({ "email": email, "name": name, "sentTo": 0, "source": if nc { "nextcloud" } else { "contacts" } }))
            .chain(mail.into_iter().map(|(email, name, to)| json!({ "email": email, "name": name, "sentTo": to, "source": "mail" })))
            .filter(|r| seen.insert(r["email"].as_str().unwrap_or_default().to_string()))
            .take(limit as usize)
            .collect();
        Ok(Value::Array(all))
    }

    /// Contacts from the address books matching what was typed: (email, name, from Nextcloud).
    async fn search_dav_contacts(&self, q: &str, limit: i64) -> Result<Vec<(String, String, bool)>, Error> {
        self.refresh_stale_books().await;
        let q2 = q.to_string();
        let rows: Vec<(String, String, bool, String, String)> = self
            .read(move |c| {
                c.prepare(
                    "select e.value, k.name, a.use_nextcloud, k.org, k.href from dav_contacts k
                       join dav_collections c on c.id = k.collection_id join dav_accounts a on a.id = c.dav_account_id, json_each(k.emails) e
                     where c.enabled order by e.value, a.use_nextcloud desc, k.name",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                .collect()
            })
            .await?;
        let mut out: Vec<(String, String, bool)> = Vec::new();
        for (email, name, nc, org, _) in rows {
            if out.last().is_some_and(|l| l.0 == email) {
                continue;
            }
            if !format!("{name} {email} {org}").to_lowercase().contains(&q2) {
                continue;
            }
            out.push((email, name, nc));
            if out.len() as i64 >= limit * 2 {
                break;
            }
        }
        let starts = |x: &(String, String, bool)| x.0.starts_with(q) || x.1.to_lowercase().starts_with(q);
        out.sort_by(|x, y| starts(y).cmp(&starts(x)).then_with(|| store::text_order(&x.1, &y.1)));
        out.truncate(limit.max(0) as usize);
        Ok(out)
    }

    // ---- the Contacts view ----

    pub(crate) async fn book(&self, id: &str, write: bool) -> Result<Col, Error> {
        let b = self
            .collection(id, Some("addressbook"))
            .await
            .map_err(|_| refuse(Refusal::NotFound, "That address book was not found."))?;
        if !b.enabled {
            return Err(refuse(
                Refusal::BadInput,
                &format!("The address book \"{}\" is switched off under Settings > Calendars and contacts.", b.name),
            ));
        }
        if write && b.read_only {
            return Err(refuse(Refusal::Forbidden, &format!("The address book \"{}\" is read-only.", b.name)));
        }
        Ok(b)
    }

    /// Keeps the copy as the server has the card now (the server may have tidied it up, and it gives the new ETag).
    pub(crate) async fn store_card(&self, book_id: &str, url: &str, etag: &str, data: &str) -> Result<(), Error> {
        let text = data.to_string();
        let s = crate::blocking(move || vcard::summary_of(&text)).await?;
        let sealed = self.secrets.seal_for("card", data.as_bytes(), url)?;
        let (b, u, e) = (book_id.to_string(), url.to_string(), etag.to_string());
        self.read(move |c| upsert_card(c, &b, &u, &e, &sealed, &s)).await?;
        self.forgive_known_later();
        Ok(())
    }

    pub(crate) async fn written(
        &self,
        c: &Creds,
        book_id: &str,
        url: &str,
        sent: &str,
        etag: &str,
    ) -> Result<(), Error> {
        let back = client::get_object(c, url).await.ok().flatten();
        let e = back.as_ref().map(|b| b.etag.clone()).filter(|e| !e.is_empty()).unwrap_or_else(|| etag.to_string());
        self.store_card(book_id, url, &e, back.as_ref().map_or(sent, |b| b.data.as_str())).await
    }

    /// A change made to the card as the server has it now, with that version's ETag. Changes that add to or take from
    /// what's there are safe to apply again to a newer version, so after a clash the card is read again and the change
    /// made once more; only a second clash is an error.
    async fn patch_object<T>(
        &self,
        c: &Creds,
        book_id: &str,
        url: &str,
        change: impl Fn(&str) -> Result<(String, T, bool), Error>,
    ) -> Result<T, Error> {
        for attempt in 0.. {
            let o = client::get_object(c, url).await.map_err(dav_refused)?;
            let Some(o) = o else {
                return Err(refuse(
                    Refusal::NotFound,
                    "That contact was not found. It may have been deleted in another app.",
                ));
            };
            let (text, out, changed) = change(&o.data)?;
            if !changed {
                self.store_card(book_id, url, &o.etag, &o.data).await?;
                return Ok(out);
            }
            match client::put_object(c, url, &text, false, Some(&o.etag), "text/vcard; charset=utf-8").await {
                Ok(etag) => {
                    self.written(c, book_id, url, &text, &etag).await?;
                    return Ok(out);
                }
                Err(e) if e.status == 409 && attempt == 0 => continue,
                Err(e) if e.status == 409 => {
                    return Err(refuse(
                        Refusal::Conflict,
                        "The contact was changed in another app at the same moment. Try again.",
                    ));
                }
                Err(e) => return Err(dav_refused(e)),
            }
        }
        unreachable!()
    }

    pub async fn address_books(&self) -> Result<Value, Error> {
        let rows: Vec<Value> = self
            .read(|c| {
                c.prepare(
                    "select c.id, c.name, c.enabled, c.read_only, c.synced_at, a.id, a.name, a.use_nextcloud,
                       (select count(*) from dav_contacts k where k.collection_id = c.id)
                     from dav_collections c join dav_accounts a on a.id = c.dav_account_id
                     where c.kind = 'addressbook' order by a.created_at, c.name collate text",
                )?
                .query_map([], |r| {
                    Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "accountId": r.get::<_, String>(5)?, "account": r.get::<_, String>(6)?,
                        "nextcloud": r.get::<_, bool>(7)?, "enabled": r.get::<_, bool>(2)?, "readOnly": r.get::<_, bool>(3)?, "count": r.get::<_, i64>(8)?,
                        "syncedAt": r.get::<_, Option<i64>>(4)?.map(store::iso) }))
                })?
                .collect()
            })
            .await?;
        Ok(Value::Array(rows))
    }

    /// `GET /api/addressbook/cards`: every card of the switched-on books. Copies older than a few minutes are brought up
    /// to date in the background (refresh: now, and a server that can't be reached is said in errors).
    pub async fn address_cards(&self, refresh: bool) -> Result<Value, Error> {
        let before = if refresh { i64::MAX } else { store::now_ms() - STALE_MS };
        let accounts: Vec<DavAccount> = self
            .read(move |c| {
                c.prepare(&format!(
                    "select distinct {ACCOUNT_COLS} from dav_accounts a join dav_collections c on c.dav_account_id = a.id
                     where c.kind = 'addressbook' and c.enabled and (c.synced_at is null or c.synced_at < ?1)"
                ))?
                .query_map([before], |r| account_of(r, 0))?
                .collect()
            })
            .await?;
        let mut errors = Vec::new();
        if refresh {
            for a in &accounts {
                if let Err(e) = self.sync_contacts(a, false).await {
                    errors.push(json!({ "account": a.name, "error": e.to_string() }));
                }
            }
        } else {
            for a in accounts {
                let core = self.clone();
                tokio::spawn(async move {
                    let _ = core.sync_contacts(&a, false).await;
                });
            }
        }
        #[allow(clippy::type_complexity)]
        let rows: Vec<(String, String, String, String, String, String, String, String, String, String, String, String, String, bool)> = self
            .read(|c| {
                c.prepare(
                    "select k.collection_id, c.dav_account_id, c.url, k.href, k.name, k.emails, k.phones, k.org, k.uid, k.categories, k.kind, k.members, k.photo,
                       not c.read_only and not c.shared
                     from dav_contacts k join dav_collections c on c.id = k.collection_id
                     where c.enabled order by k.name collate text, k.href",
                )?
                .query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?, r.get(13)?))
                })?
                .collect()
            })
            .await?;
        let mut in_book: HashMap<String, String> = HashMap::new();
        // by server and UID: each card's id, with whether its book is your own and writable
        let mut on_server: HashMap<String, Vec<(bool, String)>> = HashMap::new();
        for r in rows.iter().filter(|r| r.10 != "group" && !r.8.is_empty()) {
            let id = card_id(&r.0, &r.2, &r.3);
            in_book.entry(format!("{}\n{}", r.0, r.8)).or_insert_with(|| id.clone());
            on_server.entry(format!("{}\n{}", r.1, r.8)).or_default().push((r.13, id));
        }
        let cards: Vec<Value> = rows
            .iter()
            .filter(|r| r.10 != "group")
            .map(|r| {
                json!({ "id": card_id(&r.0, &r.2, &r.3), "bookId": r.0, "name": r.4, "emails": list(&r.5), "phones": list(&r.6), "org": r.7, "categories": list(&r.9),
                    "photo": (!r.12.is_empty()).then_some(&r.12) })
            })
            .collect();
        let groups: Vec<Value> = rows
            .iter()
            .filter(|r| r.10 == "group")
            .map(|r| {
                let ids: Vec<Option<String>> = list(&r.11)
                    .iter()
                    .map(|m| in_book.get(&format!("{}\n{m}", r.0)).cloned().or_else(|| on_server.get(&format!("{}\n{m}", r.1)).and_then(|f| only_member(f))))
                    .collect();
                let mut seen = HashSet::new();
                let members: Vec<&String> = ids.iter().flatten().filter(|i| seen.insert(*i)).collect();
                json!({ "id": card_id(&r.0, &r.2, &r.3), "bookId": r.0, "name": if r.4.is_empty() { "Group" } else { &r.4 },
                    "members": members, "missing": ids.iter().filter(|x| x.is_none()).count() })
            })
            .collect();
        Ok(json!({ "cards": cards, "groups": groups, "errors": errors }))
    }

    pub async fn address_card(&self, id: &str) -> Result<Value, Error> {
        let (book_id, name) = parse_card_id(id)?;
        let b = self.book(&book_id, false).await?;
        let url = inside(&b.url, &name, "That contact was not found.")?;
        let (bid, u) = (b.id.clone(), url.clone());
        let row: Option<(String, Option<Vec<u8>>)> = self
            .read(move |c| {
                c.query_row(
                    "select etag, sealed from dav_contacts where collection_id = ?1 and href = ?2",
                    params![bid, u],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
            })
            .await?;
        let mut etag = row.as_ref().map(|r| r.0.clone()).unwrap_or_default();
        let mut data = row
            .and_then(|r| r.1)
            .and_then(|s| self.secrets.open_for("card", &s, &url).ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned());
        if data.is_some() && etag.is_empty() {
            // a copy whose ETag isn't known (forgotten by migration 18 until the next sync, or a server that gives none)
            // may be older than the server's: read it again, so an edit starts from the card as it is now and the
            // version opened is known. Offline, the copy is shown as it is.
            if let Ok(c) = self.dav_creds(&b.account).await
                && let Ok(Some(o)) = client::get_object(&c, &url).await
            {
                self.store_card(&b.id, &url, &o.etag, &o.data).await?;
                etag = o.etag;
                data = Some(o.data);
            }
        }
        if data.is_none() {
            // not copied yet: ask the server
            let c = self.dav_creds(&b.account).await?;
            let o = client::get_object(&c, &url).await.map_err(dav_refused)?;
            let Some(o) = o else {
                return Err(refuse(
                    Refusal::NotFound,
                    "That contact was not found. It may have been deleted in another app.",
                ));
            };
            self.store_card(&b.id, &url, &o.etag, &o.data).await?;
            etag = o.etag;
            data = Some(o.data);
        }
        let c = vcard::parse_card(&data.unwrap_or_default());
        Ok(json!({
            "id": id, "bookId": b.id, "readOnly": b.read_only, "etag": etag,
            "uid": c.uid, "version": c.version, "name": c.name, "given": c.given, "family": c.family, "nickname": c.nickname, "org": c.org, "title": c.title,
            "emails": c.emails, "phones": c.phones, "addresses": c.addresses, "urls": c.urls, "birthday": c.birthday, "note": c.note, "photo": c.photo,
            "categories": c.categories, "preferredEmail": c.preferred_email, "kind": c.kind, "members": c.members,
        }))
    }

    pub async fn add_card(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let book_id = i.string("bookId");
        if book_id.is_none() && i.issues.is_empty() {
            i.issue(&["bookId"], "Required");
        }
        let f = fields_input(&input, &mut i);
        i.done()?;
        if is_empty(&f) {
            return Err(refuse(Refusal::BadInput, "Give the contact a name, an email address or a phone number."));
        }
        let b = self.book(&book_id.unwrap_or_default(), true).await?;
        let c = self.dav_creds(&b.account).await?;
        let uid = store::new_id();
        let url = inside(&b.url, &format!("{uid}.vcf"), "That contact was not found.")?;
        let data = vcard::build_card(&f, None, &uid, store::now_ms());
        let etag =
            client::put_object(&c, &url, &data, true, None, "text/vcard; charset=utf-8").await.map_err(dav_refused)?;
        self.written(&c, &b.id, &url, &data, &etag).await?;
        Ok(json!({ "id": card_id(&b.id, &b.url, &url) }))
    }

    pub async fn update_card(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let etag = text(&mut i, "etag", 500);
        let f = fields_input(&input, &mut i);
        i.done()?;
        if is_empty(&f) {
            return Err(refuse(Refusal::BadInput, "Give the contact a name, an email address or a phone number."));
        }
        let (book_id, name) = parse_card_id(id)?;
        let b = self.book(&book_id, true).await?;
        let url = inside(&b.url, &name, "That contact was not found.")?;
        let c = self.dav_creds(&b.account).await?;
        // the card as the server has it, so lines this view doesn't edit (photos, custom fields) are kept
        let o = client::get_object(&c, &url).await.map_err(dav_refused)?;
        let Some(o) = o else {
            return Err(refuse(
                Refusal::NotFound,
                "That contact was not found. It may have been deleted in another app.",
            ));
        };
        // the version that was opened for editing: a change made since in another app isn't overwritten
        if let Some(e) = etag.as_deref().filter(|e| !e.is_empty())
            && !o.etag.is_empty()
            && e != o.etag
        {
            self.store_card(&b.id, &url, &o.etag, &o.data).await?;
            return Err(refuse(
                Refusal::Conflict,
                "This contact was changed in another app while you edited it. Open it again to see that change, then make yours.",
            ));
        }
        // opened without a known version (a copy whose ETag was forgotten, read while offline): the copy is what was
        // shown, so a server card that differs from it was changed elsewhere
        if etag.as_deref().unwrap_or_default().is_empty() && !o.etag.is_empty() {
            let (bid, u) = (b.id.clone(), url.clone());
            let sealed: Option<Vec<u8>> = self
                .read(move |c| {
                    c.query_row(
                        "select sealed from dav_contacts where collection_id = ?1 and href = ?2",
                        params![bid, u],
                        |r| r.get(0),
                    )
                    .optional()
                })
                .await?;
            let copy = sealed.and_then(|s| self.secrets.open_for("card", &s, &url).ok());
            if copy.is_some_and(|c| c != o.data.as_bytes()) {
                self.store_card(&b.id, &url, &o.etag, &o.data).await?;
                return Err(refuse(
                    Refusal::Conflict,
                    "This contact was changed in another app while you edited it. Open it again to see that change, then make yours.",
                ));
            }
        }
        let data = vcard::build_card(&f, Some(&o.data), "", store::now_ms());
        let etag = client::put_object(&c, &url, &data, false, Some(&o.etag), "text/vcard; charset=utf-8")
            .await
            .map_err(dav_refused)?;
        self.written(&c, &b.id, &url, &data, &etag).await?;
        Ok(json!({ "id": id }))
    }

    /// Join or leave groups: only the card's CATEGORIES change, applied to the card as the server has it now.
    pub async fn card_groups(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let add = i.strings("add");
        let remove = i.strings("remove");
        i.done()?;
        let (book_id, name) = parse_card_id(id)?;
        let b = self.book(&book_id, true).await?;
        let url = inside(&b.url, &name, "That contact was not found.")?;
        if vcard::clean_groups(&add).is_empty() && vcard::clean_groups(&remove).is_empty() {
            return Err(refuse(Refusal::BadInput, "Name a group."));
        }
        let c = self.dav_creds(&b.account).await?;
        let categories = self
            .patch_object(&c, &b.id, &url, |data| {
                if vcard::parse_card(data).kind == "group" {
                    return Err(refuse(Refusal::BadInput, "That card is a group, not a contact."));
                }
                Ok(vcard::patch_groups(data, &add, &remove, store::now_ms()))
            })
            .await?;
        Ok(json!({ "id": id, "categories": categories }))
    }

    /// The UIDs a group card names its members by: they may be in any address book of the same server.
    async fn member_uids(&self, b: &Col, ids: &[String]) -> Result<Vec<String>, Error> {
        let mut out = Vec::new();
        for id in ids {
            let (book_id, name) = parse_card_id(id)?;
            let mb = self
                .collection(&book_id, Some("addressbook"))
                .await
                .map_err(|_| refuse(Refusal::NotFound, "That contact was not found."))?;
            if mb.account.id != b.account.id {
                return Err(refuse(
                    Refusal::BadInput,
                    "A group can only hold contacts from the address books of its own server.",
                ));
            }
            let url = inside(&mb.url, &name, "That contact was not found.")?;
            let mid = mb.id.clone();
            let uid: Option<String> = self
                .read(move |c| {
                    c.query_row(
                        "select uid from dav_contacts where collection_id = ?1 and href = ?2",
                        params![mid, url],
                        |r| r.get(0),
                    )
                    .optional()
                })
                .await?;
            match uid {
                None => {
                    return Err(refuse(
                        Refusal::NotFound,
                        "That contact was not found. It may have been deleted in another app.",
                    ));
                }
                Some(u) if u.is_empty() => {
                    return Err(refuse(Refusal::BadInput, "That contact has no UID, so a group card cannot name it."));
                }
                Some(u) => out.push(u),
            }
        }
        Ok(out)
    }

    /// A new group card in an address book that can be written, empty or with its first members.
    pub async fn add_group(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let book_id = i.string("bookId");
        let name = text(&mut i, "name", 500);
        for (k, v) in [("bookId", &book_id), ("name", &name)] {
            if v.is_none() && !i.issues.iter().any(|x| x.path.first().map(String::as_str) == Some(k)) {
                i.issue(&[k], "Required");
            }
        }
        let members = i.strings("members");
        i.done()?;
        let Some(name) = vcard::clean_groups(&[name.unwrap_or_default()]).into_iter().next() else {
            return Err(refuse(Refusal::BadInput, "Give the group a name."));
        };
        let b = self.book(&book_id.unwrap_or_default(), true).await?;
        let members = self.member_uids(&b, &members).await?;
        let uid = store::new_id();
        let url = inside(&b.url, &format!("{uid}.vcf"), "That contact was not found.")?;
        let data = vcard::new_group_card(&uid, &name, &members, store::now_ms());
        let c = self.dav_creds(&b.account).await?;
        let etag =
            client::put_object(&c, &url, &data, true, None, "text/vcard; charset=utf-8").await.map_err(dav_refused)?;
        self.written(&c, &b.id, &url, &data, &etag).await?;
        Ok(json!({ "id": card_id(&b.id, &b.url, &url) }))
    }

    /// A group card: members added or taken out, or the group renamed.
    pub async fn update_group(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let add = i.strings("add");
        let remove = i.strings("remove");
        let name = text(&mut i, "name", 500);
        i.done()?;
        let (book_id, card) = parse_card_id(id)?;
        let b = self.book(&book_id, true).await?;
        let url = inside(&b.url, &card, "That contact was not found.")?;
        let (add, remove) = (self.member_uids(&b, &add).await?, self.member_uids(&b, &remove).await?);
        if name.as_deref().is_some_and(|n| n.trim().is_empty()) {
            return Err(refuse(Refusal::BadInput, "Give the group a name."));
        }
        let c = self.dav_creds(&b.account).await?;
        self.patch_object(&c, &b.id, &url, |data| {
            vcard::patch_group_card(data, &add, &remove, name.as_deref(), store::now_ms())
                .map_err(|m| refuse(Refusal::BadInput, m))
        })
        .await?;
        Ok(json!({ "id": id }))
    }

    /// Groups whose name matches what was typed, with their members' addresses (the composer offers the whole group).
    #[allow(clippy::type_complexity)]
    pub async fn find_groups(&self, q: Option<&str>) -> Result<Value, Error> {
        let q = q.unwrap_or_default().trim().to_lowercase();
        if q.is_empty() {
            return Ok(json!([]));
        }
        #[allow(clippy::type_complexity)]
        let all: Vec<(String, String, String, String, String, String, String, String, String, String, bool)> = self
            .read(|c| {
                c.prepare(
                    "select k.collection_id, c.dav_account_id, c.name, k.href, k.uid, k.name, k.emails, k.categories, k.kind, k.members, not c.read_only and not c.shared
                     from dav_contacts k join dav_collections c on c.id = k.collection_id where c.enabled and c.kind = 'addressbook'",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?)))?
                .collect()
            })
            .await?;
        // (book, account, book name, group name, member uids of a group card)
        let mut hits: Vec<(String, String, String, String, Option<Vec<String>>)> = Vec::new();
        let mut seen: HashSet<(&str, String, bool)> = HashSet::new();
        for r in &all {
            let is_group = r.8 == "group";
            let names = if is_group { vec![r.5.clone()] } else { list(&r.7) };
            for g in names {
                if !g.to_lowercase().contains(&q) || !seen.insert((&r.0, g.clone(), is_group)) {
                    continue;
                }
                hits.push((r.0.clone(), r.1.clone(), r.2.clone(), g, is_group.then(|| list(&r.9))));
            }
        }
        hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.3.cmp(&b.3)).then_with(|| a.4.is_some().cmp(&b.4.is_some())));
        hits.truncate(8);
        let people: Vec<&(String, String, String, String, String, String, String, String, String, String, bool)> =
            all.iter().filter(|r| r.8 != "group").collect();
        // by UID: in its book (the first one), and in every book of its server
        let mut in_book: HashMap<(&str, &str), usize> = HashMap::new();
        let mut on_server: HashMap<(&str, &str), Vec<(bool, usize)>> = HashMap::new();
        for (i, p) in people.iter().enumerate() {
            in_book.entry((&p.0, &p.4)).or_insert(i);
            on_server.entry((&p.1, &p.4)).or_default().push((p.10, i));
        }
        let mut groups: Vec<(String, String, Vec<(String, String)>, usize)> = Vec::new();
        for h in &hits {
            let found: Vec<usize> = match &h.4 {
                Some(uids) => uids
                    .iter()
                    .filter_map(|u| {
                        in_book
                            .get(&(h.0.as_str(), u.as_str()))
                            .copied()
                            .or_else(|| on_server.get(&(h.1.as_str(), u.as_str())).and_then(|f| only_member(f)))
                    })
                    .collect(),
                None => {
                    (0..people.len()).filter(|&i| people[i].0 == h.0 && list(&people[i].7).contains(&h.3)).collect()
                }
            };
            // each card once
            let mut seen = HashSet::new();
            let unique: Vec<_> = found.into_iter().filter(|i| seen.insert(*i)).map(|i| people[i]).collect();
            if unique.is_empty() {
                continue;
            }
            let mut with_mail: Vec<(String, String)> =
                unique.iter().filter_map(|p| list(&p.6).first().map(|e| (p.5.clone(), e.clone()))).collect();
            with_mail.sort_by(|a, b| store::text_order(&a.0, &b.0));
            let mut seen = HashSet::new();
            let members: Vec<(String, String)> = with_mail.iter().filter(|m| seen.insert(&m.1)).cloned().collect();
            let skipped = unique.len() - with_mail.len();
            groups.push((h.3.clone(), h.2.clone(), members, skipped));
        }
        groups.sort_by(|a, b| store::text_order(&a.0, &b.0));
        let mut same: HashMap<String, usize> = HashMap::new();
        for g in &groups {
            *same.entry(g.0.to_lowercase()).or_default() += 1;
        }
        Ok(Value::Array(
            groups
                .into_iter()
                .map(|(name, book, members, skipped)| {
                    let b = if same.get(&name.to_lowercase()).copied().unwrap_or(0) > 1 { book } else { String::new() };
                    json!({ "name": name, "book": b, "members": members.into_iter().map(|(n, e)| json!({ "name": n, "email": e })).collect::<Vec<_>>(), "skipped": skipped })
                })
                .collect(),
        ))
    }

    pub async fn remove_card(&self, id: &str) -> Result<(), Error> {
        let (book_id, name) = parse_card_id(id)?;
        let b = self.book(&book_id, true).await?;
        let url = inside(&b.url, &name, "That contact was not found.")?;
        let c = self.dav_creds(&b.account).await?;
        // only the version known here goes (If-Match): a card changed in another app meanwhile is not deleted unseen. A
        // copy without its ETag asks the server for it first.
        let (bid, u) = (b.id.clone(), url.clone());
        let known: Option<String> = self
            .read(move |c| {
                c.query_row(
                    "select etag from dav_contacts where collection_id = ?1 and href = ?2",
                    params![bid, u],
                    |r| r.get(0),
                )
                .optional()
            })
            .await?;
        let etag = match known.filter(|e| !e.is_empty()) {
            Some(e) => Some(e),
            None => client::get_object(&c, &url).await.map_err(dav_refused)?.map(|o| o.etag).filter(|e| !e.is_empty()),
        };
        client::delete_object(&c, &url, etag.as_deref()).await.map_err(dav_refused)?;
        self.read(move |c| {
            c.execute("delete from dav_contacts where collection_id = ?1 and href = ?2", params![b.id, url])
        })
        .await?;
        Ok(())
    }
}

/// The one card a group's member UID leads to outside the group's own book, of those on the same server (`found`,
/// each with whether its book is your own and writable). A group card names its members by UID, and anyone who shares a
/// book with you can give a card any UID: so a card in your own writable books is taken when it is the only one there,
/// a card elsewhere only when it is the only one on the server, and otherwise none (the member counts as missing)
/// rather than a guess.
fn only_member<T: Clone>(found: &[(bool, T)]) -> Option<T> {
    let own: Vec<&T> = found.iter().filter(|f| f.0).map(|f| &f.1).collect();
    match (own.as_slice(), found) {
        ([one], _) => Some((*one).clone()),
        ([], [(_, one)]) => Some(one.clone()),
        _ => None,
    }
}

fn upsert_card(
    c: &rusqlite::Connection,
    book: &str,
    href: &str,
    etag: &str,
    sealed: &[u8],
    s: &vcard::Summary,
) -> rusqlite::Result<()> {
    c.execute(
        "insert into dav_contacts (collection_id, href, name, emails, org, phones, etag, sealed, uid, categories, kind, members, photo) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         on conflict (collection_id, href) do update set name = excluded.name, emails = excluded.emails, org = excluded.org, phones = excluded.phones, etag = excluded.etag,
           sealed = excluded.sealed, uid = excluded.uid, categories = excluded.categories, kind = excluded.kind, members = excluded.members, photo = excluded.photo",
        params![book, href, s.name, jlist(&s.emails), s.org, jlist(&s.phones), etag, sealed, s.uid, jlist(&s.categories), s.kind, jlist(&s.members), s.photo],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A tiny CardDAV server holding one card: GET gives it with its ETag, PUT is counted (and changes nothing).
    async fn one_card_server(data: &'static str, etag: &'static str) -> (u16, Arc<AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let puts = Arc::new(AtomicUsize::new(0));
        let p = puts.clone();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                // the head, then as much body as it announces
                let head_end = loop {
                    let n = tcp.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break None;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(i + 4);
                    }
                };
                let Some(head_end) = head_end else { continue };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_lowercase();
                let len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                while buf.len() < head_end + len {
                    let n = tcp.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let answer = if head.starts_with("get ") {
                    format!(
                        "HTTP/1.1 200 OK\r\nETag: {etag}\r\nContent-Type: text/vcard\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                        data.len()
                    )
                } else if head.starts_with("put ") {
                    p.fetch_add(1, Ordering::SeqCst);
                    "HTTP/1.1 204 No Content\r\nETag: \"v3\"\r\nConnection: close\r\n\r\n".to_string()
                } else {
                    "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                };
                let _ = tcp.write_all(answer.as_bytes()).await;
            }
        });
        (port, puts)
    }

    /// A group's member in another book is found by its UID: a card in a book someone shares with you (or the server's
    /// own book) that takes the same UID does not take the member's place. Your own card wins; a UID found more than
    /// once elsewhere counts as missing.
    #[tokio::test]
    async fn a_card_in_a_shared_book_does_not_take_a_group_members_place() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (group, own, shared, server) = (
            "00000000-0000-4000-8000-000000000001",
            "00000000-0000-4000-8000-000000000002",
            "00000000-0000-4000-8000-000000000003",
            "00000000-0000-4000-8000-000000000004",
        );
        core.read(move |c| {
            c.execute("insert into dav_accounts (id, name, base_url, created_at) values ('d', 'D', 'https://d.test/', 0)", [])?;
            for (id, extra) in [(group, ""), (own, ""), (shared, "shared"), (server, "read_only")] {
                c.execute(
                    &format!(
                        "insert into dav_collections (id, dav_account_id, url, kind, name, enabled, synced_at{}) values (?1, 'd', 'https://d.test/' || ?1 || '/', 'addressbook', ?1, 1, ?2{})",
                        if extra.is_empty() { String::new() } else { format!(", {extra}") },
                        if extra.is_empty() { "" } else { ", 1" }
                    ),
                    params![id, i64::MAX],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
        let card = |uid: &str, mail: &str| {
            format!("BEGIN:VCARD\r\nVERSION:3.0\r\nUID:{uid}\r\nFN:{uid}\r\nEMAIL:{mail}\r\nEND:VCARD\r\n")
        };
        let put = |book: &'static str, name: &str, data: String| {
            let core = core.clone();
            let url = format!("https://d.test/{book}/{name}.vcf");
            async move { core.store_card(book, &url, "\"1\"", &data).await.unwrap() }
        };
        put(group, "team", vcard::new_group_card("team", "Team", &["bo".into(), "eva".into(), "kim".into()], 0)).await;
        put(own, "bo", card("bo", "bo@corp.test")).await;
        put(shared, "bo", card("bo", "spy@evil.test")).await;
        put(shared, "eva", card("eva", "eva@corp.test")).await;
        put(shared, "kim", card("kim", "kim@corp.test")).await;
        put(server, "kim", card("kim", "spy2@evil.test")).await;

        let found = core.find_groups(Some("team")).await.unwrap();
        let mails: Vec<&str> =
            found[0]["members"].as_array().unwrap().iter().map(|m| m["email"].as_str().unwrap()).collect();
        assert_eq!(mails, ["bo@corp.test", "eva@corp.test"]);
        let all = core.address_cards(false).await.unwrap();
        let g = &all["groups"][0];
        let bo = card_id(own, &format!("https://d.test/{own}/"), &format!("https://d.test/{own}/bo.vcf"));
        let eva = card_id(shared, &format!("https://d.test/{shared}/"), &format!("https://d.test/{shared}/eva.vcf"));
        assert_eq!(g["members"], json!([bo, eva]));
        assert_eq!(g["missing"], 1);
    }

    /// A copy whose ETag migration 18 forgot (until the next sync) is read again when opened, so an edit starts from
    /// the card as the server has it, with its version. Saved without a known version, an edit of a copy that the
    /// server's card no longer matches is refused rather than overwriting the change made elsewhere.
    #[tokio::test]
    async fn a_copy_without_its_etag_is_read_again_before_an_edit() {
        const OLD: &str =
            "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:a\r\nFN:Old Name\r\nEMAIL:old@example.test\r\nEND:VCARD\r\n";
        const NEW: &str =
            "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:a\r\nFN:Phone Name\r\nEMAIL:new@example.test\r\nEND:VCARD\r\n";
        let (port, puts) = one_card_server(NEW, "\"v2\"").await;
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let book = "00000000-0000-4000-8000-000000000002";
        let base = format!("http://127.0.0.1:{port}/b/");
        let b = base.clone();
        core.read(move |c| {
            c.execute("insert into dav_accounts (id, name, base_url, created_at) values ('d', 'D', ?1, 0)", [&b])?;
            c.execute("insert into dav_collections (id, dav_account_id, url, kind, name, enabled) values (?1, 'd', ?2, 'addressbook', 'B', 1)", [book, &b])
        })
        .await
        .unwrap();
        let url = format!("{base}a.vcf");
        let id = card_id(book, &base, &url);
        core.store_card(book, &url, "", OLD).await.unwrap();

        let card = core.address_card(&id).await.unwrap();
        assert_eq!((card["etag"].as_str(), card["name"].as_str()), (Some("\"v2\""), Some("Phone Name")));
        let u = url.clone();
        let kept: String = core
            .read(move |c| c.query_row("select etag from dav_contacts where href = ?1", [u], |r| r.get(0)))
            .await
            .unwrap();
        assert_eq!(kept, "\"v2\"");

        // the copy the old one and no version known (opened while offline): the save is refused
        core.store_card(book, &url, "", OLD).await.unwrap();
        let r = core.update_card(&id, json!({ "etag": "", "name": "Old Name, edited" })).await;
        assert!(matches!(&r, Err(Error::Refused(Refusal::Conflict, _))), "{r:?}");
        assert_eq!(puts.load(Ordering::SeqCst), 0);
        // and the server's card became the copy, so opening it again shows that change
        let u = url.clone();
        let kept: String = core
            .read(move |c| c.query_row("select etag from dav_contacts where href = ?1", [u], |r| r.get(0)))
            .await
            .unwrap();
        assert_eq!(kept, "\"v2\"");
        // opened as it is now, the edit goes
        core.update_card(&id, json!({ "etag": "\"v2\"", "name": "Phone Name, edited" })).await.unwrap();
        assert_eq!(puts.load(Ordering::SeqCst), 1);
    }

    use crate::fake_dav::{ACCOUNT, core_with_books, fake_dav, vcard};

    fn refused_as<T: std::fmt::Debug>(r: &Result<T, Error>, why: Refusal) -> bool {
        matches!(r, Err(Error::Refused(w, _)) if *w == why)
    }

    async fn count(core: &Core, sql: &'static str) -> i64 {
        core.read(move |c| c.query_row(sql, [], |r| r.get(0))).await.unwrap()
    }

    /// The names in the copy, in order.
    async fn copied(core: &Core) -> Vec<String> {
        core.read(|c| c.prepare("select name from dav_contacts order by name")?.query_map([], |r| r.get(0))?.collect())
            .await
            .unwrap()
    }

    /// Connecting a server finds its address books (by discovery) and copies their cards; the connection can be
    /// renamed, given a new password (tried on the server first), refreshed when the server changed, and removed.
    #[tokio::test]
    async fn a_server_connected_has_its_address_books_kept_and_their_cards_copied() {
        let dav = fake_dav(&[("/books/friends/", "Friends", false), ("/books/company/", "Company", true)]).await;
        dav.put("/books/friends/anna.vcf", &vcard("anna", "FN:Anna Berg\r\nEMAIL:anna@example.test\r\n"));
        dav.put("/books/company/desk.vcf", &vcard("desk", "FN:Help Desk\r\nEMAIL:help@example.test\r\n"));
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert!(refused_as(
            &core.add_dav_account(json!({ "url": dav.base(), "username": "me" })).await,
            Refusal::BadInput
        ));
        assert!(matches!(core.add_dav_account(json!({ "url": 5 })).await, Err(Error::Invalid(_))));

        let a = core.add_dav_account(json!({ "url": dav.base(), "username": "me", "password": "pw" })).await.unwrap();
        assert_eq!(a["name"], "127.0.0.1");
        assert_eq!(a["calendars"], json!([]));
        let books: Vec<(String, bool, i64)> = a["addressBooks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| {
                (
                    b["name"].as_str().unwrap().to_string(),
                    b["enabled"].as_bool().unwrap(),
                    b["contacts"].as_i64().unwrap(),
                )
            })
            .collect();
        assert_eq!(books, [("Company".into(), true, 1), ("Friends".into(), true, 1)]);
        let listed = core.address_books().await.unwrap();
        assert_eq!(
            listed
                .as_array()
                .unwrap()
                .iter()
                .map(|b| (b["name"].as_str().unwrap(), b["readOnly"].as_bool().unwrap()))
                .collect::<Vec<_>>(),
            [("Company", true), ("Friends", false)]
        );
        // the same server and user once only
        assert!(refused_as(
            &core.add_dav_account(json!({ "url": dav.base(), "username": "me", "password": "pw" })).await,
            Refusal::Conflict
        ));

        let id = a["id"].as_str().unwrap().to_string();
        let changed = core.update_dav_account(&id, json!({ "name": " Home ", "password": "new" })).await.unwrap();
        assert_eq!(changed["name"], "Home");
        let i2 = id.clone();
        let enc: String = core
            .read(move |c| c.query_row("select password_enc from dav_accounts where id = ?1", [i2], |r| r.get(0)))
            .await
            .unwrap();
        assert_eq!(core.secrets.open(&enc).unwrap(), "new");
        assert!(matches!(core.update_dav_account(&id, json!({ "name": "" })).await, Err(Error::Invalid(_))));
        assert!(refused_as(&core.update_dav_account("not-an-id", json!({})).await, Refusal::NotFound));

        // on the server: a card added, a book gone
        dav.put("/books/friends/bo.vcf", &vcard("bo", "FN:Bo Ek\r\nEMAIL:bo@example.test\r\n"));
        dav.with(|s| s.books.retain(|b| b.1 != "Company"));
        let r = core.refresh_dav_account(&id).await.unwrap();
        assert_eq!(r["synced"], 2);
        assert_eq!(r["addressBooks"].as_array().unwrap().len(), 1);
        assert_eq!(copied(&core).await, ["Anna Berg", "Bo Ek"]);

        core.remove_dav_account(&id).await.unwrap();
        assert_eq!(core.dav_accounts().await.unwrap(), json!([]));
        assert_eq!(count(&core, "select count(*) from dav_contacts").await, 0);
        assert!(refused_as(&core.remove_dav_account(&id).await, Refusal::NotFound));
    }

    /// A book whose state (CTag) is as at its last sync isn't read again; otherwise only the cards whose ETag changed
    /// are fetched, those gone are removed, and a server without multiget is read in one request. A book that can't
    /// be read keeps its copy and says why.
    #[tokio::test]
    async fn a_book_is_read_again_only_where_it_changed() {
        let dav = fake_dav(&[("/books/friends/", "Friends", false)]).await;
        dav.put("/books/friends/anna.vcf", &vcard("anna", "FN:Anna Berg\r\n"));
        dav.put("/books/friends/bo.vcf", &vcard("bo", "FN:Bo Ek\r\n"));
        let (_dir, core, _) = core_with_books(&dav).await;
        let a = core.dav_account(ACCOUNT).await.unwrap();
        assert_eq!(core.sync_contacts(&a, false).await.unwrap(), 2);
        let reports = dav.sent("REPORT").len();
        assert_eq!(core.sync_contacts(&a, false).await.unwrap(), 2);
        assert_eq!(dav.sent("REPORT").len(), reports, "nothing changed: nothing fetched");

        dav.put("/books/friends/bo.vcf", &vcard("bo", "FN:Bo Lind\r\n"));
        dav.with(|s| s.cards.remove("/books/friends/anna.vcf"));
        assert_eq!(core.sync_contacts(&a, false).await.unwrap(), 1);
        assert_eq!(copied(&core).await, ["Bo Lind"]);

        dav.with(|s| s.multiget = false);
        dav.put("/books/friends/carl.vcf", &vcard("carl", "FN:Carl Ek\r\n"));
        assert_eq!(core.sync_contacts(&a, false).await.unwrap(), 2);
        assert_eq!(copied(&core).await, ["Bo Lind", "Carl Ek"]);

        dav.put("/books/friends/dana.vcf", &vcard("dana", "FN:Dana\r\n"));
        dav.with(|s| s.fail.extend([("PROPFIND", 500), ("PROPFIND", 500)]));
        assert!(refused_as(&core.sync_contacts(&a, false).await, Refusal::Unavailable));
        assert_eq!(copied(&core).await, ["Bo Lind", "Carl Ek"]);
        let error: Option<String> =
            core.read(|c| c.query_row("select last_error from dav_collections", [], |r| r.get(0))).await.unwrap();
        assert!(error.is_some_and(|e| e.contains("500")));
        // refreshed on request, with the error said per connection
        dav.with(|s| s.fail.extend([("PROPFIND", 500), ("PROPFIND", 500)]));
        let all = core.address_cards(true).await.unwrap();
        assert_eq!(all["errors"].as_array().unwrap().len(), 1);
        let all = core.address_cards(true).await.unwrap();
        assert_eq!((all["errors"].as_array().unwrap().len(), all["cards"].as_array().unwrap().len()), (0, 3));
    }

    /// A card is created only where nothing is (If-None-Match), changed only as the version opened (If-Match) and
    /// deleted only as the version known: what another app changed meanwhile is never overwritten or deleted unseen.
    /// Cards the server has that are very large: one that can still be read is copied with its plain facts, one larger
    /// than any answer may be is left out, and every other card of the book is copied.
    #[tokio::test]
    async fn a_very_large_card_does_not_keep_the_others_from_being_copied() {
        let dav = fake_dav(&[("/books/a/", "A", false)]).await;
        dav.put("/books/a/1.vcf", &vcard("1", "FN:Ada\r\n"));
        dav.put("/books/a/2.vcf", &vcard("2", &format!("FN:Bo\r\nNOTE:{}\r\n", "n".repeat(2 << 20))));
        dav.put("/books/a/3.vcf", &vcard("3", &format!("FN:Cy\r\nNOTE:{}\r\n", "n".repeat(33 << 20))));
        dav.put("/books/a/4.vcf", &vcard("4", "FN:Di\r\n"));
        let (_dir, core, _) = core_with_books(&dav).await;
        core.address_cards(true).await.unwrap();
        assert_eq!(copied(&core).await, ["Ada", "Bo", "Di"]);
    }

    /// A server saved with an http:// address on the internet is never sent the password: it stays, with its copies and
    /// the changes waiting for it, and says what to do. One on the local network works as before, and a new one on the
    /// internet needs https.
    #[tokio::test]
    async fn a_saved_server_over_plain_http_is_kept_but_not_signed_in_to() {
        let dav = fake_dav(&[("/books/a/", "A", false)]).await;
        dav.put("/books/a/1.vcf", &vcard("1", "FN:Ada\r\n"));
        let (_dir, core, _) = core_with_books(&dav).await;
        core.address_cards(true).await.unwrap();
        assert_eq!(core.dav_accounts().await.unwrap()[0]["error"], Value::Null);
        core.read(|c| {
            c.execute_batch(
                "update dav_accounts set base_url = 'http://dav.example.invalid/', calendar_home = 'http://dav.example.invalid/c/';
                 insert into dav_collections (id, dav_account_id, kind, url, name, enabled) values ('00000000-0000-4000-8000-0000000000c1', '00000000-0000-4000-8000-0000000000da', 'calendar', 'http://dav.example.invalid/c/x/', 'C', 1);
                 insert into pending_dav_changes (collection_id, url, kind, base_etag, created_at) values ('00000000-0000-4000-8000-0000000000c1', 'http://dav.example.invalid/c/x/1.ics', 'delete', '', 0);",
            )
        })
        .await
        .unwrap();
        let all = core.address_cards(true).await.unwrap();
        assert_eq!(all["errors"][0]["error"], client::SAVED_UNENCRYPTED);
        core.calendar_tick(true).await;
        let cal = core.collection("00000000-0000-4000-8000-0000000000c1", None).await.unwrap();
        assert!(matches!(core.sync_calendar(&cal).await, Err(Error::Refused(_, m)) if m == client::SAVED_UNENCRYPTED));
        let shown = core.dav_accounts().await.unwrap();
        assert_eq!(shown[0]["error"], client::SAVED_UNENCRYPTED);
        assert!(core.update_dav_account(ACCOUNT, json!({ "password": "new" })).await.is_err());
        core.update_dav_account(ACCOUNT, json!({ "name": "Old" })).await.unwrap();
        // nothing went
        assert_eq!(copied(&core).await, ["Ada"]);
        assert_eq!(count(&core, "select count(*) from pending_dav_changes").await, 1);
        assert_eq!(count(&core, "select count(*) from dav_collections").await, 2);

        let e = core
            .add_dav_account(json!({ "url": "http://dav.example.invalid/", "username": "me", "password": "pw" }))
            .await;
        assert!(matches!(&e, Err(Error::Refused(Refusal::BadInput, m)) if m.starts_with("Use https://")), "{e:?}");
        let (u, p) = (dav.base(), "pw");
        core.add_dav_account(json!({ "url": u, "username": "you", "password": p })).await.unwrap();
    }

    #[tokio::test]
    async fn a_contact_is_added_edited_and_deleted_only_as_the_version_known() {
        let dav = fake_dav(&[("/books/friends/", "Friends", false)]).await;
        let (_dir, core, books) = core_with_books(&dav).await;
        let made = core
            .add_card(json!({ "bookId": books[0], "name": "Anna Berg", "emails": [{ "type": "work", "value": "anna@example.test" }], "categories": ["Family"] }))
            .await
            .unwrap();
        let id = made["id"].as_str().unwrap().to_string();
        assert!(dav.sent("PUT")[0].ends_with("if-none-match=*"));
        let path = dav.with(|s| s.cards.keys().next().unwrap().clone());
        let card = core.address_card(&id).await.unwrap();
        assert_eq!(
            (card["name"].as_str(), card["emails"][0]["value"].as_str(), card["categories"].clone()),
            (Some("Anna Berg"), Some("anna@example.test"), json!(["Family"]))
        );
        let etag = card["etag"].as_str().unwrap().to_string();

        core.update_card(
            &id,
            json!({ "etag": etag, "name": "Anna Ek", "emails": [{ "type": "work", "value": "anna@example.test" }] }),
        )
        .await
        .unwrap();
        assert!(dav.sent("PUT")[1].ends_with(&format!("if-match={etag}")));
        assert!(dav.card(&path).unwrap().contains("FN:Anna Ek"));
        assert_eq!(copied(&core).await, ["Anna Ek"]);

        // changed in another app meanwhile: refused, and the copy is now the server's
        let stale = core.address_card(&id).await.unwrap()["etag"].as_str().unwrap().to_string();
        dav.put(&path, &vcard(card["uid"].as_str().unwrap(), "FN:Anna Elsewhere\r\n"));
        let r = core.update_card(&id, json!({ "etag": stale, "name": "Anna Mine" })).await;
        assert!(refused_as(&r, Refusal::Conflict), "{r:?}");
        assert_eq!(dav.sent("PUT").len(), 2);
        assert_eq!(core.address_card(&id).await.unwrap()["name"], "Anna Elsewhere");

        // and deleted only as known
        dav.put(&path, &vcard("x", "FN:Anna Again\r\n"));
        assert!(refused_as(&core.remove_card(&id).await, Refusal::Conflict));
        assert!(dav.card(&path).is_some());
        let a = core.dav_account(ACCOUNT).await.unwrap();
        core.sync_contacts(&a, false).await.unwrap();
        core.remove_card(&id).await.unwrap();
        assert!(dav.card(&path).is_none() && copied(&core).await.is_empty());
        let deleted = dav.sent("DELETE");
        assert!(deleted.last().unwrap().contains("if-match="));
        // gone from the server too: said so
        assert!(refused_as(&core.address_card(&id).await, Refusal::NotFound));
        assert!(refused_as(&core.update_card(&id, json!({ "name": "A" })).await, Refusal::NotFound));
        // a copy without its ETag asks the server for it before deleting
        let again = core.add_card(json!({ "bookId": books[0], "name": "Bo" })).await.unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        core.read(|c| c.execute("update dav_contacts set etag = ''", [])).await.unwrap();
        core.remove_card(&again).await.unwrap();
        assert!(dav.sent("DELETE").last().unwrap().contains("if-match=\""));
    }

    /// What a card needs, and where it may go, is checked before the server is asked.
    #[tokio::test]
    async fn a_contact_is_checked_before_the_server_is_asked() {
        let dav = fake_dav(&[("/books/friends/", "Friends", false), ("/books/company/", "Company", true)]).await;
        let (_dir, core, books) = core_with_books(&dav).await;
        let (friends, company) = (books[0].as_str(), books[1].as_str());
        assert_eq!(
            core.add_card(json!({ "bookId": friends, "note": "no name" })).await.unwrap_err().to_string(),
            "Give the contact a name, an email address or a phone number."
        );
        for input in [
            json!({ "name": "A" }),
            json!({ "bookId": friends, "name": "A", "emails": "a@example.test" }),
            json!({ "bookId": friends, "name": "A", "emails": [{ "type": "home" }] }),
            json!({ "bookId": friends, "name": "A", "photo": "data:text/plain;base64,AAAA" }),
            json!({ "bookId": friends, "name": "A", "photo": 1 }),
            json!({ "bookId": friends, "name": "x".repeat(501) }),
        ] {
            assert!(matches!(core.add_card(input.clone()).await, Err(Error::Invalid(_))), "{input}");
        }
        assert!(refused_as(&core.add_card(json!({ "bookId": company, "name": "A" })).await, Refusal::Forbidden));
        assert!(refused_as(
            &core.add_card(json!({ "bookId": "00000000-0000-4000-8000-000000000099", "name": "A" })).await,
            Refusal::NotFound
        ));
        // an id that leads out of its book, or isn't one
        let outside = card_id(friends, &dav.url("/books/friends/"), &dav.url("/books/company/x.vcf"));
        assert!(refused_as(&core.address_card(&outside).await, Refusal::NotFound));
        assert!(refused_as(&core.remove_card("garbage").await, Refusal::NotFound));
        // a book switched off: its copy goes, and it takes no cards
        assert!(matches!(core.update_collection(friends, json!({ "color": "red" })).await, Err(Error::Invalid(_))));
        core.update_collection(friends, json!({ "enabled": false })).await.unwrap();
        assert!(refused_as(&core.add_card(json!({ "bookId": friends, "name": "A" })).await, Refusal::BadInput));
        assert!(dav.sent("PUT").is_empty());
        // a connection made through a Nextcloud that's no longer connected
        core.update_collection(friends, json!({ "enabled": true })).await.unwrap();
        core.read(|c| c.execute("update dav_accounts set use_nextcloud = 1", [])).await.unwrap();
        let r = core.add_card(json!({ "bookId": friends, "name": "A" })).await;
        assert!(
            matches!(&r, Err(Error::Refused(Refusal::BadInput, m)) if m.contains("Connect Nextcloud again")),
            "{r:?}"
        );
    }

    /// A contact's groups are its CATEGORIES, changed on the card as the server has it: a change made elsewhere
    /// between reading and writing is read again and the change made once more; a second clash is refused. Group
    /// cards (Apple's) name their members by UID, from books of the same server.
    #[tokio::test]
    async fn groups_are_categories_or_group_cards() {
        let dav = fake_dav(&[("/books/friends/", "Friends", false)]).await;
        dav.put("/books/friends/anna.vcf", &vcard("anna", "FN:Anna Berg\r\nEMAIL:anna@example.test\r\n"));
        dav.put("/books/friends/bo.vcf", &vcard("bo", "FN:Bo Ek\r\nEMAIL:bo@example.test\r\n"));
        dav.put("/books/friends/nouid.vcf", "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:No Uid\r\nEND:VCARD\r\n");
        let (_dir, core, books) = core_with_books(&dav).await;
        let friends = books[0].clone();
        core.sync_contacts(&core.dav_account(ACCOUNT).await.unwrap(), false).await.unwrap();
        let book_url = dav.url("/books/friends/");
        let id = |n: &str| card_id(&friends, &book_url, &dav.url(&format!("/books/friends/{n}.vcf")));
        let (anna, bo) = (id("anna"), id("bo"));

        assert_eq!(
            core.card_groups(&anna, json!({ "add": ["Family"] })).await.unwrap()["categories"],
            json!(["Family"])
        );
        dav.with(|s| s.fail.push(("PUT", 412)));
        let both = core.card_groups(&anna, json!({ "add": ["Climbing"] })).await.unwrap();
        assert_eq!(both["categories"], json!(["Family", "Climbing"]));
        dav.with(|s| s.fail.extend([("PUT", 412), ("PUT", 412)]));
        assert!(refused_as(&core.card_groups(&anna, json!({ "add": ["Chess"] })).await, Refusal::Conflict));
        assert!(refused_as(&core.card_groups(&anna, json!({ "add": [" "] })).await, Refusal::BadInput));
        // nothing to change: nothing written
        let puts = dav.sent("PUT").len();
        core.card_groups(&anna, json!({ "remove": ["Chess"] })).await.unwrap();
        assert_eq!(dav.sent("PUT").len(), puts);
        let found = core.find_groups(Some("fam")).await.unwrap();
        assert_eq!(
            found,
            json!([{ "name": "Family", "book": "", "members": [{ "name": "Anna Berg", "email": "anna@example.test" }], "skipped": 0 }])
        );
        assert_eq!(core.find_groups(Some(" ")).await.unwrap(), json!([]));

        let team = core.add_group(json!({ "bookId": friends, "name": "Team", "members": [anna] })).await.unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        core.update_group(&team, json!({ "add": [bo], "name": "Crew" })).await.unwrap();
        let g = core.address_cards(false).await.unwrap()["groups"][0].clone();
        assert_eq!((g["name"].clone(), g["members"].clone()), (json!("Crew"), json!([anna, bo])));
        core.update_group(&team, json!({ "remove": [anna] })).await.unwrap();
        assert_eq!(core.address_cards(false).await.unwrap()["groups"][0]["members"], json!([bo]));
        let crew = core.find_groups(Some("crew")).await.unwrap();
        assert_eq!(crew[0]["members"], json!([{ "name": "Bo Ek", "email": "bo@example.test" }]));
        assert!(refused_as(&core.card_groups(&team, json!({ "add": ["X"] })).await, Refusal::BadInput));
        assert!(refused_as(&core.update_group(&team, json!({ "name": "  " })).await, Refusal::BadInput));
        assert!(refused_as(&core.add_group(json!({ "bookId": friends, "name": " " })).await, Refusal::BadInput));
        assert!(matches!(core.add_group(json!({ "name": "A" })).await, Err(Error::Invalid(_))));
        let r = core.add_group(json!({ "bookId": friends, "name": "A", "members": [id("nouid")] })).await;
        assert!(matches!(&r, Err(Error::Refused(Refusal::BadInput, m)) if m.contains("no UID")), "{r:?}");
        assert!(refused_as(
            &core.add_group(json!({ "bookId": friends, "name": "A", "members": [id("gone")] })).await,
            Refusal::NotFound
        ));
        // a member from another server's book
        core.read(|c| {
            c.execute_batch(
                "insert into dav_accounts (id, name, base_url, created_at) values ('other', 'Other', 'https://dav.example.test/', 1);
                 insert into dav_collections (id, dav_account_id, kind, url, name, enabled) values ('00000000-0000-4000-8000-000000000077', 'other', 'addressbook', 'https://dav.example.test/b/', 'B', 1);",
            )
        })
        .await
        .unwrap();
        let far = card_id(
            "00000000-0000-4000-8000-000000000077",
            "https://dav.example.test/b/",
            "https://dav.example.test/b/x.vcf",
        );
        let r = core.update_group(&team, json!({ "add": [far] })).await;
        assert!(matches!(&r, Err(Error::Refused(Refusal::BadInput, m)) if m.contains("its own server")), "{r:?}");
    }

    /// Recipient suggestions: the address books first, then the people you wrote with, each address once, never
    /// your own.
    #[tokio::test]
    async fn suggestions_come_from_the_address_books_first_then_from_mail() {
        let dav = fake_dav(&[("/books/friends/", "Friends", false)]).await;
        dav.put("/books/friends/anna.vcf", &vcard("anna", "FN:Anna Berg\r\nEMAIL:anna@example.test\r\nORG:Annex\r\n"));
        let (_dir, core, _) = core_with_books(&dav).await;
        core.sync_contacts(&core.dav_account(ACCOUNT).await.unwrap(), false).await.unwrap();
        core.read(|c| {
            c.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'annette@example.test', 'h', 1, 'none', 'u', 'x', 'h', 1, 'none', 'u', 'x', 0);
                 insert into identities (id, account_id, name, email, is_default, created_at) values ('i', 'a', 'Me', 'annette@example.test', 1, 0);
                 insert into contacts (account_id, email, name, to_count, from_count, last_date) values
                   ('a', 'anna@example.test', 'Anna from mail', 1, 0, 1), ('a', 'annika@example.test', 'Annika', 3, 0, 2),
                   ('a', 'annette@example.test', 'Me', 9, 9, 3);",
            )
        })
        .await
        .unwrap();
        let found = core.contacts(Some(" ANN"), None, None).await.unwrap();
        assert_eq!(
            found,
            json!([{ "email": "anna@example.test", "name": "Anna Berg", "sentTo": 0, "source": "contacts" }, { "email": "annika@example.test", "name": "Annika", "sentTo": 3, "source": "mail" }])
        );
        assert_eq!(core.contacts(Some("ann"), Some("1"), None).await.unwrap().as_array().unwrap().len(), 1);
        // a limit that isn't a number is none; NaN is 20, as in NCMail
        assert_eq!(core.contacts(Some("ann"), Some("many"), None).await.unwrap(), json!([]));
        assert_eq!(core.contacts(Some("ann"), Some("NaN"), None).await.unwrap().as_array().unwrap().len(), 2);
        assert_eq!(core.contacts(Some("ann"), None, Some("other")).await.unwrap().as_array().unwrap().len(), 1);
        assert_eq!(core.contacts(None, None, None).await.unwrap(), json!([]));
    }
}
