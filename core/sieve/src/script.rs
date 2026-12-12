//! Filter rules and the out-of-office reply as data, and the Sieve script made from them (NCMail's sieve/script.ts).
//! The data travels inside the script as a comment, so the server holds the only copy. The script's name and marker
//! stay NCMail's ("ncmail", "# ncmail:config:"), so filters saved by NCMail are read here and the other way round.

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The longest value an action may hold (a folder path for "move", an address for "forward").
pub const MAX_ACTION_VALUE: usize = 200;
pub const SCRIPT_NAME: &str = "ncmail";

const FIELDS: [&str; 6] = ["from", "to", "cc", "subject", "list-id", "size"];
/// "address-is": the address in the field is exactly the value (any case), not the whole header: `from` "bo@x.test"
/// doesn't match jumbo@x.test or "bo@x.test.evil".
const OPS: [&str; 7] = ["contains", "is", "not-contains", "starts-with", "ends-with", "over", "address-is"];
/// The fields that hold addresses, for "address-is" (on another field it is "is").
const ADDRESS_FIELDS: [&str; 3] = ["from", "to", "cc"];
const ACTIONS: [&str; 7] = ["move", "read", "star", "label", "discard", "forward", "stop"];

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub field: String,
    pub op: String,
    pub value: String,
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
    fn string(&mut self, o: &Map<String, Value>, path: &[String], k: &str, default: Option<&str>, min: usize, max: usize) -> String {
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
    fn choice(&mut self, o: &Map<String, Value>, path: &[String], k: &str, default: Option<&str>, options: &[&str]) -> String {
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
    fn array<'a>(&mut self, o: &'a Map<String, Value>, path: &[String], k: &str, default: bool, min: usize, max: usize) -> Option<&'a Vec<Value>> {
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
    format!("Invalid option: expected one of {}", options.iter().map(|o| format!("\"{o}\"")).collect::<Vec<_>>().join("|"))
}

fn is_day(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10 && b[4] == b'-' && b[7] == b'-' && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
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
                Some(v) => c.issue(&Check::at(&p, "days"), format!("Invalid input: expected number, received {}", js_type(v))),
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
                    Some(Value::String(_)) => c.issue(&Check::at(&p, k), "Invalid string: must match pattern /^\\d{4}-\\d{2}-\\d{2}$/"),
                    Some(v) => c.issue(&Check::at(&p, k), format!("Invalid input: expected string, received {}", js_type(v))),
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
                    let value = c.string(co, &cp, "value", None, 1, 200);
                    r.conditions.push(Condition { field, op, value });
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
    let lines: Vec<String> = crlf.split("\r\n").map(|l| if l.starts_with('.') { format!(".{l}") } else { l.to_string() }).collect();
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
        let addrs = if own_addresses.is_empty() { String::new() } else { format!(" :addresses [{}]", own_addresses.iter().map(|a| q(a)).collect::<Vec<_>>().join(", ")) };
        let subject = if js_trim(&v.subject).is_empty() { String::new() } else { format!(" :subject {}", q(&v.subject)) };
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
                    let mb = parse_int(&c.value).filter(|n| *n != 0.0).unwrap_or(1.0).max(1.0);
                    return format!("size :over {}M", js_int(mb));
                }
                let h = q(&c.field);
                match c.op.as_str() {
                    "address-is" if ADDRESS_FIELDS.contains(&c.field.as_str()) => format!("address :is :all {h} {}", q(&c.value)),
                    "is" | "address-is" => format!("header :is {h} {}", q(&c.value)),
                    "not-contains" => format!("not header :contains {h} {}", q(&c.value)),
                    "starts-with" => format!("header :matches {h} {}", q(&format!("{}*", lit(&c.value)))),
                    "ends-with" => format!("header :matches {h} {}", q(&format!("*{}", lit(&c.value)))),
                    _ => format!("header :contains {h} {}", q(&c.value)),
                }
            })
            .collect();
        let mut flags: Vec<String> = Vec::new();
        let (mut folder, mut discard, mut stop) = (String::new(), false, false);
        let mut extra: Vec<String> = Vec::new();
        for a in &r.actions {
            match a.kind.as_str() {
                "read" => flags.push("\\Seen".into()),
                "star" => flags.push("\\Flagged".into()),
                "label" if is_label(&a.value) => flags.push(format!("$ncl_{}", a.value)),
                "move" if !a.value.is_empty() => folder = a.value.clone(),
                "discard" => discard = true,
                "forward" if is_address(&a.value) => {
                    add(&mut need, "copy");
                    extra.push(format!("redirect :copy {};", q(&a.value)));
                }
                "stop" => stop = true,
                _ => {}
            }
        }
        let mut acts: Vec<String> = Vec::new();
        let fl = if flags.is_empty() { String::new() } else { format!(" :flags [{}]", flags.iter().map(|f| q(f)).collect::<Vec<_>>().join(", ")) };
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
            acts.extend(extra);
            // a message that was filed doesn't go on to later rules
            if stop || !folder.is_empty() {
                acts.push("stop;".into());
            }
        }
        let cond = if tests.len() == 1 { tests[0].clone() } else { format!("{}({})", if r.matching == "all" { "allof" } else { "anyof" }, tests.join(", ")) };
        let name = r.name.replace(['\r', '\n'], " ");
        body.push(format!("# {}\r\nif {cond} {{\r\n  {}\r\n}}", if name.is_empty() { "Rule" } else { &name }, acts.join("\r\n  ")));
    }

    need.sort_unstable();
    let embedded = base64::engine::general_purpose::STANDARD.encode(serde_json::to_string(cfg).expect("settings serialise"));
    let mut parts = vec!["# Managed by Mail. Change these rules in the app; edits made here are overwritten.".to_string(), format!("# ncmail:config:{embedded}")];
    if !need.is_empty() {
        parts.push(format!("require [{}];", need.iter().map(|n| q(n)).collect::<Vec<_>>().join(", ")));
    }
    parts.extend(body);
    parts.join("\r\n") + "\r\n"
}

