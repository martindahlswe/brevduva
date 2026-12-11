//! A message's own simple CSS rules, written into the style attributes of the elements they apply to before its HTML is
//! cleaned (the cleaner drops <style> blocks and class attributes and keeps inline styles only). The same as Brevduva's
//! src/service/inlineStyles.ts, which 0.12.4 applies to NCMail's cleaner, character for character.
//!
//! Outlook and Word put every line of a message in <p class="MsoNormal"> and take the paragraph margins away in a <style>
//! block (p.MsoNormal {margin:0cm}): without that rule each line of a signature stood a blank line apart from the next.
//!
//! Only `tag`, `.class` and `tag.class` selectors are used (most specific last, then in order of appearance), never for
//! <html> or <body>; at-rules (@media, @font-face, @page) and other selectors are left out. An element's own style comes
//! after, so it still wins. What comes out is cleaned as before: only the allowed properties and values are kept.

use std::sync::LazyLock;

use regex::{Captures, Regex};

struct Rule {
    tag: Option<String>,
    cls: Option<String>,
    specificity: u8,
    order: usize,
    decls: Vec<(String, String)>,
}

static STYLE_BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<style\b[^>]*>([\s\S]*?)</style\s*>").unwrap());
static HAS_STYLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<style\b").unwrap());
static COMMENT_MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<!--|-->").unwrap());
static CSS_COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/\*[\s\S]*?\*/").unwrap());
static RULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([^{}]+)\{([^{}]*)\}").unwrap());
static IMPORTANT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)!\s*important").unwrap());
static SIMPLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^([a-z][a-z0-9]*)?(?:\.([A-Za-z0-9_-]+))?$").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)<([a-z][a-z0-9]*)\b((?:[^>"']|"[^"]*"|'[^']*')*)>"#).unwrap());
static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\sclass\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>"']+))"#).unwrap());
static STYLE_ATTR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\sstyle\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap());
static SELF_CLOSING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/\s*$").unwrap());

/// CSS without at-rules that have a block (nested blocks included).
fn without_at_rules(css: &str) -> String {
    let c: Vec<char> = css.chars().collect();
    let find = |from: usize, ch: char| c[from..].iter().position(|x| *x == ch).map(|p| p + from);
    let mut out = String::with_capacity(css.len());
    let mut i = 0;
    while i < c.len() {
        if c[i] != '@' {
            out.push(c[i]);
            i += 1;
            continue;
        }
        let (brace, semi) = (find(i, '{'), find(i, ';'));
        if let Some(s) = semi
            && brace.is_none_or(|b| s < b)
        {
            i = s + 1; // @import ...; @charset ...;
            continue;
        }
        let Some(b) = brace else { break };
        let mut depth = 0;
        let mut j = b;
        while j < c.len() {
            if c[j] == '{' {
                depth += 1;
            } else if c[j] == '}' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            j += 1;
        }
        i = j + 1;
    }
    out
}

/// JavaScript's String.prototype.trim (white space and line terminators, the BOM included).
fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn rules_of(html: &str) -> Vec<Rule> {
    let mut rules = Vec::new();
    let mut order = 0;
    for block in STYLE_BLOCK.captures_iter(html) {
        let text = COMMENT_MARK.replace_all(&block[1], "");
        let css = without_at_rules(&CSS_COMMENT.replace_all(&text, ""));
        for r in RULE.captures_iter(&css) {
            let decls: Vec<(String, String)> = r[2]
                .split(';')
                .filter_map(|d| {
                    let at = d.find(':')?;
                    let name = js_trim(&d[..at]).to_lowercase();
                    let value = js_trim(&IMPORTANT.replace_all(&d[at + 1..], "")).to_string();
                    (!name.is_empty() && !value.is_empty()).then_some((name, value))
                })
                .collect();
            if decls.is_empty() {
                continue;
            }
            for s in r[1].split(',') {
                let Some(m) = SIMPLE.captures(js_trim(s)) else { continue };
                if m.get(1).is_none() && m.get(2).is_none() {
                    continue;
                }
                let tag = m.get(1).map(|t| t.as_str().to_lowercase());
                if matches!(tag.as_deref(), Some("html" | "body")) {
                    continue;
                }
                let cls = m.get(2).map(|c| c.as_str().to_lowercase());
                let specificity = if cls.is_some() { 10 } else { 0 } + u8::from(tag.is_some());
                rules.push(Rule { tag, cls, specificity, order, decls: decls.clone() });
                order += 1;
            }
        }
    }
    rules.sort_by_key(|r| (r.specificity, r.order));
    rules
}

