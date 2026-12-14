//! Contact cards (vCard 3.0, RFC 2426, and 4.0, RFC 6350) read into the fields the Contacts view shows and edits, and
//! written back. A card is changed in place: the properties the view edits are replaced, every other line (photos, custom
//! fields, another app's extensions, the UID, the version) is kept as the server had it, so editing here never loses what
//! another app put there.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

pub const PRODID: &str = "-//Brevduva//Brevduva//EN";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Typed {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Address {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub street: String,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub postcode: String,
    #[serde(default)]
    pub country: String,
}

/// What the Contacts view edits.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContactFields {
    /// FN: the name as shown
    pub name: String,
    pub given: String,
    pub family: String,
    pub nickname: String,
    pub org: String,
    pub title: String,
    pub emails: Vec<Typed>,
    pub phones: Vec<Typed>,
    pub addresses: Vec<Address>,
    pub urls: Vec<Typed>,
    /// YYYY-MM-DD, or --MM-DD without a year; "" when none
    pub birthday: String,
    pub note: String,
    /// CATEGORIES: the groups the contact is in. None: the card's stay as they are.
    pub categories: Option<Vec<String>>,
    /// PHOTO, as a data: URL (see [`clean_photo`]). None: the card's photo stays as it is; Some(None): it is taken off.
    pub photo: Option<Option<String>>,
}

/// A card as read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Card {
    pub uid: String,
    pub version: String,
    pub name: String,
    pub given: String,
    pub family: String,
    pub nickname: String,
    pub org: String,
    pub title: String,
    pub emails: Vec<Typed>,
    pub phones: Vec<Typed>,
    pub addresses: Vec<Address>,
    pub urls: Vec<Typed>,
    pub birthday: String,
    pub note: String,
    pub photo: Option<String>,
    pub categories: Vec<String>,
    /// The address marked as preferred (PREF), else the first one.
    pub preferred_email: String,
    /// "group" for a group card as Apple's Contacts makes them.
    pub kind: String,
    /// A group card's members: the UIDs of their cards (urn:uuid: taken off).
    pub members: Vec<String>,
}

#[derive(Debug, Clone)]
struct Line {
    group: String,
    name: String,
    params: Vec<(String, Vec<String>)>,
    value: String,
    raw: String,
}

impl Line {
    fn param(&self, k: &str) -> Vec<String> {
        self.params.iter().filter(|(n, _)| n == k).flat_map(|(_, v)| v.clone()).collect()
    }
}

