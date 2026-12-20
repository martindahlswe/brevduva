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

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

// Limits on the work inlining may do. A mail sender writes the <style> block and the tags, so without them one small
// mail could make the reader work for hours and fill memory (a 0.5 MB mail could ask for about 14 GB of output). When a
// limit is passed the message is shown without its <style> rules inlined, exactly as before this feature existed: the
// cleaner drops the <style> block either way, so only the look changes, never the text.

/// Most bytes of <style> text (all blocks of one message together) that are inlined: 64 KB. Real newsletters and
/// Outlook mails carry a few KB to about 30 KB.
const MAX_STYLE_BYTES: usize = 64 * 1024;
/// Most simple rules (one per selector, `p, li {..}` counts two) that are inlined: 2,000. Real mails have tens to a
/// few hundred.
const MAX_RULES: usize = 2_000;
/// Most declarations (`margin:0` is one) over all those rules: 10,000. Real mails have a few hundred to a few thousand.
const MAX_DECLS: usize = 10_000;
/// The inlined HTML may grow to at most 4 times the original plus 1 MB. Real mails grow by a fraction; a mail that
/// would grow past this is shown without inlining.
const MAX_GROWTH_FACTOR: usize = 4;
const MAX_GROWTH_EXTRA: usize = 1024 * 1024;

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
static SIMPLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^([a-z][a-z0-9]*)?(?:\.([A-Za-z0-9_-]+))?$").unwrap());
static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)<([a-z][a-z0-9]*)\b((?:[^>"']|"[^"]*"|'[^']*')*)>"#).unwrap());
static CLASS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\sclass\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>"']+))"#).unwrap());
static STYLE_ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\sstyle\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap());
static SELF_CLOSING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/\s*$").unwrap());

/// CSS without at-rules that have a block (nested blocks included).
fn without_at_rules(css: &str) -> String {
    let c: Vec<char> = css.chars().collect();
    // For every position, where the next '{' and the next ';' are (or None), worked out once from the end backwards.
    // Searching forward again for each '@' made a long run of "@;" take quadratic time.
    let mut next_brace = vec![None; c.len() + 1];
    let mut next_semi = vec![None; c.len() + 1];
    for k in (0..c.len()).rev() {
        next_brace[k] = if c[k] == '{' { Some(k) } else { next_brace[k + 1] };
        next_semi[k] = if c[k] == ';' { Some(k) } else { next_semi[k + 1] };
    }
    let find = |from: usize, ch: char| if ch == '{' { next_brace[from] } else { next_semi[from] };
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

/// The message's simple rules, or None when its style text passes one of the limits above (then nothing is inlined).
fn rules_of(html: &str) -> Option<Vec<Rule>> {
    let style_bytes: usize = STYLE_BLOCK.captures_iter(html).map(|b| b[1].len()).sum();
    if style_bytes > MAX_STYLE_BYTES {
        eprintln!("brevduva: a message's <style> text is {style_bytes} bytes, over {MAX_STYLE_BYTES}: not inlined");
        return None;
    }
    let mut rules = Vec::new();
    let mut order = 0;
    let mut decl_count = 0;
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
                decl_count += decls.len();
                if rules.len() >= MAX_RULES || decl_count > MAX_DECLS {
                    eprintln!(
                        "brevduva: a message has over {MAX_RULES} style rules or {MAX_DECLS} declarations: not inlined"
                    );
                    return None;
                }
                rules.push(Rule { tag, cls, specificity, order, decls: decls.clone() });
                order += 1;
            }
        }
    }
    rules.sort_by_key(|r| (r.specificity, r.order));
    Some(rules)
}

fn attr_text(s: &str, quote: char) -> String {
    let s = s.replace('&', "&amp;");
    if quote == '"' { s.replace('"', "&quot;") } else { s.replace('\'', "&#39;") }
}

