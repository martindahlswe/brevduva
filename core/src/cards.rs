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
    if !uid.is_empty()
        && uid.len() <= 200
        && uid.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b))
        && !uid.starts_with('.')
    {
        format!("{uid}.vcf")
    } else {
        format!("{}.vcf", store::new_id())
    }
}

impl Core {
    /// A card as copied here: its ETag and text. None when it isn't copied (yet).
    async fn copied_card(&self, book_id: &str, url: &str) -> Result<Option<(String, String)>, Error> {
        let (b, u) = (book_id.to_string(), url.to_string());
        let row: Option<(String, Option<Vec<u8>>)> = self
            .read(move |c| {
                c.query_row(
                    "select etag, sealed from dav_contacts where collection_id = ?1 and href = ?2",
                    params![b, u],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
            })
            .await?;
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
            let items: Vec<vcard::DupItem> = idx
                .iter()
                .map(|&i| vcard::DupItem {
                    name: rows[i].3.clone(),
                    emails: list(&rows[i].4),
                    phones: list(&rows[i].5),
                })
                .collect();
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
        let Some(k) = ids.iter().position(|x| *x == keep) else {
            return Err(refuse(Refusal::BadInput, "The contact to keep must be one of those merged."));
        };
        ids.swap(0, k);
        let photo = match &photo_from {
            None => None,
            Some(p) => Some(
                ids.iter()
                    .position(|x| x == p)
                    .ok_or_else(|| refuse(Refusal::BadInput, "The photo must be one of the merged contacts'."))?,
            ),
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
                None => {
                    return Err(refuse(
                        Refusal::NotFound,
                        "One of the contacts was not found. It may have been deleted in another app.",
                    ));
                }
            }
        }
        if found.iter().any(|o| vcard::parse_card(&o.data).kind == "group") {
            return Err(refuse(Refusal::BadInput, "A group card can't be merged with contacts."));
        }
        let texts: Vec<&str> = found.iter().map(|o| o.data.as_str()).collect();
        let fields = vcard::merge(&texts, 0, photo);
        let data = vcard::build_card(&fields, Some(&found[0].data), "", store::now_ms());
        let etag = client::put_object(&c, &urls[0], &data, false, Some(&found[0].etag), VCARD).await.map_err(|e| {
            if e.status == 409 {
                refuse(Refusal::Conflict, "A contact was changed in another app at the same moment. Try again.")
            } else {
                dav_refused(e)
            }
        })?;
        self.written(&c, &b.id, &urls[0], &data, &etag).await?;
        let mut failed = Vec::new();
        for (url, o) in urls.iter().zip(&found).skip(1) {
            match client::delete_object(&c, url, Some(&o.etag)).await {
                Ok(()) => {
                    let (bid, u) = (b.id.clone(), url.clone());
                    self.read(move |c| {
                        c.execute("delete from dav_contacts where collection_id = ?1 and href = ?2", params![bid, u])
                    })
                    .await?;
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
            let etag = client::put_object(&c, &url, data, now.is_none(), now.as_ref().map(|o| o.etag.as_str()), VCARD)
                .await
                .map_err(dav_refused)?;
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
            return Err(refuse(
                Refusal::BadInput,
                "At most 5000 contacts can be exported at once; export the address book instead.",
            ));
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
        let name =
            if cards.len() == 1 { file_name(&names[0], "Contact") } else { format!("{} contacts.vcf", cards.len()) };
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
            return Err(refuse(
                Refusal::BadInput,
                "No contacts were found in that file. A .vcf file holds cards from BEGIN:VCARD to END:VCARD.",
            ));
        }
        if cards.len() > MAX_IMPORT {
            return Err(refuse(
                Refusal::TooLarge,
                "A file can hold at most 5000 contacts here. Split it, and import the parts one by one.",
            ));
        }
        let bid = b.id.clone();
        let have: HashMap<String, String> = self
            .read(move |c| {
                c.prepare("select uid, href from dav_contacts where collection_id = ?1 and uid != ''")?
                    .query_map([bid], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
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
        let jobs: Vec<(String, String)> =
            prepared.into_iter().enumerate().filter(|(n, (_, uid))| seen.get(uid) == Some(n)).map(|(_, x)| x).collect();
        let results: Vec<Result<bool, (String, String)>> =
            futures_util::stream::iter(jobs.into_iter().map(|(data, uid)| {
                let (c, b, have) = (&c, &b, &have);
                async move {
                    let who = || {
                        let n = vcard::parse_card(&data).name;
                        if n.is_empty() { "A contact".to_string() } else { n }
                    };
                    if data.len() > MAX_CARD {
                        return Err((who(), "The card is larger than 1 MB.".to_string()));
                    }
                    self.import_one(c, b, &data, &uid, have.get(&uid).map(String::as_str))
                        .await
                        .map_err(|e| (who(), e.to_string()))
                }
            }))
            .buffer_unordered(AT_ONCE)
            .collect()
            .await;
        let updated = results.iter().filter(|r| matches!(r, Ok(true))).count();
        let added = results.iter().filter(|r| matches!(r, Ok(false))).count();
        let failed: Vec<Value> = results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .map(|(name, error)| json!({ "name": name, "error": error }))
            .collect();
        Ok(
            json!({ "added": added, "updated": updated, "failedCount": failed.len(), "failed": failed.into_iter().take(20).collect::<Vec<_>>() }),
        )
    }

    /// One card of an import: over the card with its UID (`existing`, its address), or new. Whether it replaced one.
    async fn import_one(
        &self,
        c: &Creds,
        b: &crate::contacts::Col,
        data: &str,
        uid: &str,
        existing: Option<&str>,
    ) -> Result<bool, Error> {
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
        assert!(
            matches!(&r, Err(Error::Refused(Refusal::BadInput, m)) if m == "The same contact was chosen twice."),
            "{r:?}"
        );
    }

    #[test]
    fn names() {
        assert_eq!(file_name("Åsa: Berg/Ek", "Contact"), "Åsa_ Berg_Ek.vcf");
        assert_eq!(file_name("  ..  ", "Contacts"), "Contacts.vcf");
        assert_eq!(object_name("abc-123@x.test"), "abc-123@x.test.vcf");
        assert!(object_name("urn:uuid:1 2").ends_with(".vcf") && !object_name("urn:uuid:1 2").contains(':'));
        assert!(!object_name("../x").starts_with('.'));
    }

    use crate::fake_dav::{Dav, core_with_books, fake_dav, vcard};

    fn refused_as<T: std::fmt::Debug>(r: &Result<T, Error>, why: Refusal) -> bool {
        matches!(r, Err(Error::Refused(w, _)) if *w == why)
    }

    /// The id of the card at /books/{book}/{name}.vcf of the fake server.
    fn id_at(dav: &Dav, book_id: &str, book: &str, name: &str) -> String {
        card_id(book_id, &dav.url(&format!("/books/{book}/")), &dav.url(&format!("/books/{book}/{name}.vcf")))
    }

    /// A contact's photo comes from the copy, as its type and bytes; the mail list finds it by each address of the
    /// card, with the photo's fingerprint.
    #[tokio::test]
    async fn a_contacts_photo_is_served_from_the_copy() {
        let dav = fake_dav(&[("/books/friends/", "Friends", false)]).await;
        let (_dir, core, books) = core_with_books(&dav).await;
        let with = core
            .add_card(json!({ "bookId": books[0], "name": "Pia", "emails": [{ "value": "pia@example.test" }, { "value": "p@example.test" }], "photo": "data:image/png;base64,iVBORw0KGgo=" }))
            .await
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let without = core
            .add_card(json!({ "bookId": books[0], "name": "Nils", "emails": [{ "value": "nils@example.test" }] }))
            .await
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let (mime, bytes) = core.card_photo(&with).await.unwrap();
        assert_eq!((mime.as_str(), bytes.as_slice()), ("image/png", b"\x89PNG\r\n\x1a\n".as_slice()));
        assert!(refused_as(&core.card_photo(&without).await, Refusal::NotFound));
        let photos = core.contact_photos().await.unwrap();
        let v = vcard::fingerprint("data:image/png;base64,iVBORw0KGgo=");
        assert_eq!(
            photos,
            json!({ "pia@example.test": { "id": with, "v": v }, "p@example.test": { "id": with, "v": v } })
        );
    }

    /// Cards in one book with the same address are offered as duplicates; merged, the kept card gets everything of
    /// both (written as the version read) and the other is deleted (as the version read); the merge can be undone.
    #[tokio::test]
    async fn duplicates_are_merged_into_one_card_and_the_merge_can_be_undone() {
        let dav = fake_dav(&[("/books/friends/", "Friends", false)]).await;
        let one = vcard("a1", "FN:Anna Berg\r\nEMAIL:anna@example.test\r\nTEL:+46 70 123 45 67\r\n");
        let two = vcard("a2", "FN:Anna B\r\nEMAIL:ANNA@example.test\r\nORG:Example AB\r\n");
        dav.put("/books/friends/a1.vcf", &one);
        dav.put("/books/friends/a2.vcf", &two);
        dav.put("/books/friends/carl.vcf", &vcard("carl", "FN:Carl\r\nEMAIL:carl@example.test\r\n"));
        let (_dir, core, books) = core_with_books(&dav).await;
        core.address_cards(true).await.unwrap();
        let (a1, a2) = (id_at(&dav, &books[0], "friends", "a1"), id_at(&dav, &books[0], "friends", "a2"));
        let dups = core.duplicate_cards().await.unwrap();
        assert_eq!(dups.as_array().unwrap().len(), 1);
        let mut ids: Vec<&str> =
            dups[0]["cards"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
        ids.sort();
        let mut want = [a1.as_str(), a2.as_str()];
        want.sort();
        assert_eq!(ids, want);

        let merged = core.merge_cards(json!({ "ids": [a2, a1, a2], "keep": a1 })).await.unwrap();
        assert_eq!((merged["id"].as_str(), merged["notDeleted"].as_i64()), (Some(a1.as_str()), Some(0)));
        let kept = dav.card("/books/friends/a1.vcf").unwrap();
        assert!(kept.contains("FN:Anna Berg") && kept.contains("Example AB") && kept.contains("123 45 67"), "{kept}");
        assert!(dav.card("/books/friends/a2.vcf").is_none());
        assert!(dav.sent("PUT").last().unwrap().contains("if-match="));
        assert!(dav.sent("DELETE").last().unwrap().contains("if-match="));
        assert!(core.duplicate_cards().await.unwrap().as_array().unwrap().is_empty());

        let r = core.restore_cards(json!({ "cards": merged["undo"] })).await.unwrap();
        assert_eq!(r["restored"], 2);
        assert_eq!(
            (dav.card("/books/friends/a1.vcf").unwrap(), dav.card("/books/friends/a2.vcf").unwrap()),
            (one, two)
        );
        assert_eq!(core.duplicate_cards().await.unwrap().as_array().unwrap().len(), 1);
    }

    /// A merge is checked before anything is written: two to ten cards of one book, the kept one and the photo's
    /// among them, no group cards, all still on the server.
    #[tokio::test]
    async fn a_merge_is_checked_before_anything_is_written() {
        let dav = fake_dav(&[("/books/friends/", "Friends", false), ("/books/work/", "Work", false)]).await;
        dav.put("/books/friends/a.vcf", &vcard("a", "FN:A\r\n"));
        dav.put("/books/friends/team.vcf", &vcard("team", "FN:Team\r\nX-ADDRESSBOOKSERVER-KIND:group\r\n"));
        let (_dir, core, books) = core_with_books(&dav).await;
        let id = |book: usize, name: &str| id_at(&dav, &books[book], if book == 0 { "friends" } else { "work" }, name);
        let (a, b, team, w) = (id(0, "a"), id(0, "b"), id(0, "team"), id(1, "w"));
        let bad = |r: Result<Value, Error>, words: &str| {
            assert!(matches!(&r, Err(Error::Refused(_, m)) if m.contains(words)), "{words}: {r:?}")
        };
        bad(core.merge_cards(json!({ "ids": [a], "keep": a })).await, "at least two");
        let many: Vec<String> = (0..11).map(|i| id(0, &format!("c{i}"))).collect();
        bad(core.merge_cards(json!({ "ids": many, "keep": many[0] })).await, "At most 10");
        bad(core.merge_cards(json!({ "ids": [a, b], "keep": team })).await, "must be one of those merged");
        bad(core.merge_cards(json!({ "ids": [a, b], "keep": a, "photoFrom": team })).await, "photo must be one");
        bad(core.merge_cards(json!({ "ids": [a, w], "keep": a })).await, "same address book");
        bad(core.merge_cards(json!({ "ids": [a, b], "keep": a })).await, "not found");
        bad(core.merge_cards(json!({ "ids": [a, team], "keep": a, "photoFrom": null })).await, "group card");
        assert!(matches!(core.merge_cards(json!({ "ids": [a, b] })).await, Err(Error::Invalid(_))));
        assert!(matches!(
            core.merge_cards(json!({ "ids": [a, b], "keep": a, "photoFrom": 1 })).await,
            Err(Error::Invalid(_))
        ));
        assert!(dav.sent("PUT").is_empty() && dav.sent("DELETE").is_empty());
        // and what is put back must be one card each
        bad(core.restore_cards(json!({ "cards": [] })).await, "Nothing to put back");
        bad(core.restore_cards(json!({ "cards": [{ "id": a, "data": "hello" }] })).await, "not a contact card");
        assert!(matches!(core.restore_cards(json!({ "cards": [{ "id": a }] })).await, Err(Error::Invalid(_))));
    }

    /// An address book, or the cards chosen, as one .vcf file, every card as the server has it.
    #[tokio::test]
    async fn cards_are_exported_as_the_server_has_them() {
        let dav = fake_dav(&[("/books/friends/", "Friends: close", false)]).await;
        let (anna, bo) = (vcard("anna", "FN:Anna Berg\r\nX-CUSTOM:kept\r\n"), vcard("bo", "FN:Bo Ek\r\n"));
        dav.put("/books/friends/anna.vcf", &anna);
        dav.put("/books/friends/bo.vcf", &bo);
        let (_dir, core, books) = core_with_books(&dav).await;
        let id = |n: &str| id_at(&dav, &books[0], "friends", n);
        // not copied yet: read from the server
        let (name, text) = core.export_cards(None, Some(&id("anna"))).await.unwrap();
        assert_eq!((name.as_str(), text.as_str()), ("Anna Berg.vcf", anna.as_str()));
        core.address_cards(true).await.unwrap();
        let (name, text) = core.export_cards(Some(&books[0]), None).await.unwrap();
        assert_eq!((name.as_str(), text), ("Friends_ close.vcf", format!("{anna}{bo}")));
        let (name, _) = core.export_cards(None, Some(&format!("{}, {}", id("anna"), id("bo")))).await.unwrap();
        assert_eq!(name, "2 contacts.vcf");
        assert!(refused_as(&core.export_cards(None, Some(" , ")).await, Refusal::BadInput));
        assert!(refused_as(&core.export_cards(None, Some(&id("gone"))).await, Refusal::NotFound));
        assert!(refused_as(
            &core.export_cards(Some("00000000-0000-4000-8000-000000000099"), None).await,
            Refusal::NotFound
        ));
    }

    /// An import adds each card of the file; one whose UID the book has (or that is already on the server under its
    /// name) replaces that one; the last of the same UID twice wins. What fails is said by the card's name.
    #[tokio::test]
    async fn an_import_adds_new_cards_and_replaces_those_with_the_same_uid() {
        let dav = fake_dav(&[("/books/friends/", "Friends", false), ("/books/company/", "Company", true)]).await;
        dav.put("/books/friends/anna-on-server.vcf", &vcard("anna", "FN:Anna Old\r\n"));
        let (_dir, core, books) = core_with_books(&dav).await;
        core.address_cards(true).await.unwrap();
        // on the server under its name, but not copied here yet
        dav.put("/books/friends/clash.vcf", &vcard("clash", "FN:Clash Old\r\n"));
        let file = [
            vcard("anna", "FN:Anna New\r\n"),
            vcard("new-1", "FN:First Try\r\n"),
            vcard("new-1", "FN:Second Try\r\n"),
            "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Without Uid\r\nEND:VCARD\r\n".to_string(),
            vcard("clash", "FN:Clash New\r\n"),
        ]
        .concat();
        let r = core.import_cards(json!({ "bookId": books[0], "text": file })).await.unwrap();
        assert_eq!(r, json!({ "added": 2, "updated": 2, "failedCount": 0, "failed": [] }));
        assert!(dav.card("/books/friends/anna-on-server.vcf").unwrap().contains("FN:Anna New"));
        assert!(dav.card("/books/friends/new-1.vcf").unwrap().contains("FN:Second Try"));
        assert!(dav.card("/books/friends/clash.vcf").unwrap().contains("FN:Clash New"));
        assert_eq!(dav.with(|s| s.cards.len()), 4);

        dav.with(|s| s.fail.push(("PUT", 500)));
        let r = core.import_cards(json!({ "bookId": books[0], "text": vcard("z", "FN:Zed\r\n") })).await.unwrap();
        assert_eq!((r["failedCount"].as_i64(), r["failed"][0]["name"].as_str()), (Some(1), Some("Zed")));
        assert!(refused_as(
            &core.import_cards(json!({ "bookId": books[0], "text": "not a card" })).await,
            Refusal::BadInput
        ));
        assert!(refused_as(&core.import_cards(json!({ "bookId": books[1], "text": file })).await, Refusal::Forbidden));
        assert!(matches!(core.import_cards(json!({ "text": file })).await, Err(Error::Invalid(_))));
    }
}
