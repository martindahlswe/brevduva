//! Nextcloud Files over WebDAV (NCMail's `nextcloud/files.ts`): browse, fetch files to attach, and save attachments.

use crate::link::{Ask, Link, NcError, fail, fetch};
use crate::text::{dec, enc};

/// The largest file taken from Nextcloud to attach.
pub const MAX: usize = 100 * 1024 * 1024;

fn root(l: &Link) -> String {
    format!("{}/remote.php/dav/files/{}", l.base, enc(&l.username))
}

fn url_for(l: &Link, segs: &[String]) -> String {
    format!("{}/{}", root(l), segs.iter().map(|s| enc(s)).collect::<Vec<_>>().join("/"))
}

/// "/a/b" with no ".." tricks, as a list of segments.
pub fn clean_path(p: &str) -> Result<Vec<String>, NcError> {
    let segs: Vec<String> = p.split('/').filter(|s| !s.is_empty() && *s != ".").map(str::to_string).collect();
    if segs.iter().any(|s| s == ".." || s.chars().any(|c| ('\u{0}'..='\u{1f}').contains(&c))) {
        return Err(fail(400, "That folder name is not allowed."));
    }
    Ok(segs)
}

/// One entry of a folder.
#[derive(Debug, Clone, PartialEq)]
pub struct FileItem {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub size: f64,
    pub modified: String,
    pub content_type: String,
}

/// A number as JavaScript's `Number()` reads a property's text: "" is 0, anything not a number is NaN.
fn number(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    t.parse().unwrap_or(f64::NAN)
}

/// The entries of a folder, in the server's order (sorting is the caller's).
pub async fn list(l: &Link, path: &str) -> Result<Vec<FileItem>, NcError> {
    let segs = clean_path(path)?;
    let body = r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:getcontentlength/><d:getlastmodified/><d:resourcetype/><d:getcontenttype/></d:prop></d:propfind>"#;
    let ask = Ask::new("PROPFIND").header("depth", "1").header("content-type", "application/xml").body(body);
    let r = fetch(l, &format!("{}/", url_for(l, &segs)), ask).await?;
    if r.status == 404 {
        return Err(fail(404, "That folder does not exist."));
    }
    if r.status >= 300 {
        return Err(fail(502, format!("Nextcloud answered {}", r.status)));
    }
    let prefix = url::Url::parse(&root(l)).map(|u| u.path().to_string()).unwrap_or_default();
    let prefix = dec(&prefix);
    let mut out = Vec::new();
    for resp in brevduva_dav::client::multistatus(&r.text()) {
        let full = dec(&resp.href);
        let full = full.trim_end_matches('/');
        let rel = full.strip_prefix(prefix.as_str()).unwrap_or(full);
        let rel_segs: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
        if rel_segs.len() <= segs.len() {
            continue; // the folder itself
        }
        let text = |n: &str| resp.prop(n).map(|p| p.text.clone()).unwrap_or_default();
        let dir = resp.prop("resourcetype").is_some_and(|p| p.children.iter().any(|c| c.name == "collection"));
        out.push(FileItem {
            name: rel_segs[rel_segs.len() - 1].to_string(),
            path: format!("/{}", rel_segs.join("/")),
            dir,
            size: number(&text("getcontentlength")),
            modified: text("getlastmodified"),
            content_type: text("getcontenttype"),
        });
    }
    Ok(out)
}

/// Writes a file into a folder without replacing anything: "report.pdf" becomes "report (1).pdf" if it exists. Returns
/// where it went.
pub async fn put(
    l: &Link,
    folder: &str,
    filename: &str,
    content: &[u8],
    content_type: &str,
) -> Result<String, NcError> {
    let segs = clean_path(folder)?;
    let safe: String = filename
        .chars()
        .map(|c| if c == '\\' || c == '/' || ('\u{0}'..='\u{1f}').contains(&c) { '_' } else { c })
        .collect();
    let safe = trim_js(&safe);
    let safe = if safe.is_empty() { "attachment".to_string() } else { safe };
    let (stem, ext) = match safe.rfind('.') {
        Some(i) if i > 0 => (safe[..i].to_string(), safe[i..].to_string()),
        _ => (safe.clone(), String::new()),
    };
    let content_type = if content_type.is_empty() { "application/octet-stream" } else { content_type };
    for n in 0..100 {
        let name = if n == 0 { safe.clone() } else { format!("{stem} ({n}){ext}") };
        let mut at = segs.clone();
        at.push(name);
        let ask =
            Ask::new("PUT").header("content-type", content_type).header("if-none-match", "*").body(content.to_vec());
        let r = fetch(l, &url_for(l, &at), ask).await?;
        if r.status == 412 {
            continue; // taken: try the next name
        }
        if r.status == 404 || r.status == 409 {
            return Err(fail(404, "That folder does not exist."));
        }
        if !r.ok() {
            return Err(fail(502, format!("Nextcloud refused the file ({})", r.status)));
        }
        return Ok(format!("/{}", at.join("/")));
    }
    Err(fail(409, "Too many files with that name."))
}

/// JavaScript's `trim()`: whitespace and line terminators, including U+FEFF.
fn trim_js(s: &str) -> String {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}').to_string()
}

/// A file to attach: its name, type and content.
pub struct Fetched {
    pub name: String,
    pub content_type: String,
    pub content: Vec<u8>,
}

/// Fetches one file, refusing what's larger than `MAX`.
pub async fn get(l: &Link, path: &str) -> Result<Fetched, NcError> {
    let segs = clean_path(path)?;
    let Some(name) = segs.last().cloned() else { return Err(fail(400, "Choose a file, not the root folder.")) };
    let too_big = || fail(413, format!("\"{name}\" is larger than {} MB.", MAX / 1024 / 1024));
    let ask = Ask { max: MAX, ..Ask::new("GET") };
    let r = match fetch(l, &url_for(l, &segs), ask).await {
        Err(e) if e.status == 413 => return Err(too_big()),
        other => other?,
    };
    if r.status == 404 {
        return Err(fail(404, format!("\"{name}\" no longer exists.")));
    }
    if !r.ok() {
        return Err(fail(502, format!("Nextcloud answered {}", r.status)));
    }
    if r.content_length.unwrap_or(0) > MAX as u64 {
        return Err(too_big());
    }
    Ok(Fetched { name, content_type: r.content_type.unwrap_or_default(), content: r.body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_without_tricks() {
        assert_eq!(clean_path("/a//./b/").unwrap(), vec!["a", "b"]);
        assert!(clean_path("/a/../b").is_err());
        assert!(clean_path("/a\u{1}").is_err());
        assert!(clean_path("/").unwrap().is_empty());
    }
}
