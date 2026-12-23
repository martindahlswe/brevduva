//! Encryption without homework: making your own OpenPGP key, finding other people's keys by themselves (their
//! provider's Web Key Directory, once you turn that on, and the Autocrypt header in their mail), sending yours along in an Autocrypt header,
//! telling the composer when everyone it writes to can get encrypted mail, and publishing your key through your
//! provider's Web Key Service when it has one.
//!
//! Keys found here are stored with the others (crypto_keys), marked in their `info` with where they came from
//! (`origin`: "wkd" or "autocrypt"); an imported key for the same address always comes first. A key that only came
//! with someone's mail (Autocrypt) is unverified: it is used when you choose to encrypt, never suggested, and a
//! signature by it never shows as Valid (pgp.rs judge; the From header that brought it proves nothing). What Autocrypt keeps
//! about a peer (last_seen, the header's time, prefer-encrypt) is in the same `info`. The settings are per account, in
//! the settings table. No schema change.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::compose::In;
use crate::secure::autocrypt::{self, PeerChange, PeerState};
use crate::secure::types::{ParsedKey, Protocol, StoredKey, addr_of};
use crate::secure::{mime, pgp, wkd};
use crate::store::rusqlite::{OptionalExtension, params};
use crate::store::{self, now_ms};
use crate::{Core, Error, Refusal, blocking};

/// A key server that doesn't answer in this time is taken as having nothing.
const FETCH_TIMEOUT: Duration = Duration::from_secs(6);
/// A key file larger than this is no key file.
const MAX_KEY_BYTES: usize = 512 * 1024;
/// An address with nothing published is asked again after this long.
const MISS_FOR: Duration = Duration::from_secs(6 * 3600);
/// Whether a provider runs a Web Key Service is asked again after this long.
const WKS_FOR: Duration = Duration::from_secs(3600);

fn bad(m: impl Into<String>) -> Error {
    Error::Refused(Refusal::BadInput, m.into())
}

// ------------------------------------------------------------------ settings

/// The account's choices under Settings > (account) > Encryption.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EncryptionSettings {
    /// Ask each recipient's mail provider for their key (its Web Key Directory, at the domain or at
    /// openpgpkey.<domain>), which tells that provider whom you're writing to. Off until you turn it on.
    pub look_up_keys: bool,
    /// Keep the key that comes in the Autocrypt header of people's mail (nothing is asked of anyone). Such a key is
    /// unverified: usable when you choose to encrypt, never suggested.
    pub keep_autocrypt_keys: bool,
    /// Send your own key along in an Autocrypt header (when you have one).
    pub send_autocrypt: bool,
    /// Encrypt by itself when everyone you write to can get encrypted mail.
    pub auto_encrypt: bool,
}

impl Default for EncryptionSettings {
    fn default() -> EncryptionSettings {
        EncryptionSettings { look_up_keys: false, keep_autocrypt_keys: true, send_autocrypt: true, auto_encrypt: false }
    }
}

fn settings_key(account_id: &str) -> String {
    format!("encryption.{account_id}")
}

// ------------------------------------------------------------------ "everyone has a key"

/// How a recipient can be reached with one kind of encryption.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Reach {
    /// No key.
    None,
    /// A key that is a good reason to encrypt: one you imported (or made), or one their provider publishes.
    Key,
    /// Only a key that came with their mail (Autocrypt): nobody vouches for it, so it is usable when you choose to
    /// encrypt, never suggested nor switched on by itself.
    Unverified,
    /// Only a key from an Autocrypt header that their mail stopped carrying long ago: unverified and maybe out of date.
    Stale,
}

/// Every recipient (and there is at least one) has a good key.
pub fn everyone_can(recipients: &[Reach]) -> bool {
    !recipients.is_empty() && recipients.iter().all(|r| *r == Reach::Key)
}

/// The kind of encryption to suggest: OpenPGP when everyone has a key for it, else S/MIME when everyone has a
/// certificate, else none.
pub fn suggestion(pgp: &[Reach], smime: &[Reach]) -> Option<Protocol> {
    if everyone_can(pgp) {
        Some(Protocol::Pgp)
    } else if everyone_can(smime) {
        Some(Protocol::Smime)
    } else {
        None
    }
}

// ------------------------------------------------------------------ lookups in progress

enum Lookup {
    Pending,
    Missed(Instant),
}

fn lookups() -> &'static Mutex<HashMap<String, Lookup>> {
    static L: OnceLock<Mutex<HashMap<String, Lookup>>> = OnceLock::new();
    L.get_or_init(Mutex::default)
}

/// Per provider domain: its Web Key Service submission address (None: it has none), and when that was found out.
type Submissions = Mutex<HashMap<String, (Instant, Option<String>)>>;

fn wks_cache() -> &'static Submissions {
    static W: OnceLock<Submissions> = OnceLock::new();
    W.get_or_init(Mutex::default)
}

/// A key for `addr` is being looked up right now.
pub(crate) fn looking(addr: &str) -> bool {
    matches!(lookups().lock().unwrap_or_else(|p| p.into_inner()).get(addr), Some(Lookup::Pending))
}

enum Fetched {
    Body(Vec<u8>),
    /// The server answered, with no key.
    Answered,
    /// No server there (or none that could be talked to).
    Unreachable,
}

fn client() -> Option<reqwest::Client> {
    crate::dav::use_ring();
    reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()
        .ok()
}

async fn fetch(client: &reqwest::Client, url: &str) -> Fetched {
    let Ok(mut r) = client.get(url).send().await else { return Fetched::Unreachable };
    if !r.status().is_success() {
        return Fetched::Answered;
    }
    let mut body = Vec::new();
    loop {
        match r.chunk().await {
            Ok(Some(c)) => {
                body.extend_from_slice(&c);
                if body.len() > MAX_KEY_BYTES {
                    return Fetched::Answered;
                }
            }
            Ok(None) => break,
            Err(_) => return Fetched::Unreachable,
        }
    }
    if body.is_empty() { Fetched::Answered } else { Fetched::Body(body) }
}

/// The advanced method first; the direct one only when there's no `openpgpkey.` host to ask.
async fn fetch_wkd(addr: &str) -> Option<Vec<u8>> {
    let urls = wkd::wkd_urls(addr)?;
    let client = client()?;
    match fetch(&client, &urls.advanced).await {
        Fetched::Body(b) => return Some(b),
        Fetched::Answered => return None,
        Fetched::Unreachable => {}
    }
    match fetch(&client, &urls.direct).await {
        Fetched::Body(b) => Some(b),
        _ => None,
    }
}

/// The key published for `addr`, if any, and the keys published there that their owners revoked.
async fn wkd_key(addr: &str) -> (Option<ParsedKey>, Vec<ParsedKey>) {
    let Some(data) = fetch_wkd(addr).await else { return (None, Vec::new()) };
    let a = addr.to_string();
    blocking(move || pgp::found_keys(&data, &a, true)).await.unwrap_or_default()
}

/// The provider's submission address, asked once an hour.
async fn submission_address(domain: &str) -> Option<String> {
    let domain = domain.to_lowercase();
    if let Some((at, found)) = wks_cache().lock().unwrap_or_else(|p| p.into_inner()).get(&domain)
        && at.elapsed() < WKS_FOR
    {
        return found.clone();
    }
    let mut found = None;
    if !wkd::reserved_domain(&domain)
        && let Some(client) = client()
    {
        for url in wkd::submission_address_urls(&domain) {
            match fetch(&client, &url).await {
                Fetched::Body(b) => {
                    found = wkd::read_submission_address(&String::from_utf8_lossy(&b));
                    break;
                }
                // an advanced host that answers without one: the provider has none
                Fetched::Answered => break,
                Fetched::Unreachable => {}
            }
        }
    }
    wks_cache().lock().unwrap_or_else(|p| p.into_inner()).insert(domain, (Instant::now(), found.clone()));
    found
}

// ------------------------------------------------------------------ the rows for found keys

/// Where a stored key came from for the address in the query's parameter `address` ("?1"), ranked: imported or made
/// here first, then a provider's directory, then Autocrypt.
pub(crate) fn origin_rank(address: &str) -> String {
    format!(
        "case when {} then 2 when json_extract(k.info, '$.origin') = 'wkd' then 1 else 0 end",
        from_mail_sql(address)
    )
}

