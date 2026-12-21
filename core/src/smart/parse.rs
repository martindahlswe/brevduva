//! Reading the model's answers. They are untrusted text: asked for as JSON (and held to a grammar), but a small model
//! may still wrap it in prose or code fences, stop in the middle, or write lists as lines. Whatever can be read is
//! kept; every string comes out as plain, trimmed, single-line-ish text of a bounded length (the page shows it as text,
//! never as HTML).

use serde::Serialize;
use serde_json::Value;

/// A summary with its suggested replies.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Summary {
    pub summary: String,
    pub decisions: Vec<String>,
    pub questions: Vec<String>,
    pub deadlines: Vec<String>,
    pub replies: Vec<String>,
}

/// One thing to do.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Action {
    pub task: String,
    /// "2026-12-20", when the mail names a day
    pub due: Option<String>,
}

/// What the model read of a proposed meeting: whether there is one, its name, and the message's words for when and
/// where (checked against the message, and the day worked out, by the caller).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EventWords {
    pub meeting: bool,
    pub title: String,
    pub when: String,
    pub place: String,
}

/// The answer without a model's thinking (`<think>…</think>`) and code fences.
fn unwrap(text: &str) -> String {
    let mut t = text.to_string();
    while let Some(a) = t.find("<think>") {
        match t[a..].find("</think>") {
            Some(b) => t.replace_range(a..a + b + "</think>".len(), ""),
            None => t.truncate(a),
        }
    }
    t.replace("```json", "").replace("```", "").trim().to_string()
}

/// The answer's JSON object: the whole of it when it parses, else the part from the first `{` to the last `}`.
fn object(text: &str) -> Option<serde_json::Map<String, Value>> {
    if let Ok(Value::Object(o)) = serde_json::from_str(text) {
        return Some(o);
    }
    let (a, b) = (text.find('{')?, text.rfind('}')?);
    match serde_json::from_str(text.get(a..=b)?) {
        Ok(Value::Object(o)) => Some(o),
        _ => None,
    }
}

/// A JSON string literal starting at `s[0] == '"'`: its text, and whether it was closed (a cut-off answer isn't).
fn read_string(s: &str) -> (String, bool, usize) {
    let mut out = String::new();
    let mut chars = s.char_indices().skip(1);
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return (out, true, i + 1),
            '\\' => match chars.next() {
                Some((_, 'n')) => out.push('\n'),
                Some((_, 't')) => out.push(' '),
                Some((_, 'u')) => {
                    let hex: String = chars.by_ref().take(4).map(|(_, c)| c).collect();
                    if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                Some((_, c)) => out.push(c),
                None => break,
            },
            c => out.push(c),
        }
    }
    (out, false, s.len())
}

/// The value after `"key":` in a broken or cut-off JSON answer: a string, or the strings of a list (a list of
/// objects gives each object's strings, as `{"task": …, "due": …}` pairs flattened in order).
fn scan_key(text: &str, key: &str) -> Option<Vec<String>> {
    let pat = format!("\"{key}\"");
    let at = text.find(&pat)? + pat.len();
    let rest = text[at..].trim_start().strip_prefix(':')?.trim_start();
    if rest.starts_with('"') {
        let (s, _, _) = read_string(rest);
        return Some(vec![s]);
    }
    let rest = rest.strip_prefix('[')?;
    let mut out = Vec::new();
    let mut i = 0;
    let bytes = rest.as_bytes();
    while i < bytes.len() {
        match bytes[i] {
            b']' => break,
            b'"' => {
                let (s, closed, used) = read_string(&rest[i..]);
                i += used;
                // an object's key ("task": …) is not a value
                if rest[i..].trim_start().starts_with(':') {
                    continue;
                }
                // a string cut off by the token limit is only kept when it already says something
                if closed || s.chars().count() > 20 {
                    out.push(s);
                }
            }
            _ => i += 1,
        }
    }
    Some(out)
}

/// One string made fit to show: whitespace runs made one space, list marks and quotes around it taken away, at most
/// `max` characters.
pub fn tidy(s: &str, max: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut t = one.trim();
    loop {
        let before = t;
        t = t.trim_start_matches(['-', '*', '•', '–']).trim();
        if let Some(r) = t.strip_prefix(|c: char| c.is_ascii_digit()).and_then(|r| r.strip_prefix(['.', ')'])) {
            t = r.trim();
        }
        t = t.trim_matches(['"', '“', '”', '\'']).trim();
        if t == before {
            break;
        }
    }
    super::prompts::clip(t, max)
}

