//! A signature someone pasted as HTML (often a table with inline styles and a logo, made by a signature generator or
//! copied from another mail program). It goes into every message they send and is shown inside the app, so it keeps
//! what mail programs render (layout, colours, fonts, links, pictures) and loses what could run or reach out on its
//! own: scripts, event handlers, frames, forms, styles that load things, and links other than web, mail and phone ones.
//! The same rules as NCMail's `cleanSignatureHtml` (sanitize-html), on ammonia.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const TAGS: &[&str] = &[
    "a",
    "b",
    "i",
    "u",
    "s",
    "em",
    "strong",
    "small",
    "big",
    "sub",
    "sup",
    "span",
    "font",
    "div",
    "p",
    "br",
    "hr",
    "center",
    "blockquote",
    "pre",
    "code",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "li",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "td",
    "th",
    "caption",
    "colgroup",
    "col",
    "img",
];
const LAYOUT: &[&str] = &["style", "align", "valign", "width", "height", "bgcolor", "dir", "title"];

fn builder() -> &'static ammonia::Builder<'static> {
    static B: OnceLock<ammonia::Builder<'static>> = OnceLock::new();
    B.get_or_init(|| {
        let mut per_tag: HashMap<&'static str, HashSet<&'static str>> = HashMap::new();
        per_tag.insert("a", ["href"].into());
        per_tag.insert("img", ["src", "alt", "border"].into());
        per_tag.insert("font", ["color", "face", "size"].into());
        per_tag.insert("table", ["border", "cellpadding", "cellspacing", "role"].into());
        per_tag.insert("td", ["colspan", "rowspan", "nowrap"].into());
        per_tag.insert("th", ["colspan", "rowspan", "nowrap"].into());
        per_tag.insert("col", ["span"].into());
        let mut b = ammonia::Builder::empty();
        b.tags(TAGS.iter().copied().collect())
            .generic_attributes(LAYOUT.iter().copied().collect())
            .tag_attributes(per_tag)
            .url_schemes(["http", "https", "mailto", "tel", "data", "cid"].into())
            .link_rel(None)
            .clean_content_tags(["script", "style", "textarea", "option", "noscript"].into())
            .attribute_filter(|tag, attr, value| keep(tag, attr, value).then(|| value.into()));
        b
    })
}

/// Whether an allowed attribute keeps its value.
fn keep(tag: &str, attr: &str, value: &str) -> bool {
    let v = value.trim().to_ascii_lowercase();
    match attr {
        // styles that fetch something (url(...), @import, expression()) are dropped; everything else in style= stays
        "style" => !["url(", "expression(", "@import", "behavior:", "behaviour:", "-moz-binding"]
            .iter()
            .any(|bad| v.replace(char::is_whitespace, "").contains(&bad.replace(' ', ""))),
        "href" | "src" => {
            if v.starts_with("//") {
                return false; // no protocol-relative addresses
            }
            if v.starts_with("data:") {
                // data: pictures only as pictures, never as links
                return tag == "img"
                    && ["png", "jpeg", "jpg", "gif", "webp"]
                        .iter()
                        .any(|t| v.starts_with(&format!("data:image/{t};base64,")));
            }
            !(v.starts_with("cid:") && tag != "img")
        }
        _ => true,
    }
}

/// The signature with only what's safe to send and show.
pub fn clean(html: &str) -> String {
    if crate::reopened::too_much(html) {
        return crate::sanitize::as_text(html);
    }
    builder().clean(html).to_string().trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn keeps_layout_and_drops_what_runs_or_reaches_out() {
        assert_eq!(
            clean(
                r#"<table cellpadding="2"><tr><td style="color:red" onclick="x()">Hi<script>alert(1)</script></td></tr></table>"#
            ),
            r#"<table cellpadding="2"><tbody><tr><td style="color:red">Hi</td></tr></tbody></table>"#
        );
        assert_eq!(clean(r#"<a href="javascript:alert(1)">x</a>"#), "<a>x</a>");
        assert_eq!(clean(r#"<a href="data:image/png;base64,AA">x</a>"#), "<a>x</a>");
        assert_eq!(clean(r#"<img src="data:image/png;base64,AA">"#), r#"<img src="data:image/png;base64,AA">"#);
        assert_eq!(clean(r#"<p style="background:url(https://t.example/x)">p</p>"#), "<p>p</p>");
        assert_eq!(clean(r#"<iframe src="https://x.example"></iframe><b>ok</b>"#), "<b>ok</b>");
        // one that would grow without end keeps its words
        let tags: String = (0..3000).map(|i| format!("<font color=\"#{i:06}\">")).collect();
        assert!(clean(&format!("<p>{tags}{}", "<p>Ann".repeat(3000))).starts_with("<p>Ann<br>Ann<br>"));
    }
}
