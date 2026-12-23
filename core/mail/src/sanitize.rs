//! Cleaning a message's HTML for the reader, with the rules of NCMail's `sanitizeEmailHtml` (sanitize-html there, ammonia
//! here): the same tags, attributes and style properties, links only with an explicit http(s), mailto or tel scheme and
//! opening in a new window. Remote images are normally kept, for the viewer's content policy to hold back until allowed;
//! `has_remote_images` says whether there are any. With `allow_remote: false` they are removed outright.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

/// Bumped whenever what `sanitize` returns changes: a cached copy from an older version is cleaned again. 2: a message's
/// own simple CSS rules are honoured (crate::inline_styles), as Brevduva 0.12.4 does. 3: pictures only from http://,
/// https:// or data: (a relative one, kept before, would be fetched from this app).
pub const VERSION: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SafeHtml {
    pub v: u32,
    pub html: String,
    pub has_remote_images: bool,
}

const STYLE_PROPS: &[&str] = &[
    "color",
    "background-color",
    "background",
    "font",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "text-align",
    "text-decoration",
    "line-height",
    "letter-spacing",
    "vertical-align",
    "white-space",
    "width",
    "max-width",
    "min-width",
    "height",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "border",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "border-color",
    "border-style",
    "border-width",
    "border-radius",
    "border-collapse",
    "border-spacing",
    "display",
    "list-style-type",
];
/// sanitize-html's own list (its defaults), and what NCMail adds
const TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "footer",
    "header",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hgroup",
    "main",
    "nav",
    "section",
    "blockquote",
    "dd",
    "div",
    "dl",
    "dt",
    "figcaption",
    "figure",
    "hr",
    "li",
    "menu",
    "ol",
    "p",
    "pre",
    "ul",
    "a",
    "abbr",
    "b",
    "bdi",
    "bdo",
    "br",
    "cite",
    "code",
    "data",
    "dfn",
    "em",
    "i",
    "kbd",
    "mark",
    "q",
    "rb",
    "rp",
    "rt",
    "rtc",
    "ruby",
    "s",
    "samp",
    "small",
    "span",
    "strong",
    "sub",
    "sup",
    "time",
    "u",
    "var",
    "wbr",
    "caption",
    "col",
    "colgroup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "img",
    "center",
    "font",
];
/// Tags whose content goes with them
const DROPPED: &[&str] = &["script", "style", "textarea", "option", "xmp"];
const GENERIC: &[&str] = &[
    "style",
    "align",
    "valign",
    "bgcolor",
    "width",
    "height",
    "border",
    "cellpadding",
    "cellspacing",
    "colspan",
    "rowspan",
    "dir",
    "lang",
];

/// A style value that is allowed: no expression(), javascript:, @import, behavior or CSS escapes; without remote content,
/// no url() or image-set() either.
fn safe_value(v: &str, allow_remote: bool) -> bool {
    let l = v.to_ascii_lowercase();
    if ["expression", "javascript:", "@import", "behavior", "\\"].iter().any(|b| l.contains(b)) {
        return false;
    }
    if !allow_remote && (l.contains("image-set") || loads_css(&l, false)) {
        return false;
    }
    true
}