fn unfold(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let b: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < b.len() {
        if b[i] == '\r' && i + 2 < b.len() + 1 && b.get(i + 1) == Some(&'\n') && matches!(b.get(i + 2), Some(' ' | '\t')) {
            i += 3;
            continue;
        }
        if b[i] == '\n' && matches!(b.get(i + 1), Some(' ' | '\t')) {
            i += 2;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Splits on `sep` outside double quotes.
fn split_unquoted(s: &str, sep: char) -> Vec<String> {
    let (mut out, mut cur, mut q) = (Vec::new(), String::new(), false);
    for c in s.chars() {
        if c == '"' {
            q = !q;
        }
        if c == sep && !q {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

fn parse_line(raw: &str) -> Option<Line> {
    // the value starts at the first colon outside a quoted parameter value
    let mut q = false;
    let mut at = None;
    for (i, c) in raw.char_indices() {
        if c == '"' {
            q = !q;
        } else if c == ':' && !q {
            at = Some(i);
            break;
        }
    }
    let i = at?;
    let (head, value) = (&raw[..i], &raw[i + 1..]);
    let mut parts = split_unquoted(head, ';');
    let mut name = parts.remove(0).trim().to_string();
    let mut group = String::new();
    if let Some(dot) = name.rfind('.')
        && dot > 0
    {
        group = name[..dot].to_string();
        name = name[dot + 1..].to_string();
    }
    let mut params: Vec<(String, Vec<String>)> = Vec::new();
    for p in parts {
        // vCard 2.1 and some 3.0 writers leave the TYPE= out: "TEL;WORK;VOICE:..."
        let (k, v) = match p.find('=') {
            Some(eq) => (p[..eq].trim().to_uppercase(), p[eq + 1..].to_string()),
            None => ("TYPE".to_string(), p.clone()),
        };
        let vals: Vec<String> = split_unquoted(&v, ',').into_iter().map(|x| x.trim().trim_matches('"').to_string()).filter(|x| !x.is_empty()).collect();
        match params.iter_mut().find(|(n, _)| *n == k) {
            Some((_, list)) => list.extend(vals),
            None => params.push((k, vals)),
        }
    }
    Some(Line { group, name: name.to_uppercase(), params, value: value.to_string(), raw: raw.to_string() })
}

/// Text value: \n is a line end, \, \; and \\ are themselves.
fn unesc(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\'
            && let Some(&n) = it.peek()
            && matches!(n, 'n' | 'N' | ',' | ';' | '\\')
        {
            it.next();
            out.push(if n == 'n' || n == 'N' { '\n' } else { n });
            continue;
        }
        out.push(c);
    }
    out
}

/// A text value escaped for a card line; every line end (a lone CR too) becomes \n, so no value can start a line of
/// its own.
fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace("\r\n", "\\n").replace(['\r', '\n'], "\\n")
}

/// A structured value (N, ADR, ORG) split at the semicolons that are not escaped.
fn fields_of(v: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev = '\0';
    for c in v.chars() {
        if c == ';' && prev != '\\' {
            out.push(unesc(&std::mem::take(&mut cur)));
        } else {
            cur.push(c);
        }
        prev = c;
    }
    out.push(unesc(&cur));
    out
}

/// A list value (CATEGORIES): the parts between the commas that aren't escaped, each unescaped.
pub fn split_list(v: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut it = v.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' && it.peek().is_some() {
            let n = it.next().unwrap_or_default();
            cur.push(if n == 'n' || n == 'N' { '\n' } else { n });
        } else if c == ',' {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out.into_iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

/// Group names as one CATEGORIES value: each escaped, so a comma in a name stays part of it.
pub fn join_list(names: &[String]) -> String {
    names.iter().map(|n| esc(n)).collect::<Vec<_>>().join(",")
}

fn uid_of(member: &str) -> String {
    let m = member.trim();
    // get(): byte 9 may fall inside a letter such as é, and slicing there would panic
    match m.get(..9) {
        Some(p) if p.eq_ignore_ascii_case("urn:uuid:") => m[9..].to_string(),
        _ => m.to_string(),
    }
}

const NOISE: [&str; 9] = ["PREF", "INTERNET", "VOICE", "X400", "MSG", "POSTAL", "PARCEL", "DOM", "INTL"];

/// The type as people say it: home, work, cell, ...
fn type_of(l: &Line, labels: &HashMap<String, String>) -> String {
    if !l.group.is_empty()
        && let Some(label) = labels.get(&l.group)
    {
        // Apple's own labels look like _$!<Mobile>!$_; ones people make are plain text
        if let Some(inner) = label.strip_prefix("_$!<").and_then(|x| x.strip_suffix(">!$_")) {
            return inner.to_lowercase();
        }
        return label.trim().to_string();
    }
    let t: Vec<String> =
        l.param("TYPE").iter().flat_map(|x| x.split(',').map(str::to_uppercase).collect::<Vec<_>>()).filter(|x| !NOISE.contains(&x.as_str())).collect();
    if t.iter().any(|x| x == "CELL" || x == "MOBILE") {
        return "mobile".into();
    }
    t.first().map(|x| x.to_lowercase()).unwrap_or_default()
}

fn digits(s: &str, n: usize) -> Option<&str> {
    s.get(..n).filter(|x| x.bytes().all(|b| b.is_ascii_digit()))
}

fn birthday_of(v: &str) -> String {
    let s = v.trim();
    // YYYY-?MM-?DD
    if let Some(y) = digits(s, 4) {
        let rest = &s[4..];
        let rest = rest.strip_prefix('-').unwrap_or(rest);
        if let Some(m) = digits(rest, 2) {
            let rest2 = &rest[2..];
            let rest2 = rest2.strip_prefix('-').unwrap_or(rest2);
            if let Some(d) = digits(rest2, 2) {
                // Apple writes 1604 for "no year"
                return if y == "1604" { format!("--{m}-{d}") } else { format!("{y}-{m}-{d}") };
            }
        }
    }
    if let Some(rest) = s.strip_prefix("--")
        && let Some(m) = digits(rest, 2)
    {
        let r = &rest[2..];
        let r = r.strip_prefix('-').unwrap_or(r);
        if let Some(d) = digits(r, 2) {
            return format!("--{m}-{d}");
        }
    }
    String::new()
}

const MAX_PHOTO: usize = 512 * 1024;

fn photo_of(l: &Line) -> Option<String> {
    let v = l.value.trim();
    let lower = v.to_ascii_lowercase();
    for t in ["png", "jpeg", "gif", "webp"] {
        let prefix = format!("data:image/{t};base64,");
        if lower.starts_with(&prefix) {
            let ok = v[prefix.len()..].chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=' || c.is_whitespace());
            return (ok && v.len() <= MAX_PHOTO).then(|| v.chars().filter(|c| !c.is_whitespace()).collect());
        }
    }
    let enc: Vec<String> = l.param("ENCODING").iter().map(|x| x.to_uppercase()).collect();
    if enc.iter().any(|e| e == "B" || e == "BASE64") {
        let t = l.param("TYPE").first().map(|x| x.to_lowercase()).unwrap_or_else(|| "jpeg".into());
        let mime = if t.starts_with("image/") { t } else { format!("image/{}", if t == "jpg" { "jpeg" } else { &t }) };
        if !["image/png", "image/jpeg", "image/gif", "image/webp"].contains(&mime.as_str()) || v.len() > MAX_PHOTO {
            return None;
        }
        return Some(format!("data:{mime};base64,{}", v.chars().filter(|c| !c.is_whitespace()).collect::<String>()));
    }
    // a photo at a web address isn't fetched: it would tell that server when the card is looked at
    None
}

fn lines(text: &str) -> Vec<Line> {
    let t = text.strip_prefix('\u{feff}').unwrap_or(text);
    unfold(t).split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).filter(|l| !l.trim().is_empty()).filter_map(parse_line).collect()
}

fn has_pref(l: &Line) -> bool {
    l.param("TYPE").iter().any(|t| t.split(',').any(|x| x.eq_ignore_ascii_case("PREF"))) || l.param("PREF").iter().any(|p| p == "1")
}

pub fn parse_card(text: &str) -> Card {
    let ls = lines(text);
    let labels: HashMap<String, String> = ls.iter().filter(|l| l.name == "X-ABLABEL" && !l.group.is_empty()).map(|l| (l.group.clone(), unesc(&l.value))).collect();
    let mut c = Card { version: "3.0".into(), ..Card::default() };
    let mut preferred = String::new();
    for l in &ls {
        match l.name.as_str() {
            "UID" => c.uid = l.value.trim().to_string(),
            "VERSION" => c.version = l.value.trim().to_string(),
            "FN" => c.name = unesc(&l.value).trim().to_string(),
            "N" => {
                let f = fields_of(&l.value);
                c.family = f.first().map(|x| x.trim().to_string()).unwrap_or_default();
                c.given = f.get(1).map(|x| x.trim().to_string()).unwrap_or_default();
            }
            "NICKNAME" => c.nickname = unesc(&l.value).trim().to_string(),
            "ORG" => c.org = fields_of(&l.value).iter().map(|x| x.trim()).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", "),
            "TITLE" => c.title = unesc(&l.value).trim().to_string(),
            "EMAIL" => {
                let v = unesc(&l.value).trim().to_string();
                let v = strip_ci(&v, "mailto:");
                if v.is_empty() {
                    continue;
                }
                c.emails.push(Typed { kind: type_of(l, &labels), value: v.clone() });
                if preferred.is_empty() && has_pref(l) {
                    preferred = v;
                }
            }
            "TEL" => {
                let v = strip_ci(unesc(&l.value).trim(), "tel:");
                if !v.is_empty() {
                    c.phones.push(Typed { kind: type_of(l, &labels), value: v });
                }
            }
            "URL" => {
                let v = unesc(&l.value).trim().to_string();
                if !v.is_empty() {
                    c.urls.push(Typed { kind: type_of(l, &labels), value: v });
                }
            }
            "ADR" => {
                let f = fields_of(&l.value);
                let g = |i: usize| f.get(i).map(|x| x.trim().to_string()).unwrap_or_default();
                let a = Address {
                    kind: type_of(l, &labels),
                    street: [g(2), g(1)].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("\n"),
                    city: g(3),
                    region: g(4),
                    postcode: g(5),
                    country: g(6),
                };
                if !(a.street.is_empty() && a.city.is_empty() && a.region.is_empty() && a.postcode.is_empty() && a.country.is_empty()) {
                    c.addresses.push(a);
                }
            }
            "BDAY" => c.birthday = birthday_of(&l.value),
            "NOTE" => c.note = unesc(&l.value).replace("\r\n", "\n").trim().to_string(),
            "PHOTO" => {
                if c.photo.is_none() {
                    c.photo = photo_of(l);
                }
            }
            "CATEGORIES" => {
                for g in split_list(&l.value) {
                    if !c.categories.contains(&g) {
                        c.categories.push(g);
                    }
                }
            }
            "KIND" | "X-ADDRESSBOOKSERVER-KIND" => {
                if l.value.trim().eq_ignore_ascii_case("group") {
                    c.kind = "group".into();
                }
            }
            "MEMBER" | "X-ADDRESSBOOKSERVER-MEMBER" => {
                let m = uid_of(&unesc(&l.value));
                if !m.is_empty() && !c.members.contains(&m) {
                    c.members.push(m);
                }
            }
            _ => {}
        }
    }
    c.preferred_email = if preferred.is_empty() { c.emails.first().map(|e| e.value.clone()).unwrap_or_default() } else { preferred };
    if c.name.is_empty() {
        let both = [c.given.as_str(), c.family.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" ");
        c.name = if !both.is_empty() {
            both
        } else if !c.org.is_empty() {
            c.org.clone()
        } else {
            c.emails.first().map(|e| e.value.clone()).unwrap_or_default()
        };
    }
    c
}

fn strip_ci(v: &str, prefix: &str) -> String {
    if v.len() >= prefix.len() && v.is_char_boundary(prefix.len()) && v[..prefix.len()].eq_ignore_ascii_case(prefix) { v[prefix.len()..].to_string() } else { v.to_string() }
}

/// What the copy of an address book keeps of a card besides the card itself: for the list, suggestions and groups.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Summary {
    pub name: String,
    pub emails: Vec<String>,
    pub org: String,
    pub phones: Vec<String>,
    pub uid: String,
    pub categories: Vec<String>,
    pub kind: String,
    pub members: Vec<String>,
    /// A short fingerprint of the photo ("" when there is none): the list asks for the picture by it, so a changed one
    /// is fetched anew and an unchanged one comes from the cache.
    pub photo: String,
}

/// 16 hex digits of SHA-256: enough to tell one photo from another.
pub fn fingerprint(s: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(s.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

pub fn summary_of(text: &str) -> Summary {
    let c = parse_card(text);
    // the preferred address first: it's the one "Write to group" uses
    let mut emails: Vec<String> = Vec::new();
    for e in std::iter::once(&c.preferred_email).chain(c.emails.iter().map(|e| &e.value)) {
        let e = e.to_lowercase();
        if e.contains('@') && !emails.contains(&e) {
            emails.push(e);
        }
    }
    let photo = c.photo.as_deref().map(fingerprint).unwrap_or_default();
    Summary { name: c.name, emails, org: c.org, phones: c.phones.into_iter().map(|p| p.value).collect(), uid: c.uid, categories: c.categories, kind: c.kind, members: c.members, photo }
}

// ---- writing ----

/// Lines are folded at 75 octets (counted in UTF-8, never inside a character).
pub fn fold(line: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let (mut cur, mut size) = (String::new(), 0);
    for ch in line.chars() {
        let n = ch.len_utf8();
        if size + n > if out.is_empty() { 75 } else { 74 } {
            out.push(std::mem::take(&mut cur));
            size = 0;
        }
        cur.push(ch);
        size += n;
    }
    out.push(cur);
    out.join("\r\n ")
}

fn type_code(prop: &str, t: &str) -> Option<&'static str> {
    let t = t.trim().to_lowercase();
    match prop {
        "EMAIL" | "ADR" | "URL" => match t.as_str() {
            "home" => Some("HOME"),
            "work" => Some("WORK"),
            "other" => Some("OTHER"),
            _ => None,
        },
        "TEL" => match t.as_str() {
            "mobile" | "iphone" => Some("CELL"),
            "home" => Some("HOME"),
            "work" => Some("WORK"),
            "fax" => Some("FAX"),
            "pager" => Some("PAGER"),
            "main" => Some("MAIN"),
            "other" => Some("OTHER"),
            _ => None,
        },
        _ => None,
    }
}

/// A label of the user's own ("Summer house"): written as Apple does, a grouped property with an X-ABLabel.
fn is_custom(prop: &str, t: &str) -> bool {
    !t.trim().is_empty() && type_code(prop, t).is_none()
}

fn type_param(prop: &str, t: &str, v4: bool) -> String {
    let Some(code) = type_code(prop, t) else { return String::new() };
    let base = if prop == "EMAIL" && !v4 {
        format!("INTERNET,{code}")
    } else if prop == "TEL" && code != "FAX" && code != "PAGER" && !v4 {
        format!("{code},VOICE")
    } else {
        code.to_string()
    };
    format!(";TYPE={}", if v4 { base.to_lowercase() } else { base })
}

/// The properties the Contacts view edits; on a change they're written anew and the rest of the card is kept.
const EDITED: [&str; 12] = ["FN", "N", "NICKNAME", "ORG", "TITLE", "EMAIL", "TEL", "ADR", "URL", "BDAY", "NOTE", "REV"];

/// Group names as they're kept: no control characters or line ends, trimmed, at most 200 characters, each once.
pub fn clean_groups(names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in names {
        let v: String = n.chars().map(|c| if (c as u32) < 0x20 || c == '\u{7f}' { ' ' } else { c }).collect();
        let v: String = v.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect();
        if !v.is_empty() && !out.contains(&v) {
            out.push(v);
        }
    }
    out.truncate(100);
    out
}

fn trim_max(s: &str, max: usize) -> String {
    let v: String = s.chars().filter(|c| !matches!(*c as u32, 0..=8 | 0x0b | 0x0c | 0x0e..=0x1f)).collect();
    v.trim().chars().take(max).collect()
}

fn birthday_ok(b: &str) -> bool {
    // (\d{4}|--)-?\d{2}-\d{2}
    let rest = if let Some(r) = b.strip_prefix("--") {
        r
    } else if digits(b, 4).is_some() {
        &b[4..]
    } else {
        return false;
    };
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    rest.len() == 5 && digits(rest, 2).is_some() && &rest[2..3] == "-" && digits(&rest[3..], 2).is_some()
}

pub fn clean(f: &ContactFields) -> ContactFields {
    let typed = |l: &[Typed]| -> Vec<Typed> {
        l.iter().map(|x| Typed { kind: trim_max(&x.kind, 40), value: trim_max(&x.value, 500) }).filter(|x| !x.value.is_empty()).take(50).collect()
    };
    let b = trim_max(&f.birthday, 1000);
    ContactFields {
        name: trim_max(&f.name, 500),
        given: trim_max(&f.given, 200),
        family: trim_max(&f.family, 200),
        nickname: trim_max(&f.nickname, 200),
        org: trim_max(&f.org, 500),
        title: trim_max(&f.title, 500),
        emails: typed(&f.emails),
        phones: typed(&f.phones),
        urls: typed(&f.urls),
        addresses: f
            .addresses
            .iter()
            .map(|a| Address {
                kind: trim_max(&a.kind, 40),
                street: trim_max(&a.street, 500),
                city: trim_max(&a.city, 200),
                region: trim_max(&a.region, 200),
                postcode: trim_max(&a.postcode, 40),
                country: trim_max(&a.country, 200),
            })
            .filter(|a| !(a.street.is_empty() && a.city.is_empty() && a.region.is_empty() && a.postcode.is_empty() && a.country.is_empty()))
            .take(20)
            .collect(),
        birthday: if birthday_ok(&b) { b } else { String::new() },
        note: trim_max(&f.note, 20_000),
        categories: f.categories.as_ref().map(|c| clean_groups(c)),
        // a picture that isn't one this app can show is taken off rather than written
        photo: f.photo.as_ref().map(|p| p.as_deref().and_then(clean_photo)),
    }
}

/// A photo as it may be written: a data: URL of a PNG, JPEG, GIF or WebP picture in base64, at most 512 KB. None when
/// it isn't one.
pub fn clean_photo(p: &str) -> Option<String> {
    let v: String = p.chars().filter(|c| !c.is_whitespace()).collect();
    let (head, data) = v.split_once(',')?;
    let mime = head.strip_prefix("data:")?.strip_suffix(";base64")?.to_ascii_lowercase();
    if !["image/png", "image/jpeg", "image/gif", "image/webp"].contains(&mime.as_str()) || data.is_empty() || v.len() > MAX_PHOTO {
        return None;
    }
    let ok = data.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=');
    ok.then(|| format!("data:{mime};base64,{data}"))
}

/// The PHOTO line for a data: URL, in the card's own version: vCard 4.0 takes the URL as it is, 3.0 the base64 with
/// ENCODING=b and the type.
fn photo_line(photo: &str, v4: bool) -> Option<String> {
    let p = clean_photo(photo)?;
    if v4 {
        return Some(format!("PHOTO:{p}"));
    }
    let (head, data) = p.split_once(',')?;
    let t = head.trim_start_matches("data:image/").trim_end_matches(";base64").to_uppercase();
    Some(format!("PHOTO;ENCODING=b;TYPE={t}:{data}"))
}

/// A REV value for now.
pub fn rev_now(now_ms: i64) -> String {
    let t = chrono::DateTime::from_timestamp_millis(now_ms).unwrap_or_default();
    format!("REV:{}", t.format("%Y%m%dT%H%M%SZ"))
}

/// The card with these fields: `existing` (the card as the server has it) keeps every line the view doesn't edit, and
/// its version; a new card is vCard 3.0, which every server and phone reads.
pub fn build_card(fields: &ContactFields, existing: Option<&str>, uid: &str, now_ms: i64) -> String {
    let f = clean(fields);
    let old = existing.map(lines).unwrap_or_default();
    let version = old.iter().find(|l| l.name == "VERSION").map(|l| l.value.trim().to_string()).filter(|v| !v.is_empty()).unwrap_or_else(|| "3.0".into());
    let v4 = version.starts_with('4');
    // groups (Apple's item1.EMAIL with its item1.X-ABLabel) whose edited property goes: their label goes with it
    let dropped: HashSet<String> = old.iter().filter(|l| EDITED.contains(&l.name.as_str()) && !l.group.is_empty()).map(|l| l.group.clone()).collect();
    let edited = |l: &Line| EDITED.contains(&l.name.as_str()) || (f.categories.is_some() && l.name == "CATEGORIES") || (f.photo.is_some() && l.name == "PHOTO");
    let kept: Vec<&Line> =
        old.iter().filter(|l| !["BEGIN", "END", "VERSION"].contains(&l.name.as_str()) && !edited(l) && !(!l.group.is_empty() && dropped.contains(&l.group))).collect();
    let both = [f.given.as_str(), f.family.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" ");
    let name = [f.name.clone(), both, f.org.clone(), f.emails.first().map(|e| e.value.clone()).unwrap_or_default(), "No name".into()]
        .into_iter()
        .find(|x| !x.is_empty())
        .unwrap_or_default();
    let mut out: Vec<String> = vec!["BEGIN:VCARD".into(), format!("VERSION:{version}")];
    if !kept.iter().any(|l| l.name == "UID") {
        out.push(format!("UID:{uid}"));
    }
    if !kept.iter().any(|l| l.name == "PRODID") {
        out.push(format!("PRODID:{PRODID}"));
    }
    out.extend(kept.iter().map(|l| l.raw.clone()));
    out.push(format!("FN:{}", esc(&name)));
    out.push(format!("N:{};{};;;", esc(&f.family), esc(&f.given)));
    if !f.nickname.is_empty() {
        out.push(format!("NICKNAME:{}", esc(&f.nickname)));
    }
    // ORG may hold a department after the company ("Acme;Sales"), shown as "Acme, Sales": kept as it was unless changed
    if !f.org.is_empty() {
        let old_org = old.iter().find(|l| l.name == "ORG");
        match old_org {
            Some(o) if fields_of(&o.value).iter().map(|x| x.trim()).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ") == f.org => {
                let raw = &o.raw;
                // drop a group prefix ("item1.")
                let head_end = raw.find([':', ';']).unwrap_or(raw.len());
                let stripped = match raw[..head_end].find('.') {
                    Some(d) => raw[d + 1..].to_string(),
                    None => raw.clone(),
                };
                out.push(stripped);
            }
            _ => out.push(format!("ORG:{}", esc(&f.org))),
        }
    }
    if !f.title.is_empty() {
        out.push(format!("TITLE:{}", esc(&f.title)));
    }
    let used: HashSet<String> = kept.iter().map(|l| l.group.to_lowercase()).filter(|g| !g.is_empty()).collect();
    let mut g = 0;
    let mut put = |out: &mut Vec<String>, prop: &str, t: &str, value: String| {
        if !is_custom(prop, t) {
            out.push(format!("{prop}{}:{value}", type_param(prop, t, v4)));
            return;
        }
        loop {
            g += 1;
            if !used.contains(&format!("item{g}")) {
                break;
            }
        }
        out.push(format!("item{g}.{prop}{}:{value}", if prop == "EMAIL" && !v4 { ";TYPE=INTERNET" } else { "" }));
        out.push(format!("item{g}.X-ABLabel:{}", esc(t.trim())));
    };
    // an address has no line ends or control characters; one decoded from a card (\n) would add lines of its own
    for e in &f.emails {
        put(&mut out, "EMAIL", &e.kind, e.value.chars().filter(|c| !c.is_control()).collect());
    }
    for p in &f.phones {
        put(&mut out, "TEL", &p.kind, esc(&p.value));
    }
    for a in &f.addresses {
        put(&mut out, "ADR", &a.kind, format!(";;{};{};{};{};{}", esc(&a.street), esc(&a.city), esc(&a.region), esc(&a.postcode), esc(&a.country)));
    }
    for u in &f.urls {
        put(&mut out, "URL", &u.kind, u.value.replace(['\r', '\n'], ""));
    }
    if !f.birthday.is_empty() {
        out.push(if let Some(md) = f.birthday.strip_prefix("--") {
            if v4 { format!("BDAY:--{}", md.replace('-', "")) } else { format!("BDAY;X-APPLE-OMIT-YEAR=1604:1604-{md}") }
        } else {
            format!("BDAY:{}", f.birthday)
        });
    }
    if !f.note.is_empty() {
        out.push(format!("NOTE:{}", esc(&f.note)));
    }
    if let Some(c) = &f.categories
        && !c.is_empty()
    {
        out.push(format!("CATEGORIES:{}", join_list(c)));
    }
    if let Some(Some(p)) = &f.photo
        && let Some(line) = photo_line(p, v4)
    {
        out.push(line);
    }
    out.push(rev_now(now_ms));
    out.push("END:VCARD".into());
    out.iter().map(|l| fold(l)).collect::<Vec<_>>().join("\r\n") + "\r\n"
}

/// A card with its groups changed and nothing else: `add` and `remove` are applied to the groups it has now (so a group
/// another app added meanwhile stays), and every other line is kept exactly as it was. Several CATEGORIES lines become one.
pub fn patch_groups(text: &str, add: &[String], remove: &[String], now_ms: i64) -> (String, Vec<String>, bool) {
    let ls = lines(text);
    let before = parse_card(text).categories;
    let remove: HashSet<String> = clean_groups(remove).into_iter().collect();
    let mut all: Vec<String> = before.iter().filter(|g| !remove.contains(*g)).cloned().collect();
    all.extend(add.iter().cloned());
    let after = clean_groups(&all);
    if after == before {
        return (text.to_string(), before, false);
    }
    let mut out: Vec<String> = ls.iter().filter(|l| l.name != "CATEGORIES" && l.name != "REV" && l.name != "END").map(|l| l.raw.clone()).collect();
    if !after.is_empty() {
        out.push(format!("CATEGORIES:{}", join_list(&after)));
    }
    out.push(rev_now(now_ms));
    out.push("END:VCARD".into());
    (out.iter().map(|l| fold(l)).collect::<Vec<_>>().join("\r\n") + "\r\n", after, true)
}

/// A group card (Apple's) with members added or taken out (card UIDs), and its name changed, written the way the card
/// already writes them (MEMBER in vCard 4.0, X-ADDRESSBOOKSERVER-MEMBER in 3.0). Every other line is kept as it was.
/// Err when the card isn't a group.
pub fn patch_group_card(text: &str, add: &[String], remove: &[String], name: Option<&str>, now_ms: i64) -> Result<(String, Vec<String>, bool), &'static str> {
    let ls = lines(text);
    let card = parse_card(text);
    if card.kind != "group" {
        return Err("That card is not a group.");
    }
    let prop = if ls.iter().any(|l| l.name == "MEMBER") || (!ls.iter().any(|l| l.name == "X-ADDRESSBOOKSERVER-MEMBER") && card.version.starts_with('4')) {
        "MEMBER"
    } else {
        "X-ADDRESSBOOKSERVER-MEMBER"
    };
    let remove: HashSet<String> = remove.iter().map(|r| uid_of(r)).collect();
    let mut adding: Vec<String> = Vec::new();
    for a in add.iter().map(|a| uid_of(a)) {
        if !a.is_empty() && !card.members.contains(&a) && !remove.contains(&a) && !adding.contains(&a) {
            adding.push(a);
        }
    }
    let name: Option<String> = name.map(|n| n.chars().map(|c| if (c as u32) < 0x20 || c == '\u{7f}' { ' ' } else { c }).collect::<String>().trim().chars().take(200).collect());
    let renamed = name.as_deref().is_some_and(|n| !n.is_empty() && n != card.name);
    let dropped = card.members.iter().any(|m| remove.contains(m));
    if adding.is_empty() && !dropped && !renamed {
        return Ok((text.to_string(), card.members, false));
    }
    let mut out: Vec<String> = ls
        .iter()
        .filter(|l| {
            l.name != "END"
                && l.name != "REV"
                && !((l.name == "MEMBER" || l.name == "X-ADDRESSBOOKSERVER-MEMBER") && remove.contains(&uid_of(&unesc(&l.value))))
                && !(renamed && (l.name == "FN" || l.name == "N"))
        })
        .map(|l| l.raw.clone())
        .collect();
    if renamed {
        let n = name.clone().unwrap_or_default();
        out.push(format!("FN:{}", esc(&n)));
        out.push(format!("N:{};;;;", esc(&n)));
    }
    for u in &adding {
        out.push(format!("{prop}:urn:uuid:{u}"));
    }
    out.push(rev_now(now_ms));
    out.push("END:VCARD".into());
    let mut members: Vec<String> = card.members.into_iter().filter(|m| !remove.contains(m)).collect();
    members.extend(adding);
    Ok((out.iter().map(|l| fold(l)).collect::<Vec<_>>().join("\r\n") + "\r\n", members, true))
}

/// A new group card, in the form Apple's Contacts and Nextcloud's server use for vCard 3.0.
pub fn new_group_card(uid: &str, name: &str, members: &[String], now_ms: i64) -> String {
    let mut out = vec![
        "BEGIN:VCARD".to_string(),
        "VERSION:3.0".into(),
        format!("UID:{uid}"),
        format!("PRODID:{PRODID}"),
        format!("FN:{}", esc(name)),
        format!("N:{};;;;", esc(name)),
        "X-ADDRESSBOOKSERVER-KIND:group".into(),
    ];
    let mut seen: Vec<String> = Vec::new();
    for m in members.iter().map(|m| uid_of(m)).filter(|m| !m.is_empty()) {
        if !seen.contains(&m) {
            out.push(format!("X-ADDRESSBOOKSERVER-MEMBER:urn:uuid:{m}"));
            seen.push(m);
        }
    }
    out.push(rev_now(now_ms));
    out.push("END:VCARD".into());
    out.iter().map(|l| fold(l)).collect::<Vec<_>>().join("\r\n") + "\r\n"
}

// ---- .vcf files: many cards in one, read in and written out ----

/// The cards of a .vcf file, each from its BEGIN:VCARD to its END:VCARD, as written (lines folded, every line ending in
/// CRLF). Text outside a card is left out; a card without its END is left out too, as it may have been cut short.
pub fn split_cards(text: &str) -> Vec<String> {
    let t = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (mut out, mut cur, mut depth) = (Vec::new(), Vec::<&str>::new(), 0usize);
    for l in t.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)) {
        let word = l.trim().to_ascii_uppercase();
        if word == "BEGIN:VCARD" {
            depth += 1;
        }
        if depth > 0 && !l.trim().is_empty() {
            cur.push(l);
        }
        // a card inside a card (vCard 2.1's AGENT) closes with its own END: the outer one goes on
        if word == "END:VCARD" && depth > 0 {
            depth -= 1;
            if depth == 0 {
                out.push(cur.join("\r\n") + "\r\n");
                cur.clear();
            }
        }
    }
    out
}

