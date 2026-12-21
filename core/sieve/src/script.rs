//! Filter rules and the out-of-office reply as data, and the Sieve script made from them (NCMail's sieve/script.ts).
//! The data travels inside the script as a comment, so the server holds the only copy. The script's name and marker
//! stay NCMail's ("ncmail", "# ncmail:config:"), so filters saved by NCMail are read here and the other way round.

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The longest value an action may hold (a folder path for "move" and "copy", an address for "forward").
pub const MAX_ACTION_VALUE: usize = 200;
pub const SCRIPT_NAME: &str = "ncmail";

const FIELDS: [&str; 8] = ["from", "to", "cc", "subject", "list-id", "size", "header", "body"];
/// "address-is": the address in the field is exactly the value (any case), not the whole header: `from` "bo@x.test"
/// doesn't match jumbo@x.test or "bo@x.test.evil".
const OPS: [&str; 10] =
    ["contains", "is", "not-contains", "starts-with", "ends-with", "matches", "exists", "over", "under", "address-is"];
/// The fields that hold addresses, for "address-is" (on another field it is "is").
const ADDRESS_FIELDS: [&str; 3] = ["from", "to", "cc"];
/// The longest header name a condition may test.
const MAX_HEADER: usize = 100;
/// "copy": into a folder as well, the message staying where it is (and going on to later rules).
const ACTIONS: [&str; 8] = ["move", "copy", "read", "star", "label", "discard", "forward", "stop"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Vacation {
    pub enabled: bool,
    pub subject: String,
    pub body: String,
    pub days: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

impl Default for Vacation {
    fn default() -> Self {
        Vacation { enabled: false, subject: String::new(), body: String::new(), days: 7, from: None, to: None }
    }
}

/// One test of a rule. `field` is a header the app knows ("from", "list-id"…), "header" (any header, named in
/// `header`), "body" (the message text: Sieve's "body" extension) or "size" (`op` "over" or "under", the value in MB,
/// or with a K suffix in KB).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Condition {
    pub field: String,
    pub op: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub header: String,
}

impl Condition {
    pub fn new(field: &str, op: &str, value: &str) -> Condition {
        Condition { field: field.into(), op: op.into(), value: value.into(), header: String::new() }
    }
}

/// A header name as a filter may test it (RFC 5322's printable characters but the colon).
pub fn is_header_name(s: &str) -> bool {
    (1..=MAX_HEADER).contains(&s.len()) && s.bytes().all(|b| (33..=126).contains(&b) && b != b':')
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Action {
    #[serde(rename = "type")]
    pub kind: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(rename = "match")]
    pub matching: String,
    pub conditions: Vec<Condition>,
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Config {
    pub vacation: Vacation,
    pub rules: Vec<Rule>,
}

/// What's wrong with one part of the settings: its path and the words.
pub type Issue = (Vec<String>, String);

/// JavaScript's string length (UTF-16 units).
fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn js_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

struct Check {
    issues: Vec<Issue>,
}

impl Check {
    fn issue(&mut self, path: &[String], m: impl Into<String>) {
        self.issues.push((path.to_vec(), m.into()));
    }
    fn at(path: &[String], k: &str) -> Vec<String> {
        let mut p = path.to_vec();
        p.push(k.into());
        p
    }
    /// A string (absent: `default`, or "Required" without one), at most `max` long, at least `min`.
    fn string(
        &mut self,
        o: &Map<String, Value>,
        path: &[String],
        k: &str,
        default: Option<&str>,
        min: usize,
        max: usize,
    ) -> String {
        let p = Self::at(path, k);
        match o.get(k) {
            None => match default {
                Some(d) => d.into(),
                None => {
                    self.issue(&p, "Invalid input: expected string, received undefined");
                    String::new()
                }
            },
            Some(Value::String(s)) => {
                if js_len(s) < min {
                    self.issue(&p, format!("Too small: expected string to have >={min} characters"));
                }
                if js_len(s) > max {
                    self.issue(&p, format!("Too big: expected string to have <={max} characters"));
                }
                s.clone()
            }
            Some(v) => {
                self.issue(&p, format!("Invalid input: expected string, received {}", js_type(v)));
                String::new()
            }
        }
    }
    fn boolean(&mut self, o: &Map<String, Value>, path: &[String], k: &str, default: bool) -> bool {
        match o.get(k) {
            None => default,
            Some(Value::Bool(b)) => *b,
            Some(v) => {
                self.issue(&Self::at(path, k), format!("Invalid input: expected boolean, received {}", js_type(v)));
                default
            }
        }
    }
    fn choice(
        &mut self,
        o: &Map<String, Value>,
        path: &[String],
        k: &str,
        default: Option<&str>,
        options: &[&str],
    ) -> String {
        let p = Self::at(path, k);
        match o.get(k) {
            None => match default {
                Some(d) => d.into(),
                None => {
                    self.issue(&p, one_of(options));
                    String::new()
                }
            },
            Some(Value::String(s)) if options.contains(&s.as_str()) => s.clone(),
            Some(_) => {
                self.issue(&p, one_of(options));
                String::new()
            }
        }
    }
    fn object<'a>(&mut self, v: &'a Value, path: &[String]) -> Option<&'a Map<String, Value>> {
        match v {
            Value::Object(o) => Some(o),
            v => {
                self.issue(path, format!("Invalid input: expected object, received {}", js_type(v)));
                None
            }
        }
    }
    /// An array of `min`..=`max` items (absent: `default`).
    fn array<'a>(
        &mut self,
        o: &'a Map<String, Value>,
        path: &[String],
        k: &str,
        default: bool,
        min: usize,
        max: usize,
    ) -> Option<&'a Vec<Value>> {
        let p = Self::at(path, k);
        match o.get(k) {
            None => {
                if !default {
                    self.issue(&p, "Invalid input: expected array, received undefined");
                }
                None
            }
            Some(Value::Array(a)) => {
                if a.len() < min {
                    self.issue(&p, format!("Too small: expected array to have >={min} items"));
                }
                if a.len() > max {
                    self.issue(&p, format!("Too big: expected array to have <={max} items"));
                }
                Some(a)
            }
            Some(v) => {
                self.issue(&p, format!("Invalid input: expected array, received {}", js_type(v)));
                None
            }
        }
    }
}

