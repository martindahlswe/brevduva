//! More of the Contacts view: photos, duplicates merged into one card, and .vcf files read in and written out.
//!  - a photo is the card's PHOTO, written in the card's own vCard version; the list and the mail list ask for it by
//!    the fingerprint kept with the copy, so an unchanged photo comes from the cache
//!  - likely duplicates are looked for in each address book that can be written: the same email address, or the same
//!    name and a phone number in common. A merge writes one card with everything of all of them (one name and photo,
//!    chosen) over one of them, and deletes the others; what they were is handed back, so the merge can be undone
//!  - an import reads every card of a .vcf file into one address book: a card whose UID is there already replaces it

use std::collections::HashMap;

use base64::Engine;
use futures_util::StreamExt;
use serde_json::{Value, json};

use crate::compose::In;
use crate::contacts::{card_id, dav_refused, inside, list, parse_card_id, refuse};
use crate::dav::client::{self, Creds};
use crate::dav::vcard;
use crate::store::rusqlite::{OptionalExtension, params};
use crate::{Core, Error, Refusal, store};

/// Cards merged into one at a time, at most.
const MAX_MERGE: usize = 10;
/// Cards one import may hold.
const MAX_IMPORT: usize = 5000;
/// One card read in or put back, at most (a card with a big photo fits).
const MAX_CARD: usize = 1024 * 1024;
/// Cards written to the server at the same time during an import.
const AT_ONCE: usize = 4;
const VCARD: &str = "text/vcard; charset=utf-8";

/// A file name made from a name someone chose: no characters a file system refuses, not too long.
fn file_name(name: &str, fallback: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let n = n.trim().trim_matches('.').chars().take(80).collect::<String>();
    format!("{}.vcf", if n.trim().is_empty() { fallback } else { n.trim() })
}

/// The name a new card is kept under on the server: its UID when that's safe in an address, else a new one.
fn object_name(uid: &str) -> String {
    if !uid.is_empty() && uid.len() <= 200 && uid.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b)) && !uid.starts_with('.') {
        format!("{uid}.vcf")
    } else {
        format!("{}.vcf", store::new_id())
    }
}

impl Core {
    /// A card as copied here: its ETag and text. None when it isn't copied (yet).
    async fn copied_card(&self, book_id: &str, url: &str) -> Result<Option<(String, String)>, Error> {
        let (b, u) = (book_id.to_string(), url.to_string());
        let row: Option<(String, Option<Vec<u8>>)> =
            self.read(move |c| c.query_row("select etag, sealed from dav_contacts where collection_id = ?1 and href = ?2", params![b, u], |r| Ok((r.get(0)?, r.get(1)?))).optional()).await?;
        Ok(row.and_then(|(etag, sealed)| {
            let s = sealed?;
            let data = self.secrets.open_for("card", &s, url).ok()?;
            Some((etag, String::from_utf8_lossy(&data).into_owned()))
        }))
    }