/// The settings stored in a script written earlier (here or by NCMail).
pub fn read_config(script: Option<&str>) -> Option<Config> {
    let script = script?;
    let b64 = script.split('\n').find_map(|l| {
        let rest = l.strip_prefix("# ncmail:config:")?;
        let run: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')).collect();
        (!run.is_empty()).then_some(run)
    })?;
    let lenient = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true).with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    let clean: String = b64.split('=').next().unwrap_or_default().to_string();
    let bytes = lenient.decode(clean.as_bytes()).ok()?;
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&bytes)).ok()?;
    parse_config(&v).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert!(s.contains("require [\"date\", \"fileinto\", \"imap4flags\", \"mailbox\", \"relational\", \"vacation\"];"), "{s}");
        assert!(s.contains("header :matches \"from\" \"news\\\\**\""), "{s}");
        assert!(s.contains("text:\r\nHej\r\n..punkt\r\n.\r\n"), "{s}");
        assert!(s.contains("fileinto :create :flags [\"\\\\Seen\"] \"Nyheter\";\r\n  stop;"), "{s}");
        assert_eq!(read_config(Some(&s)), Some(cfg));
        assert!(parse_config(&json!({ "rules": [{ "id": "x", "conditions": [], "actions": [{ "type": "read" }] }] })).is_err());
        assert_eq!(js_int(1e22), "1e+22");
        assert_eq!(js_int(12345678901234567890.0), "12345678901234567000");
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
        assert!(s.contains("if address :is :all \"from\" \"bo@x.test\" {\r\n  fileinto :create \"Junk\";\r\n  stop;\r\n}"), "{s}");
        assert!(!s.contains("header :contains \"from\""), "{s}");
        // only address fields hold an address: elsewhere it is the whole header
        assert!(s.contains("if header :is \"subject\" \"Hi\""), "{s}");
        // read back as written; scripts with the older ops stay readable
        assert_eq!(read_config(Some(&s)), Some(cfg));
        let old = parse_config(&json!({ "rules": [{ "id": "s1", "conditions": [{ "field": "from", "op": "contains", "value": "bo@x.test" }], "actions": [{ "type": "move", "value": "Junk" }] }] })).unwrap();
        assert_eq!(read_config(Some(&build_script(&old, &[]))), Some(old));
    }
}
