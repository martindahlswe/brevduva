//! For tests: a CardDAV server on this computer that keeps its address books in memory. It answers what the app
//! asks of one: discovery (the principal, the homes), the address books in a home, a book's state (its CTag) and
//! its cards' ETags, multiget and query REPORTs, and GET, PUT and DELETE of a card with If-Match / If-None-Match, as
//! a real server does (412 when the version given isn't the one there).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::Core;
use crate::store::rusqlite::params;

/// The id of the connection [`core_with_books`] makes.
pub(crate) const ACCOUNT: &str = "00000000-0000-4000-8000-0000000000da";

pub(crate) struct DavState {
    /// Address books: (path, display name, read-only).
    pub books: Vec<(String, String, bool)>,
    /// Cards by path: (ETag, text).
    pub cards: BTreeMap<String, (String, String)>,
    /// Bumped by every change: each card's new ETag, and the books' CTag.
    pub version: u64,
    /// Whether REPORT addressbook-multiget is understood (else 501, as servers without it answer).
    pub multiget: bool,
    /// Each request: "METHOD path", with " if-match=…" / " if-none-match=…" when sent.
    pub log: Vec<String>,
    /// The next request with this method gets this status instead, before anything is done.
    pub fail: Vec<(&'static str, u16)>,
}

#[derive(Clone)]
pub(crate) struct Dav {
    pub port: u16,
    pub state: Arc<Mutex<DavState>>,
}

impl Dav {
    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }
    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
    pub fn with<T>(&self, f: impl FnOnce(&mut DavState) -> T) -> T {
        f(&mut self.state.lock().unwrap())
    }
    /// A card put on the server by someone else (another app).
    pub fn put(&self, path: &str, text: &str) -> String {
        self.with(|s| {
            s.version += 1;
            let etag = format!("\"{}\"", s.version);
            s.cards.insert(path.to_string(), (etag.clone(), text.to_string()));
            etag
        })
    }
    pub fn card(&self, path: &str) -> Option<String> {
        self.with(|s| s.cards.get(path).map(|c| c.1.clone()))
    }
    /// The requests made with this method.
    pub fn sent(&self, method: &str) -> Vec<String> {
        self.with(|s| s.log.iter().filter(|l| l.starts_with(&format!("{method} "))).cloned().collect())
    }
}

/// A vCard 3.0 with these lines between its UID and its end.
pub(crate) fn vcard(uid: &str, lines: &str) -> String {
    format!("BEGIN:VCARD\r\nVERSION:3.0\r\nUID:{uid}\r\n{lines}END:VCARD\r\n")
}

/// The server, with these address books (path, name, read-only) and nothing in them.
pub(crate) async fn fake_dav(books: &[(&str, &str, bool)]) -> Dav {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Arc::new(Mutex::new(DavState {
        books: books.iter().map(|(p, n, r)| (p.to_string(), n.to_string(), *r)).collect(),
        cards: BTreeMap::new(),
        version: 1,
        multiget: true,
        log: Vec::new(),
        fail: Vec::new(),
    }));
    let st = state.clone();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let st = st.clone();
            tokio::spawn(serve(tcp, st));
        }
    });
    Dav { port, state }
}

async fn serve(mut tcp: tokio::net::TcpStream, st: Arc<Mutex<DavState>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        let n = tcp.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let first: Vec<&str> = lines.next().unwrap_or_default().split(' ').collect();
    let (method, path) =
        (first.first().copied().unwrap_or_default().to_string(), first.get(1).copied().unwrap_or_default().to_string());
    let headers: Vec<(String, String)> =
        lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())).collect();
    let header = |k: &str| headers.iter().find(|(h, _)| h == k).map(|(_, v)| v.clone());
    let len: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    while buf.len() < head_end + len {
        let n = tcp.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8_lossy(&buf[head_end..]).into_owned();
    let (status, etag, out) =
        answer(&mut st.lock().unwrap(), &method, &path, header("if-match"), header("if-none-match"), &body);
    let etag = etag.map(|e| format!("ETag: {e}\r\n")).unwrap_or_default();
    let ctype = if status == 207 { "application/xml; charset=utf-8" } else { "text/vcard; charset=utf-8" };
    let reply = format!(
        "HTTP/1.1 {status} X\r\n{etag}Content-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
        out.len()
    );
    let _ = tcp.write_all(reply.as_bytes()).await;
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn response(href: &str, props: &str) -> String {
    format!(
        "<d:response><d:href>{}</d:href><d:propstat><d:prop>{props}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>",
        esc(href)
    )
}

fn multistatus(responses: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="DAV:" xmlns:card="urn:ietf:params:xml:ns:carddav" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/">{responses}</d:multistatus>"#
    )
}

fn card_data(path: &str, etag: &str, text: &str) -> String {
    response(path, &format!("<d:getetag>{}</d:getetag><card:address-data>{}</card:address-data>", esc(etag), esc(text)))
}