/// `url(` (with white space before the parenthesis) or, with `any`, image-set(, src(, image( too.
fn loads_css(l: &str, any: bool) -> bool {
    let words: &[&str] = if any { &["url", "image-set", "src", "image"] } else { &["url"] };
    for w in words {
        let mut from = 0;
        while let Some(i) = l[from..].find(w) {
            let at = from + i;
            from = at + 1;
            let before_ok = at == 0 || !l[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if before_ok && l[at + w.len()..].trim_start().starts_with('(') {
                return true;
            }
        }
    }
    false
}

/// The declarations of a style attribute, split on `;` outside parentheses and quotes.
fn declarations(style: &str) -> Vec<(String, String)> {
    let (mut out, mut cur, mut depth, mut quote) = (Vec::new(), String::new(), 0i32, None::<char>);
    let mut push = |cur: &mut String| {
        if let Some((p, v)) = cur.split_once(':') {
            let (p, v) = (p.trim().to_ascii_lowercase(), v.trim().to_string());
            if !p.is_empty() && !v.is_empty() {
                out.push((p, v));
            }
        }
        cur.clear();
    };
    for c in style.chars() {
        match (c, quote) {
            ('"' | '\'', None) => quote = Some(c),
            (q, Some(open)) if q == open => quote = None,
            ('(', None) => depth += 1,
            (')', None) => depth -= 1,
            (';', None) if depth <= 0 => {
                push(&mut cur);
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    push(&mut cur);
    out
}

fn clean_style(style: &str, allow_remote: bool) -> Option<String> {
    let kept: Vec<String> = declarations(style)
        .into_iter()
        .filter(|(p, v)| STYLE_PROPS.contains(&p.as_str()) && safe_value(v, allow_remote))
        .map(|(p, v)| format!("{p}:{v}"))
        .collect();
    (!kept.is_empty()).then(|| kept.join(";"))
}

/// A data: URL inside url(...), taken out before looking for remote loads in styles.
fn without_data_urls(v: &str) -> String {
    let l = v.to_ascii_lowercase();
    let mut out = String::new();
    let mut i = 0;
    while i < l.len() {
        if l[i..].starts_with("url") {
            let rest = l[i + 3..].trim_start();
            if let Some(inner) = rest.strip_prefix('(') {
                let t = inner.trim_start().trim_start_matches(['"', '\'']).trim_start();
                if t.starts_with("data:") {
                    let close = inner.find(')').map(|j| l.len() - inner.len() + j + 1).unwrap_or(l.len());
                    i = close;
                    continue;
                }
            }
        }
        let c = l[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

fn decode_attr(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Whether any style attribute in cleaned HTML loads something remote.
fn style_loads_remote(html: &str) -> bool {
    let mut rest = html;
    while let Some(i) = rest.find(" style=\"") {
        let after = &rest[i + 8..];
        let end = after.find('"').unwrap_or(after.len());
        if loads_css(&without_data_urls(&decode_attr(&after[..end])), true) {
            return true;
        }
        rest = &after[end..];
    }
    false
}

/// An image address that isn't inline in the message (http(s), protocol-relative, relative).
fn remote_src(src: &str) -> bool {
    let t = src.trim_start();
    !t.is_empty() && !t.to_ascii_lowercase().starts_with("data:")
}

/// Whether `v` starts with one of `schemes`, after only what a browser itself takes off the front (spaces and control
/// characters): with any other white space first, a browser reads it as a relative address.
fn has_scheme(v: &str, schemes: &[&str]) -> bool {
    let l = v.trim_start_matches(|c: char| c <= ' ').to_ascii_lowercase();
    schemes.iter().any(|s| l.starts_with(s))
}

/// The words of a message whose HTML can't be cleaned within reasonable memory: its text, line by line.
pub(crate) fn as_text(html: &str) -> String {
    let text = crate::body::html_to_text(html);
    let escaped = text.trim().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!("<p>{}</p>", escaped.replace("\r\n", "\n").replace('\n', "<br>"))
}

pub fn sanitize(html: &str, allow_remote: bool) -> SafeHtml {
    let inlined = crate::inline_styles::inline_styles(html);
    // (the message's own rules make every tag longer: without them it may still do)
    let html = match [inlined.as_str(), html].into_iter().find(|h| !crate::reopened::too_much(h)) {
        Some(h) => h,
        None => {
            eprintln!("brevduva: a message's formatting tags would be opened again too many times: shown as text");
            return SafeHtml { v: VERSION, html: as_text(html), has_remote_images: false };
        }
    };
    let remote = Arc::new(AtomicBool::new(false));
    let seen = remote.clone();
    let tag_attributes: HashMap<&str, HashSet<&str>> = HashMap::from([
        ("a", HashSet::from(["href", "name"])),
        ("img", HashSet::from(["src", "alt", "width", "height"])),
        ("font", HashSet::from(["color", "face", "size"])),
        ("div", HashSet::from(["data-signature"])),
    ]);
    let mut b = ammonia::Builder::empty();
    b.tags(TAGS.iter().copied().collect())
        .clean_content_tags(DROPPED.iter().copied().collect())
        .generic_attributes(GENERIC.iter().copied().collect())
        .tag_attributes(tag_attributes)
        .url_schemes(HashSet::from(["http", "https", "mailto", "tel", "data"]))
        .url_relative(ammonia::UrlRelative::PassThrough)
        .link_rel(Some("noopener noreferrer"))
        .set_tag_attribute_value("a", "target", "_blank")
        .strip_comments(true)
        .attribute_filter(move |element, attribute, value| -> Option<Cow<'_, str>> {
            match (element, attribute) {
                (_, "style") => clean_style(value, allow_remote).map(Cow::Owned),
                // links only with an explicit scheme: a relative or protocol-relative one would point into this app or at a
                // host the link check can't see
                ("a", "href") => {
                    has_scheme(value, &["http:", "https:", "mailto:", "tel:"]).then_some(Cow::Borrowed(value))
                }
                // pictures only from the web or in the mail itself: a relative one ("/api/...", "api/...", even "http:/api")
                // would be fetched from this app, with its sign-in; the app's own pictures are data: URLs by now
                ("img", "src") => {
                    if !has_scheme(value, &["http://", "https://", "data:"]) {
                        return None;
                    }
                    if remote_src(value) {
                        seen.store(true, Ordering::Relaxed);
                        if !allow_remote {
                            return None;
                        }
                    }
                    Some(Cow::Borrowed(value))
                }
                _ => Some(Cow::Borrowed(value)),
            }
        });
    // the attributes this sets, in the order NCMail writes them (dropping a link's address reorders them here)
    let out = b
        .clean(html)
        .to_string()
        .replace(r#"rel="noopener noreferrer" target="_blank""#, r#"target="_blank" rel="noopener noreferrer""#);
    let has_remote_images = remote.load(Ordering::Relaxed) || style_loads_remote(&out);
    SafeHtml { v: VERSION, html: out, has_remote_images }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_like_ncmail() {
        let s = sanitize(
            r#"<p onclick="x()" style="color: red; position: fixed; background: url(javascript:x)">Hi <a href="https://e.test/">link</a> <a href="/api/x">rel</a></p><script>alert(1)</script><img src="https://e.test/p.png"><img src="data:image/png;base64,AA=="><style>p{}</style>"#,
            true,
        );
        assert!(!s.html.contains("onclick") && !s.html.contains("script") && !s.html.contains("p{}"), "{}", s.html);
        assert!(s.html.contains(r#"style="color:red""#), "{}", s.html);
        assert!(
            s.html.contains(r#"<a href="https://e.test/" rel="noopener noreferrer" target="_blank">link</a>"#)
                || s.html.contains(r#"href="https://e.test/""#),
            "{}",
            s.html
        );
        assert!(!s.html.contains("/api/x"), "{}", s.html);
        assert!(s.html.contains("https://e.test/p.png") && s.has_remote_images);
        let local = sanitize(
            r#"<img src="https://e.test/p.png"><p style="background: url(https://e.test/b.png); color: blue">x</p>"#,
            false,
        );
        assert!(!local.html.contains("e.test"), "{}", local.html);
        assert!(local.has_remote_images);
        assert!(!sanitize(r#"<p style="background:url(data:image/png;base64,AA==)">x</p>"#, true).has_remote_images);
        assert!(sanitize(r#"<p style="background:url('https://t.test/x')">x</p>"#, true).has_remote_images);
    }

    /// Tags left open are opened again in every block after them: past a limit the message is shown as its text, and
    /// below it (as in real, badly made mail) as it is.
    #[test]
    fn a_message_that_would_grow_without_end_is_shown_as_text() {
        let page = |open: usize, blocks: usize| {
            let tags: String = (0..open).map(|i| format!("<font color=\"#{i:06}\">")).collect();
            format!("<p>{tags}{}", "<p>1 &lt; 2 &amp; done".repeat(blocks))
        };
        let s = sanitize(&page(3000, 3000), true);
        assert!(s.html.len() < 200_000, "{}", s.html.len());
        assert!(s.html.starts_with("<p>1 &lt; 2 &amp; done<br>1 &lt; 2 &amp; done<br>"), "{}", &s.html[..80]);
        assert!(!s.has_remote_images);
        let long = format!("<p><font face=\"{}\">{}", "x".repeat(200_000), "<p>word".repeat(3000));
        assert!(sanitize(&long, true).html.len() < 100_000);
        let s = sanitize(&page(5, 200), true);
        assert_eq!(s.html.matches("<font").count(), 5 * 201);
    }

    #[test]
    fn only_web_and_data_pictures_are_kept() {
        for (src, kept) in [
            ("https://e.test/p.png", true),
            ("  http://e.test/p.png", true),
            ("data:image/png;base64,AA==", true),
            ("/api/x?y=1", false),
            ("api/x", false),
            ("./x.png", false),
            ("//e.test/p.png", false),
            ("http:/api/x", false),
            ("https:api/x", false),
            ("\u{3000}https://e.test/p.png", false),
            ("cid:a@b", false),
            ("javascript:x", false),
        ] {
            let html = sanitize(&format!(r#"<img src="{src}" alt="a">"#), true).html;
            assert_eq!(html.contains("src="), kept, "{src:?}: {html}");
        }
    }
}
