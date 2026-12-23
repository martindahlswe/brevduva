//! Contact details from signatures (smart features): when someone in your contacts signs a message with a phone number,
//! title or company their card doesn't have, the reader offers to add it. The signature is found by plain rules (after
//! "-- " or a sign-off like "Best regards"); phone numbers are read from it by code, and the model only says which of
//! its lines is the title and which the company, under a grammar. Everything it says must be the signature's own
//! words. The card is compared afresh each time (a kept answer is the signature's details, not what to change), and
//! nothing changes until the person presses Update in the reader, which saves the card the usual way.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::store::rusqlite::{OptionalExtension, params};
use crate::{Core, Error};

/// The most lines a signature is read to.
const MAX_LINES: usize = 10;
/// The most characters of a signature given to the model.
pub const MAX_SIGNATURE: usize = 600;

/// Lines that end a message and start its signature.
const SIGN_OFFS: &[&str] = &[
    "best regards",
    "kind regards",
    "warm regards",
    "regards",
    "best wishes",
    "best",
    "thanks",
    "thank you",
    "many thanks",
    "cheers",
    "sincerely",
    "yours sincerely",
    "med vänliga hälsningar",
    "med vänlig hälsning",
    "vänliga hälsningar",
    "vänlig hälsning",
    "bästa hälsningar",
    "hälsningar",
    "mvh",
    "hälsar",
    "tack",
    "tack så mycket",
];