fn answer(
    s: &mut DavState,
    method: &str,
    path: &str,
    if_match: Option<String>,
    if_none: Option<String>,
    body: &str,
) -> (u16, Option<String>, String) {
    let mut line = format!("{method} {path}");
    if let Some(e) = &if_match {
        line.push_str(&format!(" if-match={e}"));
    }
    if let Some(e) = &if_none {
        line.push_str(&format!(" if-none-match={e}"));
    }
    s.log.push(line);
    if let Some(i) = s.fail.iter().position(|(m, _)| *m == method) {
        return (s.fail.remove(i).1, None, String::new());
    }
    let in_book = |s: &DavState, book: &str| -> Vec<(String, String, String)> {
        s.cards
            .iter()
            .filter(|(p, _)| p.starts_with(book) && p.len() > book.len())
            .map(|(p, (e, t))| (p.clone(), e.clone(), t.clone()))
            .collect()
    };
    let is_book = s.books.iter().any(|(b, _, _)| b == path);
    match method {
        "PROPFIND" if body.contains("addressbook-home-set") => (
            207,
            None,
            multistatus(&response(
                path,
                "<card:addressbook-home-set><d:href>/books/</d:href></card:addressbook-home-set><c:calendar-home-set><d:href>/cals/</d:href></c:calendar-home-set>",
            )),
        ),
        "PROPFIND" if body.contains("current-user-principal") && !body.contains("resourcetype") => (
            207,
            None,
            multistatus(&response(
                path,
                "<d:current-user-principal><d:href>/principals/me/</d:href></d:current-user-principal>",
            )),
        ),
        "PROPFIND" if path == "/books/" && body.contains("displayname") => {
            let mut all = response(path, "<d:resourcetype><d:collection/></d:resourcetype>");
            for (b, name, read_only) in &s.books {
                let privileges = if *read_only {
                    "<d:privilege><d:read/></d:privilege>"
                } else {
                    "<d:privilege><d:read/></d:privilege><d:privilege><d:write/></d:privilege>"
                };
                all.push_str(&response(
                    b,
                    &format!("<d:resourcetype><d:collection/><card:addressbook/></d:resourcetype><d:displayname>{}</d:displayname><d:current-user-privilege-set>{privileges}</d:current-user-privilege-set>", esc(name)),
                ));
            }
            (207, None, multistatus(&all))
        }
        "PROPFIND" if body.contains("displayname") => {
            (207, None, multistatus(&response(path, "<d:resourcetype><d:collection/></d:resourcetype>")))
        }
        "PROPFIND" if is_book && body.contains("getctag") => {
            (207, None, multistatus(&response(path, &format!("<cs:getctag>{}</cs:getctag>", s.version))))
        }
        "PROPFIND" if is_book && body.contains("getetag") => {
            let mut all = response(path, "<d:resourcetype><d:collection/><card:addressbook/></d:resourcetype>");
            for (p, e, _) in in_book(s, path) {
                all.push_str(&response(&p, &format!("<d:getetag>{}</d:getetag><d:resourcetype/>", esc(&e))));
            }
            (207, None, multistatus(&all))
        }
        "REPORT" if is_book && body.contains("addressbook-multiget") => {
            if !s.multiget {
                return (501, None, String::new());
            }
            let mut all = String::new();
            for href in body
                .split("<d:href>")
                .skip(1)
                .filter_map(|x| x.split_once("</d:href>"))
                .map(|(h, _)| h.replace("&amp;", "&"))
            {
                if let Some((e, t)) = s.cards.get(&href) {
                    all.push_str(&card_data(&href, e, t));
                }
            }
            (207, None, multistatus(&all))
        }
        "REPORT" if is_book => {
            (207, None, multistatus(&in_book(s, path).iter().map(|(p, e, t)| card_data(p, e, t)).collect::<String>()))
        }
        "GET" => match s.cards.get(path) {
            Some((e, t)) => (200, Some(e.clone()), t.clone()),
            None => (404, None, String::new()),
        },
        "PUT" => {
            let there = s.cards.get(path).map(|c| c.0.clone());
            if (if_none.as_deref() == Some("*") && there.is_some())
                || if_match.as_ref().is_some_and(|e| there.as_ref() != Some(e))
            {
                return (412, None, String::new());
            }
            s.version += 1;
            let etag = format!("\"{}\"", s.version);
            s.cards.insert(path.to_string(), (etag.clone(), body.to_string()));
            (if there.is_some() { 204 } else { 201 }, Some(etag), String::new())
        }
        "DELETE" => {
            let there = s.cards.get(path).map(|c| c.0.clone());
            match there {
                None => (404, None, String::new()),
                Some(e) if if_match.as_ref().is_some_and(|m| *m != e) => (412, None, String::new()),
                Some(_) => {
                    s.cards.remove(path);
                    s.version += 1;
                    (204, None, String::new())
                }
            }
        }
        _ => (405, None, String::new()),
    }
}

/// A core with the fake server connected (as [`ACCOUNT`], without discovery) and its address books kept, switched on,
/// with ids "00000000-0000-4000-8000-00000000000N" (N from 1, in the server's order). Nothing copied yet; the books
/// count as just synced, so nothing copies them in the background (a refresh asked for does).
pub(crate) async fn core_with_books(dav: &Dav) -> (tempfile::TempDir, Core, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path(), [7; 32]).await.unwrap();
    let pw = core.secrets.seal("pw").unwrap();
    let books: Vec<(String, String, String, bool)> = dav.with(|s| {
        s.books
            .iter()
            .enumerate()
            .map(|(i, (p, n, r))| (format!("00000000-0000-4000-8000-{:012}", i + 1), dav.url(p), n.clone(), *r))
            .collect()
    });
    let (base, ids, now) = (dav.base(), books.iter().map(|b| b.0.clone()).collect(), crate::store::now_ms());
    core.read(move |c| {
        c.execute(
            "insert into dav_accounts (id, name, base_url, username, password_enc, calendar_home, addressbook_home, created_at) values (?1, 'Cards', ?2, 'me', ?3, ?4, ?5, 0)",
            params![ACCOUNT, base, pw, format!("{base}cals/"), format!("{base}books/")],
        )?;
        for (id, url, name, read_only) in books {
            c.execute(
                "insert into dav_collections (id, dav_account_id, kind, url, name, enabled, read_only, synced_at) values (?1, ?2, 'addressbook', ?3, ?4, 1, ?5, ?6)",
                params![id, ACCOUNT, url, name, read_only, now],
            )?;
        }
        Ok(())
    })
    .await
    .unwrap();
    (dir, core, ids)
}