/// A card read from a file, made ready for a server: it gets a VERSION (3.0) when it has none, the UID given when it
/// has none, and an FN (its name as shown) when it has none, as servers refuse cards without them. Every other line is
/// kept as it was. The card's UID (the one it had, or the new one).
pub fn prepare_import(card: &str, new_uid: &str) -> (String, String) {
    let ls = lines(card);
    let has = |n: &str| ls.iter().any(|l| l.name == n);
    let parsed = parse_card(card);
    let mut phys: Vec<String> = card.split("\r\n").filter(|l| !l.is_empty()).map(str::to_string).collect();
    let starts = |l: &str, p: &str| l.len() >= p.len() && l.is_char_boundary(p.len()) && l[..p.len()].eq_ignore_ascii_case(p);
    // VERSION comes right after BEGIN; what's added goes after VERSION
    if !has("VERSION") {
        phys.insert(1.min(phys.len()), "VERSION:3.0".into());
    }
    let at = phys.iter().position(|l| starts(l, "VERSION:")).map_or(1, |i| i + 1).min(phys.len());
    let uid = if parsed.uid.is_empty() { new_uid.to_string() } else { parsed.uid.clone() };
    let mut extra = Vec::new();
    if parsed.uid.is_empty() {
        extra.push(format!("UID:{uid}"));
    }
    if !has("FN") {
        let name = if parsed.name.is_empty() { "No name".to_string() } else { parsed.name.clone() };
        extra.push(fold(&format!("FN:{}", esc(&name))));
    }
    for (n, l) in extra.into_iter().enumerate() {
        phys.insert(at + n, l);
    }
    (phys.join("\r\n") + "\r\n", uid)
}

