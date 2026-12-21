//! Reading the filter rules back out of a Sieve script the app wrote ([`crate::script::build_script`]), for when the
//! settings comment it carries is missing or can't be read.
//!
//! Only what the app writes is understood: anything else (a script written by hand or by another program) gives None,
//! so it is never mistaken for the app's rules and overwritten with less than it holds. Rules that were switched off
//! are not in a script, so they can't come back this way.

use crate::script::{Action, Condition, Config, Rule, Vacation};

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Tag(String),
    Str(String),
    Num(u64, char),
    Comment(String),
    Punct(char),
}

fn tokens(s: &str) -> Option<Vec<Tok>> {
    let b: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            ' ' | '\t' | '\r' | '\n' => i += 1,
            '#' => {
                let start = i + 1;
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
                out.push(Tok::Comment(b[start..i].iter().collect::<String>().trim_end_matches('\r').to_string()));
            }
            '/' if b.get(i + 1) == Some(&'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                    i += 1;
                }
                if i + 1 >= b.len() {
                    return None;
                }
                i += 2;
            }
            '"' => {
                let mut v = String::new();
                i += 1;
                loop {
                    match b.get(i)? {
                        '"' => break,
                        '\\' => {
                            v.push(*b.get(i + 1)?);
                            i += 2;
                        }
                        ch => {
                            v.push(*ch);
                            i += 1;
                        }
                    }
                }
                i += 1;
                out.push(Tok::Str(v));
            }
            '[' | ']' | '(' | ')' | '{' | '}' | ',' | ';' => {
                out.push(Tok::Punct(c));
                i += 1;
            }
            ':' => {
                let start = i + 1;
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == '_') {
                    i += 1;
                }
                if i == start {
                    return None;
                }
                out.push(Tok::Tag(b[start..i].iter().collect::<String>().to_ascii_lowercase()));
            }
            d if d.is_ascii_digit() => {
                let start = i;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                let n: u64 = b[start..i].iter().collect::<String>().parse().ok()?;
                let unit = match b.get(i).map(|c| c.to_ascii_uppercase()) {
                    Some(u @ ('K' | 'M' | 'G')) => {
                        i += 1;
                        u
                    }
                    _ => ' ',
                };
                out.push(Tok::Num(n, unit));
            }
            a if a.is_ascii_alphabetic() || a == '_' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == '_') {
                    i += 1;
                }
                let word: String = b[start..i].iter().collect::<String>().to_ascii_lowercase();
                if word == "text" && b.get(i) == Some(&':') {
                    // a multi-line string: up to a line holding only ".", with dot-stuffing undone
                    i += 1;
                    while i < b.len() && b[i] != '\n' {
                        i += 1;
                    }
                    i += 1;
                    let mut lines = Vec::new();
                    loop {
                        if i >= b.len() {
                            return None;
                        }
                        let start = i;
                        while i < b.len() && b[i] != '\n' {
                            i += 1;
                        }
                        let line: String = b[start..i].iter().collect::<String>().trim_end_matches('\r').to_string();
                        i += 1;
                        if line == "." {
                            break;
                        }
                        lines.push(
                            line.strip_prefix('.')
                                .filter(|_| line.starts_with(".."))
                                .map(str::to_string)
                                .unwrap_or(line),
                        );
                    }
                    out.push(Tok::Str(lines.join("\n")));
                } else {
                    out.push(Tok::Ident(word));
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The extensions a script's `require` commands ask for (lowercase), in order; empty when it can't be read.
pub fn required(script: &str) -> Vec<String> {
    let toks = tokens(script).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    let mut at_start = true;
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            Tok::Comment(_) => {}
            Tok::Ident(w) if at_start && w == "require" => {
                i += 1;
                while i < toks.len() && toks[i] != Tok::Punct(';') {
                    if let Tok::Str(x) = &toks[i] {
                        let x = x.to_ascii_lowercase();
                        if !out.contains(&x) {
                            out.push(x);
                        }
                    }
                    i += 1;
                }
                at_start = true;
            }
            Tok::Punct(';' | '{' | '}') => at_start = true,
            _ => at_start = false,
        }
        i += 1;
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
enum Arg {
    Tag(String),
    Str(String),
    List(Vec<String>),
    Num(u64, char),
}

#[derive(Debug, Clone)]
struct Test {
    name: String,
    args: Vec<Arg>,
    tests: Vec<Test>,
}

#[derive(Debug, Clone)]
struct Command {
    /// The comment line just before it.
    note: Option<String>,
    name: String,
    args: Vec<Arg>,
    test: Option<Test>,
    block: Option<Vec<Command>>,
}

/// How deeply tests and blocks may sit inside each other (`anyof(anyof(...))`, `if ... { if ... { ... } }`). Each
/// level makes the parser call itself once more, and every call uses some stack: without a limit, a script of a few
/// tens of KB nested over and over (which the Sieve server could send) used up the whole stack and crashed the app.
/// The app's own scripts nest 3 or 4 levels deep, so 32 leaves plenty of room; anything deeper gives None.
const MAX_NESTING: usize = 32;

struct Parser {
    toks: Vec<Tok>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.at).cloned();
        self.at += 1;
        t
    }
    fn punct(&mut self, c: char) -> Option<()> {
        (self.next()? == Tok::Punct(c)).then_some(())
    }
    fn args(&mut self) -> Option<Vec<Arg>> {
        let mut out = Vec::new();
        loop {
            match self.peek() {
                Some(Tok::Tag(t)) => out.push(Arg::Tag(t.clone())),
                Some(Tok::Str(s)) => out.push(Arg::Str(s.clone())),
                Some(Tok::Num(n, u)) => out.push(Arg::Num(*n, *u)),
                Some(Tok::Punct('[')) => {
                    self.at += 1;
                    let mut list = Vec::new();
                    loop {
                        match self.next()? {
                            Tok::Str(s) => list.push(s),
                            _ => return None,
                        }
                        match self.next()? {
                            Tok::Punct(',') => continue,
                            Tok::Punct(']') => break,
                            _ => return None,
                        }
                    }
                    out.push(Arg::List(list));
                    continue;
                }
                _ => return Some(out),
            }
            self.at += 1;
        }
    }
    /// A test, `depth` levels inside other tests and blocks.
    fn test(&mut self, depth: usize) -> Option<Test> {
        if depth > MAX_NESTING {
            return None;
        }
        let Tok::Ident(name) = self.next()? else { return None };
        let args = self.args()?;
        let mut tests = Vec::new();
        if self.peek() == Some(&Tok::Punct('(')) {
            self.at += 1;
            loop {
                tests.push(self.test(depth + 1)?);
                match self.next()? {
                    Tok::Punct(',') => continue,
                    Tok::Punct(')') => break,
                    _ => return None,
                }
            }
        } else if matches!(self.peek(), Some(Tok::Ident(_))) {
            tests.push(self.test(depth + 1)?);
        }
        Some(Test { name, args, tests })
    }
    /// Commands up to the end (`top`) or to the `}` that closes a block `depth` levels down.
    fn commands(&mut self, top: bool, depth: usize) -> Option<Vec<Command>> {
        if depth > MAX_NESTING {
            return None;
        }
        let mut out = Vec::new();
        let mut note = None;
        loop {
            match self.peek() {
                None if top => return Some(out),
                None => return None,
                Some(Tok::Punct('}')) if !top => {
                    self.at += 1;
                    return Some(out);
                }
                Some(Tok::Comment(c)) => {
                    note = Some(c.trim().to_string());
                    self.at += 1;
                }
                Some(Tok::Ident(_)) => {
                    let Some(Tok::Ident(name)) = self.next() else { return None };
                    let args = self.args()?;
                    let (test, block) = if matches!(name.as_str(), "if" | "elsif") {
                        let t = self.test(depth + 1)?;
                        self.punct('{')?;
                        (Some(t), Some(self.commands(false, depth + 1)?))
                    } else if name == "else" {
                        return None;
                    } else {
                        self.punct(';')?;
                        (None, None)
                    };
                    out.push(Command { note: note.take(), name, args, test, block });
                }
                _ => return None,
            }
        }
    }
}