fn strings(v: Option<&Value>, max_items: usize, max_len: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |s: &str| {
        let t = tidy(s, max_len);
        let none = ["none", "n/a", "inga", "ingen", "inget", "-", ""];
        if !none.contains(&t.to_lowercase().trim_end_matches('.'))
            && !out.iter().any(|o| o.eq_ignore_ascii_case(&t))
            && out.len() < max_items
        {
            out.push(t);
        }
    };
    match v {
        Some(Value::String(s)) => add(s),
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).for_each(&mut add),
        _ => {}
    }
    out
}

/// The lines under a heading of a plain-text answer ("Summary:", "Replies:"…), for a model that wrote no JSON.
fn section(text: &str, names: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        let l = line.trim();
        let head = l.trim_start_matches(['#', '*', ' ']).to_lowercase();
        if let Some(name) = names.iter().find(|n| head.starts_with(*n)) {
            inside = true;
            // "Summary: the text" on the heading's own line
            let after = l.split_once(':').map(|(_, r)| r.trim()).unwrap_or("");
            if !after.is_empty() && head.len() > name.len() {
                out.push(after.to_string());
            }
            continue;
        }
        if inside && l.ends_with(':') && !l.starts_with(['-', '*', '•']) {
            break; // the next heading
        }
        if inside && !l.is_empty() {
            out.push(l.to_string());
        }
    }
    out
}

/// A summary from the model's answer; `None` when there's nothing usable in it.
pub fn summary(text: &str) -> Option<Summary> {
    let t = unwrap(text);
    let s = match object(&t) {
        Some(o) => Summary {
            summary: strings(o.get("summary"), 1, 1200).pop().unwrap_or_default(),
            decisions: strings(o.get("decisions"), 5, 300),
            questions: strings(o.get("open_questions").or(o.get("questions")), 5, 300),
            deadlines: strings(o.get("deadlines"), 5, 300),
            replies: strings(o.get("replies"), 3, 500),
        },
        None if t.contains('{') => {
            let get = |k: &str, n: usize, len: usize| strings(scan_key(&t, k).map(Value::from).as_ref(), n, len);
            Summary {
                summary: get("summary", 1, 1200).pop().unwrap_or_default(),
                decisions: get("decisions", 5, 300),
                questions: get("open_questions", 5, 300),
                deadlines: get("deadlines", 5, 300),
                replies: get("replies", 3, 500),
            }
        }
        None => {
            let get = |names: &[&str], n: usize, len: usize| strings(Some(&Value::from(section(&t, names))), n, len);
            let mut summary = section(&t, &["summary", "sammanfattning"]).join(" ");
            if summary.is_empty() {
                // prose with no headings at all: the prose is the summary
                summary = t.lines().take_while(|l| !l.trim().ends_with(':')).collect::<Vec<_>>().join(" ");
            }
            Summary {
                summary: tidy(&summary, 1200),
                decisions: get(&["decisions", "beslut"], 5, 300),
                questions: get(&["open questions", "questions", "öppna frågor", "frågor"], 5, 300),
                deadlines: get(&["deadlines", "tidsgränser", "datum"], 5, 300),
                replies: get(&["replies", "suggested replies", "svar", "förslag"], 3, 500),
            }
        }
    };
    (!s.summary.is_empty() || !s.replies.is_empty()).then_some(s)
}

/// A day the calendar has ("2026-12-20"), or nothing.
fn day(s: &str) -> Option<String> {
    let s = s.trim();
    brevduva_time::ymd(s).map(|_| s.to_string())
}

/// What to do, from the model's answer (an empty list is an answer too: nothing to do).
pub fn actions(text: &str) -> Option<Vec<Action>> {
    let t = unwrap(text);
    let mut out: Vec<Action> = Vec::new();
    let mut add = |task: &str, due: Option<String>| {
        let task = tidy(task, 300);
        if !task.is_empty() && !out.iter().any(|a| a.task.eq_ignore_ascii_case(&task)) && out.len() < 8 {
            out.push(Action { task, due });
        }
    };
    if let Some(o) = object(&t) {
        let Some(Value::Array(items)) = o.get("actions") else { return Some(Vec::new()) };
        for item in items {
            match item {
                Value::Object(i) => {
                    let task = i.get("task").or(i.get("title")).and_then(Value::as_str).unwrap_or("");
                    add(task, i.get("due").and_then(Value::as_str).and_then(day));
                }
                Value::String(s) => add(s, None),
                _ => {}
            }
        }
        return Some(out);
    }
    if t.contains("\"actions\"") {
        // cut off: pairs of task and due as they come
        let flat = scan_key(&t, "actions").unwrap_or_default();
        let mut i = 0;
        while i < flat.len() {
            let due = flat.get(i + 1).and_then(|d| if d.is_empty() { Some(None) } else { day(d).map(Some) });
            match due {
                Some(d) => {
                    add(&flat[i], d);
                    i += 2;
                }
                None => {
                    add(&flat[i], None);
                    i += 1;
                }
            }
        }
        return Some(out);
    }
    // lines of a list
    for line in t
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with(['-', '*', '•']) || l.chars().next().is_some_and(|c| c.is_ascii_digit()))
    {
        add(line, None);
    }
    (!out.is_empty()).then_some(out)
}