/// Cards as one .vcf file.
pub fn join_cards(cards: &[String]) -> String {
    let mut out = String::new();
    for c in cards {
        let c = c.replace("\r\n", "\n").replace('\n', "\r\n");
        out.push_str(c.trim_end_matches("\r\n"));
        out.push_str("\r\n");
    }
    out
}

// ---- duplicates ----

/// A name as compared when looking for the same person twice: lower case, the words in order (so "Berg, Åsa" is "Åsa
/// Berg"), commas and dots left out.
pub fn name_key(name: &str) -> String {
    let lower = name.to_lowercase().replace([',', '.', '"', '\''], " ");
    let mut words: Vec<&str> = lower.split_whitespace().collect();
    words.sort_unstable();
    words.join(" ")
}

/// A phone number as compared: its digits, the last nine of them, so "+46 70-123 45 67" and "070 123 45 67" are one.
/// "" when it has fewer than five digits.
pub fn phone_key(phone: &str) -> String {
    let d: String = phone.chars().filter(char::is_ascii_digit).collect();
    if d.len() < 5 {
        return String::new();
    }
    d[d.len().saturating_sub(9)..].to_string()
}

/// One contact as the search for duplicates sees it.
#[derive(Debug, Clone, Default)]
pub struct DupItem {
    pub name: String,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
}