/// Whether nothing but their mail says that key `k` is this address's: a key kept from mail, or one a provider's
/// directory has for another of its addresses only (`info.fromMail` names those that came with mail).
fn from_mail_sql(address: &str) -> String {
    format!(
        "(coalesce(json_extract(k.info, '$.origin'), '') = 'autocrypt'
          or exists (select 1 from json_each(k.info, '$.fromMail') where value = {address}))"
    )
}

/// The addresses of a key that only came with mail, though the key itself was found in a provider's directory.
pub(crate) fn from_mail(info: &Value) -> Vec<String> {
    let list = info.get("fromMail").and_then(Value::as_array);
    list.into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

fn peer_of(info: &Value) -> PeerState {
    let n = |k: &str| info.get(k).and_then(Value::as_i64).unwrap_or(0);
    PeerState {
        last_seen: n("lastSeen"),
        autocrypt_timestamp: n("autocryptTimestamp"),
        prefer_encrypt: info.get("preferEncrypt").and_then(Value::as_bool).unwrap_or(false),
    }
}

fn set_peer(info: &mut Value, s: &PeerState) {
    if let Some(o) = info.as_object_mut() {
        o.insert("lastSeen".into(), json!(s.last_seen));
        o.insert("autocryptTimestamp".into(), json!(s.autocrypt_timestamp));
        o.insert("preferEncrypt".into(), json!(s.prefer_encrypt));
    }
}

fn set_origin(k: &mut ParsedKey, origin: &str) {
    if !k.info.is_object() {
        k.info = json!({});
    }
    if let Some(o) = k.info.as_object_mut() {
        o.insert("origin".into(), json!(origin));
        o.insert("foundAt".into(), json!(now_ms()));
    }
}

impl Core {
    pub async fn encryption_settings(&self, account_id: &str) -> Result<EncryptionSettings, Error> {
        Ok(self
            .setting(&settings_key(account_id))
            .await?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default())
    }

    async fn encryption_account(&self, account_id: &str) -> Result<(), Error> {
        let a = account_id.to_string();
        let found =
            self.read(move |c| c.query_row("select 1 from accounts where id = ?1", [a], |_| Ok(())).optional()).await?;
        found.ok_or_else(|| Error::Refused(Refusal::NotFound, "Account not found".into()))
    }

    /// `GET /api/accounts/:id/encryption`: the settings, and whether you have a key of your own here.
    pub async fn encryption(&self, account_id: &str) -> Result<Value, Error> {
        self.encryption_account(account_id).await?;
        let a = account_id.to_string();
        let own: bool = self
            .read(move |c| {
                c.query_row("select exists (select 1 from crypto_keys where account_id = ?1 and kind = 'pgp' and has_private and can_encrypt)", [a], |r| r.get(0))
            })
            .await?;
        Ok(json!({ "settings": self.encryption_settings(account_id).await?, "hasPgpKey": own }))
    }

    /// `PATCH /api/accounts/:id/encryption`: changes only what is sent.
    pub async fn set_encryption(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let (look, keep, send, auto) =
            (i.bool("lookUpKeys"), i.bool("keepAutocryptKeys"), i.bool("sendAutocrypt"), i.bool("autoEncrypt"));
        i.done()?;
        self.encryption_account(account_id).await?;
        let mut s = self.encryption_settings(account_id).await?;
        s.look_up_keys = look.unwrap_or(s.look_up_keys);
        s.keep_autocrypt_keys = keep.unwrap_or(s.keep_autocrypt_keys);
        s.send_autocrypt = send.unwrap_or(s.send_autocrypt);
        s.auto_encrypt = auto.unwrap_or(s.auto_encrypt);
        self.set_setting(&settings_key(account_id), Some(&serde_json::to_string(&s).unwrap_or_default())).await?;
        self.encryption(account_id).await
    }

    /// `POST /api/accounts/:id/keys/create`: an OpenPGP key for all of the account's sender addresses. It is stored
    /// like an imported one; a copy locked with `passphrase` is kept for the backup file.
    pub async fn create_key(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let pass = i.string("passphrase");
        i.done()?;
        let pass = pass.unwrap_or_default();
        self.encryption_account(account_id).await?;
        let a = account_id.to_string();
        let ids: Vec<(String, String)> = self
            .read(move |c| {
                c.prepare("select name, email from identities where account_id = ?1 order by is_default desc, rowid")?
                    .query_map([a], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .await?;
        let mut emails: Vec<String> = Vec::new();
        for (_, e) in &ids {
            let e = e.trim().to_lowercase();
            if !e.is_empty() && !emails.contains(&e) {
                emails.push(e);
            }
        }
        if emails.is_empty() {
            return Err(bad("Add a sender address to this account first."));
        }
        let name = ids.first().map(|i| i.0.clone()).unwrap_or_default();
        let g = blocking(move || pgp::pgp_generate(&name, &emails, &pass)).await?.map_err(bad)?;
        let mut key = g.key;
        set_origin(&mut key, "created");
        let sealed = self.secrets.seal(&g.backup)?;
        if let Some(o) = key.info.as_object_mut() {
            o.insert("backupEnc".into(), json!(sealed));
        }
        let (id, _) = self.save_key(account_id, &key, false).await?;
        Ok(
            json!({ "id": id, "fingerprint": key.fingerprint, "emails": key.emails, "backup": format!("/api/keys/{id}/backup") }),
        )
    }

    /// `GET /api/keys/:id/backup`: the passphrase-locked copy of a key made here, as a file name and its content.
    pub async fn key_backup(&self, id: &str) -> Result<(String, Vec<u8>), Error> {
        let id = id.to_string();
        let row: Option<(String, String)> = self
            .read(move |c| {
                c.query_row("select info, emails from crypto_keys where id = ?1 and has_private", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()
            })
            .await?;
        let none = || {
            Error::Refused(
                Refusal::NotFound,
                "There is no backup of this key here: only keys made in Brevduva have one.".into(),
            )
        };
        let (info, emails) = row.ok_or_else(none)?;
        let info: Value = serde_json::from_str(&info).unwrap_or(Value::Null);
        let sealed = info.get("backupEnc").and_then(Value::as_str).ok_or_else(none)?;
        let armored = self.secrets.open(sealed)?;
        let first: String =
            serde_json::from_str::<Vec<String>>(&emails).unwrap_or_default().into_iter().next().unwrap_or_default();
        let safe: String =
            first.chars().map(|c| if c.is_ascii_alphanumeric() || "@.-_".contains(c) { c } else { '_' }).collect();
        Ok((
            format!("{} secret key backup.asc", if safe.is_empty() { "OpenPGP".to_string() } else { safe }),
            armored.into_bytes(),
        ))
    }

    /// Stores a key found for someone (one address). A key already stored by other means stays as it is; one found
    /// the same way before gets this address added to its others. One that came with their mail and is then found in
    /// their provider's directory counts as found there, for that address: its others stay ones from mail.
    async fn save_found_key(&self, account_id: &str, k: &ParsedKey, origin: &str) -> Result<(), Error> {
        let (a, k, origin, now) = (account_id.to_string(), k.clone(), origin.to_string(), now_ms());
        self.read(move |c| {
            let tx = c.transaction()?;
            let found: Option<(String, Option<String>, String, String)> = tx
                .query_row(
                    "select id, json_extract(info, '$.origin'), emails, info from crypto_keys where account_id = ?1 and kind = ?2 and fingerprint = ?3",
                    params![a, k.kind.as_str(), k.fingerprint],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let emails = serde_json::to_string(&k.emails).unwrap_or_else(|_| "[]".into());
            match found {
                None => {
                    tx.execute(
                        "insert into crypto_keys (id, account_id, kind, has_private, emails, name, fingerprint, key_ids, not_before, not_after, can_sign, can_encrypt, public_data, private_enc, info, from_message, created_at)
                         values (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, null, ?13, 0, ?14)",
                        params![
                            store::new_id(), a, k.kind.as_str(), emails, k.name, k.fingerprint, serde_json::to_string(&k.key_ids).unwrap_or_default(), k.not_before, k.not_after,
                            k.can_sign, k.can_encrypt, k.public_data, k.info.to_string(), now
                        ],
                    )?;
                }
                // found in a directory before, and now with mail: that only adds an address, one from mail
                Some((id, Some(o), had, info)) if o == "wkd" && origin == "autocrypt" => {
                    let mut all: Vec<String> = serde_json::from_str(&had).unwrap_or_default();
                    let mut info: Value = serde_json::from_str(&info).unwrap_or_else(|_| json!({}));
                    let mut mail = from_mail(&info);
                    for e in &k.emails {
                        if !all.contains(e) {
                            all.push(e.clone());
                            mail.push(e.clone());
                        }
                    }
                    if k.emails.iter().any(|e| mail.contains(e)) {
                        set_peer(&mut info, &peer_of(&k.info));
                        info["fromMail"] = json!(mail);
                        tx.execute(
                            "update crypto_keys set emails = ?2, info = ?3 where id = ?1 and json_extract(info, '$.revoked') is not 1",
                            params![id, json!(all).to_string(), info.to_string()],
                        )?;
                    }
                }
                Some((id, Some(o), had, old)) if o == origin || (o == "autocrypt" && origin == "wkd") => {
                    // the key found for another of its addresses keeps those too (an alias doesn't take the key away)
                    let mut all: Vec<String> = serde_json::from_str(&had).unwrap_or_default();
                    for e in &k.emails {
                        if !all.contains(e) {
                            all.push(e.clone());
                        }
                    }
                    let mut info = k.info.clone();
                    if origin == "wkd" {
                        let old: Value = serde_json::from_str(&old).unwrap_or(Value::Null);
                        let mut mail = if o == "autocrypt" { all.clone() } else { from_mail(&old) };
                        mail.retain(|e| !k.emails.contains(e));
                        if !mail.is_empty() {
                            set_peer(&mut info, &peer_of(&old));
                            info["fromMail"] = json!(mail);
                        }
                    }
                    let emails = serde_json::to_string(&all).unwrap_or_else(|_| "[]".into());
                    tx.execute(
                        "update crypto_keys set emails = ?2, name = ?3, public_data = ?4, info = ?5, can_sign = ?6, can_encrypt = ?7, not_before = ?8, not_after = ?9 where id = ?1 and json_extract(info, '$.revoked') is not 1",
                        params![id, emails, k.name, k.public_data, info.to_string(), k.can_sign, k.can_encrypt, k.not_before, k.not_after],
                    )?;
                }
                Some(_) => {}
            }
            tx.commit()
        })
        .await
    }

    /// The key kept from `addr`'s Autocrypt headers, and what is known about them: (row id, fingerprint, info).
    async fn autocrypt_peer(&self, account_id: &str, addr: &str) -> Result<Option<(String, String, Value)>, Error> {
        let (a, addr) = (account_id.to_string(), addr.to_string());
        self.read(move |c| {
            c.query_row(
                &format!(
                    "select id, fingerprint, info from crypto_keys k where account_id = ?1 and kind = 'pgp' and {}
                       and exists (select 1 from json_each(k.emails) where value = ?2) order by created_at desc limit 1",
                    from_mail_sql("?2")
                ),
                params![a, addr],
                |r| Ok((r.get(0)?, r.get(1)?, serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or(Value::Null))),
            )
            .optional()
        })
        .await
    }

    /// Looks for the OpenPGP keys of these addresses in their providers' key directories, in the background: the
    /// composer asks again and finds them stored. Addresses already looked up without luck wait a while.
    pub(crate) async fn find_keys(&self, account_id: &str, addrs: &[String]) {
        if !self.encryption_settings(account_id).await.is_ok_and(|s| s.look_up_keys) {
            return;
        }
        let mut todo = Vec::new();
        {
            let mut l = lookups().lock().unwrap_or_else(|p| p.into_inner());
            for a in addrs {
                let Some((_, domain)) = wkd::split_address(a) else { continue };
                if wkd::reserved_domain(&domain) {
                    continue;
                }
                match l.get(a) {
                    Some(Lookup::Pending) => continue,
                    Some(Lookup::Missed(at)) if at.elapsed() < MISS_FOR => continue,
                    _ => {}
                }
                l.insert(a.clone(), Lookup::Pending);
                todo.push(a.clone());
            }
        }
        for a in todo {
            let (core, account) = (self.clone(), account_id.to_string());
            tokio::spawn(async move {
                let (found, revoked) = wkd_key(&a).await;
                for k in &revoked {
                    if let Err(e) = core.mark_revoked(&account, k).await {
                        crate::note!("wkd: {e}");
                    }
                }
                let saved = match found {
                    Some(mut k) => {
                        set_origin(&mut k, "wkd");
                        core.save_found_key(&account, &k, "wkd").await.is_ok()
                    }
                    None => false,
                };
                // (a key that is of no use, revoked say, isn't asked for again and again)
                let saved = saved && core.pgp_reach(&a).await.is_ok_and(|(r, _)| r == Reach::Key);
                let mut l = lookups().lock().unwrap_or_else(|p| p.into_inner());
                if saved {
                    l.remove(&a);
                } else {
                    l.insert(a, Lookup::Missed(Instant::now()));
                }
            });
        }
    }

    /// How `addr` can be reached with OpenPGP, and where its key came from.
    pub(crate) async fn pgp_reach(&self, addr: &str) -> Result<(Reach, Option<String>), Error> {
        let a = addr.to_lowercase();
        let address = a.clone();
        let rows: Vec<(Option<i64>, Option<i64>, String)> = self
            .read(move |c| {
                c.prepare(&format!(
                    "select not_before, not_after, info from crypto_keys k where k.kind = 'pgp' and k.can_encrypt
                       and exists (select 1 from json_each(k.emails) where value = ?1)
                     order by k.has_private desc, k.from_message, {}, k.created_at desc, k.rowid desc",
                    origin_rank("?1")
                ))?
                .query_map([a], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
            })
            .await?;
        let now = now_ms();
        let Some((_, _, info)) =
            rows.into_iter().find(|(b, e, _)| b.is_none_or(|b| b <= now) && e.is_none_or(|e| e >= now))
        else {
            return Ok((Reach::None, None));
        };
        let info: Value = serde_json::from_str(&info).unwrap_or(Value::Null);
        let origin = match from_mail(&info).contains(&address) {
            true => Some("autocrypt".to_string()),
            false => info.get("origin").and_then(Value::as_str).map(str::to_string),
        };
        let reach = match origin.as_deref() {
            Some("autocrypt") if !autocrypt::encouraged(&peer_of(&info)) => Reach::Stale,
            Some("autocrypt") => Reach::Unverified,
            _ => Reach::Key,
        };
        Ok((reach, origin))
    }

    /// The Autocrypt header for a message from `from` (an address of this account), when the account sends one and
    /// there is a key of your own for that address.
    pub(crate) async fn autocrypt_header(&self, account_id: &str, from: &str) -> Option<String> {
        let s = self.encryption_settings(account_id).await.ok()?;
        if !s.send_autocrypt {
            return None;
        }
        let addr = addr_of(from);
        let key = self.own_encryption_key(&addr, Protocol::Pgp).await.ok()??;
        let a = addr.clone();
        let data = blocking(move || pgp::autocrypt_keydata(&key.public_data, &a)).await.ok()?.ok()?;
        Some(autocrypt::emit(&addr, s.auto_encrypt, &data))
    }

    /// Reads the Autocrypt header of a message that was fetched (and Autocrypt's rules for one without): the sender's
    /// key is kept, replaced, or noted as not sent anymore. Never fails the caller.
    pub(crate) async fn note_autocrypt(&self, account_id: &str, folder_special: Option<&str>, raw: &[u8]) {
        if let Err(e) = self.autocrypt_from(account_id, folder_special, raw).await {
            crate::note!("autocrypt: {e}");
        }
    }

    /// Whether the account's receiving server says that a message with these headers may be forged.
    async fn failed_checks(&self, account_id: &str, head: &str, from: &str) -> Result<bool, Error> {
        use crate::mail::{auth, headers};
        let block = mime::latin1_bytes(head);
        let results = headers::raw_headers(&block, "Authentication-Results");
        let spf = headers::raw_header(&block, "Received-SPF");
        let a = auth::parse_auth(&results, spf.as_deref(), &self.trusted_authserv_ids(account_id).await?);
        Ok(!auth::auth_warnings(&a, from.rsplit('@').next().unwrap_or_default()).is_empty())
    }

    async fn autocrypt_from(&self, account_id: &str, folder_special: Option<&str>, raw: &[u8]) -> Result<(), Error> {
        // spam isn't trusted with keys, and your own mail is about your keys, not someone else's
        if matches!(folder_special, Some("\\Junk" | "\\Sent" | "\\Drafts")) {
            return Ok(());
        }
        let (head, _) = mime::split_message(raw);
        let hs = mime::parse_headers(&head);
        let from_v = mime::header_value(&hs, "from").unwrap_or("");
        if from_v.matches('@').count() != 1 {
            return Ok(());
        }
        let from = crate::protect::from_address(from_v).trim().to_lowercase();
        if from.is_empty() {
            return Ok(());
        }
        let values: Vec<&str> =
            hs.iter().filter(|h| h.name.eq_ignore_ascii_case("autocrypt")).map(|h| h.value.as_str()).collect();
        let header = autocrypt::pick(&values, &from);
        // a key its owner revoked, sent along: the copy kept here takes the revocation (only the key itself can make
        // one, so who sent it doesn't matter), whether or not keys from mail are kept
        if let Some(h) = &header {
            let data = h.keydata.clone();
            let (_, revoked) = blocking(move || pgp::found_keys(&data, "", false)).await?;
            for k in &revoked {
                self.mark_revoked(account_id, k).await?;
            }
        }
        let peer = self.autocrypt_peer(account_id, &from).await?;
        if header.is_none() && peer.is_none() {
            return Ok(());
        }
        if !self.encryption_settings(account_id).await?.keep_autocrypt_keys {
            return Ok(());
        }
        let f = from.clone();
        let own: bool = self
            .read(move |c| {
                c.query_row("select exists (select 1 from identities where lower(email) = ?1)", [f], |r| r.get(0))
            })
            .await?;
        if own {
            return Ok(());
        }
        // mail that failed the receiving server's checks is not from who it says: its key isn't theirs, nor does it
        // tell whether they still use the one they had
        if self.failed_checks(account_id, &head, &from).await? {
            return Ok(());
        }
        let now = now_ms();
        let date = mail_parser::MessageParser::new()
            .parse_headers(head.as_bytes())
            .and_then(|m| m.date().map(|d| d.to_timestamp() * 1000))
            .unwrap_or(now)
            .min(now);
        let state = peer.as_ref().map(|p| peer_of(&p.2));
        match autocrypt::update(state.as_ref(), header.as_ref(), date) {
            PeerChange::Nothing => Ok(()),
            PeerChange::Seen(t) => {
                let Some((id, _, mut info)) = peer else { return Ok(()) };
                let mut s = peer_of(&info);
                s.last_seen = t;
                set_peer(&mut info, &s);
                let text = info.to_string();
                self.read(move |c| c.execute("update crypto_keys set info = ?2 where id = ?1", params![id, text]))
                    .await?;
                Ok(())
            }
            PeerChange::Key(s) => {
                let Some(h) = header else { return Ok(()) };
                let a = from.clone();
                // only a key with a user ID for the sender's address: anyone can send someone else's public key in a
                // header, and it must not be taken as theirs (nor take another address's key away)
                let Some(mut k) = blocking(move || pgp::public_key_for(&h.keydata, &a, true)).await? else {
                    return Ok(());
                };
                set_origin(&mut k, "autocrypt");
                set_peer(&mut k.info, &s);
                // a new key for them replaces the one kept from their earlier mail
                // (for this address only: the old key stays for its other addresses)
                if let Some((id, fp, _)) = peer
                    && fp != k.fingerprint
                {
                    let addr = from.clone();
                    self.read(move |c| {
                        c.execute("update crypto_keys set emails = (select json_group_array(value) from json_each(emails) where value <> ?2) where id = ?1", params![id, addr])?;
                        c.execute("delete from crypto_keys where id = ?1 and json_array_length(emails) = 0", [id])
                    })
                    .await?;
                }
                self.save_found_key(account_id, &k, "autocrypt").await
            }
        }
    }

    // -------------------------------------------------------------- the Web Key Service

    fn wks_key(account_id: &str) -> String {
        format!("wks.{account_id}")
    }

    /// What was sent for publishing: address -> { fingerprint, state ("sent" or "confirmed"), at }.
    async fn wks_state(&self, account_id: &str) -> Result<serde_json::Map<String, Value>, Error> {
        Ok(self
            .setting(&Core::wks_key(account_id))
            .await?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default())
    }

    async fn set_wks_state(&self, account_id: &str, m: &serde_json::Map<String, Value>) -> Result<(), Error> {
        self.set_setting(&Core::wks_key(account_id), Some(&Value::Object(m.clone()).to_string())).await
    }

    /// `GET /api/accounts/:id/encryption/publish`: the sender addresses whose provider takes keys for its directory
    /// (a Web Key Service), with your key for each and how far publishing it got. Empty when no provider does. Only
    /// your own provider is asked, so this doesn't wait for "look up keys".
    pub async fn wks_status(&self, account_id: &str) -> Result<Value, Error> {
        self.encryption_account(account_id).await?;
        let a = account_id.to_string();
        let ids: Vec<String> = self
            .read(move |c| {
                c.prepare("select lower(email) from identities where account_id = ?1 order by is_default desc, rowid")?
                    .query_map([a], |r| r.get(0))?
                    .collect()
            })
            .await?;
        let state = self.wks_state(account_id).await?;
        let mut out = Vec::new();
        for e in ids {
            let Some(key) = self.own_encryption_key(&e, Protocol::Pgp).await? else { continue };
            let Some((_, domain)) = wkd::split_address(&e) else { continue };
            let Some(submission) = submission_address(&domain).await else { continue };
            let st = state
                .get(&e)
                .filter(|s| s.get("fingerprint").and_then(Value::as_str) == Some(key.fingerprint.as_str()));
            out.push(json!({
                "email": e, "keyId": key.id, "fingerprint": key.fingerprint, "submissionAddress": submission,
                "state": st.and_then(|s| s.get("state")).cloned().unwrap_or(Value::Null),
            }));
        }
        Ok(json!({ "addresses": out }))
    }

    /// Sends a message through the account's mail server, without a copy in Sent.
    async fn send_plain(&self, account_id: &str, from: &str, to: &str, raw: &[u8]) -> Result<(), Error> {
        let (_, smtp_server) = self.account_servers(account_id).await?;
        crate::mail::smtp::send(&smtp_server, from, &[to.to_string()], raw)
            .await
            .map_err(|e| Error::Refused(Refusal::Unavailable, e.0))
    }

    /// `POST /api/accounts/:id/encryption/publish` `{ email }`: sends your key for that address to the provider's Web
    /// Key Service (encrypted to the service's own key when it publishes one). The service answers with a message to
    /// confirm; opening it confirms by itself.
    pub async fn wks_publish(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let email = i.string("email");
        i.done()?;
        let email = email.unwrap_or_default().trim().to_lowercase();
        let a = account_id.to_string();
        let e = email.clone();
        let mine: bool = self
            .read(move |c| {
                c.query_row(
                    "select exists (select 1 from identities where account_id = ?1 and lower(email) = ?2)",
                    params![a, e],
                    |r| r.get(0),
                )
            })
            .await?;
        if !mine {
            return Err(bad("That is not one of this account's sender addresses."));
        }
        let key = self
            .own_encryption_key(&email, Protocol::Pgp)
            .await?
            .ok_or_else(|| bad("You have no OpenPGP key for this address yet."))?;
        let domain = wkd::split_address(&email).map(|d| d.1).unwrap_or_default();
        let submission =
            submission_address(&domain).await.ok_or_else(|| bad("Your provider does not take keys for publishing."))?;
        let mut raw = wks_mail(&email, &submission, "Key publishing request", "application/pgp-keys", &key.public_data);
        raw = encrypted_for(&submission, raw).await?;
        self.send_plain(account_id, &email, &submission, &raw).await?;
        let mut state = self.wks_state(account_id).await?;
        state.insert(email.clone(), json!({ "fingerprint": key.fingerprint, "state": "sent", "at": now_ms() }));
        self.set_wks_state(account_id, &state).await?;
        Ok(json!({ "ok": true, "submissionAddress": submission }))
    }

    /// A Web Key Service's confirmation request, found in a message that was opened (decrypted): when it is for a key
    /// sent from here, from that provider's submission address, the confirmation goes back.
    pub(crate) async fn wks_confirm(&self, account_id: &str, from: &str, inner: &[u8]) {
        if let Err(e) = self.wks_answer(account_id, from, inner).await {
            crate::note!("wks: could not confirm: {e}");
        }
    }

    async fn wks_answer(&self, account_id: &str, from: &str, inner: &[u8]) -> Result<(), Error> {
        let text = String::from_utf8_lossy(inner);
        if !text.contains("confirmation-request") || !text.to_ascii_lowercase().contains("application/vnd.gnupg.wks") {
            return Ok(());
        }
        let Some(req) = wkd::parse_wks(&text).filter(|r| r.kind == "confirmation-request" && !r.nonce.is_empty())
        else {
            return Ok(());
        };
        let mut state = self.wks_state(account_id).await?;
        let Some(sent) = state.get(&req.address) else { return Ok(()) };
        if sent.get("fingerprint").and_then(Value::as_str) != Some(req.fingerprint.as_str())
            || sent.get("state").and_then(Value::as_str) != Some("sent")
        {
            return Ok(());
        }
        let domain = wkd::split_address(&req.address).map(|d| d.1).unwrap_or_default();
        let from = addr_of(from);
        if submission_address(&domain).await.as_deref() != Some(req.sender.as_str()) || from != req.sender {
            return Ok(());
        }
        let raw = wks_mail(
            &req.address,
            &req.sender,
            "Key publication confirmation",
            "application/vnd.gnupg.wks",
            &wkd::confirmation_response(&req),
        );
        let raw = encrypted_for(&req.sender, raw).await?;
        self.send_plain(account_id, &req.address, &req.sender, &raw).await?;
        state.insert(
            req.address.clone(),
            json!({ "fingerprint": req.fingerprint, "state": "confirmed", "at": now_ms() }),
        );
        self.set_wks_state(account_id, &state).await
    }
}

/// A Web Key Service message: one part of `content_type`.
fn wks_mail(from: &str, to: &str, subject: &str, content_type: &str, body: &str) -> Vec<u8> {
    use crate::mail::compose::one_line;
    // the service's address is read from its website and its messages: no line break of its own goes into a header
    let (from, to, subject, content_type) = (one_line(from), one_line(to), one_line(subject), one_line(content_type));
    let date = brevduva_time::format_utc(brevduva_time::now_ms(), "%a, %d %b %Y %H:%M:%S +0000");
    let body = body.replace("\r\n", "\n").replace('\n', "\r\n");
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nDate: {date}\r\nMessage-ID: {}\r\nMIME-Version: 1.0\r\nWks-Draft-Version: 3\r\nContent-Type: {content_type}\r\nContent-Transfer-Encoding: 7bit\r\n\r\n{body}",
        crate::mail::compose::new_message_id(&from)
    )
    .into_bytes()
}

/// The message encrypted to the key `to` publishes, or as it is when it publishes none.
async fn encrypted_for(to: &str, raw: Vec<u8>) -> Result<Vec<u8>, Error> {
    let (Some(k), _) = wkd_key(to).await else { return Ok(raw) };
    let key: StoredKey = k.stored("wks");
    blocking(move || {
        let (outer, entity) = mime::entity_of(&raw);
        pgp::pgp_encrypt(&entity, &[key]).map(|a| mime::assemble_pgp_encrypted(&outer, &a)).map_err(bad)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyone_has_a_key() {
        use Reach::*;
        assert!(!everyone_can(&[]), "nobody to write to");
        assert!(everyone_can(&[Key]));
        assert!(everyone_can(&[Key, Key, Key]));
        assert!(!everyone_can(&[Key, None]));
        assert!(!everyone_can(&[Key, Stale]), "a stale Autocrypt key is no reason to suggest it");
        assert!(!everyone_can(&[Key, Unverified]), "nor is a key that only came with their mail");
        assert_eq!(suggestion(&[Unverified], &[]), Option::None);
        assert_eq!(suggestion(&[Key, Key], &[None, Key]), Some(Protocol::Pgp));
        assert_eq!(suggestion(&[Key, None], &[Key, Key]), Some(Protocol::Smime));
        assert_eq!(suggestion(&[Key, None], &[None, Key]), Option::None);
        assert_eq!(suggestion(&[], &[]), Option::None);
    }

    #[test]
    fn settings_default_on_but_not_automatic() {
        let s: EncryptionSettings = serde_json::from_str("{}").unwrap();
        // asking recipients' providers tells them whom you write to: off until you turn it on
        assert_eq!(
            s,
            EncryptionSettings {
                look_up_keys: false,
                keep_autocrypt_keys: true,
                send_autocrypt: true,
                auto_encrypt: false
            }
        );
        let s: EncryptionSettings = serde_json::from_str(r#"{"autoEncrypt":true}"#).unwrap();
        assert!(s.auto_encrypt && !s.look_up_keys);
    }

    #[test]
    fn wks_mail_is_one_part() {
        let raw = String::from_utf8(wks_mail(
            "a@b.se",
            "key-submission@b.se",
            "Key publishing request",
            "application/pgp-keys",
            "-----BEGIN\nx\n",
        ))
        .unwrap();
        assert!(raw.contains("\r\nContent-Type: application/pgp-keys\r\n"));
        assert!(raw.ends_with("\r\n\r\n-----BEGIN\r\nx\r\n"));
    }

    use crate::accounts::{AccountInput, ServerInput};

    async fn core_with_account() -> (Core, String, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let server = |h: &str| ServerInput {
            host: h.into(),
            port: 993,
            security: "tls".into(),
            username: "me".into(),
            password: "pw".into(),
        };
        let a = core
            .add_account(AccountInput {
                name: "Work".into(),
                sender_name: Some("Me".into()),
                email: "me@example.com".into(),
                imap: server("imap.example.com"),
                smtp: server("smtp.example.com"),
                sync_months: None,
            })
            .await
            .unwrap();
        (core, a.id, dir)
    }

    fn message(from: &str, date: &str, autocrypt: Option<&str>) -> Vec<u8> {
        let ac = autocrypt.map(|h| format!("{h}\r\n")).unwrap_or_default();
        format!("{ac}From: Bob <{from}>\r\nTo: me@example.com\r\nDate: {date}\r\nSubject: hi\r\n\r\nhello\r\n")
            .into_bytes()
    }

    #[tokio::test]
    async fn made_key_backup_and_autocrypt_out() {
        let (core, account, _dir) = core_with_account().await;
        assert!(matches!(
            core.create_key(&account, json!({ "passphrase": "short" })).await,
            Err(Error::Refused(Refusal::BadInput, _))
        ));
        let made = core.create_key(&account, json!({ "passphrase": "a good long passphrase" })).await.unwrap();
        let id = made["id"].as_str().unwrap();
        assert_eq!(made["emails"], json!(["me@example.com"]));
        // the key list says there's a backup, and never shows it
        let list = core.keys(&account).await.unwrap();
        let k = &list["identities"][0]["keys"][0];
        assert_eq!(k["hasBackup"], true);
        assert!(k["info"].get("backupEnc").is_none());
        // the backup is locked with the passphrase
        let (name, data) = core.key_backup(id).await.unwrap();
        assert!(name.ends_with(".asc") && name.contains("me@example.com"));
        assert!(pgp::parse_pgp(&data, None).needs_password);
        assert_eq!(
            pgp::parse_pgp(&data, Some("a good long passphrase")).keys[0].fingerprint,
            made["fingerprint"].as_str().unwrap()
        );
        // sent mail carries it in an Autocrypt header, unless that's turned off
        let h = core.autocrypt_header(&account, "Me <me@example.com>").await.unwrap();
        let parsed = autocrypt::parse(h.trim_start_matches("Autocrypt:").replace("\r\n", "").as_str()).unwrap();
        assert_eq!(parsed.addr, "me@example.com");
        assert!(!parsed.prefer_encrypt);
        assert_eq!(
            pgp::public_key_for(&parsed.keydata, "me@example.com", true).unwrap().fingerprint,
            made["fingerprint"].as_str().unwrap()
        );
        core.set_encryption(&account, json!({ "autoEncrypt": true })).await.unwrap();
        assert!(
            autocrypt::parse(
                core.autocrypt_header(&account, "me@example.com")
                    .await
                    .unwrap()
                    .trim_start_matches("Autocrypt:")
                    .replace("\r\n", "")
                    .as_str()
            )
            .unwrap()
            .prefer_encrypt
        );
        core.set_encryption(&account, json!({ "sendAutocrypt": false })).await.unwrap();
        assert!(core.autocrypt_header(&account, "me@example.com").await.is_none());
        assert!(core.autocrypt_header(&account, "other@example.com").await.is_none());
        assert!(core.set_encryption(&account, json!({ "autoEncrypt": "yes" })).await.is_err());
    }

    /// A revoked copy of a key kept here marks it as revoked: it is no longer offered to encrypt to, and the key
    /// list says so (RFC 9580 §5.2.1). A revoked key nobody has is not added.
    #[tokio::test]
    async fn a_revocation_disables_the_kept_key() {
        let (core, account, _dir) = core_with_account().await;
        let b64 = |s: &str| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, s.as_bytes());
        let revoked = b64(include_str!("../secure/testdata/rob-revoked.asc"));
        let r = core
            .import_keys(&account, json!({ "files": [{ "name": "rob.asc", "contentBase64": revoked }] }))
            .await
            .unwrap();
        assert_eq!(r["imported"], json!([]));
        assert!(core.encryption_key("rob@example.net", Protocol::Pgp).await.unwrap().is_none());
        let good = b64(include_str!("../secure/testdata/rob.asc"));
        core.import_keys(&account, json!({ "files": [{ "name": "rob.asc", "contentBase64": good }] })).await.unwrap();
        assert!(core.encryption_key("rob@example.net", Protocol::Pgp).await.unwrap().is_some());
        let r = core
            .import_keys(&account, json!({ "files": [{ "name": "rob.asc", "contentBase64": revoked }] }))
            .await
            .unwrap();
        assert!(r["errors"].to_string().contains("now marked as revoked"), "{r}");
        assert!(core.encryption_key("rob@example.net", Protocol::Pgp).await.unwrap().is_none());
        // the old copy again doesn't bring it back
        core.import_keys(&account, json!({ "files": [{ "name": "rob.asc", "contentBase64": good }] })).await.unwrap();
        assert!(core.encryption_key("rob@example.net", Protocol::Pgp).await.unwrap().is_none());
        let list = core.keys(&account).await.unwrap();
        assert!(list.to_string().contains("\"status\":\"revoked\""), "{list}");
    }

    /// A revocation that comes with mail (in its Autocrypt header) marks the kept key as revoked too, as an imported
    /// one does, even with keys from mail not kept.
    #[tokio::test]
    async fn a_revocation_in_mail_disables_the_kept_key() {
        let (core, account, _dir) = core_with_account().await;
        let b64 = |s: &str| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, s.as_bytes());
        core.import_keys(&account, json!({ "files": [{ "name": "rob.asc", "contentBase64": b64(include_str!("../secure/testdata/rob.asc")) }] })).await.unwrap();
        assert!(core.encryption_key("rob@example.net", Protocol::Pgp).await.unwrap().is_some());
        core.set_encryption(&account, json!({ "keepAutocryptKeys": false })).await.unwrap();
        let keydata =
            pgp::autocrypt_keydata(include_str!("../secure/testdata/rob-revoked.asc"), "rob@example.net").unwrap();
        let header = autocrypt::emit("rob@example.net", false, &keydata);
        core.note_autocrypt(
            &account,
            None,
            &message("rob@example.net", "Mon, 01 May 2024 10:00:00 +0000", Some(&header)),
        )
        .await;
        assert!(core.encryption_key("rob@example.net", Protocol::Pgp).await.unwrap().is_none());
        let list = core.keys(&account).await.unwrap();
        assert!(list.to_string().contains("\"status\":\"revoked\""), "{list}");
    }

    #[tokio::test]
    async fn autocrypt_in_follows_the_rules() {
        let (core, account, _dir) = core_with_account().await;
        let bob = pgp::pgp_generate("Bob", &["bob@example.net".into()], "bobs passphrase").unwrap();
        let header = autocrypt::emit(
            "bob@example.net",
            true,
            &pgp::autocrypt_keydata(&bob.key.public_data, "bob@example.net").unwrap(),
        );
        assert_eq!(core.pgp_reach("bob@example.net").await.unwrap(), (Reach::None, Option::None));
        // spam brings no keys
        core.note_autocrypt(
            &account,
            Some("\\Junk"),
            &message("bob@example.net", "Mon, 01 Jan 2024 10:00:00 +0000", Some(&header)),
        )
        .await;
        assert_eq!(core.pgp_reach("bob@example.net").await.unwrap().0, Reach::None);
        core.note_autocrypt(
            &account,
            Some("\\Inbox"),
            &message("bob@example.net", "Mon, 01 Jan 2024 10:00:00 +0000", Some(&header)),
        )
        .await;
        assert_eq!(core.pgp_reach("bob@example.net").await.unwrap(), (Reach::Unverified, Some("autocrypt".into())));
        let k = core.encryption_key("bob@example.net", Protocol::Pgp).await.unwrap().unwrap();
        assert_eq!(k.fingerprint, bob.key.fingerprint);
        // an older message without the header changes nothing; mail without it for more than 35 days makes it stale
        core.note_autocrypt(&account, None, &message("bob@example.net", "Mon, 01 Dec 2023 10:00:00 +0000", None)).await;
        assert_eq!(core.pgp_reach("bob@example.net").await.unwrap().0, Reach::Unverified);
        core.note_autocrypt(&account, None, &message("bob@example.net", "Mon, 01 Apr 2024 10:00:00 +0000", None)).await;
        assert_eq!(core.pgp_reach("bob@example.net").await.unwrap().0, Reach::Stale);
        // his new key replaces the old one
        let bob2 = pgp::pgp_generate("Bob", &["bob@example.net".into()], "bobs passphrase").unwrap();
        let header2 = autocrypt::emit(
            "bob@example.net",
            false,
            &pgp::autocrypt_keydata(&bob2.key.public_data, "bob@example.net").unwrap(),
        );
        core.note_autocrypt(
            &account,
            None,
            &message("bob@example.net", "Mon, 01 May 2024 10:00:00 +0000", Some(&header2)),
        )
        .await;
        assert_eq!(core.pgp_reach("bob@example.net").await.unwrap().0, Reach::Unverified);
        assert_eq!(
            core.encryption_key("bob@example.net", Protocol::Pgp).await.unwrap().unwrap().fingerprint,
            bob2.key.fingerprint
        );
        assert_eq!(core.keys(&account).await.unwrap()["contacts"].as_array().unwrap().len(), 1, "the old key is gone");
        // a header for someone else than the sender counts for nothing
        let carol = pgp::pgp_generate("Carol", &["carol@example.net".into()], "carols passphrase").unwrap();
        let wrong = autocrypt::emit(
            "carol@example.net",
            false,
            &pgp::autocrypt_keydata(&carol.key.public_data, "carol@example.net").unwrap(),
        );
        core.note_autocrypt(
            &account,
            None,
            &message("mallory@example.net", "Mon, 01 May 2024 10:00:00 +0000", Some(&wrong)),
        )
        .await;
        assert_eq!(core.pgp_reach("carol@example.net").await.unwrap().0, Reach::None);
        assert_eq!(core.pgp_reach("mallory@example.net").await.unwrap().0, Reach::None);
        // an imported key comes before one from Autocrypt
        let imported = pgp::pgp_generate("Bob", &["bob@example.net".into()], "bobs passphrase").unwrap();
        let file =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, imported.key.public_data.as_bytes());
        core.import_keys(&account, json!({ "files": [{ "name": "bob.asc", "contentBase64": file }] })).await.unwrap();
        assert_eq!(
            core.encryption_key("bob@example.net", Protocol::Pgp).await.unwrap().unwrap().fingerprint,
            imported.key.fingerprint
        );
        assert_eq!(core.pgp_reach("bob@example.net").await.unwrap(), (Reach::Key, Option::None));
        // with "Keep keys that come with mail" off, headers are left alone
        core.set_encryption(&account, json!({ "keepAutocryptKeys": false })).await.unwrap();
        let dave = pgp::pgp_generate("Dave", &["dave@example.net".into()], "daves passphrase").unwrap();
        let dh = autocrypt::emit(
            "dave@example.net",
            false,
            &pgp::autocrypt_keydata(&dave.key.public_data, "dave@example.net").unwrap(),
        );
        core.note_autocrypt(&account, None, &message("dave@example.net", "Mon, 01 May 2024 10:00:00 +0000", Some(&dh)))
            .await;
        assert_eq!(core.pgp_reach("dave@example.net").await.unwrap().0, Reach::None);
    }

    #[tokio::test]
    async fn the_composer_hears_who_has_a_key() {
        let (core, account, _dir) = core_with_account().await;
        let bob = pgp::pgp_generate("Bob", &["bob@example.net".into()], "bobs passphrase").unwrap();
        let file = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bob.key.public_data.as_bytes());
        core.import_keys(&account, json!({ "files": [{ "name": "bob.asc", "contentBase64": file }] })).await.unwrap();
        let s = core.security(&account, None, Some("Bob <bob@example.net>")).await.unwrap();
        assert_eq!(s["suggest"], "pgp");
        assert_eq!(s["recipients"][0]["pgp"], true);
        assert_eq!(s["autoEncrypt"], false);
        // reserved domains are never looked up, so nothing is "looking"
        let s = core.security(&account, None, Some("bob@example.net, ann@example.net")).await.unwrap();
        assert_eq!(s["suggest"], Value::Null);
        assert_eq!(
            s["recipients"][1],
            json!({ "email": "ann@example.net", "pgp": false, "smime": false, "pgpFrom": null, "pgpStale": false, "pgpUnverified": false, "looking": false })
        );
        assert_eq!(s["looking"], false);
        assert_eq!(core.security(&account, None, Some("")).await.unwrap()["suggest"], Value::Null);
    }

    /// A key that only came with someone's mail is unverified: the composer can encrypt to it when asked, but never
    /// suggests it (nor switches encryption on by itself); once a key of theirs is imported, it suggests again.
    #[tokio::test]
    async fn an_autocrypt_key_alone_is_never_suggested() {
        let (core, account, _dir) = core_with_account().await;
        core.set_encryption(&account, json!({ "autoEncrypt": true })).await.unwrap();
        let bob = pgp::pgp_generate("Bob", &["bob@example.net".into()], "bobs passphrase").unwrap();
        let header = autocrypt::emit(
            "bob@example.net",
            true,
            &pgp::autocrypt_keydata(&bob.key.public_data, "bob@example.net").unwrap(),
        );
        core.note_autocrypt(
            &account,
            None,
            &message("bob@example.net", "Mon, 01 May 2024 10:00:00 +0000", Some(&header)),
        )
        .await;
        let s = core.security(&account, None, Some("bob@example.net")).await.unwrap();
        assert_eq!(
            (&s["suggest"], &s["recipients"][0]["pgp"], &s["recipients"][0]["pgpUnverified"]),
            (&Value::Null, &json!(true), &json!(true))
        );
        // encrypting by hand still finds it
        assert_eq!(
            core.recipient_keys(&["bob@example.net".into()], Protocol::Pgp).await.unwrap()[0].fingerprint,
            bob.key.fingerprint
        );
        let file = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bob.key.public_data.as_bytes());
        core.import_keys(&account, json!({ "files": [{ "name": "bob.asc", "contentBase64": file }] })).await.unwrap();
        let s = core.security(&account, None, Some("bob@example.net")).await.unwrap();
        assert_eq!((&s["suggest"], &s["recipients"][0]["pgpUnverified"]), (&json!("pgp"), &json!(false)));
    }

    /// A key that came in an Autocrypt header is unauthenticated, so it never makes a signature show as
    /// Valid. Mallory sends mail From bob with his own key (user ID bob@) in the header and a PGP/MIME signature by it.
    #[tokio::test]
    async fn an_autocrypt_key_never_vouches_for_a_signature() {
        use crate::secure::types::SignatureStatus;
        let (core, account, _dir) = core_with_account().await;
        let mallory = pgp::pgp_generate("Bob", &["bob@example.net".into()], "mallorys passphrase").unwrap();
        let header = autocrypt::emit(
            "bob@example.net",
            true,
            &pgp::autocrypt_keydata(&mallory.key.public_data, "bob@example.net").unwrap(),
        );
        let part = "Content-Type: text/plain\r\n\r\nPlease pay the attached invoice.";
        let forged = |signer: &ParsedKey| {
            let sig = pgp::pgp_sign(part.as_bytes(), &signer.stored("s")).unwrap();
            format!(
                "{header}\r\nFrom: Bob <bob@example.net>\r\nTo: me@example.com\r\nDate: Mon, 01 May 2024 10:00:00 +0000\r\nSubject: invoice\r\n\
                 Content-Type: multipart/signed; protocol=\"application/pgp-signature\"; micalg=pgp-sha256; boundary=\"b\"\r\n\r\n\
                 --b\r\n{part}\r\n--b\r\nContent-Type: application/pgp-signature\r\n\r\n{sig}\r\n--b--\r\n"
            )
            .into_bytes()
        };
        let mail = forged(&mallory.key);
        // reading it keeps Mallory's key as Bob's (unverified): it still serves for encrypting to bob@ by hand
        core.note_autocrypt(&account, Some("\\Inbox"), &mail).await;
        assert_eq!(core.pgp_reach("bob@example.net").await.unwrap(), (Reach::Unverified, Some("autocrypt".into())));
        assert_eq!(
            core.recipient_keys(&["bob@example.net".into()], Protocol::Pgp).await.unwrap()[0].fingerprint,
            mallory.key.fingerprint
        );
        // ...but the signature by it is only "correct, not trusted", never "Signed by Bob"
        let sig = core.inspect_secure(mail.clone(), 0, None).await.unwrap().1.signature.unwrap();
        assert_eq!(sig.status, SignatureStatus::Untrusted, "{}", sig.message);
        // once Bob's real key is imported, a signature by any other key for bob@ is a mismatch
        let bob = pgp::pgp_generate("Bob", &["bob@example.net".into()], "bobs passphrase").unwrap();
        let file = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bob.key.public_data.as_bytes());
        core.import_keys(&account, json!({ "files": [{ "name": "bob.asc", "contentBase64": file }] })).await.unwrap();
        let sig = core.inspect_secure(mail, 0, None).await.unwrap().1.signature.unwrap();
        assert_eq!(sig.status, SignatureStatus::Mismatch, "{}", sig.message);
        // and Bob's own signature is Valid
        let sig = core.inspect_secure(forged(&bob.key), 0, None).await.unwrap().1.signature.unwrap();
        assert_eq!(sig.status, SignatureStatus::Valid, "{}", sig.message);
    }

    /// Asking a recipient's provider for their key is off by default: nobody is asked until it is turned on.
    #[tokio::test]
    async fn keys_are_looked_up_only_once_turned_on() {
        let (core, account, _dir) = core_with_account().await;
        assert!(!core.encryption(&account).await.unwrap()["settings"]["lookUpKeys"].as_bool().unwrap());
        // a domain of its own for this test (the lookups in progress are shared); nothing answers there
        let who = "nobody@brevduva-lookup-test.se";
        let s = core.security(&account, None, Some(who)).await.unwrap();
        assert_eq!((&s["looking"], &s["recipients"][0]["looking"]), (&json!(false), &json!(false)));
        assert!(!looking(who));
        core.set_encryption(&account, json!({ "lookUpKeys": true })).await.unwrap();
        let s = core.security(&account, None, Some(who)).await.unwrap();
        assert_eq!(s["looking"], true);
        assert!(looking(who));
    }

    #[tokio::test]
    async fn an_autocrypt_key_is_only_taken_for_an_address_it_names() {
        let (core, account, _dir) = core_with_account().await;
        let header = |addr: &str, k: &ParsedKey, uid: &str| {
            autocrypt::emit(addr, false, &pgp::autocrypt_keydata(&k.public_data, uid).unwrap())
        };
        let carol =
            pgp::pgp_generate("Carol", &["carol@example.net".into(), "carol@example.org".into()], "carols passphrase")
                .unwrap();
        core.note_autocrypt(
            &account,
            None,
            &message(
                "carol@example.net",
                "Mon, 01 May 2024 10:00:00 +0000",
                Some(&header("carol@example.net", &carol.key, "carol@example.net")),
            ),
        )
        .await;
        assert_eq!(core.pgp_reach("carol@example.net").await.unwrap().0, Reach::Unverified);
        // Mallory sends Carol's key as his own: it names no mallory@, so it isn't taken, and Carol keeps it
        core.note_autocrypt(
            &account,
            None,
            &message(
                "mallory@example.net",
                "Mon, 02 May 2024 10:00:00 +0000",
                Some(&header("mallory@example.net", &carol.key, "carol@example.net")),
            ),
        )
        .await;
        assert_eq!(core.pgp_reach("mallory@example.net").await.unwrap().0, Reach::None);
        assert_eq!(core.pgp_reach("carol@example.net").await.unwrap().0, Reach::Unverified);
        // the same key from her other address: both addresses have it
        core.note_autocrypt(
            &account,
            None,
            &message(
                "carol@example.org",
                "Mon, 03 May 2024 10:00:00 +0000",
                Some(&header("carol@example.org", &carol.key, "carol@example.org")),
            ),
        )
        .await;
        assert_eq!(core.pgp_reach("carol@example.org").await.unwrap().0, Reach::Unverified);
        assert_eq!(core.pgp_reach("carol@example.net").await.unwrap().0, Reach::Unverified);
        assert_eq!(core.keys(&account).await.unwrap()["contacts"].as_array().unwrap().len(), 1);
        // a new key from one address replaces the old one there only
        let carol2 = pgp::pgp_generate("Carol", &["carol@example.org".into()], "carols passphrase").unwrap();
        core.note_autocrypt(
            &account,
            None,
            &message(
                "carol@example.org",
                "Mon, 04 May 2024 10:00:00 +0000",
                Some(&header("carol@example.org", &carol2.key, "carol@example.org")),
            ),
        )
        .await;
        assert_eq!(
            core.encryption_key("carol@example.org", Protocol::Pgp).await.unwrap().unwrap().fingerprint,
            carol2.key.fingerprint
        );
        assert_eq!(
            core.encryption_key("carol@example.net", Protocol::Pgp).await.unwrap().unwrap().fingerprint,
            carol.key.fingerprint
        );
    }

    #[tokio::test]
    async fn each_account_keeps_its_own_autocrypt_keys() {
        let (core, account, _dir) = core_with_account().await;
        let server = |h: &str| ServerInput {
            host: h.into(),
            port: 993,
            security: "tls".into(),
            username: "me2".into(),
            password: "pw".into(),
        };
        let other = core
            .add_account(AccountInput {
                name: "Home".into(),
                sender_name: None,
                email: "me@example.org".into(),
                imap: server("imap.example.org"),
                smtp: server("smtp.example.org"),
                sync_months: None,
            })
            .await
            .unwrap()
            .id;
        let bob = pgp::pgp_generate("Bob", &["bob@example.net".into()], "bobs passphrase").unwrap();
        let header = autocrypt::emit(
            "bob@example.net",
            false,
            &pgp::autocrypt_keydata(&bob.key.public_data, "bob@example.net").unwrap(),
        );
        let m = message("bob@example.net", "Mon, 01 May 2024 10:00:00 +0000", Some(&header));
        core.note_autocrypt(&account, None, &m).await;
        core.note_autocrypt(&other, None, &m).await;
        for a in [&account, &other] {
            assert_eq!(core.keys(a).await.unwrap()["contacts"].as_array().unwrap().len(), 1, "{a}");
        }
    }

    fn lookup_running(addr: &str) {
        lookups().lock().unwrap().insert(addr.into(), Lookup::Pending);
    }

    fn found_in_directory(g: &pgp::Generated, addr: &str) -> ParsedKey {
        let data = pgp::autocrypt_keydata(&g.key.public_data, addr).unwrap();
        let mut k = pgp::public_key_for(&data, addr, true).unwrap();
        set_origin(&mut k, "wkd");
        k
    }

    fn key_header(g: &pgp::Generated, addr: &str) -> String {
        autocrypt::emit(addr, true, &pgp::autocrypt_keydata(&g.key.public_data, addr).unwrap())
    }

    /// A key that only came with mail doesn't stop the search for one in the provider's directory; found there too, it
    /// counts as found, for the address it was found for and no other.
    #[tokio::test]
    async fn a_key_from_mail_is_still_looked_up() {
        let (core, account, _dir) = core_with_account().await;
        let (one, two) = ("one@lookup.example.net", "two@lookup.example.net");
        let g = pgp::pgp_generate("Bob", &[one.into(), two.into()], "bobs passphrase").unwrap();
        for (addr, day) in [(one, 1), (two, 2)] {
            let date = format!("Wed, 0{day} May 2024 10:00:00 +0000");
            core.note_autocrypt(&account, None, &message(addr, &date, Some(&key_header(&g, addr)))).await;
            assert_eq!(core.pgp_reach(addr).await.unwrap().0, Reach::Unverified);
        }
        lookup_running(one);
        let s = core.security(&account, None, Some(one)).await.unwrap();
        assert_eq!(
            (&s["looking"], &s["recipients"][0]["looking"], &s["suggest"]),
            (&json!(true), &json!(true), &Value::Null)
        );
        core.save_found_key(&account, &found_in_directory(&g, one), "wkd").await.unwrap();
        assert_eq!(core.pgp_reach(one).await.unwrap(), (Reach::Key, Some("wkd".into())));
        assert_eq!(core.pgp_reach(two).await.unwrap(), (Reach::Unverified, Some("autocrypt".into())));
        let s = core.security(&account, None, Some(one)).await.unwrap();
        assert_eq!((&s["looking"], &s["suggest"]), (&json!(false), &json!("pgp")), "found: nothing more to look for");
        // mail from the other address changes nothing about either
        core.note_autocrypt(
            &account,
            None,
            &message(two, "Fri, 03 May 2024 10:00:00 +0000", Some(&key_header(&g, two))),
        )
        .await;
        assert_eq!(core.pgp_reach(one).await.unwrap().0, Reach::Key);
        assert_eq!(core.pgp_reach(two).await.unwrap().0, Reach::Unverified);
        // nor does its key vouch for the other address's signatures
        assert_eq!(core.known_keys().await.unwrap()[0].emails, [one]);
        core.save_found_key(&account, &found_in_directory(&g, two), "wkd").await.unwrap();
        assert_eq!(core.pgp_reach(two).await.unwrap().0, Reach::Key);
        assert_eq!(core.pgp_reach(one).await.unwrap().0, Reach::Key);
        lookups().lock().unwrap().remove(one);
    }

    /// No key is kept from mail that the account's receiving server says may be forged; from mail that passed, or that
    /// nothing is known about, it is.
    #[tokio::test]
    async fn no_key_is_kept_from_mail_that_failed_the_checks() {
        let (core, account, _dir) = core_with_account().await;
        core.set_authserv(&account, json!({ "ids": "mx.example.com" })).await.unwrap();
        for (n, (results, kept)) in [
            ("Authentication-Results: mx.example.com; dmarc=fail header.from=example.net\r\n", false),
            ("Authentication-Results: mx.example.com; dmarc=pass header.from=example.net\r\n", true),
            ("Authentication-Results: elsewhere.test; dmarc=fail header.from=example.net\r\n", true),
            ("", true),
        ]
        .into_iter()
        .enumerate()
        {
            let addr = format!("bob{n}@example.net");
            let g = pgp::pgp_generate("Bob", std::slice::from_ref(&addr), "bobs passphrase").unwrap();
            let mut raw = results.as_bytes().to_vec();
            raw.extend(message(&addr, "Wed, 01 May 2024 10:00:00 +0000", Some(&key_header(&g, &addr))));
            core.note_autocrypt(&account, None, &raw).await;
            assert_eq!(core.pgp_reach(&addr).await.unwrap().0 != Reach::None, kept, "{results}");
        }
    }
}