fn tag(args: &[Arg], t: &str) -> bool {
    args.iter().any(|a| matches!(a, Arg::Tag(x) if x == t))
}

/// The value after a tag (":days 7", ":subject \"x\"").
fn after_tag<'a>(args: &'a [Arg], t: &str) -> Option<&'a Arg> {
    let i = args.iter().position(|a| matches!(a, Arg::Tag(x) if x == t))?;
    args.get(i + 1)
}

/// The strings of a test or command that aren't a tag's value, in order.
fn strings(args: &[Arg], valued: &[&str]) -> Vec<Arg> {
    let mut out = Vec::new();
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
            continue;
        }
        match a {
            Arg::Tag(t) if valued.contains(&t.as_str()) => skip = true,
            Arg::Tag(_) => {}
            other => out.push(other.clone()),
        }
    }
    out
}

fn one(a: &Arg) -> Option<String> {
    match a {
        Arg::Str(s) => Some(s.clone()),
        Arg::List(l) if l.len() == 1 => Some(l[0].clone()),
        _ => None,
    }
}

/// `x` when `pattern` is the literal text `x` (with `*` `?` `\` escaped) and nothing else.
fn unlit(pattern: &str) -> Option<String> {
    let mut out = String::new();
    let mut it = pattern.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => out.push(it.next()?),
            '*' | '?' => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

const KNOWN: [&str; 5] = ["from", "to", "cc", "subject", "list-id"];

fn condition(t: &Test) -> Option<Condition> {
    if t.name == "not" {
        let inner = condition(t.tests.first()?)?;
        if t.tests.len() != 1 || inner.op != "contains" || inner.field == "size" {
            return None;
        }
        return Some(Condition { op: "not-contains".into(), ..inner });
    }
    if t.name == "size" {
        let op = if tag(&t.args, "under") {
            "under"
        } else if tag(&t.args, "over") {
            "over"
        } else {
            return None;
        };
        let Some(Arg::Num(n, u)) = t.args.iter().find(|a| matches!(a, Arg::Num(..))) else { return None };
        let value = if *u == 'K' || *u == 'G' { format!("{n}{u}") } else { n.to_string() };
        return Some(Condition::new("size", op, &value));
    }
    let field = |h: &str| -> Condition {
        let l = h.to_ascii_lowercase();
        if KNOWN.contains(&l.as_str()) {
            Condition::new(&l, "", "")
        } else {
            Condition { field: "header".into(), header: h.to_string(), ..Default::default() }
        }
    };
    // the message text is present: written as `true` (script.rs), the one test that is
    if t.name == "true" && t.args.is_empty() && t.tests.is_empty() {
        return Some(Condition::new("body", "exists", ""));
    }
    if t.name == "exists" {
        let h = one(t.args.first()?)?;
        return Some(Condition { op: "exists".into(), ..field(&h) });
    }
    let (mut c, rest) = match t.name.as_str() {
        "header" => {
            let s = strings(&t.args, &["comparator"]);
            let [h, v] = s.as_slice() else { return None };
            (field(&one(h)?), one(v)?)
        }
        // the Screener's exact address (script.rs "address-is"): `address :is :all "from" "bo@x.test"`
        "address" if tag(&t.args, "is") && tag(&t.args, "all") => {
            let s = strings(&t.args, &["comparator"]);
            let [h, v] = s.as_slice() else { return None };
            return Some(Condition { op: "address-is".into(), value: one(v)?, ..field(&one(h)?) });
        }
        "body" => {
            let s = strings(&t.args, &["comparator", "content"]);
            let [v] = s.as_slice() else { return None };
            (Condition::new("body", "", ""), one(v)?)
        }
        _ => return None,
    };
    let op = if tag(&t.args, "is") {
        ("is", rest)
    } else if tag(&t.args, "matches") {
        if let Some(v) = rest.strip_suffix('*').and_then(unlit) {
            ("starts-with", v)
        } else if let Some(v) = rest.strip_prefix('*').and_then(unlit) {
            ("ends-with", v)
        } else {
            ("matches", rest)
        }
    } else {
        ("contains", rest)
    };
    c.op = op.0.into();
    c.value = op.1;
    Some(c)
}

fn rule(n: usize, note: Option<&str>, test: &Test, block: &[Command]) -> Option<Rule> {
    let (matching, tests) = match test.name.as_str() {
        "allof" => ("all", test.tests.clone()),
        "anyof" => ("any", test.tests.clone()),
        _ => ("all", vec![test.clone()]),
    };
    let conditions = tests.iter().map(condition).collect::<Option<Vec<_>>>()?;
    let mut actions = Vec::new();
    let flags = |args: &[Arg], actions: &mut Vec<Action>| -> Option<()> {
        let Some(Arg::List(fl)) = after_tag(args, "flags") else { return Some(()) };
        for f in fl {
            let a = match f.as_str() {
                "\\Seen" => Action { kind: "read".into(), value: String::new() },
                "\\Flagged" => Action { kind: "star".into(), value: String::new() },
                l => Action { kind: "label".into(), value: l.strip_prefix("$ncl_")?.to_string() },
            };
            actions.push(a);
        }
        Some(())
    };
    let (mut moved, mut discarded) = (false, false);
    for c in block {
        match c.name.as_str() {
            "fileinto" => {
                let s = strings(&c.args, &["flags"]);
                let [f] = s.as_slice() else { return None };
                // ":copy": into the folder as well (the flags are the message's own, read from the keep or the move)
                if c.args.iter().any(|a| matches!(a, Arg::Tag(t) if t == "copy")) {
                    actions.push(Action { kind: "copy".into(), value: one(f)? });
                    continue;
                }
                actions.push(Action { kind: "move".into(), value: one(f)? });
                flags(&c.args, &mut actions)?;
                moved = true;
            }
            "keep" => flags(&c.args, &mut actions)?,
            "discard" => {
                actions.push(Action { kind: "discard".into(), value: String::new() });
                discarded = true;
            }
            "redirect" => {
                let s = strings(&c.args, &[]);
                let [a] = s.as_slice() else { return None };
                actions.push(Action { kind: "forward".into(), value: one(a)? });
            }
            // filing and deleting stop by themselves
            "stop" if !moved && !discarded => actions.push(Action { kind: "stop".into(), value: String::new() }),
            "stop" => {}
            _ => return None,
        }
    }
    let name = note.filter(|n| *n != "Rule").unwrap_or_default().to_string();
    Some(Rule { id: format!("rule-{n}"), name, enabled: true, matching: matching.into(), conditions, actions })
}

fn vacation(c: &Command, v: &mut Vacation) -> Option<()> {
    v.enabled = true;
    if let Some(Arg::Num(d, _)) = after_tag(&c.args, "days") {
        v.days = i64::try_from(*d).ok()?;
    }
    if let Some(s) = after_tag(&c.args, "subject") {
        v.subject = one(s)?;
    }
    let s = strings(&c.args, &["days", "subject", "addresses", "from", "handle", "seconds"]);
    let [body] = s.as_slice() else { return None };
    v.body = one(body)?;
    Some(())
}

/// The settings a script written by the app holds, read from its rules (switched-on rules and the out-of-office
/// reply). None for anything the app doesn't write.
pub fn parse_script(text: &str) -> Option<Config> {
    let mut p = Parser { toks: tokens(text)?, at: 0 };
    let commands = p.commands(true, 0)?;
    let mut cfg = Config::default();
    let mut n = 0;
    for c in &commands {
        match (c.name.as_str(), &c.test, &c.block) {
            ("require", _, _) => {}
            ("vacation", _, _) => vacation(c, &mut cfg.vacation)?,
            ("if", Some(t), Some(block))
                if block.len() == 1
                    && block[0].name == "vacation"
                    && t.name == "allof"
                    && t.tests.iter().all(|x| x.name == "currentdate") =>
            {
                vacation(&block[0], &mut cfg.vacation)?;
                for d in &t.tests {
                    let s = strings(&d.args, &["zone", "comparator", "value"]);
                    let [_, day] = s.as_slice() else { return None };
                    match after_tag(&d.args, "value").and_then(one).as_deref() {
                        Some("ge") => cfg.vacation.from = Some(one(day)?),
                        Some("le") => cfg.vacation.to = Some(one(day)?),
                        _ => return None,
                    }
                }
            }
            ("if", Some(t), Some(block)) => {
                n += 1;
                cfg.rules.push(rule(n, c.note.as_deref(), t, block)?);
            }
            _ => return None,
        }
    }
    Some(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scripts nested 100,000 levels deep give None instead of using up the stack. Run on
    /// a thread with a normal 2 MB stack: without the nesting limit the whole test program aborts with a stack overflow.
    #[test]
    fn deep_nesting_is_refused() {
        let n = 100_000;
        let scripts = [
            // tests inside tests
            format!("if {}true{} {{ stop; }}", "anyof(".repeat(n), ")".repeat(n)),
            // a test followed by a test followed by a test ...
            format!("if {}true {{ stop; }}", "a ".repeat(n)),
            // blocks inside blocks
            format!("{}stop;{}", "if true { ".repeat(n), " }".repeat(n)),
        ];
        let results = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || scripts.iter().map(|s| parse_script(s).is_none()).collect::<Vec<_>>())
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(results, [true, true, true]);
    }
}