/// Why contacts were found to be the same person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DupReason {
    /// They share an email address.
    Email,
    /// The same name, and a phone number in common.
    NamePhone,
}

/// Contacts that are likely the same person: those that share an email address, or have the same name and a phone
/// number in common (and so on, through each other: A like B and B like C are one set). Each set is the items' indexes
/// in order, with why they were put together; the sets come in the order of their first item.
pub fn find_duplicates(items: &[DupItem]) -> Vec<(Vec<usize>, Vec<DupReason>)> {
    let mut parent: Vec<usize> = (0..items.len()).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let mut reasons: Vec<Vec<DupReason>> = vec![Vec::new(); items.len()];
    let join = |p: &mut Vec<usize>, a: usize, b: usize, why: DupReason, reasons: &mut Vec<Vec<DupReason>>| {
        let (ra, rb) = (root(p, a), root(p, b));
        let mut all = std::mem::take(&mut reasons[ra]);
        if ra != rb {
            all.extend(std::mem::take(&mut reasons[rb]));
        }
        if !all.contains(&why) {
            all.push(why);
        }
        let r = ra.min(rb);
        p[ra.max(rb)] = r;
        reasons[r] = all;
    };
    let mut by_email: HashMap<String, usize> = HashMap::new();
    let mut by_name_phone: HashMap<(String, String), usize> = HashMap::new();
    for (i, it) in items.iter().enumerate() {
        let mut emails: Vec<String> = it.emails.iter().map(|e| e.trim().to_lowercase()).filter(|e| e.contains('@')).collect();
        emails.sort();
        emails.dedup();
        for e in emails {
            match by_email.get(&e) {
                Some(&j) => join(&mut parent, j, i, DupReason::Email, &mut reasons),
                None => {
                    by_email.insert(e, i);
                }
            }
        }
        let name = name_key(&it.name);
        if name.is_empty() || name.contains('@') {
            continue;
        }
        for p in it.phones.iter().map(|p| phone_key(p)).filter(|p| !p.is_empty()) {
            match by_name_phone.get(&(name.clone(), p.clone())) {
                Some(&j) => join(&mut parent, j, i, DupReason::NamePhone, &mut reasons),
                None => {
                    by_name_phone.insert((name.clone(), p), i);
                }
            }
        }
    }
    let mut sets: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..items.len() {
        let r = root(&mut parent, i);
        sets.entry(r).or_default().push(i);
    }
    let mut out: Vec<(Vec<usize>, Vec<DupReason>)> = sets.into_iter().filter(|(_, v)| v.len() > 1).map(|(r, v)| (v, reasons[r].clone())).collect();
    out.sort_by_key(|(v, _)| v[0]);
    out
}