/// A phone number in a signature: "+46 70 111 22 33", "070-111 22 33", "(08) 123 456".
static PHONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\+?\(?\d[\d\s\-().]{5,18}\d").expect("a valid pattern"));

/// A Swedish organisation or personal number ("556677-8899").
static ORG_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{6}-\d{4}$").expect("a valid pattern"));

/// Where the quoted part of a reply starts.
fn quote_head(line: &str) -> bool {
    let l = line.trim().to_lowercase();
    (l.starts_with("on ") && l.contains(" wrote") && l.ends_with(':'))
        || (l.starts_with("den ") && l.contains(" skrev") && l.ends_with(':'))
        || l.starts_with("-----original message-----")
        || l.starts_with("-----ursprungligt meddelande-----")
        || l.starts_with("from: ")
        || l.starts_with("från: ")
}

/// The message's signature: the lines after "-- ", else after its last sign-off ("Best regards,"), before any quoted
/// reply; at most `MAX_LINES` lines, blank ones left out. `None` when there is none, or it is a line or less.
pub fn signature_block(text: &str) -> Option<String> {
    let mut own: Vec<&str> = Vec::new();
    for line in text.lines() {
        if quote_head(line) {
            break;
        }
        if !line.trim_start().starts_with('>') {
            own.push(line.trim_end());
        }
    }
    let start = own.iter().position(|l| *l == "--" || *l == "-- ").map(|i| i + 1).or_else(|| {
        // the last sign-off near the end ("Best regards," or "Best regards, Erik")
        let from = own.len().saturating_sub(MAX_LINES + 6);
        (from..own.len())
            .rev()
            .find(|&i| {
                let l = own[i].trim().trim_end_matches([',', '.', '!', '/']).to_lowercase();
                SIGN_OFFS.iter().any(|s| l == *s || (l.starts_with(s) && l[s.len()..].starts_with([',', ' '])))
            })
            .map(|i| {
                // "Best regards, Erik": the name is on the sign-off line
                if own[i].contains(',') && !own[i].trim().ends_with(',') { i } else { i + 1 }
            })
    })?;
    let lines: Vec<String> = own[start..]
        .iter()
        .map(|l| {
            let l = l.trim();
            // "Best regards, Erik" → "Erik"
            match l.split_once(',') {
                Some((head, rest)) if SIGN_OFFS.contains(&head.trim().to_lowercase().as_str()) => {
                    rest.trim().to_string()
                }
                _ => l.to_string(),
            }
        })
        .filter(|l| !l.is_empty())
        .take(MAX_LINES)
        .collect();
    if lines.len() < 2 {
        return None;
    }
    let s = lines.join("\n");
    Some(super::prompts::clip(&s, MAX_SIGNATURE))
}

/// A phone's digits as compared: the last nine, so "+46 70 111 22 33" and "070-111 22 33" are the same number.
pub fn phone_key(p: &str) -> String {
    let d: String = p.chars().filter(char::is_ascii_digit).collect();
    d.chars().skip(d.len().saturating_sub(9)).collect()
}

/// The phone numbers in a signature, each with its kind as the card names them ("mobile", "work", or "" when the line
/// doesn't say), once each.
pub fn phones(signature: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in signature.lines() {
        let low = line.to_lowercase();
        // company and bank numbers
        if [
            "org.nr",
            "orgnr",
            "org nr",
            "org. nr",
            "vat",
            "moms",
            "bankgiro",
            "plusgiro",
            "iban",
            "bic",
            "reg.nr",
            "company no",
        ]
        .iter()
        .any(|w| low.contains(w))
        {
            continue;
        }
        for m in PHONE.find_iter(line) {
            let number = m.as_str().trim().trim_end_matches(['-', '.', '(']).trim().to_string();
            let digits = number.chars().filter(char::is_ascii_digit).count();
            // not a phone: a date, a postcode, an organisation number ("556677-8899")
            if !(7..=15).contains(&digits) || number.matches('-').count() > 2 || ORG_NUMBER.is_match(&number) {
                continue;
            }
            let before = &low[..low.find(&number.to_lowercase()).unwrap_or(0)];
            let label = before.rsplit(['|', '·', ',']).next().unwrap_or("").trim();
            let has = |ws: &[&str]| {
                ws.iter().any(|w| label.starts_with(w) || label.ends_with(w) || label.contains(&format!("{w}:")))
            };
            let kind = if has(&["mobile", "mobil", "mob", "cell", "m", "mobiltelefon"]) {
                "mobile"
            } else if has(&["fax"]) {
                continue;
            } else if has(&[
                "tel", "phone", "telefon", "direct", "direkt", "office", "kontor", "växel", "t", "work", "arbete",
            ]) {
                "work"
            } else if number.starts_with("+467") || number.starts_with("07") || number.starts_with("+46 7") {
                // a Swedish mobile number says so itself
                "mobile"
            } else {
                ""
            };
            if !out.iter().any(|(_, n)| phone_key(n) == phone_key(&number)) {
                out.push((kind.to_string(), number));
            }
        }
    }
    out.truncate(3);
    out
}

/// The model's title or company, kept only when it is the signature's own words, short, and not a name, address or
/// number.
pub fn checked(value: &str, signature: &str, name: &str) -> String {
    let v = super::parse::tidy(value, 100);
    let v = v.trim_matches(['|', ',', '-', ' ']).to_string();
    let low = v.to_lowercase();
    let ok = v.chars().count() >= 2
        && signature.to_lowercase().contains(&low)
        && !low.contains('@')
        && !low.contains("www.")
        && !low.contains("http")
        && v.chars().filter(char::is_ascii_digit).count() < 3
        && !name.to_lowercase().contains(&low)
        && !low.contains(&name.trim().to_lowercase())
        && signature.lines().next().is_none_or(|first| first.trim().to_lowercase() != low)
        && !SIGN_OFFS.contains(&low.as_str());
    if ok { v } else { String::new() }
}

/// What a signature's details add to a card: a phone it hasn't, and a title or company that differs (never what to
/// take away). Each with what the card has now (`was`, empty when nothing).
pub fn changes(found: &Value, card: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let have: Vec<String> =
        card["phones"].as_array().into_iter().flatten().filter_map(|p| p["value"].as_str()).map(phone_key).collect();
    for p in found["phones"].as_array().into_iter().flatten() {
        let n = p["value"].as_str().unwrap_or("");
        if !n.is_empty() && !have.contains(&phone_key(n)) {
            out.push(json!({ "field": "phone", "type": p["type"], "value": n, "was": "" }));
        }
    }
    for f in ["title", "org"] {
        let new = found[f].as_str().unwrap_or("").trim();
        let was = card[f].as_str().unwrap_or("").trim();
        // the company as the card keeps it: "Acme;Sales" (a department after ";")
        let was_first = was.split(';').next().unwrap_or("").trim();
        if !new.is_empty() && !new.eq_ignore_ascii_case(was) && !new.eq_ignore_ascii_case(was_first) {
            out.push(json!({ "field": f, "value": new, "was": was_first }));
        }
    }
    out
}

/// The person's card, found by their address: its id as the address book gives it, and the fields compared.
pub struct ContactCard {
    pub id: String,
    pub name: String,
    pub card: Value,
}

/// What the model is asked about: a message's signature and the sender's card.
pub struct SignatureAsk {
    /// The message's account (the answer is kept with it).
    pub account: String,
    pub email: String,
    pub signature: String,
    pub contact: ContactCard,
}

impl SignatureAsk {
    /// Where the answer is kept: the address and the signature (hashed: the keys are not sealed), so a signature seen
    /// before, in any message, isn't read again.
    pub fn key_part(&self) -> String {
        use sha2::{Digest, Sha256};
        let h = Sha256::digest(format!("{}\n{}", self.email, self.signature).as_bytes());
        h.iter().take(8).map(|b| format!("{b:02x}")).collect()
    }

    /// The answer: the signature's details (the model's title and company, checked, and the phones read by code), and
    /// what they add to the card now.
    pub fn result(&self, found: &Value) -> Value {
        json!({
            "contact": { "id": self.contact.id, "name": self.contact.name },
            "found": found,
            "changes": changes(found, &self.contact.card),
        })
    }

    /// The signature's details, from the model's answer (`{"title": …, "org": …}`).
    pub fn found(&self, answer: &Value) -> Value {
        let s = |k: &str| checked(answer[k].as_str().unwrap_or(""), &self.signature, &self.contact.name);
        let (title, org) = (s("title"), s("org"));
        let phones: Vec<Value> =
            phones(&self.signature).into_iter().map(|(t, v)| json!({ "type": t, "value": v })).collect();
        json!({ "title": if title.eq_ignore_ascii_case(&org) { String::new() } else { title }, "org": org, "phones": phones })
    }
}

impl Core {
    /// A message's signature and its sender's card, when there is both (mail from lists left out, and mail that may be
    /// forged: it says nothing of the contact).
    pub(crate) async fn signature_ask(&self, id: &str) -> Result<Option<SignatureAsk>, Error> {
        let m = self.message(id).await?;
        if m.unsubscribe.is_some() || super::no_reply_address(&m.item.from_addr) || super::may_be_forged(&m) {
            return Ok(None);
        }
        let Some(signature) = signature_block(&m.text) else { return Ok(None) };
        let Some(contact) = self.card_by_email(&m.item.from_addr).await? else { return Ok(None) };
        Ok(Some(SignatureAsk { account: m.account_id, email: m.item.from_addr.to_lowercase(), signature, contact }))
    }

    /// The card of someone in your (switched on, writable) address books with this address; the first one.
    pub(crate) async fn card_by_email(&self, email: &str) -> Result<Option<ContactCard>, Error> {
        let e = email.trim().to_lowercase();
        if e.is_empty() {
            return Ok(None);
        }
        let row: Option<(String, String, String, Option<Vec<u8>>)> = self
            .read(move |c| {
                c.query_row(
                    "select k.collection_id, b.url, k.href, k.sealed from dav_contacts k join dav_collections b on b.id = k.collection_id
                     where b.enabled and not b.read_only and k.kind != 'group'
                       and exists (select 1 from json_each(k.emails) j where lower(j.value) = ?1)
                     order by k.collection_id, k.href limit 1",
                    params![e],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
            })
            .await?;
        let Some((book, book_url, href, Some(sealed))) = row else { return Ok(None) };
        let Ok(data) = self.secrets.open_for("card", &sealed, &href) else { return Ok(None) };
        let c = crate::dav::vcard::parse_card(&String::from_utf8_lossy(&data));
        let card = json!({ "title": c.title, "org": c.org, "phones": c.phones });
        Ok(Some(ContactCard { id: crate::contacts::card_id(&book, &book_url, &href), name: c.name, card }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ERIK: &str = "Hi,\n\nAttached is our quote as agreed.\n\nBest regards,\nErik Holm\nInstallation manager | VVS Example AB\nMobile +46 70 111 22 33\n\nOn 12 Dec, Sara wrote:\n> Could you send the quote?\n> Best regards,\n> Sara\n> Mobile 070-999 88 77";

    #[test]
    fn the_signature_is_after_the_sign_off_and_before_the_quote() {
        assert_eq!(
            signature_block(ERIK).as_deref(),
            Some("Erik Holm\nInstallation manager | VVS Example AB\nMobile +46 70 111 22 33")
        );
        let dashes = "Hej!\nSes på fredag.\n-- \nLisa Ek\nEkonomichef, Exempel AB\nTel 08-123 456 78";
        assert_eq!(signature_block(dashes).as_deref(), Some("Lisa Ek\nEkonomichef, Exempel AB\nTel 08-123 456 78"));
        assert_eq!(
            signature_block("Text\nMvh, Anna\nSäljare\n0701234567").as_deref(),
            Some("Anna\nSäljare\n0701234567")
        );
        assert_eq!(signature_block("Just a line.\nThanks"), None, "a sign-off with nothing after it");
        assert_eq!(signature_block("No signature here at all."), None);
    }

    #[test]
    fn phones_are_read_by_code_with_their_kind() {
        let s = "Erik Holm\nTel: 08-555 123 45 | Mobil: 070-111 22 33\nFax 08-555 123 46\nOrg.nr 556677-8899\nStorgatan 4, 123 45 Stad\n556677-8899";
        assert_eq!(
            phones(s),
            [("work".to_string(), "08-555 123 45".to_string()), ("mobile".to_string(), "070-111 22 33".to_string())]
        );
        assert_eq!(phones("Erik\n+46 70 111 22 33"), [("mobile".to_string(), "+46 70 111 22 33".to_string())]);
        assert_eq!(phone_key("+46 70 111 22 33"), phone_key("070-111 22 33"));
    }

    #[test]
    fn the_model_s_title_and_company_must_be_the_signature_s_words() {
        let s = "Erik Holm\nInstallation manager | VVS Example AB\nMobile +46 70 111 22 33";
        assert_eq!(checked("Installation manager", s, "Erik Holm"), "Installation manager");
        assert_eq!(checked("Head of Sales", s, "Erik Holm"), "", "not in the signature");
        assert_eq!(checked("Erik Holm", s, "Erik Holm"), "", "the name");
        assert_eq!(checked("Erik", s, "Erik Holm"), "", "part of the name");
        assert_eq!(checked("Anna", "Anna\n0701234567", "Anna Berg"), "");
        assert_eq!(checked("+46 70 111 22 33", s, "Erik Holm"), "");
    }

    #[test]
    fn only_what_the_card_lacks_or_has_otherwise() {
        let found = json!({ "title": "Installation manager", "org": "VVS Example AB",
            "phones": [{ "type": "mobile", "value": "+46 70 111 22 33" }, { "type": "work", "value": "08-555 123 45" }] });
        let card = json!({ "title": "Technician", "org": "VVS Example AB;Service", "phones": [{ "type": "work", "value": "08555 12345" }] });
        assert_eq!(
            changes(&found, &card),
            [
                json!({ "field": "phone", "type": "mobile", "value": "+46 70 111 22 33", "was": "" }),
                json!({ "field": "title", "value": "Installation manager", "was": "Technician" }),
            ]
        );
        assert!(
            changes(
                &found,
                &json!({ "title": "installation manager", "org": "VVS Example AB", "phones": found["phones"] })
            )
            .is_empty()
        );
    }

    /// With `BREVDUVA_TEST_MODEL` (a chat model's GGUF file): a few signatures, the title and company read of them.
    #[test]
    #[ignore = "needs a model file (BREVDUVA_TEST_MODEL)"]
    fn live_with_a_real_model() {
        use std::sync::atomic::AtomicBool;
        let model =
            brevduva_llm::Model::load(std::path::Path::new(&std::env::var("BREVDUVA_TEST_MODEL").unwrap())).unwrap();
        let cases = [
            (
                "Erik Holm",
                "Erik Holm\nInstallation manager | VVS Example AB\nMobile +46 70 111 22 33",
                "Installation manager",
                "VVS Example AB",
            ),
            ("Lisa Ek", "Lisa Ek\nEkonomichef, Exempel AB\nTel 08-123 456 78", "Ekonomichef", "Exempel AB"),
            ("Anna Berg", "Anna\n0701234567", "", ""),
            (
                "Johan Lind",
                "Johan Lind\nSenior Developer\nNorthwind Example Ltd\nwww.northwind-example.test",
                "Senior Developer",
                "Northwind Example Ltd",
            ),
        ];
        for (name, sig, title, org) in cases {
            let (system, user) = crate::smart::prompts::signature_prompt(name, sig);
            let g = crate::smart::prompts::signature_grammar();
            let l = super::super::limits(super::super::Kind::Signature);
            let t = std::time::Instant::now();
            let out = model
                .generate(
                    &brevduva_llm::Request {
                        system: &system,
                        user: &user,
                        grammar: Some(&g),
                        max_tokens: l.tokens,
                        max_prefill: super::super::PREFILL,
                        max_time: l.time,
                        temperature: l.temperature,
                    },
                    &AtomicBool::new(false),
                    &mut |_| {},
                )
                .unwrap();
            let v: Value = serde_json::from_str(&out.text).unwrap();
            let (got_t, got_o) = (
                checked(v["title"].as_str().unwrap_or(""), sig, name),
                checked(v["org"].as_str().unwrap_or(""), sig, name),
            );
            eprintln!("--- {name} ({:.1} s): {} => {got_t:?} / {got_o:?}", t.elapsed().as_secs_f32(), out.text);
            assert_eq!((got_t.as_str(), got_o.as_str()), (title, org), "{sig}");
        }
    }

    #[tokio::test]
    async fn a_card_is_found_by_its_address() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let href = "https://dav.example.test/b/erik.vcf";
        let card = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:e1\r\nFN:Erik Holm\r\nTITLE:Technician\r\nEMAIL:Erik@vvs-example.test\r\nTEL;TYPE=WORK:08-555 123 45\r\nEND:VCARD\r\n";
        let sealed = core.secrets.seal_for("card", card.as_bytes(), href).unwrap();
        core.read(move |c| {
            c.execute_batch(
                "insert into dav_accounts (id, name, base_url, created_at) values ('d', 'D', 'https://dav.example.test/', 0);
                 insert into dav_collections (id, dav_account_id, kind, url, name) values ('b', 'd', 'addressbook', 'https://dav.example.test/b/', 'B');",
            )?;
            c.execute(
                "insert into dav_contacts (collection_id, href, name, emails, sealed) values ('b', ?1, 'Erik Holm', '[\"erik@vvs-example.test\"]', ?2)",
                params![href, sealed],
            )
        })
        .await
        .unwrap();
        let k = core.card_by_email("ERIK@vvs-example.test").await.unwrap().unwrap();
        assert_eq!(k.name, "Erik Holm");
        assert_eq!(k.card["title"], "Technician");
        assert_eq!(crate::contacts::parse_card_id(&k.id).unwrap(), ("b".to_string(), "erik.vcf".to_string()));
        assert!(core.card_by_email("someone@else.test").await.unwrap().is_none());
    }
}