fn attr_text(s: &str, quote: char) -> String {
    let s = s.replace('&', "&amp;");
    if quote == '"' { s.replace('"', "&quot;") } else { s.replace('\'', "&#39;") }
}

pub fn inline_styles(html: &str) -> String {
    if !HAS_STYLE.is_match(html) {
        return html.to_string();
    }
    let rules = rules_of(html);
    if rules.is_empty() {
        return html.to_string();
    }
    TAG.replace_all(html, |c: &Captures<'_>| {
        let (whole, name, attrs) = (&c[0], &c[1], &c[2]);
        let tag = name.to_lowercase();
        let classes: Vec<String> = CLASS
            .captures(attrs)
            .and_then(|m| m.get(1).or(m.get(2)).or(m.get(3)))
            .map(|m| m.as_str().to_lowercase())
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let hit: Vec<&Rule> = rules
            .iter()
            .filter(|r| r.tag.as_ref().is_none_or(|t| *t == tag) && r.cls.as_ref().is_none_or(|k| classes.contains(k)))
            .collect();
        if hit.is_empty() {
            return whole.to_string();
        }
        // a Map in insertion order where a later value for a property moves it last
        let mut merged: Vec<(&str, &str)> = Vec::new();
        for r in &hit {
            for (k, v) in &r.decls {
                merged.retain(|(x, _)| x != k);
                merged.push((k, v));
            }
        }
        let css = merged.iter().map(|(k, v)| format!("{k}:{v}")).collect::<Vec<_>>().join(";");
        if let Some(st) = STYLE_ATTR.captures(attrs) {
            let (quote, old) = match st.get(1) {
                Some(v) => ('"', v.as_str()),
                None => ('\'', st.get(2).map_or("", |v| v.as_str())),
            };
            let replaced = attrs.replacen(&st[0], &format!(" style={quote}{};{old}{quote}", attr_text(&css, quote)), 1);
            return format!("<{name}{replaced}>");
        }
        let self_closing = SELF_CLOSING.is_match(attrs);
        let rest = if self_closing { SELF_CLOSING.replace(attrs, "").into_owned() } else { attrs.to_string() };
        format!("<{name}{rest} style=\"{}\"{}>", attr_text(&css, '"'), if self_closing { " /" } else { "" })
    })
    .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTLOOK: &str = "<html><head><style><!--\n@font-face {font-family:\"Cambria Math\"; panose-1:2 4 5 3 5 4 6 3 2 4;}\n\
        p.MsoNormal, li.MsoNormal, div.MsoNormal {margin:0cm; font-size:11.0pt; font-family:\"Calibri\",sans-serif;}\n\
        a:link, span.MsoHyperlink {color:#0563C1;}\n@media only screen and (max-width:600px) { p {margin:20px} }\nbody {margin:40px}\n\
        --></style></head><body><div class=WordSection1>\n<p class=\"MsoNormal\">Med vänlig hälsning<o:p></o:p></p>\n\
        <p class=MsoNormal style=\"color:red\">Patrik</p>\n<p>A paragraph of its own</p><br/></div></body></html>";

    #[test]
    fn simple_rules_go_into_the_elements() {
        let out = inline_styles(OUTLOOK);
        assert!(out.contains("<p class=\"MsoNormal\" style=\"margin:0cm;font-size:11.0pt;font-family:&quot;Calibri&quot;,sans-serif\">Med"), "{out}");
        assert!(out.contains("font-family:&quot;Calibri&quot;,sans-serif;color:red\">Patrik"), "{out}");
        assert!(out.contains("<p>A paragraph of its own") && out.contains("<div class=WordSection1>") && out.contains("<body>"), "{out}");
        assert_eq!(inline_styles("<p class=a>x</p>"), "<p class=a>x</p>");
    }

    #[test]
    fn a_more_specific_rule_wins() {
        let out = inline_styles(r#"<style>.a{color:blue} p{color:green;margin:1px} p.a{color:red}</style><p class="b a">x</p><p>y</p><img class="a"/>"#);
        assert!(out.contains(r#"<p class="b a" style="margin:1px;color:red">x"#), "{out}");
        assert!(out.contains(r#"<p style="color:green;margin:1px">y"#), "{out}");
        assert!(out.contains(r#"<img class="a" style="color:blue" />"#), "{out}");
    }

    #[test]
    fn the_cleaner_keeps_the_margins() {
        let s = crate::sanitize::sanitize(OUTLOOK, true);
        assert!(s.html.contains("<p style=\"margin:0cm;font-size:11.0pt;font-family:&quot;Calibri&quot;,sans-serif\">Med vänlig hälsning</p>"), "{}", s.html);
    }
}
