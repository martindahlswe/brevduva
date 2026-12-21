//! Filters in plain words (smart features): "Put invoices from the power company in Bills and mark them read" becomes
//! a rule of the filter editor's own kind: When (a few tests of From, To, Cc, Subject or the text) and Then (move to a
//! folder, mark read, star). The model writes that small structure under a grammar, never Sieve: the app checks it
//! with its own Sieve code (brevduva-sieve's `parse_config`), points a folder at one of the account's own, and tries it
//! on the last year of mail before anything is saved. What a server filter can't do ("the ones over 5000 kr") is said
//! and left out. Nothing is saved here: the rule goes to the filter editor, unsaved, and Save there saves it the usual
//! way (directly over ManageSieve, or through Nextcloud Mail).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::search::{HIT_COLUMNS, Hit, hit_of};
use crate::store::rusqlite::{self, params_from_iter, types::Value as Sql};
use crate::threads::READABLE;
use crate::{Core, Error};

/// The longest description.
pub const MAX_DESCRIPTION: usize = 400;
/// How far back a rule is tried.
const TRY_DAYS: i64 = 365;
/// The messages shown of those a rule would have matched.
const TRY_SHOWN: i64 = 5;
/// The most folders named to the model (those the description names first); any of the account's may be chosen.
const MAX_FOLDERS: usize = 80;
/// The most folders read of an account.
const ALL_FOLDERS: usize = 5000;

pub(crate) const FIELDS: [&str; 5] = ["from", "to", "cc", "subject", "body"];
pub(crate) const OPS: [&str; 5] = ["contains", "is", "not-contains", "starts-with", "ends-with"];
pub(crate) const ACTIONS: [&str; 3] = ["move", "read", "star"];

/// The model's rule, as read: `None` when it can't be read.
pub fn parse(text: &str) -> Option<Value> {
    let t = text.trim();
    let start = t.find('{')?;
    let end = t.rfind('}')?;
    serde_json::from_str::<Value>(t.get(start..=end)?).ok()
}

/// A folder named in the model's answer, as one of the account's own (its path): the same path or name, any case;
/// `None` when the account has none such.
pub fn own_folder(named: &str, folders: &[(String, String)]) -> Option<String> {
    let n = named.trim().trim_matches(['"', '\'', '/']).to_lowercase();
    if n.is_empty() {
        return None;
    }
    let found = |f: &dyn Fn(&(String, String)) -> bool| folders.iter().find(|x| f(x)).map(|x| x.0.clone());
    found(&|(p, _)| p.to_lowercase() == n)
        .or_else(|| found(&|(_, name)| name.to_lowercase() == n))
        .or_else(|| found(&|(p, _)| p.to_lowercase().rsplit(['/', '.']).next() == Some(n.as_str())))
}

/// Things a server filter can't do, told from the description's own words (the small model doesn't say so reliably),
/// each with what is said about it.
const CANT: &[(&[&str], &str)] = &[
    (
        &["delete", "remove", "radera", "ta bort", "släng", "trash"],
        "Deleting mail is left out: choose Delete it in the editor if you want that.",
    ),
    (
        &["forward", "vidarebefordra", "send a copy", "skicka en kopia", "skicka vidare"],
        "Forwarding is left out: choose Send a copy to in the editor if you want that.",
    ),
    (
        &["reply", "answer", "svara"],
        "Replying is left out: a filter here can't write replies (the out-of-office reply is above).",
    ),
    (&["attachment", "bilaga", "pdf"], "Tests of attachments are left out: a filter can't look at them."),
];
/// Amounts ("over 5000 kr", "500 SEK", "€20"): a filter can't read them.
static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(\d[\d\s.,]*\s*(kr|kronor|sek|eur|euro|usd|dollars?|€|\$))|([€$]\s*\d)|(over|under|över|mer än|more than|less than)\s+\d").expect("a valid pattern")
});
/// Addresses and domains in the description ("anna@work.test", "kraft-example.test").
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[a-z0-9._%+-]*@?[a-z0-9-]+(\.[a-z0-9-]+)*\.[a-z]{2,}\b").expect("a valid pattern")
});
/// Where a part of a description ends.
static PART_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[,;]|\.(\s|$)").expect("a valid pattern"));
/// The words for each action, one of which the description must use for the action to be kept.
const VERBS: &[(&str, &[&str])] = &[
    (
        "move",
        &[
            "move", "put", "file", "sort", "into", " in ", " to ", "copy", "lägg", "flytta", "sortera", "kopiera",
            " i ", " till ",
        ],
    ),
    ("read", &["read", "läst", "läs"]),
    ("star", &["star", "flag", "important", "stjärn", "flagg", "viktig"]),
];
/// Kinds of mail and the subject words they have (a test may use these though the description doesn't).
const KINDS: &[(&[&str], &[&str])] = &[
    (&["invoice", "faktur", "bill", "räkning"], &["faktura", "invoice", "räkning", "bill"]),
    (&["receipt", "kvitto", "kvitton"], &["kvitto", "receipt", "order"]),
    (&["newsletter", "nyhetsbrev"], &["nyhetsbrev", "newsletter"]),
];