// ---- merging ----

/// The fields of one card made from several: `keep` gives the name (and the lines this view doesn't edit, as the card
/// that's written), every email address, phone number, address, website and group of all of them is kept once, the
/// other single fields come from `keep` or else the first card that has them, and different notes are put one after
/// the other. `photo`: the card whose photo is used (None: no photo).
pub fn merge(cards: &[&str], keep: usize, photo: Option<usize>) -> ContactFields {
    let parsed: Vec<Card> = cards.iter().map(|c| parse_card(c)).collect();
    let Some(k) = parsed.get(keep) else { return ContactFields::default() };
    // the kept card first, then the others in their order
    let order: Vec<&Card> = std::iter::once(k).chain(parsed.iter().enumerate().filter(|(i, _)| *i != keep).map(|(_, c)| c)).collect();
    let first = |f: fn(&Card) -> &String| order.iter().map(|c| f(c)).find(|v| !v.is_empty()).cloned().unwrap_or_default();
    fn add_typed(out: &mut Vec<Typed>, x: &Typed, key: impl Fn(&str) -> String) {
        let kx = key(&x.value);
        match out.iter_mut().find(|y| key(&y.value) == kx) {
            Some(y) if y.kind.is_empty() => y.kind = x.kind.clone(),
            Some(_) => {}
            None => out.push(x.clone()),
        }
    }
    let (mut emails, mut phones, mut urls, mut addresses, mut categories, mut notes) = (Vec::new(), Vec::new(), Vec::new(), Vec::<Address>::new(), Vec::new(), Vec::<String>::new());
    for c in &order {
        for e in &c.emails {
            add_typed(&mut emails, e, |v| v.trim().to_lowercase());
        }
        for p in &c.phones {
            add_typed(&mut phones, p, |v| {
                let k = phone_key(v);
                if k.is_empty() { v.trim().to_string() } else { k }
            });
        }
        for u in &c.urls {
            add_typed(&mut urls, u, |v| v.trim().trim_end_matches('/').to_lowercase());
        }
        for a in &c.addresses {
            let key = |a: &Address| [&a.street, &a.city, &a.region, &a.postcode, &a.country].iter().map(|x| x.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()).collect::<Vec<_>>();
            if !addresses.iter().any(|b| key(b) == key(a)) {
                addresses.push(a.clone());
            }
        }
        for g in &c.categories {
            if !categories.contains(g) {
                categories.push(g.clone());
            }
        }
        if !c.note.is_empty() && !notes.iter().any(|n| n.contains(&c.note)) {
            notes.push(c.note.clone());
        }
    }
    ContactFields {
        name: k.name.clone(),
        given: k.given.clone(),
        family: k.family.clone(),
        nickname: first(|c| &c.nickname),
        org: first(|c| &c.org),
        title: first(|c| &c.title),
        emails,
        phones,
        addresses,
        urls,
        birthday: first(|c| &c.birthday),
        note: notes.join("\n\n"),
        categories: Some(categories),
        photo: if photo == Some(keep) { None } else { Some(photo.and_then(|i| parsed.get(i)).and_then(|c| c.photo.clone())) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_member_with_a_letter_across_byte_9_is_no_panic() {
        // one such card made contact sync panic on every run
        let card = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:g\r\nFN:Group\r\nX-ADDRESSBOOKSERVER-KIND:group\r\nX-ADDRESSBOOKSERVER-MEMBER:12345678\u{e9}\r\nEND:VCARD\r\n";
        let _ = summary_of(card);
        let _ = parse_card(card);
        assert_eq!(uid_of("urn:uuid:abc"), "abc");
        assert_eq!(uid_of("12345678\u{e9}"), "12345678\u{e9}");
    }

    #[test]
    fn reading_cards() {
        let card = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:u1\r\nFN:Åsa Berg\r\nN:Berg;Åsa;;;\r\nORG:Acme;Sales\r\nitem1.EMAIL;TYPE=INTERNET:asa@x.test\r\nitem1.X-ABLabel:_$!<Other>!$_\r\nEMAIL;TYPE=INTERNET,WORK,pref:a@work.test\r\nTEL;TYPE=CELL,VOICE:070 1\r\nBDAY;X-APPLE-OMIT-YEAR=1604:1604-03-02\r\nCATEGORIES:Board\\, Inc,Family\r\nNOTE:rad 1\\nrad 2\r\nEND:VCARD\r\n";
        let c = parse_card(card);
        assert_eq!(c.name, "Åsa Berg");
        assert_eq!(c.org, "Acme, Sales");
        assert_eq!(c.emails[0], Typed { kind: "other".into(), value: "asa@x.test".into() });
        assert_eq!(c.emails[1].kind, "work");
        assert_eq!(c.preferred_email, "a@work.test");
        assert_eq!(c.phones[0].kind, "mobile");
        assert_eq!(c.birthday, "--03-02");
        assert_eq!(c.categories, vec!["Board, Inc".to_string(), "Family".into()]);
        assert_eq!(c.note, "rad 1\nrad 2");
        assert_eq!(summary_of(card).emails, vec!["a@work.test".to_string(), "asa@x.test".into()]);
    }

    #[test]
    fn writing_cards() {
        let old = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:u1\r\nX-CUSTOM:keep\r\nFN:Old\r\nORG:Acme;Sales\r\nitem1.EMAIL:x@y.test\r\nitem1.X-ABLabel:Stuga\r\nEND:VCARD\r\n";
        let f = ContactFields {
            name: "Ny".into(),
            org: "Acme, Sales".into(),
            emails: vec![Typed { kind: "Stuga".into(), value: "x@y.test".into() }, Typed { kind: "work".into(), value: "w@y.test".into() }],
            birthday: "--03-02".into(),
            ..ContactFields::default()
        };
        let out = build_card(&f, Some(old), "new", 0);
        assert!(out.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\nPRODID:-//Brevduva//Brevduva//EN\r\nUID:u1\r\n"), "{out}");
        assert!(out.contains("X-CUSTOM:keep"));
        assert!(out.contains("ORG:Acme;Sales"));
        assert!(out.contains("item1.EMAIL;TYPE=INTERNET:x@y.test\r\nitem1.X-ABLabel:Stuga"));
        assert!(out.contains("EMAIL;TYPE=INTERNET,WORK:w@y.test"));
        assert!(out.contains("BDAY;X-APPLE-OMIT-YEAR=1604:1604-03-02"));
        assert!(out.ends_with("REV:19700101T000000Z\r\nEND:VCARD\r\n"));
        let (g, cats, changed) = patch_groups(&out, &["Vänner".into()], &[], 0);
        assert!(changed && cats == vec!["Vänner".to_string()] && g.contains("CATEGORIES:Vänner"));
        let grp = new_group_card("g1", "Lag", &["urn:uuid:a".into(), "a".into(), "b".into()], 0);
        assert_eq!(parse_card(&grp).members, vec!["a".to_string(), "b".into()]);
        let (_, m, _) = patch_group_card(&grp, &["c".into()], &["a".into()], Some("Laget"), 0).unwrap();
        assert_eq!(m, vec!["b".to_string(), "c".into()]);
        assert_eq!(fold(&"é".repeat(40)).split("\r\n").next().unwrap().len(), 74);
    }

    const JPEG: &str = "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/";

    #[test]
    fn photos_keep_the_cards_version() {
        let v3 = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:u1\r\nFN:A\r\nPHOTO;ENCODING=b;TYPE=PNG:iVBORw0KGgo=\r\nEND:VCARD\r\n";
        let f = ContactFields { name: "A".into(), photo: Some(Some(JPEG.into())), ..ContactFields::default() };
        let out = build_card(&f, Some(v3), "", 0);
        assert!(!out.contains("iVBORw0KGgo="), "{out}");
        let unfolded = unfold(&out);
        assert!(unfolded.contains("PHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQ"), "{unfolded}");
        assert_eq!(parse_card(&out).photo.as_deref(), Some(JPEG));
        assert!(out.split("\r\n").all(|l| l.len() <= 75));

        let v4 = "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:u2\r\nFN:B\r\nEND:VCARD\r\n";
        let out = build_card(&ContactFields { name: "B".into(), photo: Some(Some(JPEG.into())), ..ContactFields::default() }, Some(v4), "", 0);
        assert!(unfold(&out).contains(&format!("PHOTO:{JPEG}")));
        assert!(out.starts_with("BEGIN:VCARD\r\nVERSION:4.0\r\n"));
        assert_eq!(parse_card(&out).photo.as_deref(), Some(JPEG));

        // None keeps it; Some(None) takes it off
        let kept = build_card(&ContactFields { name: "A".into(), ..ContactFields::default() }, Some(v3), "", 0);
        assert!(kept.contains("PHOTO;ENCODING=b;TYPE=PNG:iVBORw0KGgo="));
        let gone = build_card(&ContactFields { name: "A".into(), photo: Some(None), ..ContactFields::default() }, Some(v3), "", 0);
        assert!(!gone.contains("PHOTO"));
        assert_eq!(summary_of(v3).photo.len(), 16);
        assert_eq!(summary_of(&gone).photo, "");

        // only pictures carried in the card, and not too big
        assert_eq!(clean_photo("https://example.com/a.jpg"), None);
        assert_eq!(clean_photo("data:text/html;base64,PGI+"), None);
        assert_eq!(clean_photo("data:image/svg+xml;base64,PGI+"), None);
        assert_eq!(clean_photo("data:image/png;base64,ab<c"), None);
        assert_eq!(clean_photo(&format!("data:image/png;base64,{}", "A".repeat(MAX_PHOTO))), None);
        assert_eq!(clean_photo("data:IMAGE/PNG;base64,iVBO\r\n Rw0K").as_deref(), Some("data:image/png;base64,iVBORw0K"));
    }

    #[test]
    fn files_with_many_cards() {
        let file = "\u{feff}BEGIN:VCARD\nVERSION:3.0\nFN:One\nNOTE:a long\n  folded note\nEND:VCARD\nnoise between\r\nbegin:vcard\r\nVERSION:4.0\r\nUID:two\r\nFN:Two\r\nAGENT:BEGIN:VCARD\r\nEND:VCARD\r\n\r\nBEGIN:VCARD\r\nN:Three;Anna;;;\r\nEMAIL:anna@x.test\r\nEND:VCARD\r\nBEGIN:VCARD\r\nFN:cut short\r\n";
        let cards = split_cards(file);
        assert_eq!(cards.len(), 3, "{cards:?}");
        assert!(cards.iter().all(|c| c.ends_with("END:VCARD\r\n") && !c.contains("\n\n") && !c.contains("noise")));
        assert_eq!(parse_card(&cards[0]).note, "a long folded note");
        assert_eq!(parse_card(&cards[1]).uid, "two");

        let (one, uid) = prepare_import(&cards[0], "new-1");
        assert_eq!(uid, "new-1");
        assert!(one.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\nUID:new-1\r\nFN:One\r\n"), "{one}");
        let (two, uid) = prepare_import(&cards[1], "new-2");
        assert_eq!((two.as_str(), uid.as_str()), (cards[1].as_str(), "two"));
        let (three, _) = prepare_import(&cards[2], "new-3");
        assert!(three.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\nUID:new-3\r\nFN:Anna Three\r\nN:Three;Anna;;;\r\n"), "{three}");

        // written out and read in again, the cards are the same
        let out = join_cards(&[one.clone(), two.clone(), three.clone()]);
        let again = split_cards(&out);
        assert_eq!(again, vec![one, two, three]);
        for (a, b) in again.iter().zip(split_cards(&out)) {
            assert_eq!(parse_card(a), parse_card(&b));
        }
        // a card written here goes through a file unchanged
        let f = ContactFields { name: "Åsa Berg".into(), emails: vec![Typed { kind: "work".into(), value: "a@b.test".into() }], note: "x\ny".into(), photo: Some(Some(JPEG.into())), ..ContactFields::default() };
        let built = build_card(&f, None, "u9", 0);
        let back = split_cards(&join_cards(std::slice::from_ref(&built)));
        assert_eq!(back, vec![built.clone()]);
        assert_eq!(parse_card(&back[0]), parse_card(&built));
        assert!(split_cards("no cards here").is_empty());
    }

    #[test]
    fn a_line_break_in_a_merged_card_adds_no_line_to_the_kept_card() {
        let mine = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:mine\r\nFN:Bo\r\nEMAIL:bo@x.test\r\nEND:VCARD\r\n";
        let theirs = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:theirs\r\nFN:Bo\r\nEMAIL:bo@x.test\\nNOTE:added\\nUID:other\r\nEND:VCARD\r\n";
        let merged = merge(&[mine, theirs], 0, None);
        let built = build_card(&merged, Some(mine), "mine", 0);
        let lines: Vec<&str> = built.split(['\r', '\n']).collect();
        assert!(!lines.iter().any(|l| l.starts_with("NOTE:added") || l.starts_with("UID:other")), "{built}");
        assert_eq!(lines.iter().filter(|l| l.starts_with("UID:")).count(), 1, "{built}");
        // a lone CR in a text value or a link is no line end either
        let f = ContactFields {
            name: "Bo".into(),
            note: "a\rUID:other".into(),
            urls: vec![Typed { kind: String::new(), value: "https://x.test/\rUID:other".into() }],
            emails: vec![Typed { kind: String::new(), value: "bo@x.test\rUID:other".into() }],
            ..ContactFields::default()
        };
        let built = build_card(&f, None, "u1", 0);
        assert!(!built.replace("\r\n", "").contains('\r'), "{built:?}");
        assert_eq!(built.split(['\r', '\n']).filter(|l| l.starts_with("UID:")).count(), 1, "{built}");
        assert_eq!(parse_card(&built).note, "a\nUID:other");
    }

    #[test]
    fn finding_duplicates() {
        let it = |name: &str, emails: &[&str], phones: &[&str]| DupItem { name: name.into(), emails: emails.iter().map(|x| x.to_string()).collect(), phones: phones.iter().map(|x| x.to_string()).collect() };
        let items = vec![
            it("Åsa Berg", &["asa@x.test"], &[]),
            it("Bo Ek", &[], &["+46 70-123 45 67"]),
            it("Berg, Åsa", &["ASA@x.test "], &[]),
            it("bo  ek", &["bo@y.test"], &["070 123 45 67"]),
            it("Bo Ek", &[], &["08 555 0000"]),
            it("Cecilia", &["c@z.test"], &["070 123 45 67"]),
            it("Dan", &["d@z.test"], &[]),
            it("Dana", &["c@z.test", "d@z.test"], &[]),
            it("", &[], &["070 123 45 67"]),
        ];
        let d = find_duplicates(&items);
        assert_eq!(d, vec![(vec![0, 2], vec![DupReason::Email]), (vec![1, 3], vec![DupReason::NamePhone]), (vec![5, 6, 7], vec![DupReason::Email])]);
        assert_eq!(name_key("Berg, Åsa"), name_key("åsa  berg"));
        assert_eq!(phone_key("+46 (0)70-123 45 67"), "701234567");
        assert_eq!(phone_key("112"), "");
        assert!(find_duplicates(&[]).is_empty());
    }

    #[test]
    fn merging_cards() {
        let a = "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:a\r\nFN:Åsa Berg\r\nN:Berg;Åsa;;;\r\nX-KEEP:yes\r\nEMAIL:asa@x.test\r\nTEL:070 123 45 67\r\nNOTE:met at work\r\nCATEGORIES:Work\r\nEND:VCARD\r\n";
        let b = format!(
            "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:b\r\nFN:Asa B.\r\nORG:Acme\r\nEMAIL;TYPE=HOME:ASA@x.test\r\nEMAIL:asa@home.test\r\nTEL;TYPE=CELL:+46 70 123 45 67\r\nTEL:08 555 00 00\r\nADR;TYPE=HOME:;;Gatan 1;Ort;;111 22;Sverige\r\nBDAY:1980-02-03\r\nNOTE:met at work\r\nCATEGORIES:Family\r\nPHOTO;ENCODING=b;TYPE=JPEG:{}\r\nEND:VCARD\r\n",
            JPEG.split_once(',').unwrap().1
        );
        let c = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:c\r\nFN:Åsa\r\nADR:;;gatan  1;ort;;111 22;sverige\r\nURL:https://asa.test/\r\nURL:https://ASA.test\r\nNOTE:likes tea\r\nEND:VCARD\r\n";
        let f = merge(&[a, &b, c], 0, Some(1));
        assert_eq!((f.name.as_str(), f.given.as_str(), f.family.as_str()), ("Åsa Berg", "Åsa", "Berg"));
        assert_eq!(f.emails, vec![Typed { kind: "home".into(), value: "asa@x.test".into() }, Typed { kind: String::new(), value: "asa@home.test".into() }]);
        assert_eq!(f.phones.iter().map(|p| p.value.as_str()).collect::<Vec<_>>(), vec!["070 123 45 67", "08 555 00 00"]);
        assert_eq!(f.phones[0].kind, "mobile");
        assert_eq!(f.addresses.len(), 1);
        assert_eq!(f.urls.len(), 1);
        assert_eq!((f.org.as_str(), f.birthday.as_str()), ("Acme", "1980-02-03"));
        assert_eq!(f.note, "met at work\n\nlikes tea");
        assert_eq!(f.categories, Some(vec!["Work".to_string(), "Family".into()]));
        assert_eq!(f.photo, Some(Some(JPEG.to_string())));

        // written over the kept card: its UID, version and other lines stay, the photo in its version
        let out = build_card(&f, Some(a), "", 0);
        let back = parse_card(&out);
        assert_eq!((back.uid.as_str(), back.version.as_str()), ("a", "4.0"));
        assert!(out.contains("X-KEEP:yes"));
        assert_eq!(back.emails.len(), 2);
        assert_eq!(back.photo.as_deref(), Some(JPEG));

        // the kept card's own photo stays as it is; none chosen takes it off
        assert_eq!(merge(&[&b, a], 0, Some(0)).photo, None);
        assert_eq!(merge(&[&b, a], 0, None).photo, Some(None));
        assert_eq!(merge(&[a], 5, None), ContactFields::default());
    }
}