pub fn inline_styles(html: &str) -> String {
    if !HAS_STYLE.is_match(html) {
        return html.to_string();
    }
    let Some(rules) = rules_of(html) else { return html.to_string() };
    if rules.is_empty() {
        return html.to_string();
    }
    let max_out = html.len().saturating_mul(MAX_GROWTH_FACTOR).saturating_add(MAX_GROWTH_EXTRA);
    let mut out = String::with_capacity(html.len());
    let mut last = 0;
    for c in TAG.captures_iter(html) {
        let m = c.get(0).expect("group 0 is the whole match");
        out.push_str(&html[last..m.start()]);
        last = m.end();
        out.push_str(&styled_tag(&c[0], &c[1], &c[2], &rules));
        if out.len() > max_out {
            eprintln!("brevduva: inlining a message's styles would make it over {max_out} bytes: not inlined");
            return html.to_string();
        }
    }
    out.push_str(&html[last..]);
    out
}

/// One tag with the rules that match it written into its style attribute (or the tag unchanged when none match).
fn styled_tag(whole: &str, name: &str, attrs: &str, rules: &[Rule]) -> String {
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
    // A Map in insertion order where a later value for a property moves it last: keep each declaration only if it is
    // the last one for its property. The map remembers where that last one is, so this is one pass, not one per
    // declaration.
    let all: Vec<(&str, &str)> =
        hit.iter().flat_map(|r| r.decls.iter().map(|(k, v)| (k.as_str(), v.as_str()))).collect();
    let mut last_of: HashMap<&str, usize> = HashMap::new();
    for (i, (k, _)) in all.iter().enumerate() {
        last_of.insert(k, i);
    }
    let css = all
        .iter()
        .enumerate()
        .filter(|(i, (k, _))| last_of[k] == *i)
        .map(|(_, (k, v))| format!("{k}:{v}"))
        .collect::<Vec<_>>()
        .join(";");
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
        assert!(
            out.contains("<p>A paragraph of its own")
                && out.contains("<div class=WordSection1>")
                && out.contains("<body>"),
            "{out}"
        );
        assert_eq!(inline_styles("<p class=a>x</p>"), "<p class=a>x</p>");
    }

    #[test]
    fn a_more_specific_rule_wins() {
        let out = inline_styles(
            r#"<style>.a{color:blue} p{color:green;margin:1px} p.a{color:red}</style><p class="b a">x</p><p>y</p><img class="a"/>"#,
        );
        assert!(out.contains(r#"<p class="b a" style="margin:1px;color:red">x"#), "{out}");
        assert!(out.contains(r#"<p style="color:green;margin:1px">y"#), "{out}");
        assert!(out.contains(r#"<img class="a" style="color:blue" />"#), "{out}");
    }

    /// A 20,000-declaration rule and 100,000 matching tags (about 0.5 MB of mail) made
    /// about 14 GB of output and hung; a long run of "@;" took quadratic time. Both now finish at once.
    #[test]
    fn a_huge_style_block_is_not_inlined() {
        let decls: String = (0..20_000).map(|i| format!("a{i}:x;")).collect();
        let html = format!("<style>p{{{decls}}}</style>{}", "<p>".repeat(100_000));
        let start = std::time::Instant::now();
        assert_eq!(inline_styles(&html), html);
        // Under the style limit, but the output would pass 4x the input: also left as it is.
        let decls: String = (0..5_000).map(|i| format!("a{i}:x;")).collect();
        let html = format!("<style>p{{{decls}}}</style>{}", "<p>".repeat(100_000));
        assert_eq!(inline_styles(&html), html);
        let html = format!("<style>{}p{{margin:0}}</style><p>x</p>", "@;".repeat(30_000));
        assert!(inline_styles(&html).contains("<p style=\"margin:0\">x"));
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
    }

    #[test]
    fn the_cleaner_keeps_the_margins() {
        let s = crate::sanitize::sanitize(OUTLOOK, true);
        assert!(s.html.contains("<p style=\"margin:0cm;font-size:11.0pt;font-family:&quot;Calibri&quot;,sans-serif\">Med vänlig hälsning</p>"), "{}", s.html);
    }
}