    /// `GET /api/addressbook/photo?id=`: the contact's photo, as its type and bytes.
    pub async fn card_photo(&self, id: &str) -> Result<(String, Vec<u8>), Error> {
        let none = || refuse(Refusal::NotFound, "That contact has no photo.");
        let (book_id, name) = parse_card_id(id)?;
        let b = self.book(&book_id, false).await?;
        let url = inside(&b.url, &name, "That contact was not found.")?;
        let (_, text) = self.copied_card(&b.id, &url).await?.ok_or_else(none)?;
        let photo = vcard::parse_card(&text).photo.ok_or_else(none)?;
        let (head, data) = photo.split_once(',').ok_or_else(none)?;
        let mime = head.trim_start_matches("data:").trim_end_matches(";base64").to_string();
        let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|_| none())?;
        Ok((mime, bytes))
    }

    /// `GET /api/addressbook/photos`: for each email address of a contact with a photo, which card it's on and the
    /// photo's fingerprint, so the mail list can show the sender's photo. The first card with an address wins.
    pub async fn contact_photos(&self) -> Result<Value, Error> {
        #[allow(clippy::type_complexity)]
        let rows: Vec<(String, String, String, String, String)> = self
            .read(|c| {
                c.prepare(
                    "select k.collection_id, c.url, k.href, k.emails, k.photo from dav_contacts k join dav_collections c on c.id = k.collection_id
                     join dav_accounts a on a.id = c.dav_account_id
                     where c.enabled and k.photo != '' order by a.use_nextcloud desc, a.created_at, c.name collate text, k.name collate text",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                .collect()
            })
            .await?;
        let mut out = serde_json::Map::new();
        for (book, url, href, emails, photo) in rows {
            let id = card_id(&book, &url, &href);
            for e in list(&emails) {
                out.entry(e).or_insert_with(|| json!({ "id": id, "v": photo }));
            }
        }
        Ok(Value::Object(out))
    }

    /// `GET /api/addressbook/duplicates`: sets of contacts in one address book (that can be written) that are likely
    /// the same person.
    pub async fn duplicate_cards(&self) -> Result<Value, Error> {
        #[allow(clippy::type_complexity)]
        let rows: Vec<(String, String, String, String, String, String, String)> = self
            .read(|c| {
                c.prepare(
                    "select k.collection_id, c.url, k.href, k.name, k.emails, k.phones, k.org from dav_contacts k join dav_collections c on c.id = k.collection_id
                     where c.enabled and not c.read_only and k.kind != 'group' order by k.collection_id, k.name collate text, k.href",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?
                .collect()
            })
            .await?;
        let mut by_book: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            match by_book.last_mut() {
                Some((b, l)) if *b == r.0 => l.push(i),
                _ => by_book.push((r.0.clone(), vec![i])),
            }
        }
        let mut sets = Vec::new();
        for (book, idx) in by_book {
            let items: Vec<vcard::DupItem> = idx.iter().map(|&i| vcard::DupItem { name: rows[i].3.clone(), emails: list(&rows[i].4), phones: list(&rows[i].5) }).collect();
            for (set, why) in vcard::find_duplicates(&items) {
                let cards: Vec<Value> = set
                    .iter()
                    .map(|&n| {
                        let r = &rows[idx[n]];
                        json!({ "id": card_id(&r.0, &r.1, &r.2), "name": r.3, "emails": list(&r.4), "phones": list(&r.5), "org": r.6 })
                    })
                    .collect();
                sets.push(json!({ "bookId": book, "reasons": why, "cards": cards }));
            }
        }
        Ok(Value::Array(sets))
    }

    /// `POST /api/addressbook/merge` { ids, keep, photoFrom }: the cards (two or more, of one address book) become one,
    /// written over `keep`; the others are deleted. `photoFrom`: the card whose photo is used (null: none; left out:
    /// the kept card's). The cards as they were come back as `undo`, for `restore`.
    pub async fn merge_cards(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let ids = i.strings("ids");
        let keep = i.string("keep");
        let photo_from = match i.get("photoFrom") {
            None => Some(keep.clone().unwrap_or_default()),
            Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => {
                i.issue(&["photoFrom"], "Expected string");
                None
            }
        };
        if keep.is_none() && i.issues.is_empty() {
            i.issue(&["keep"], "Required");
        }
        i.done()?;
        let keep = keep.unwrap_or_default();
        let mut ids: Vec<String> = ids.into_iter().fold(Vec::new(), |mut v, x| {
            if !v.contains(&x) {
                v.push(x);
            }
            v
        });
        if ids.len() < 2 {
            return Err(refuse(Refusal::BadInput, "Choose at least two contacts to merge."));
        }
        if ids.len() > MAX_MERGE {
            return Err(refuse(Refusal::BadInput, "At most 10 contacts can be merged at once."));
        }
        let Some(k) = ids.iter().position(|x| *x == keep) else { return Err(refuse(Refusal::BadInput, "The contact to keep must be one of those merged.")) };
        ids.swap(0, k);
        let photo = match &photo_from {
            None => None,
            Some(p) => Some(ids.iter().position(|x| x == p).ok_or_else(|| refuse(Refusal::BadInput, "The photo must be one of the merged contacts'."))?),
        };
        let mut book: Option<crate::contacts::Col> = None;
        let mut urls = Vec::new();
        for id in &ids {
            let (book_id, name) = parse_card_id(id)?;
            if book.as_ref().is_some_and(|b| b.id != book_id) {
                return Err(refuse(Refusal::BadInput, "Only contacts of the same address book can be merged."));
            }
            if book.is_none() {
                book = Some(self.book(&book_id, true).await?);
            }
            let b = book.as_ref().expect("set above");
            let url = inside(&b.url, &name, "That contact was not found.")?;
            // two ids for one card ("a.vcf", "./a.vcf"): merging would delete the card it keeps
            if urls.contains(&url) {
                return Err(refuse(Refusal::BadInput, "The same contact was chosen twice."));
            }
            urls.push(url);
        }
        let b = book.expect("two or more");
        let c = self.dav_creds(&b.account).await?;
        // the cards as the server has them now, with their ETags: nothing changed meanwhile in another app is lost
        let mut found = Vec::new();
        for url in &urls {
            match client::get_object(&c, url).await.map_err(dav_refused)? {
                Some(o) => found.push(o),
                None => return Err(refuse(Refusal::NotFound, "One of the contacts was not found. It may have been deleted in another app.")),
            }
        }
        if found.iter().any(|o| vcard::parse_card(&o.data).kind == "group") {
            return Err(refuse(Refusal::BadInput, "A group card can't be merged with contacts."));
        }
        let texts: Vec<&str> = found.iter().map(|o| o.data.as_str()).collect();
        let fields = vcard::merge(&texts, 0, photo);
        let data = vcard::build_card(&fields, Some(&found[0].data), "", store::now_ms());
        let etag = client::put_object(&c, &urls[0], &data, false, Some(&found[0].etag), VCARD).await.map_err(|e| {
            if e.status == 409 { refuse(Refusal::Conflict, "A contact was changed in another app at the same moment. Try again.") } else { dav_refused(e) }
        })?;
        self.written(&c, &b.id, &urls[0], &data, &etag).await?;
        let mut failed = Vec::new();
        for (url, o) in urls.iter().zip(&found).skip(1) {
            match client::delete_object(&c, url, Some(&o.etag)).await {
                Ok(()) => {
                    let (bid, u) = (b.id.clone(), url.clone());
                    self.read(move |c| c.execute("delete from dav_contacts where collection_id = ?1 and href = ?2", params![bid, u])).await?;
                }
                Err(e) => failed.push(e.message),
            }
        }
        let undo: Vec<Value> = ids.iter().zip(&found).map(|(id, o)| json!({ "id": id, "data": o.data })).collect();
        Ok(json!({ "id": ids[0], "undo": undo, "notDeleted": failed.len(), "error": failed.first() }))
    }

    /// `POST /api/addressbook/restore` { cards: [{ id, data }] }: cards put back as they were (a merge undone): each is
    /// written at its own place, over what's there now or anew.
    pub async fn restore_cards(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let items = i.array("cards");
        let mut cards = Vec::new();
        for (n, x) in items.iter().enumerate() {
            match (x.get("id").and_then(Value::as_str), x.get("data").and_then(Value::as_str)) {
                (Some(id), Some(data)) => cards.push((id.to_string(), data.to_string())),
                _ => i.issue(&["cards", &n.to_string()], "Expected { id, data }"),
            }
        }
        i.done()?;
        if cards.is_empty() || cards.len() > MAX_MERGE {
            return Err(refuse(Refusal::BadInput, "Nothing to put back."));
        }
        for (id, data) in &cards {
            if data.len() > MAX_CARD || vcard::split_cards(data).len() != 1 {
                return Err(refuse(Refusal::BadInput, "That is not a contact card."));
            }
            let (book_id, name) = parse_card_id(id)?;
            let b = self.book(&book_id, true).await?;
            let url = inside(&b.url, &name, "That contact was not found.")?;
            let c = self.dav_creds(&b.account).await?;
            let now = client::get_object(&c, &url).await.map_err(dav_refused)?;
            let etag = client::put_object(&c, &url, data, now.is_none(), now.as_ref().map(|o| o.etag.as_str()), VCARD).await.map_err(dav_refused)?;
            self.written(&c, &b.id, &url, data, &etag).await?;
        }
        Ok(json!({ "restored": cards.len() }))
    }

    /// `GET /api/addressbook/export?book=` or `?ids=a,b`: the cards of an address book, or the ones chosen, as one
    /// .vcf file: its name and text. Cards are written as the server has them, every line kept.
    pub async fn export_cards(&self, book: Option<&str>, ids: Option<&str>) -> Result<(String, String), Error> {
        let mut cards = Vec::new();
        let mut names = Vec::new();
        if let Some(book) = book.filter(|b| !b.is_empty()) {
            let b = self.book(book, false).await?;
            let bid = b.id.clone();
            let rows: Vec<(String, Option<Vec<u8>>)> = self
                .read(move |c| c.prepare("select href, sealed from dav_contacts where collection_id = ?1 order by kind, name collate text, href")?.query_map([bid], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
                .await?;
            for (href, sealed) in rows {
                if let Some(d) = sealed.and_then(|s| self.secrets.open_for("card", &s, &href).ok()) {
                    cards.push(String::from_utf8_lossy(&d).into_owned());
                }
            }
            return Ok((file_name(&b.name, "Contacts"), vcard::join_cards(&cards)));
        }
        let ids: Vec<&str> = ids.unwrap_or_default().split(',').map(str::trim).filter(|x| !x.is_empty()).collect();
        if ids.is_empty() {
            return Err(refuse(Refusal::BadInput, "Choose the contacts to export."));
        }
        if ids.len() > MAX_IMPORT {
            return Err(refuse(Refusal::BadInput, "At most 5000 contacts can be exported at once; export the address book instead."));
        }
        let mut books: HashMap<String, crate::contacts::Col> = HashMap::new();
        for id in ids {
            let (book_id, name) = parse_card_id(id)?;
            if !books.contains_key(&book_id) {
                books.insert(book_id.clone(), self.book(&book_id, false).await?);
            }
            let b = &books[&book_id];
            let url = inside(&b.url, &name, "That contact was not found.")?;
            let text = match self.copied_card(&b.id, &url).await? {
                Some((_, t)) => t,
                None => {
                    let c = self.dav_creds(&b.account).await?;
                    let Some(o) = client::get_object(&c, &url).await.map_err(dav_refused)? else { continue };
                    o.data
                }
            };
            names.push(vcard::parse_card(&text).name);
            cards.push(text);
        }
        if cards.is_empty() {
            return Err(refuse(Refusal::NotFound, "Those contacts were not found."));
        }
        let name = if cards.len() == 1 { file_name(&names[0], "Contact") } else { format!("{} contacts.vcf", cards.len()) };
        Ok((name, vcard::join_cards(&cards)))
    }

    /// `POST /api/addressbook/import` { bookId, text }: every card of a .vcf file into the address book. A card whose
    /// UID is already in it replaces that one; the others are added. How many were added and replaced, and which failed.
    pub async fn import_cards(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let book_id = i.string("bookId");
        let text = i.string("text");
        for (k, v) in [("bookId", book_id.is_none()), ("text", text.is_none())] {
            if v && !i.issues.iter().any(|x| x.path.first().map(String::as_str) == Some(k)) {
                i.issue(&[k], "Required");
            }
        }
        i.done()?;
        let b = self.book(&book_id.unwrap_or_default(), true).await?;
        let cards = vcard::split_cards(&text.unwrap_or_default());
        if cards.is_empty() {
            return Err(refuse(Refusal::BadInput, "No contacts were found in that file. A .vcf file holds cards from BEGIN:VCARD to END:VCARD."));
        }
        if cards.len() > MAX_IMPORT {
            return Err(refuse(Refusal::TooLarge, "A file can hold at most 5000 contacts here. Split it, and import the parts one by one."));
        }
        let bid = b.id.clone();
        let have: HashMap<String, String> = self
            .read(move |c| c.prepare("select uid, href from dav_contacts where collection_id = ?1 and uid != ''")?.query_map([bid], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .await?;
        let c = self.dav_creds(&b.account).await?;
        // a UID twice in the file: the last card is the one that stays
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut prepared = Vec::new();
        for card in &cards {
            let (data, uid) = vcard::prepare_import(card, &store::new_id());
            seen.insert(uid.clone(), prepared.len());
            prepared.push((data, uid));
        }
        let jobs: Vec<(String, String)> = prepared.into_iter().enumerate().filter(|(n, (_, uid))| seen.get(uid) == Some(n)).map(|(_, x)| x).collect();
        let results: Vec<Result<bool, (String, String)>> = futures_util::stream::iter(jobs.into_iter().map(|(data, uid)| {
            let (c, b, have) = (&c, &b, &have);
            async move {
                let who = || {
                    let n = vcard::parse_card(&data).name;
                    if n.is_empty() { "A contact".to_string() } else { n }
                };
                if data.len() > MAX_CARD {
                    return Err((who(), "The card is larger than 1 MB.".to_string()));
                }
                self.import_one(c, b, &data, &uid, have.get(&uid).map(String::as_str)).await.map_err(|e| (who(), e.to_string()))
            }
        }))
        .buffer_unordered(AT_ONCE)
        .collect()
        .await;
        let updated = results.iter().filter(|r| matches!(r, Ok(true))).count();
        let added = results.iter().filter(|r| matches!(r, Ok(false))).count();
        let failed: Vec<Value> = results.iter().filter_map(|r| r.as_ref().err()).map(|(name, error)| json!({ "name": name, "error": error })).collect();
        Ok(json!({ "added": added, "updated": updated, "failedCount": failed.len(), "failed": failed.into_iter().take(20).collect::<Vec<_>>() }))
    }

    /// One card of an import: over the card with its UID (`existing`, its address), or new. Whether it replaced one.
    async fn import_one(&self, c: &Creds, b: &crate::contacts::Col, data: &str, uid: &str, existing: Option<&str>) -> Result<bool, Error> {
        let (url, mut replace) = match existing {
            Some(href) => (href.to_string(), true),
            None => (inside(&b.url, &object_name(uid), "That contact was not found.")?, false),
        };
        loop {
            // replaced as the server has it now, whatever its version: importing a file is meant to overwrite
            let now = if replace { client::get_object(c, &url).await.map_err(dav_refused)? } else { None };
            match client::put_object(c, &url, data, now.is_none(), now.as_ref().map(|o| o.etag.as_str()), VCARD).await {
                Ok(etag) => {
                    // the server's tidied-up version comes with the next sync; until then the copy has what was sent
                    self.store_card(&b.id, &url, &etag, data).await?;
                    return Ok(now.is_some());
                }
                // something already at that name (not in the copy yet): replaced, once
                Err(e) if e.status == 409 && !replace => replace = true,
                Err(e) => return Err(dav_refused(e)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_card_chosen_twice_is_not_merged() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.read(|c| {
            c.execute_batch(
                "insert into dav_accounts (id, name, base_url, created_at) values ('d', 'D', 'https://d.test', 0);
                 insert into dav_collections (id, dav_account_id, url, kind, name, enabled) values ('00000000-0000-4000-8000-000000000001', 'd', 'https://d.test/b/', 'addressbook', 'B', 1);",
            )
        })
        .await
        .unwrap();
        let id = |name: &str| crate::contacts::b64(&json!(["00000000-0000-4000-8000-000000000001", name]));
        let (a, same) = (id("a.vcf"), id("./a.vcf"));
        let r = core.merge_cards(json!({ "ids": [a, same], "keep": a })).await;
        assert!(matches!(&r, Err(Error::Refused(Refusal::BadInput, m)) if m == "The same contact was chosen twice."), "{r:?}");
    }

    #[test]
    fn names() {
        assert_eq!(file_name("Åsa: Berg/Ek", "Contact"), "Åsa_ Berg_Ek.vcf");
        assert_eq!(file_name("  ..  ", "Contacts"), "Contacts.vcf");
        assert_eq!(object_name("abc-123@x.test"), "abc-123@x.test.vcf");
        assert!(object_name("urn:uuid:1 2").ends_with(".vcf") && !object_name("urn:uuid:1 2").contains(':'));
        assert!(!object_name("../x").starts_with('.'));
    }
}