/// The search query in the model's answer (not yet checked: see [`crate::search::clean_query`]).
pub fn query(text: &str) -> Option<String> {
    let t = unwrap(text);
    let q = match object(&t) {
        Some(o) => o.get("query").and_then(Value::as_str).map(str::to_string),
        None => scan_key(&t, "query").and_then(|v| v.into_iter().next()),
    }
    .or_else(|| {
        // a bare line ("from:anna budget")
        let line = t.lines().map(str::trim).find(|l| !l.is_empty())?;
        (!line.contains('{')).then(|| line.trim_start_matches("Query:").trim_start_matches("query:").to_string())
    })?;
    let q: String = q.split_whitespace().collect::<Vec<_>>().join(" ");
    (!q.is_empty()).then_some(q)
}

/// One of Catch up's lines: what a message is about, and whether it asks the reader something.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CatchLine {
    pub line: String,
    pub asks: bool,
}

/// Catch up's lines from the model's answer, in order; a cut-off answer gives its lines so far (without "asks").
pub fn catch_up(text: &str) -> Option<Vec<CatchLine>> {
    let t = unwrap(text);
    if let Some(o) = object(&t) {
        let Some(Value::Array(items)) = o.get("items") else { return Some(Vec::new()) };
        return Some(
            items
                .iter()
                .map(|i| CatchLine {
                    line: tidy(i.get("line").and_then(Value::as_str).unwrap_or(""), 200),
                    asks: i.get("asks").and_then(Value::as_bool).unwrap_or(false),
                })
                .collect(),
        );
    }
    let lines = scan_key(&t, "items")?;
    Some(
        lines
            .into_iter()
            .filter(|l| l != "true" && l != "false")
            .map(|l| CatchLine { line: tidy(&l, 200), asks: false })
            .collect(),
    )
}

/// A proposed meeting from the model's answer; `None` when it can't be read.
pub fn event(text: &str) -> Option<EventWords> {
    let t = unwrap(text);
    let o = object(&t)?;
    let get = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("");
    // the words for when and where stay as written ("2. januari" keeps its "2."): only spaces are tidied
    let words = |k: &str| super::prompts::clip(&get(k).split_whitespace().collect::<Vec<_>>().join(" "), 120);
    Some(EventWords {
        meeting: o.get("meeting").and_then(Value::as_bool).unwrap_or(false),
        title: tidy(get("title"), 80),
        when: words("when"),
        place: words("place"),
    })
}

/// The longest text writing help gives back (characters).
pub const MAX_WRITTEN: usize = 8_000;