/// The description's parts ("…in Bills, mark them read, and star the ones over 5000 kr" → three).
fn clauses(d: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let low = d.to_lowercase();
    // (a full stop ends a part only before a space: "kraft-example.test" stays whole)
    for part in PART_END.split(&low) {
        for (i, p) in part.split(" and ").flat_map(|x| x.split(" och ")).enumerate() {
            if i > 0 || !out.last().is_some_and(String::is_empty) {
                out.push(String::new());
            }
            out.last_mut().expect("one").push_str(p);
        }
    }
    out.into_iter().map(|c| format!(" {} ", c.trim())).filter(|c| c.trim().len() > 1).collect()
}

/// What in a clause a filter can't do (said once each).
fn cant_in(clause: &str) -> Vec<&'static str> {
    let mut out: Vec<&'static str> =
        CANT.iter().filter(|(w, _)| w.iter().any(|x| clause.contains(x))).map(|x| x.1).collect();
    if AMOUNT.is_match(clause) {
        out.push("Amounts are left out: a mail server filter can't read them.");
    }
    out
}

/// Whether a test's value comes from the description (or is a subject word of a kind of mail it names).
fn grounded(value: &str, description: &str) -> bool {
    let (v, d) = (value.to_lowercase(), description.to_lowercase());
    v.chars().count() >= 3
        && (d.contains(&v)
            || KINDS.iter().any(|(names, words)| names.iter().any(|n| d.contains(n)) && words.contains(&v.as_str())))
}