fn one_of(options: &[&str]) -> String {
    format!(
        "Invalid option: expected one of {}",
        options.iter().map(|o| format!("\"{o}\"")).collect::<Vec<_>>().join("|")
    )
}

fn is_day(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// The settings as sent (NCMail's configSchema): unknown keys left out, defaults filled in.
pub fn parse_config(v: &Value) -> Result<Config, Vec<Issue>> {
    let mut c = Check { issues: Vec::new() };
    let root: Vec<String> = Vec::new();
    let Some(o) = c.object(v, &root) else { return Err(c.issues) };
    let mut cfg = Config::default();
    if let Some(vv) = o.get("vacation") {
        let p = Check::at(&root, "vacation");
        if let Some(vo) = c.object(vv, &p) {
            cfg.vacation.enabled = c.boolean(vo, &p, "enabled", false);
            cfg.vacation.subject = c.string(vo, &p, "subject", Some(""), 0, 200);
            cfg.vacation.body = c.string(vo, &p, "body", Some(""), 0, 5000);
            match vo.get("days") {
                None => {}
                Some(Value::Number(n)) => {
                    let f = n.as_f64().unwrap_or(f64::NAN);
                    if f.fract() != 0.0 || !f.is_finite() {
                        c.issue(&Check::at(&p, "days"), "Invalid input: expected int, received number");
                    } else if f < 1.0 {
                        c.issue(&Check::at(&p, "days"), "Too small: expected number to be >=1");
                    } else if f > 30.0 {
                        c.issue(&Check::at(&p, "days"), "Too big: expected number to be <=30");
                    } else {
                        cfg.vacation.days = f as i64;
                    }
                }
                Some(v) => {
                    c.issue(&Check::at(&p, "days"), format!("Invalid input: expected number, received {}", js_type(v)))
                }
            }
            for k in ["from", "to"] {
                match vo.get(k) {
                    None => {}
                    Some(Value::String(s)) if is_day(s) => {
                        if k == "from" {
                            cfg.vacation.from = Some(s.clone());
                        } else {
                            cfg.vacation.to = Some(s.clone());
                        }
                    }
                    Some(Value::String(_)) => {
                        c.issue(&Check::at(&p, k), "Invalid string: must match pattern /^\\d{4}-\\d{2}-\\d{2}$/")
                    }
                    Some(v) => {
                        c.issue(&Check::at(&p, k), format!("Invalid input: expected string, received {}", js_type(v)))
                    }
                }
            }
        }
    }
    if let Some(rules) = c.array(o, &root, "rules", true, 0, 50) {
        for (i, rv) in rules.iter().enumerate() {
            let p = vec!["rules".to_string(), i.to_string()];
            let Some(ro) = c.object(rv, &p) else { continue };
            let mut r = Rule {
                id: c.string(ro, &p, "id", None, 0, 40),
                name: c.string(ro, &p, "name", Some(""), 0, 80),
                enabled: c.boolean(ro, &p, "enabled", true),
                matching: c.choice(ro, &p, "match", Some("all"), &["all", "any"]),
                conditions: Vec::new(),
                actions: Vec::new(),
            };
            if let Some(list) = c.array(ro, &p, "conditions", false, 1, 8) {
                for (j, cv) in list.iter().enumerate() {
                    let cp = Check::at(&Check::at(&p, "conditions"), &j.to_string());
                    let Some(co) = c.object(cv, &cp) else { continue };
                    let field = c.choice(co, &cp, "field", None, &FIELDS);
                    let op = c.choice(co, &cp, "op", None, &OPS);
                    // "exists" needs no text
                    let value = c.string(
                        co,
                        &cp,
                        "value",
                        if op == "exists" { Some("") } else { None },
                        if op == "exists" { 0 } else { 1 },
                        200,
                    );
                    let header = if field == "header" {
                        let h = c.string(co, &cp, "header", None, 1, MAX_HEADER);
                        if !h.is_empty() && !is_header_name(&h) {
                            c.issue(&Check::at(&cp, "header"), "Invalid header name");
                        }
                        h
                    } else {
                        String::new()
                    };
                    r.conditions.push(Condition { field, op, value, header });
                }
            }
            if let Some(list) = c.array(ro, &p, "actions", false, 1, 8) {
                for (j, av) in list.iter().enumerate() {
                    let ap = Check::at(&Check::at(&p, "actions"), &j.to_string());
                    let Some(ao) = c.object(av, &ap) else { continue };
                    let kind = c.choice(ao, &ap, "type", None, &ACTIONS);
                    let value = c.string(ao, &ap, "value", Some(""), 0, MAX_ACTION_VALUE);
                    r.actions.push(Action { kind, value });
                }
            }
            cfg.rules.push(r);
        }
    }
    if c.issues.is_empty() { Ok(cfg) } else { Err(c.issues) }
}

/// JavaScript's whitespace (String.prototype.trim).
fn js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

/// A quoted Sieve string: line breaks become a space.
fn q(s: &str) -> String {
    let mut one = String::new();
    let mut in_break = false;
    for ch in s.chars() {
        if ch == '\r' || ch == '\n' {
            if !in_break {
                one.push(' ');
            }
            in_break = true;
        } else {
            in_break = false;
            one.push(ch);
        }
    }
    format!("\"{}\"", one.replace('\\', "\\\\").replace('"', "\\\""))
}

/// * and ? escaped, so a :matches pattern means the text literally.
fn lit(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if matches!(ch, '\\' | '*' | '?') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn text_block(s: &str) -> String {
    let crlf = s.replace("\r\n", "\n").replace('\n', "\r\n");
    let lines: Vec<String> =
        crlf.split("\r\n").map(|l| if l.starts_with('.') { format!(".{l}") } else { l.to_string() }).collect();
    format!("text:\r\n{}\r\n.\r\n", lines.join("\r\n"))
}

/// parseInt(s): leading whitespace, a sign and digits; None for NaN.
fn parse_int(s: &str) -> Option<f64> {
    let t = s.trim_start_matches(js_space);
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let v: f64 = digits.parse().ok()?;
    Some(if neg { -v } else { v })
}

/// A size condition's value as a number and Sieve's unit: "5" (MB), "500K", "2M"; at least 1.
fn size_of(value: &str) -> (f64, char) {
    let n = parse_int(value).filter(|n| *n != 0.0).unwrap_or(1.0).max(1.0);
    let rest =
        value.trim().trim_start_matches(['+', '-']).trim_start_matches(|c: char| c.is_ascii_digit()).trim_start();
    let unit = match rest.chars().next().map(|c| c.to_ascii_uppercase()) {
        Some('K') => 'K',
        Some('G') => 'G',
        _ => 'M',
    };
    (n, unit)
}

/// A whole number as JavaScript prints it.
fn js_int(v: f64) -> String {
    if v.abs() < 1e21 {
        return format!("{v}");
    }
    let e = format!("{v:e}");
    match e.split_once('e') {
        Some((m, x)) if !x.starts_with('-') => format!("{m}e+{x}"),
        _ => e,
    }
}

fn is_label(s: &str) -> bool {
    let n = s.len();
    (1..=40).contains(&n) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_address(s: &str) -> bool {
    let Some((a, b)) = s.split_once('@') else { return false };
    let ok = |p: &str| !p.is_empty() && !p.chars().any(|c| js_space(c) || c == '@');
    ok(a) && ok(b)
}

/// What the filters can't do on a server that lacks some of the Sieve extensions the script `require`s, in plain
/// sentences (one per thing, then what to do); None when the server has them all, or doesn't list its extensions.
pub fn unsupported(script: &str, server: &[String]) -> Option<String> {
    if server.is_empty() {
        return None;
    }
    let mut said: Vec<String> = Vec::new();
    for need in crate::parse::required(script) {
        if server.iter().any(|x| x.eq_ignore_ascii_case(&need)) {
            continue;
        }
        let sentence = match need.as_str() {
            "vacation" => "Your mail server doesn't support automatic replies in filters.".to_string(),
            "date" | "relational" => {
                "Your mail server doesn't support start and end dates for automatic replies.".to_string()
            }
            "fileinto" | "mailbox" => {
                "Your mail server doesn't support filters that move messages to folders.".to_string()
            }
            "imap4flags" => {
                "Your mail server doesn't support filters that mark messages as read, starred or labelled.".to_string()
            }
            "copy" => "Your mail server doesn't support filters that forward a copy or copy to a folder.".to_string(),
            "body" => "Your mail server's filters can't look at the message text.".to_string(),
            other => format!("Your mail server doesn't support the Sieve extension \"{other}\"."),
        };
        if !said.contains(&sentence) {
            said.push(sentence);
        }
    }
    if said.is_empty() {
        return None;
    }
    said.push("Change those settings and save again.".into());
    Some(said.join(" "))
}

pub fn build_script(cfg: &Config, own_addresses: &[String]) -> String {
    let mut need: Vec<&str> = Vec::new();
    let add = |need: &mut Vec<&str>, x: &'static str| {
        if !need.contains(&x) {
            need.push(x);
        }
    };
    let mut body: Vec<String> = Vec::new();

    let v = &cfg.vacation;
    if v.enabled && !js_trim(&v.body).is_empty() {
        add(&mut need, "vacation");
        let addrs = if own_addresses.is_empty() {
            String::new()
        } else {
            format!(" :addresses [{}]", own_addresses.iter().map(|a| q(a)).collect::<Vec<_>>().join(", "))
        };
        let subject =
            if js_trim(&v.subject).is_empty() { String::new() } else { format!(" :subject {}", q(&v.subject)) };
        let call = format!("vacation :days {}{subject}{addrs} {};", v.days, text_block(&v.body));
        if v.from.is_some() || v.to.is_some() {
            add(&mut need, "date");
            add(&mut need, "relational");
            let mut tests = Vec::new();
            if let Some(f) = v.from.as_deref().filter(|f| !f.is_empty()) {
                tests.push(format!("currentdate :value \"ge\" \"date\" {}", q(f)));
            }
            if let Some(t) = v.to.as_deref().filter(|t| !t.is_empty()) {
                tests.push(format!("currentdate :value \"le\" \"date\" {}", q(t)));
            }
            body.push(format!("if allof({}) {{\r\n{call}\r\n}}", tests.join(", ")));
        } else {
            body.push(call);
        }
    }

    for r in cfg.rules.iter().filter(|r| r.enabled) {
        let tests: Vec<String> = r
            .conditions
            .iter()
            .map(|c| {
                if c.field == "size" {
                    let (n, unit) = size_of(&c.value);
                    return format!("size :{} {}{unit}", if c.op == "under" { "under" } else { "over" }, js_int(n));
                }
                // the body: its text parts, decoded (RFC 5173)
                let (test, h) = if c.field == "body" {
                    if c.op == "exists" {
                        return "true".into();
                    }
                    add(&mut need, "body");
                    ("body :text", String::new())
                } else {
                    ("header", format!(" {}", q(if c.field == "header" { &c.header } else { &c.field })))
                };
                match c.op.as_str() {
                    "address-is" if ADDRESS_FIELDS.contains(&c.field.as_str()) => {
                        format!("address :is :all{h} {}", q(&c.value))
                    }
                    "exists" => format!("exists{h}"),
                    "not-contains" => format!("not {test} :contains{h} {}", q(&c.value)),
                    "is" | "address-is" => format!("{test} :is{h} {}", q(&c.value)),
                    "starts-with" => format!("{test} :matches{h} {}", q(&format!("{}*", lit(&c.value)))),
                    "ends-with" => format!("{test} :matches{h} {}", q(&format!("*{}", lit(&c.value)))),
                    // the person's own wildcards: * any text, ? one character
                    "matches" => format!("{test} :matches{h} {}", q(&c.value)),
                    _ => format!("{test} :contains{h} {}", q(&c.value)),
                }
            })
            .collect();
        let mut flags: Vec<String> = Vec::new();
        let (mut folder, mut discard, mut stop) = (String::new(), false, false);
        let mut extra: Vec<String> = Vec::new();
        let mut copies: Vec<String> = Vec::new();
        for a in &r.actions {
            match a.kind.as_str() {
                "read" => flags.push("\\Seen".into()),
                "star" => flags.push("\\Flagged".into()),
                "label" if is_label(&a.value) => flags.push(format!("$ncl_{}", a.value)),
                // the folder is kept by Brevduva's own path; Sieve wants its plain UTF-8 name, or `:create` makes a new one
                "move" if !a.value.is_empty() => folder = brevduva_mail::mailbox::plain_name(&a.value),
                "discard" => discard = true,
                "forward" if is_address(&a.value) => {
                    add(&mut need, "copy");
                    extra.push(format!("redirect :copy {};", q(&a.value)));
                }
                "copy" if !a.value.is_empty() => {
                    add(&mut need, "copy");
                    add(&mut need, "fileinto");
                    add(&mut need, "mailbox");
                    copies.push(brevduva_mail::mailbox::plain_name(&a.value));
                }
                "stop" => stop = true,
                _ => {}
            }
        }
        let mut acts: Vec<String> = Vec::new();
        let fl = if flags.is_empty() {
            String::new()
        } else {
            format!(" :flags [{}]", flags.iter().map(|f| q(f)).collect::<Vec<_>>().join(", "))
        };
        if !flags.is_empty() {
            add(&mut need, "imap4flags");
        }
        if discard {
            acts.push("discard;".into());
            acts.push("stop;".into());
        } else {
            if !folder.is_empty() {
                add(&mut need, "fileinto");
                add(&mut need, "mailbox");
                acts.push(format!("fileinto :create{fl} {};", q(&folder)));
            } else if !flags.is_empty() {
                acts.push(format!("keep{fl};"));
            }
            // a copy into each folder, marked as the message is
            for c in &copies {
                acts.push(format!("fileinto :copy :create{fl} {};", q(c)));
            }
            acts.extend(extra);
            // a message that was filed doesn't go on to later rules
            if stop || !folder.is_empty() {
                acts.push("stop;".into());
            }
        }
        let cond = if tests.len() == 1 {
            tests[0].clone()
        } else {
            format!("{}({})", if r.matching == "all" { "allof" } else { "anyof" }, tests.join(", "))
        };
        let name = r.name.replace(['\r', '\n'], " ");
        body.push(format!(
            "# {}\r\nif {cond} {{\r\n  {}\r\n}}",
            if name.is_empty() { "Rule" } else { &name },
            acts.join("\r\n  ")
        ));
    }

    need.sort_unstable();
    let embedded =
        base64::engine::general_purpose::STANDARD.encode(serde_json::to_string(cfg).expect("settings serialise"));
    let mut parts = vec![
        "# Managed by Mail. Change these rules in the app; edits made here are overwritten.".to_string(),
        format!("# ncmail:config:{embedded}"),
    ];
    if !need.is_empty() {
        parts.push(format!("require [{}];", need.iter().map(|n| q(n)).collect::<Vec<_>>().join(", ")));
    }
    parts.extend(body);
    parts.join("\r\n") + "\r\n"
}

/// The settings stored in a script written earlier (here or by NCMail): from the comment that carries them, or when
/// that is gone, read from the script's own rules ([`crate::parse::parse_script`]).
pub fn read_config(script: Option<&str>) -> Option<Config> {
    let script = script?;
    stored_config(script).or_else(|| crate::parse::parse_script(script))
}

fn stored_config(script: &str) -> Option<Config> {
    let b64 = script.split('\n').find_map(|l| {
        let rest = l.strip_prefix("# ncmail:config:")?;
        let run: String =
            rest.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')).collect();
        (!run.is_empty()).then_some(run)
    })?;
    let lenient = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    let clean: String = b64.split('=').next().unwrap_or_default().to_string();
    let bytes = lenient.decode(clean.as_bytes()).ok()?;
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&bytes)).ok()?;
    parse_config(&v).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_the_server_lacks_are_said_plainly() {
        let ext = |l: &str| l.split_whitespace().map(str::to_string).collect::<Vec<_>>();
        let script = "# Managed by Mail.\r\n# ncmail:config:e30=\r\nrequire [\"copy\", \"date\", \"fileinto\", \"imap4flags\", \"mailbox\", \"relational\", \"vacation\"];\r\nvacation \"x\";\r\n";
        assert_eq!(
            crate::parse::required(script),
            ["copy", "date", "fileinto", "imap4flags", "mailbox", "relational", "vacation"]
        );
        // all there, or the server didn't list them: nothing said (the server checks the script itself)
        assert_eq!(unsupported(script, &ext("copy date fileinto imap4flags mailbox relational vacation body")), None);
        assert_eq!(unsupported(script, &[]), None);
        // one sentence per thing, in the script's order, each once
        assert_eq!(
            unsupported(script, &ext("fileinto imap4flags copy date vacation")).as_deref(),
            Some(
                "Your mail server doesn't support filters that move messages to folders. Your mail server doesn't support start and end dates for automatic replies. Change those settings and save again."
            )
        );
        assert_eq!(
            unsupported("require \"body\";\r\nif body :text :contains \"x\" { keep; }\r\n", &ext("fileinto"))
                .as_deref(),
            Some("Your mail server's filters can't look at the message text. Change those settings and save again.")
        );
        assert_eq!(
            unsupported("require [\"Foo\"];", &ext("fileinto")).as_deref(),
            Some("Your mail server doesn't support the Sieve extension \"foo\". Change those settings and save again.")
        );
        // the server's list is read without regard to case
        assert_eq!(unsupported("require \"copy\";", &ext("COPY")), None);
        // only require commands count, also when there are several
        let two = "require \"vacation\"; # \"copy\"\r\nif header :is \"x\" \"require\" { keep; }\r\nrequire [\"imap4flags\"];";
        assert_eq!(crate::parse::required(two), ["vacation", "imap4flags"]);
        // what the app builds is checked from its own require line
        let cfg =
            parse_config(&serde_json::json!({ "vacation": { "enabled": true, "body": "Away" }, "rules": [] })).unwrap();
        let built = build_script(&cfg, &[]);
        assert_eq!(
            unsupported(&built, &ext("fileinto")).as_deref(),
            Some(
                "Your mail server doesn't support automatic replies in filters. Change those settings and save again."
            )
        );
    }
    use serde_json::json;

    #[test]
    fn builds_and_reads_back() {
        let cfg = parse_config(&json!({
            "vacation": { "enabled": true, "subject": "Borta", "body": "Hej\n.punkt", "days": 3, "from": "2027-01-01" },
            "rules": [{ "id": "r1", "name": "Nyheter", "conditions": [{ "field": "from", "op": "starts-with", "value": "news*" }, { "field": "size", "op": "over", "value": "5" }],
                        "actions": [{ "type": "move", "value": "Nyheter" }, { "type": "read" }] }]
        }))
        .unwrap();
        let s = build_script(&cfg, &["me@x.test".into()]);
        assert!(
            s.contains("require [\"date\", \"fileinto\", \"imap4flags\", \"mailbox\", \"relational\", \"vacation\"];"),
            "{s}"
        );
        assert!(s.contains("header :matches \"from\" \"news\\\\**\""), "{s}");
        assert!(s.contains("text:\r\nHej\r\n..punkt\r\n.\r\n"), "{s}");
        assert!(s.contains("fileinto :create :flags [\"\\\\Seen\"] \"Nyheter\";\r\n  stop;"), "{s}");
        assert_eq!(read_config(Some(&s)), Some(cfg));
        assert!(
            parse_config(&json!({ "rules": [{ "id": "x", "conditions": [], "actions": [{ "type": "read" }] }] }))
                .is_err()
        );
        assert_eq!(js_int(1e22), "1e+22");
        assert_eq!(js_int(12345678901234567890.0), "12345678901234567000");
    }

    /// A folder the server listed in raw UTF-8 (or with a bare "&") is kept with private marks; the script names it
    /// the way the server does, not as a new folder with those marks in it.
    #[test]
    fn move_names_the_folder_without_private_marks() {
        let cfg = parse_config(&json!({
            "rules": [{ "id": "r1", "name": "Bills", "conditions": [{ "field": "subject", "op": "contains", "value": "faktura" }],
                        "actions": [{ "type": "move", "value": "R\u{E000}\u{e4}kningar" }] },
                      { "id": "r2", "name": "Cartoons", "conditions": [{ "field": "subject", "op": "contains", "value": "tv" }],
                        "actions": [{ "type": "move", "value": "Tom \u{E000}& Jerry" }] }]
        }))
        .unwrap();
        let s = build_script(&cfg, &[]);
        assert!(s.contains("fileinto :create \"R\u{e4}kningar\";"), "{s}");
        assert!(s.contains("fileinto :create \"Tom & Jerry\";"), "{s}");
        assert!(!s.contains('\u{E000}'), "{s}");
        // the rule itself keeps the path, so the folder picker still finds it
        assert_eq!(read_config(Some(&s)), Some(cfg));
    }

    #[test]
    fn an_exact_address_matches_only_that_address() {
        let cfg = parse_config(&json!({
            "rules": [{ "id": "s1", "name": "Screener: bo@x.test", "conditions": [{ "field": "from", "op": "address-is", "value": "bo@x.test" }],
                        "actions": [{ "type": "move", "value": "Junk" }, { "type": "stop" }] },
                      { "id": "s2", "conditions": [{ "field": "subject", "op": "address-is", "value": "Hi" }], "actions": [{ "type": "read" }] }]
        }))
        .unwrap();
        let s = build_script(&cfg, &[]);
        assert!(
            s.contains("if address :is :all \"from\" \"bo@x.test\" {\r\n  fileinto :create \"Junk\";\r\n  stop;\r\n}"),
            "{s}"
        );
        assert!(!s.contains("header :contains \"from\""), "{s}");
        // only address fields hold an address: elsewhere it is the whole header
        assert!(s.contains("if header :is \"subject\" \"Hi\""), "{s}");
        // read back as written; scripts with the older ops stay readable
        assert_eq!(read_config(Some(&s)), Some(cfg));
        let old = parse_config(&json!({ "rules": [{ "id": "s1", "conditions": [{ "field": "from", "op": "contains", "value": "bo@x.test" }], "actions": [{ "type": "move", "value": "Junk" }] }] })).unwrap();
        assert_eq!(read_config(Some(&build_script(&old, &[]))), Some(old));
    }

    fn rule(conditions: Vec<Condition>, actions: Vec<Action>) -> Rule {
        Rule { id: "r1".into(), name: "Test".into(), enabled: true, matching: "all".into(), conditions, actions }
    }

    #[test]
    fn any_header_body_and_size() {
        let cfg = parse_config(&json!({ "rules": [{ "id": "r1", "name": "Mixed", "match": "any", "conditions": [
            { "field": "header", "header": "X-Spam-Flag", "op": "is", "value": "YES" },
            { "field": "header", "header": "X-Mailer", "op": "exists" },
            { "field": "subject", "op": "matches", "value": "[*] ?eport" },
            { "field": "body", "op": "contains", "value": "unsubscribe" },
            { "field": "body", "op": "not-contains", "value": "invoice" },
            { "field": "size", "op": "under", "value": "500K" },
            { "field": "size", "op": "over", "value": "10" }
        ], "actions": [{ "type": "star" }] }] }))
        .unwrap();
        assert_eq!(cfg.rules[0].conditions[1].value, "");
        let s = build_script(&cfg, &[]);
        assert!(s.contains("require [\"body\", \"imap4flags\"];"), "{s}");
        for want in [
            "header :is \"X-Spam-Flag\" \"YES\"",
            "exists \"X-Mailer\"",
            "header :matches \"subject\" \"[*] ?eport\"",
            "body :text :contains \"unsubscribe\"",
            "not body :text :contains \"invoice\"",
            "size :under 500K",
            "size :over 10M",
            "if anyof(",
            "keep :flags [\"\\\\Flagged\"];",
        ] {
            assert!(s.contains(want), "{want} in {s}");
        }
        assert_eq!(read_config(Some(&s)), Some(cfg));
    }

    #[test]
    fn refuses_bad_headers() {
        let bad = |h: &str| {
            parse_config(&json!({ "rules": [{ "id": "r", "conditions": [{ "field": "header", "header": h, "op": "contains", "value": "x" }], "actions": [{ "type": "read" }] }] })).is_err()
        };
        assert!(bad(""));
        assert!(bad("X-Bad: header"));
        assert!(bad("Spaced name"));
        assert!(!bad("X-Good"));
        // a header test needs its header; "exists" needs no text, the other tests do
        assert!(parse_config(&json!({ "rules": [{ "id": "r", "conditions": [{ "field": "header", "op": "exists" }], "actions": [{ "type": "read" }] }] })).is_err());
        assert!(parse_config(&json!({ "rules": [{ "id": "r", "conditions": [{ "field": "to", "op": "contains", "value": "" }], "actions": [{ "type": "read" }] }] })).is_err());
        assert!(parse_config(&json!({ "rules": [{ "id": "r", "conditions": [{ "field": "list-id", "op": "exists" }], "actions": [{ "type": "read" }] }] })).is_ok());
        // no body test, no body extension
        let plain = Config {
            rules: vec![rule(
                vec![Condition::new("from", "contains", "a")],
                vec![Action { kind: "read".into(), value: String::new() }],
            )],
            ..Default::default()
        };
        assert!(!build_script(&plain, &[]).contains("\"body\""));
    }

    #[test]
    fn reads_rules_back_without_the_settings_comment() {
        let cfg = Config {
            vacation: Vacation {
                enabled: true,
                subject: "Away \"now\"".into(),
                body: "Back soon.\n.\n..dots".into(),
                days: 3,
                from: Some("2027-01-01".into()),
                to: Some("2027-01-09".into()),
            },
            rules: vec![
                Rule {
                    id: "rule-1".into(),
                    name: "Lists".into(),
                    enabled: true,
                    matching: "any".into(),
                    conditions: vec![
                        Condition::new("list-id", "exists", ""),
                        Condition {
                            field: "header".into(),
                            header: "X-Priority".into(),
                            op: "starts-with".into(),
                            value: "1*".into(),
                        },
                        Condition::new("from", "ends-with", "@news.example"),
                        Condition::new("subject", "matches", "*[ad]*"),
                        Condition::new("cc", "not-contains", "me"),
                        Condition::new("body", "is", "x"),
                        Condition::new("body", "exists", ""),
                        Condition::new("size", "over", "2"),
                        Condition::new("size", "under", "20K"),
                    ],
                    actions: vec![
                        Action { kind: "move".into(), value: "Lists/Rust".into() },
                        Action { kind: "read".into(), value: String::new() },
                        Action { kind: "label".into(), value: "work".into() },
                        Action { kind: "copy".into(), value: "Archive/2026".into() },
                        Action { kind: "forward".into(), value: "me@example.org".into() },
                    ],
                },
                rule(
                    vec![Condition::new("to", "is", "a@b.c")],
                    vec![
                        Action { kind: "star".into(), value: String::new() },
                        Action { kind: "stop".into(), value: String::new() },
                    ],
                ),
                Rule {
                    id: "rule-3".into(),
                    name: String::new(),
                    ..rule(
                        vec![Condition::new("subject", "contains", "spam")],
                        vec![Action { kind: "discard".into(), value: String::new() }],
                    )
                },
            ],
        };
        let full = build_script(&cfg, &["me@x.test".into()]);
        let bare: String =
            full.split("\r\n").filter(|l| !l.starts_with("# ncmail:config:")).collect::<Vec<_>>().join("\r\n");
        // the Screener's exact address reads back too
        let screened = parse_config(&json!({ "rules": [{ "id": "rule-1", "name": "Screener", "conditions": [{ "field": "from", "op": "address-is", "value": "bo@x.test" }], "actions": [{ "type": "move", "value": "Junk" }, { "type": "stop" }] }] })).unwrap();
        let bare_screened: String = build_script(&screened, &[])
            .split("\r\n")
            .filter(|l| !l.starts_with("# ncmail:config:"))
            .collect::<Vec<_>>()
            .join("\r\n");
        assert_eq!(
            crate::parse::parse_script(&bare_screened).unwrap().rules[0].conditions,
            screened.rules[0].conditions
        );
        let mut want = cfg.clone();
        want.rules[1].id = "rule-2".into();
        assert_eq!(crate::parse::parse_script(&bare), Some(want.clone()));
        assert_eq!(read_config(Some(&bare)), Some(want));
        // switched-off rules aren't in the script
        let mut off = cfg.clone();
        off.rules[0].enabled = false;
        let bare = build_script(&off, &[]).replace("# ncmail:config:", "# was:");
        assert_eq!(crate::parse::parse_script(&bare).unwrap().rules.len(), 2);
        // a script the app didn't write is not taken for its rules
        assert_eq!(
            read_config(Some("require \"reject\";\r\nif header :contains \"from\" \"x\" { reject \"no\"; }\r\n")),
            None
        );
        assert_eq!(read_config(Some("if true { keep; } else { discard; }")), None);
        assert_eq!(read_config(Some("if header :contains \"from\" \"x\" { fileinto \"A\"; ")), None);
        assert_eq!(read_config(Some("")), Some(Config::default()));
    }
}