/// A text written by writing help: the JSON's `text`, or a cut-off answer's part of it, or (a model that wrote no JSON)
/// the answer itself without a line of its own that introduces it. Line breaks are kept (it goes into the composer as
/// text); other control characters, and blank lines in a row, are not.
pub fn written(text: &str) -> Option<String> {
    let t = unwrap(text);
    let s = match object(&t) {
        Some(o) => o.get("text").and_then(Value::as_str).map(str::to_string),
        None => scan_key(&t, "text").and_then(|v| v.into_iter().next()),
    }
    .unwrap_or_else(|| {
        let mut lines: Vec<&str> = t.lines().collect();
        let intro = |l: &str| {
            let l = l.trim().to_lowercase();
            (l.starts_with("here is") || l.starts_with("here's") || l.starts_with("här är") || l.starts_with("sure"))
                && l.ends_with(':')
        };
        if lines.first().is_some_and(|l| intro(l)) {
            lines.remove(0);
        }
        lines.join("\n")
    });
    let mut out = String::new();
    let mut blank = 0;
    for line in s.replace("\r\n", "\n").lines() {
        let line: String =
            line.chars().filter(|c| !c.is_control() || *c == '\t').collect::<String>().trim_end().to_string();
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(&line);
        out.push('\n');
    }
    let out = out.trim().to_string();
    let out = if out.chars().count() > MAX_WRITTEN { out.chars().take(MAX_WRITTEN).collect() } else { out };
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_was_written() {
        assert_eq!(
            written(r#"{"text": "Hi Anna,\n\nThursday works.\n\n\n\nSee you"}"#).as_deref(),
            Some("Hi Anna,\n\nThursday works.\n\nSee you")
        );
        assert_eq!(written("```json\n{\"text\": \"Hej\\u00e5\"}\n```").as_deref(), Some("Hejå"));
        assert_eq!(
            written(r#"{"text": "Hi Anna, I think we could meet on Thurs"#).as_deref(),
            Some("Hi Anna, I think we could meet on Thurs")
        );
        assert_eq!(written("Here is the shorter text:\nSee you Thursday.").as_deref(), Some("See you Thursday."));
        assert_eq!(written("{\"text\": \"\"}"), None);
        assert_eq!(written("  "), None);
    }

    #[test]
    fn reads_a_clean_summary() {
        let a = r#"{"summary": "Anna asks for the budget by Friday.", "decisions": ["Meet on Monday"], "open_questions": [], "deadlines": ["Friday"], "replies": ["I'll send it Thursday.", "Can it wait until Monday?", "Sure, attached."]}"#;
        let s = summary(a).unwrap();
        assert_eq!(s.summary, "Anna asks for the budget by Friday.");
        assert_eq!(s.decisions, vec!["Meet on Monday"]);
        assert!(s.questions.is_empty());
        assert_eq!(s.deadlines, vec!["Friday"]);
        assert_eq!(s.replies.len(), 3);
    }

    #[test]
    fn reads_a_summary_wrapped_in_junk() {
        let a = "Sure! Here is the JSON:\n```json\n{\"summary\": \"Bo  wants\\na date.\", \"decisions\": \"none\", \"open_questions\": [\"Which day?\"], \"deadlines\": [], \"replies\": [\"1. Tuesday works.\", \"- Wednesday?\", \"\\\"Let me check.\\\"\", \"a fourth\"]}\n```\nHope this helps.";
        let s = summary(a).unwrap();
        assert_eq!(s.summary, "Bo wants a date.");
        assert!(s.decisions.is_empty(), "'none' is no decision");
        assert_eq!(s.questions, vec!["Which day?"]);
        assert_eq!(s.replies, vec!["Tuesday works.", "Wednesday?", "Let me check."]);
    }

    #[test]
    fn reads_a_summary_cut_off_by_the_token_limit() {
        let a = r#"{"summary": "Lina asks whether the report can be moved.", "decisions": ["The report moves to May"], "open_questions": ["Who pays for the venue?"], "deadlines": [], "replies": ["Yes, May is fine for us.", "I need to check with"#;
        let s = summary(a).unwrap();
        assert_eq!(s.summary, "Lina asks whether the report can be moved.");
        assert_eq!(s.decisions, vec!["The report moves to May"]);
        assert_eq!(s.questions, vec!["Who pays for the venue?"]);
        assert_eq!(s.replies, vec!["Yes, May is fine for us."], "a short cut-off reply is dropped");
        assert!(summary(r#"{"summary": "Lin"#).is_some_and(|s| s.summary == "Lin"));
    }

    #[test]
    fn reads_a_plain_text_summary() {
        let a = "<think>hmm</think>Sammanfattning: Bo vill flytta mötet.\n\nBeslut:\n- Mötet flyttas\n\nSvar:\n1. Det går bra.\n2. Vilken dag?\n3. Jag återkommer.";
        let s = summary(a).unwrap();
        assert_eq!(s.summary, "Bo vill flytta mötet.");
        assert_eq!(s.decisions, vec!["Mötet flyttas"]);
        assert_eq!(s.replies, vec!["Det går bra.", "Vilken dag?", "Jag återkommer."]);
        let prose = summary("The thread is about lunch on Friday.").unwrap();
        assert_eq!(prose.summary, "The thread is about lunch on Friday.");
        assert!(summary("").is_none());
        assert!(summary("{}").is_none());
        assert!(summary("<think>never finished").is_none());
    }

    #[test]
    fn bounds_every_string() {
        let long = "x".repeat(5000);
        let s = summary(&format!(r#"{{"summary": "{long}", "replies": ["{long}"]}}"#)).unwrap();
        assert_eq!(s.summary.chars().count(), 1200);
        assert_eq!(s.replies[0].chars().count(), 500);
    }

    #[test]
    fn reads_actions() {
        let a = r#"{"actions": [{"task": "Send the budget to Anna", "due": "2026-12-18"}, {"task": "Book the room", "due": ""}, {"task": "send the budget to anna", "due": ""}, {"task": "Call Bo", "due": "2026-02-30"}]}"#;
        let got = actions(a).unwrap();
        assert_eq!(
            got,
            vec![
                Action { task: "Send the budget to Anna".into(), due: Some("2026-12-18".into()) },
                Action { task: "Book the room".into(), due: None },
                Action { task: "Call Bo".into(), due: None },
            ],
            "duplicates go, an impossible day is no due day"
        );
        assert_eq!(actions(r#"{"actions": []}"#).unwrap(), vec![]);
        assert_eq!(actions(r#"{"nothing": 1}"#).unwrap(), vec![]);
    }

    #[test]
    fn reads_actions_from_junk() {
        let cut = r#"Here: {"actions": [{"task": "Reply to Lisa about the venue", "due": "2026-12-20"}, {"task": "Order the ca"#;
        assert_eq!(
            actions(cut).unwrap(),
            vec![Action { task: "Reply to Lisa about the venue".into(), due: Some("2026-12-20".into()) }]
        );
        let lines = "You need to:\n- Sign the contract\n2. Pay the invoice\nThat's all.";
        assert_eq!(
            actions(lines).unwrap().iter().map(|a| a.task.as_str()).collect::<Vec<_>>(),
            vec!["Sign the contract", "Pay the invoice"]
        );
        assert!(actions("Nothing to do here.").is_none());
    }

    #[test]
    fn reads_catch_up_lines() {
        let l = catch_up(r#"{"items": [{"line": "Q1 plan review, Thu 7 Jan 14:00", "asks": true}, {"line": "- Quote valid until 15 Jan", "asks": false}]}"#).unwrap();
        assert_eq!(
            l,
            vec![
                CatchLine { line: "Q1 plan review, Thu 7 Jan 14:00".into(), asks: true },
                CatchLine { line: "Quote valid until 15 Jan".into(), asks: false },
            ]
        );
        // cut off: the lines so far (a line cut short only if it already says something)
        let l = catch_up(r#"{"items": [{"line": "Q1 plan review", "asks": true}, {"line": "Quote val"#).unwrap();
        assert_eq!(l, vec![CatchLine { line: "Q1 plan review".into(), asks: false }]);
        assert!(catch_up("no idea").is_none());
    }

    #[test]
    fn reads_a_proposed_meeting() {
        let e = event(
            "```json\n{\"meeting\": true, \"title\": \"Q1 planning review\", \"when\": \"Thursday next week at 2\", \"place\": \"Saturnus\"}\n```",
        )
        .unwrap();
        assert!(e.meeting);
        assert_eq!(
            (e.title.as_str(), e.when.as_str(), e.place.as_str()),
            ("Q1 planning review", "Thursday next week at 2", "Saturnus")
        );
        // none, said plainly; a long title is cut
        let e = event(&format!(
            "{{\"meeting\": false, \"title\": \"{}\", \"when\": \"\", \"place\": \"\"}}",
            "x".repeat(300)
        ))
        .unwrap();
        assert!(!e.meeting);
        assert!(e.title.chars().count() <= 80);
        // no JSON at all: nothing
        assert!(event("Yes, a meeting on Thursday.").is_none());
    }

    #[test]
    fn reads_a_query() {
        assert_eq!(
            query(r#"{"query": "from:johan has:attachment pdf before:2026-12-24"}"#).unwrap(),
            "from:johan has:attachment pdf before:2026-12-24"
        );
        assert_eq!(query("```json\n{\"query\": \"  is:unread   budget \"}\n```").unwrap(), "is:unread budget");
        assert_eq!(query(r#"{"query": "from:anna to"#).unwrap(), "from:anna to");
        assert_eq!(query("from:anna budget").unwrap(), "from:anna budget");
        assert_eq!(query("Query: in:sent").unwrap(), "in:sent");
        assert!(query(r#"{"query": ""}"#).is_none());
        assert!(query("").is_none());
    }

    #[test]
    fn tidies() {
        assert_eq!(tidy("  - 1. \"Hello  there\"  ", 100), "Hello there");
        assert_eq!(tidy("• “Quoted”", 100), "Quoted");
        assert_eq!(tidy("2026 was good", 100), "2026 was good");
    }
}