/// A rule's name as people write it ("invoice_filter", "StarMailFromAnna" → "Invoice filter", "Star mail from anna").
fn readable_name(s: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for c in s.chars() {
        if c == '_' || c == '-' {
            out.push(' ');
            prev_lower = false;
            continue;
        }
        if c.is_uppercase() && prev_lower {
            out.push(' ');
        }
        prev_lower = c.is_lowercase();
        out.extend(if out.is_empty() { c.to_uppercase().collect::<Vec<_>>() } else { c.to_lowercase().collect() });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The account's folder the description names by its name (the longest such, as a whole word; not the Inbox).
pub fn named_folder(description: &str, folders: &[(String, String)]) -> Option<String> {
    let d = format!(
        " {} ",
        description.to_lowercase().replace(|c: char| !c.is_alphanumeric() && c != '/' && c != '-', " ")
    );
    folders
        .iter()
        .filter(|(p, name)| {
            let n = name.to_lowercase();
            !p.eq_ignore_ascii_case("INBOX") && n.chars().count() >= 2 && d.contains(&format!(" {n} "))
        })
        .max_by_key(|(_, name)| name.chars().count())
        .map(|(p, _)| p.clone())
}

/// The folder paths named to the model: those the description names first, then the rest, at most `MAX_FOLDERS`.
pub fn prompt_folders(description: &str, folders: &[(String, String)]) -> Vec<String> {
    let d = description.to_lowercase();
    let (mut named, rest): (Vec<_>, Vec<_>) =
        folders.iter().partition(|(_, n)| n.chars().count() >= 2 && d.contains(&n.to_lowercase()));
    named.extend(rest);
    named.into_iter().take(MAX_FOLDERS).map(|f| f.0.clone()).collect()
}

/// The rule fit to what a filter can be and to what the description says: tests whose values come from it (an address
/// or domain it names always tested in From), actions it asks for in a part a filter can do (a move only to a folder it
/// names that the account has), what it asks that a filter can't do said in `left_out`, and the Sieve code's own check.
/// `notes` gets what the person should know.
pub fn fit(
    v: &Value,
    description: &str,
    folders: &[(String, String)],
    notes: &mut Vec<String>,
    left_out: &mut Vec<String>,
) -> Option<Value> {
    let tidy = |s: &str, max: usize| super::parse::tidy(s, max);
    let d = description.to_lowercase();
    let parts = clauses(description);
    for p in &parts {
        for c in cant_in(p) {
            if !left_out.iter().any(|x| x == c) {
                left_out.push(c.to_string());
            }
        }
    }
    // the parts a filter can do: an action is kept only when one of these asks for it
    let doable: Vec<&String> = parts.iter().filter(|p| cant_in(p).is_empty()).collect();
    let mut conditions: Vec<Value> = Vec::new();
    for c in v["conditions"].as_array().into_iter().flatten().take(4) {
        let (field, mut op) = (c["field"].as_str().unwrap_or(""), c["op"].as_str().unwrap_or(""));
        let value = tidy(c["value"].as_str().unwrap_or(""), 200);
        if !FIELDS.contains(&field) || !OPS.contains(&op) || !grounded(&value, description) {
            continue;
        }
        // tests the description doesn't ask for: the text only when it speaks of it, "not" only when it says so
        if field == "body" && !["text", "body", "says", "säger", "innehåll", "texten"].iter().any(|w| d.contains(w)) {
            continue;
        }
        if op == "not-contains"
            && ![" not ", "except", "without", "inte", "utom", "utan"].iter().any(|w| format!(" {d} ").contains(w))
        {
            continue;
        }
        if (op == "starts-with" || op == "ends-with")
            && !["start", "begin", "end", "börjar", "slutar"].iter().any(|w| d.contains(w))
        {
            op = "contains";
        }
        let c = json!({ "field": field, "op": op, "value": value });
        if !conditions.contains(&c) {
            conditions.push(c);
        }
    }
    // an address or domain the description names: tested in From when no test has it yet
    for m in doable.iter().flat_map(|p| ADDRESS.find_iter(p)) {
        let a = m.as_str().trim_start_matches('@').to_lowercase();
        if a.contains('.')
            && !conditions.iter().any(|c| c["value"].as_str().is_some_and(|x| x.to_lowercase().contains(&a)))
        {
            conditions.insert(0, json!({ "field": "from", "op": "contains", "value": a }));
        }
    }
    conditions.truncate(4);
    let mut actions: Vec<Value> = Vec::new();
    for a in v["actions"].as_array().into_iter().flatten().take(3) {
        let kind = a["type"].as_str().unwrap_or("");
        let asked = VERBS
            .iter()
            .find(|(k, _)| *k == kind)
            .is_some_and(|(_, words)| doable.iter().any(|p| words.iter().any(|w| p.contains(w))));
        if !ACTIONS.contains(&kind) || !asked || actions.iter().any(|x| x["type"] == kind) {
            continue;
        }
        let value = if kind == "move" {
            let named = tidy(a["value"].as_str().unwrap_or(""), 200);
            let short = named.rsplit(['/', '.']).next().unwrap_or("").to_lowercase();
            // the folder must be the description's own word, and one the account has
            if short.is_empty() || !d.contains(&short) {
                continue;
            }
            match own_folder(&named, folders) {
                Some(p) => p,
                None => {
                    notes.push(format!("There is no folder “{named}”: make it first, or choose another."));
                    String::new()
                }
            }
        } else {
            String::new()
        };
        actions.push(json!({ "type": kind, "value": value }));
    }
    // a move the description asks for to a folder it names, though the model left it out
    let asks_move = |p: &&String| VERBS[0].1.iter().any(|w| p.contains(w));
    if !actions.iter().any(|a| a["type"] == "move")
        && doable.iter().any(asks_move)
        && let Some(f) = named_folder(description, folders)
        && actions.len() < 3
    {
        actions.insert(0, json!({ "type": "move", "value": f }));
    }
    // "copy … to": into the folder as well, the message staying where it is
    if doable.iter().any(|p| p.contains("copy") || p.contains("kopiera")) {
        for a in actions.iter_mut().filter(|a| a["type"] == "move") {
            a["type"] = json!("copy");
        }
    }
    if conditions.is_empty() || actions.is_empty() {
        return None;
    }
    let matching = if v["match"] == "any" && conditions.len() > 1 { "any" } else { "all" };
    let name = readable_name(&tidy(v["name"].as_str().unwrap_or(""), 80));
    let rule = json!({ "id": "draft", "name": name, "enabled": true, "match": matching, "conditions": conditions, "actions": actions });
    // the Sieve code's own check (a move with no folder yet is for the person to finish, as in the editor)
    let mut checked = rule.clone();
    for a in checked["actions"].as_array_mut().into_iter().flatten() {
        if a["value"] == "" && (a["type"] == "move" || a["type"] == "copy") {
            a["value"] = json!("INBOX");
        }
    }
    crate::sieve::script::parse_config(&json!({ "rules": [checked] })).ok()?;
    Some(rule)
}

/// What a rule would have matched: its tests as SQL over the mirror (lower-case text compares), and whether one of them
/// reads the message text (only there with the local text index).
fn tried_where(rule: &Value, args: &mut Vec<Sql>) -> (String, bool) {
    let mut parts = Vec::new();
    let mut body = false;
    for c in rule["conditions"].as_array().into_iter().flatten() {
        let col = match c["field"].as_str().unwrap_or("") {
            "from" => "lower(m.from_name || ' ' || m.from_addr)",
            "to" => "lower(m.to_addrs)",
            "cc" => "lower(m.cc_addrs)",
            "subject" => "lower(m.subject)",
            "body" => {
                body = true;
                "lower(coalesce((select t.text from message_text t where t.rowid = m.id), ''))"
            }
            _ => continue,
        };
        args.push(Sql::Text(c["value"].as_str().unwrap_or("").to_lowercase()));
        let n = args.len();
        parts.push(match c["op"].as_str().unwrap_or("") {
            "is" if c["field"] == "subject" => format!("{col} = ?{n}"),
            // an address field "is" the address when it holds it
            "is" | "contains" => format!("instr({col}, ?{n}) > 0"),
            "not-contains" => format!("instr({col}, ?{n}) = 0"),
            "starts-with" if c["field"] == "subject" => format!("substr({col}, 1, length(?{n})) = ?{n}"),
            "ends-with" if c["field"] == "subject" => format!("substr({col}, -length(?{n})) = ?{n}"),
            // in an address field the name or address may come anywhere
            _ => format!("instr({col}, ?{n}) > 0"),
        });
    }
    let join = if rule["match"] == "any" { " or " } else { " and " };
    (if parts.is_empty() { "0".into() } else { format!("({})", parts.join(join)) }, body)
}

impl Core {
    /// The account's folders a rule may move mail to: (path, name).
    pub(crate) async fn filter_folders(&self, account_id: &str) -> Result<Vec<(String, String)>, Error> {
        let a = account_id.to_string();
        self.read(move |c| {
            let mut st = c.prepare(&format!(
                "select f.path, f.name from folders f where f.account_id = ?1 and f.selectable and {READABLE}
                 and (f.special_use is null or f.special_use not in ('\\Drafts', '\\Sent')) order by f.path limit {ALL_FOLDERS}"
            ))?;
            st.query_map([a], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
        })
        .await
    }

    /// A rule tried on the account's mail of the last year (Junk and Trash left out): how many it would have matched,
    /// the newest few, and whether a test of the text could only look where the local text index has it.
    pub(crate) async fn try_filter(&self, account_id: &str, rule: &Value) -> Result<Value, Error> {
        let mut args =
            vec![Sql::Text(account_id.to_string()), Sql::Integer(brevduva_time::now_ms() - TRY_DAYS * 86_400_000)];
        let (test, body) = tried_where(rule, &mut args);
        let wh = format!(
            "f.account_id = ?1 and m.date >= ?2 and {READABLE} and (f.special_use is null or f.special_use not in ('\\Trash', '\\Junk')) and {test}"
        );
        let (count, hits): (i64, Vec<Hit>) = self
            .read(move |c| {
                let n: i64 = c.query_row(
                    &format!("select count(*) from (select 1 from messages m join folders f on f.id = m.folder_id where {wh} limit 1001)"),
                    params_from_iter(args.clone()),
                    |r| r.get(0),
                )?;
                let mut st = c.prepare(&format!(
                    "select {HIT_COLUMNS} from messages m join folders f on f.id = m.folder_id where {wh} order by m.date desc, m.id desc limit {TRY_SHOWN}"
                ))?;
                let hits = st.query_map(params_from_iter(args), hit_of)?.collect::<rusqlite::Result<Vec<_>>>()?;
                Ok((n, hits))
            })
            .await?;
        Ok(json!({ "count": count.min(1000), "capped": count > 1000, "items": hits, "textOnlyIndexed": body }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders() -> Vec<(String, String)> {
        vec![
            ("INBOX".into(), "Inbox".into()),
            ("INBOX/Bills".into(), "Bills".into()),
            ("Archive".into(), "Archive".into()),
        ]
    }

    #[test]
    fn the_grammar_names_only_what_a_filter_here_can_do() {
        let g = super::super::prompts::filter_grammar();
        assert!(g.contains(r#"field ::= "\"from\"" | "\"to\"" | "\"cc\"" | "\"subject\"" | "\"body\"""#), "{g}");
        assert!(g.contains(r#"kind ::= "\"move\"" | "\"read\"" | "\"star\"""#));
        assert!(!g.contains("discard") && !g.contains("forward"));
    }

    #[test]
    fn a_folder_is_one_of_the_account_s_own() {
        assert_eq!(own_folder("bills", &folders()).as_deref(), Some("INBOX/Bills"));
        assert_eq!(own_folder("INBOX/Bills", &folders()).as_deref(), Some("INBOX/Bills"));
        assert_eq!(own_folder("Receipts", &folders()), None);
        assert_eq!(own_folder("", &folders()), None);
    }

    #[test]
    fn the_model_s_rule_is_fit_to_what_the_description_says() {
        let d = "Put invoices from the power company kraft-example.test in Bills, mark them read, and star the ones over 5000 kr";
        // as the small model wrote it: the sender left out, a made-up test of the text, the star for every one
        let v = parse(r#"{"name": "invoice_filter", "match": "all", "conditions": [{"field": "subject", "op": "contains", "value": "faktura"}, {"field": "body", "op": "ends-with", "value": "kr"}, {"field": "subject", "op": "contains", "value": "faktura"}, {"field": "date", "op": "is", "value": "x"}], "actions": [{"type": "move", "value": "INBOX/Bills"}, {"type": "read", "value": ""}, {"type": "star", "value": ""}], "left_out": []}"#).unwrap();
        let (mut notes, mut left) = (Vec::new(), Vec::new());
        let r = fit(&v, d, &folders(), &mut notes, &mut left).unwrap();
        assert_eq!(
            r["conditions"],
            json!([{ "field": "from", "op": "contains", "value": "kraft-example.test" }, { "field": "subject", "op": "contains", "value": "faktura" }])
        );
        assert_eq!(r["actions"], json!([{ "type": "move", "value": "INBOX/Bills" }, { "type": "read", "value": "" }]));
        assert_eq!(r["name"], "Invoice filter");
        assert_eq!(left, ["Amounts are left out: a mail server filter can't read them."]);
        assert!(notes.is_empty());
    }

    #[test]
    fn what_the_description_doesn_t_ask_for_is_left_out() {
        let d = "Star mail from my boss anna@work.test";
        let v = parse(r#"{"name": "StarMailFromAnna", "match": "all", "conditions": [{"field": "from", "op": "contains", "value": "anna@work.test"}, {"field": "subject", "op": "not-contains", "value": "invoice"}], "actions": [{"type": "star", "value": ""}, {"type": "move", "value": "Archive"}], "left_out": []}"#).unwrap();
        let r = fit(&v, d, &folders(), &mut Vec::new(), &mut Vec::new()).unwrap();
        assert_eq!(r["conditions"], json!([{ "field": "from", "op": "contains", "value": "anna@work.test" }]));
        assert_eq!(r["actions"], json!([{ "type": "star", "value": "" }]), "no move to a folder it doesn't name");
        assert_eq!(r["name"], "Star mail from anna");
        // a folder it names that the account hasn't: left to choose, and said
        let v2 = parse(r#"{"name": "r", "match": "all", "conditions": [{"field": "from", "op": "contains", "value": "Clas Ohlson"}], "actions": [{"type": "move", "value": "Nyhetsbrev"}]}"#).unwrap();
        let mut notes = Vec::new();
        let r = fit(&v2, "Lägg post från Clas Ohlson i Nyhetsbrev", &folders(), &mut notes, &mut Vec::new()).unwrap();
        assert_eq!(r["actions"][0]["value"], "");
        assert!(notes[0].contains("Nyhetsbrev"), "{notes:?}");
        // only things a filter can't do: no rule, and each said
        let v3 = parse(r#"{"name": "x", "match": "any", "conditions": [{"field": "from", "op": "contains", "value": "spam@x.test"}], "actions": [{"type": "move", "value": "Archive"}]}"#).unwrap();
        let mut left = Vec::new();
        assert!(
            fit(
                &v3,
                "Delete everything from spam@x.test and forward receipts to my accountant",
                &folders(),
                &mut Vec::new(),
                &mut left
            )
            .is_none()
        );
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(parse("no json").is_none());
    }

    #[test]
    fn copy_to_a_folder_the_model_missed_is_a_copy() {
        let mut many: Vec<(String, String)> = (0..120).map(|i| (format!("F{i:03}"), format!("F{i:03}"))).collect();
        many.push(("Compliments".into(), "Compliments".into()));
        let d = "Copy all emails from jira@citynetwork-example.test to the folder Compliments";
        assert_eq!(prompt_folders(d, &many)[0], "Compliments", "named first, though past the first 80");
        assert_eq!(prompt_folders(d, &many).len(), MAX_FOLDERS);
        assert_eq!(named_folder(d, &many).as_deref(), Some("Compliments"));
        assert_eq!(named_folder("Put it in the inbox", &folders()), None);
        // the model wrote no action, or a folder of its own
        for acts in [json!([]), json!([{ "type": "move", "value": "Archive" }])] {
            let v = json!({ "name": "Jira", "match": "all", "conditions": [], "actions": acts });
            let mut notes = Vec::new();
            let r = fit(&v, d, &many, &mut notes, &mut Vec::new()).unwrap();
            assert_eq!(
                r["conditions"],
                json!([{ "field": "from", "op": "contains", "value": "jira@citynetwork-example.test" }])
            );
            assert_eq!(r["actions"], json!([{ "type": "copy", "value": "Compliments" }]));
            assert!(notes.is_empty(), "{notes:?}");
        }
        // a move stays a move
        let v = json!({ "name": "Jira", "match": "all", "conditions": [], "actions": [{ "type": "move", "value": "Compliments" }] });
        let r = fit(
            &v,
            "Move all emails from jira@citynetwork-example.test to Compliments",
            &many,
            &mut Vec::new(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(r["actions"], json!([{ "type": "move", "value": "Compliments" }]));
    }

    #[test]
    fn a_description_in_parts() {
        assert_eq!(
            clauses("Put A in Bills, mark them read, and star big ones"),
            [" put a in bills ", " mark them read ", " star big ones "]
        );
        assert_eq!(clauses("Lägg X i Arkiv och markera som läst"), [" lägg x i arkiv ", " markera som läst "]);
        assert_eq!(clauses("From kraft-example.test. Then read"), [" from kraft-example.test ", " then read "]);
        assert!(grounded("faktura", "invoices from Kraft"));
        assert!(!grounded("invoice", "mail from Kraft"));
        assert!(!grounded("kr", "over 5000 kr"));
    }

    /// With `BREVDUVA_TEST_MODEL` (a chat model's GGUF file): a few descriptions, the rules made of them printed.
    #[test]
    #[ignore = "needs a model file (BREVDUVA_TEST_MODEL)"]
    fn live_with_a_real_model() {
        use std::sync::atomic::AtomicBool;
        let model =
            brevduva_llm::Model::load(std::path::Path::new(&std::env::var("BREVDUVA_TEST_MODEL").unwrap())).unwrap();
        let names: Vec<String> = folders().into_iter().map(|f| f.0).collect();
        for d in [
            "Put invoices from the power company kraft-example.test in Bills, mark them read, and star the ones over 5000 kr",
            "Lägg nyhetsbrev från Clas Ohlson i Archive",
            "Star mail from my boss anna@work.test",
            "Copy all emails from jira@citynetwork-example.test to the folder Archive",
            "Delete everything from spam@x.test and forward receipts to my accountant",
        ] {
            let (system, user) = super::super::prompts::filter_prompt(d, &names);
            let g = super::super::prompts::filter_grammar();
            let l = super::super::limits(super::super::Kind::Filter);
            let t = std::time::Instant::now();
            let out = model
                .generate(
                    &brevduva_llm::Request {
                        system: &system,
                        user: &user,
                        grammar: Some(&g),
                        max_tokens: l.tokens,
                        max_prefill: super::super::PREFILL,
                        max_time: l.time,
                        temperature: l.temperature,
                    },
                    &AtomicBool::new(false),
                    &mut |_| {},
                )
                .unwrap();
            let (mut notes, mut left) = (Vec::new(), Vec::new());
            let rule = parse(&out.text).and_then(|v| fit(&v, d, &folders(), &mut notes, &mut left));
            eprintln!(
                "--- {d:?} ({:.1} s)\n{}\n=> {}\n{notes:?} {left:?}\n",
                t.elapsed().as_secs_f32(),
                out.text,
                rule.as_ref().map(|r| r.to_string()).unwrap_or_default()
            );
            assert!(rule.is_some() || d.starts_with("Delete"), "{d}");
        }
    }

    #[tokio::test]
    async fn a_rule_is_tried_on_the_last_year_of_mail() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = brevduva_time::now_ms();
        core.read(move |c| {
            c.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values ('a', 'A', 'me@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 0);
                 insert into folders (id, account_id, path, name, selectable) values (1, 'a', 'INBOX', 'Inbox', 1);
                 insert into folders (id, account_id, path, name, special_use, selectable) values (2, 'a', 'Trash', 'Trash', '\\Trash', 1);",
            )?;
            let add = |id: i64, folder: i64, subject: &str, from: &str, age: i64| {
                c.execute(
                    "insert into messages (id, folder_id, uid, subject, from_name, from_addr, date) values (?1, ?2, ?1, ?3, 'Kraft AB', ?4, ?5)",
                    crate::store::rusqlite::params![id, folder, subject, from, now - age * 86_400_000],
                )
            };
            add(1, 1, "Faktura december", "faktura@kraft-example.test", 10)?;
            add(2, 1, "Faktura november", "faktura@kraft-example.test", 40)?;
            add(3, 1, "Nyhetsbrev", "news@kraft-example.test", 5)?;
            add(4, 2, "Faktura oktober", "faktura@kraft-example.test", 70)?; // in the trash
            add(5, 1, "Faktura 2024", "faktura@kraft-example.test", 500)?; // over a year ago
            Ok(())
        })
        .await
        .unwrap();
        let rule = json!({ "match": "all", "conditions": [
            { "field": "from", "op": "contains", "value": "Kraft-Example.test" },
            { "field": "subject", "op": "starts-with", "value": "faktura" },
        ] });
        let t = core.try_filter("a", &rule).await.unwrap();
        assert_eq!(t["count"], 2);
        assert_eq!(t["items"][0]["id"], "1");
        assert_eq!(t["textOnlyIndexed"], false);
        let any = json!({ "match": "any", "conditions": [
            { "field": "subject", "op": "contains", "value": "nyhetsbrev" },
            { "field": "subject", "op": "is", "value": "faktura december" },
        ] });
        assert_eq!(core.try_filter("a", &any).await.unwrap()["count"], 2);
        let not =
            json!({ "match": "all", "conditions": [{ "field": "subject", "op": "not-contains", "value": "faktura" }] });
        assert_eq!(core.try_filter("a", &not).await.unwrap()["count"], 1);
        let body = json!({ "match": "all", "conditions": [{ "field": "body", "op": "contains", "value": "kr" }] });
        assert_eq!(core.try_filter("a", &body).await.unwrap()["textOnlyIndexed"], true);
        assert_eq!(core.filter_folders("a").await.unwrap()[0].0, "INBOX");
    }
}
