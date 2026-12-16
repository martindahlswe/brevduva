//! Which folder is the Inbox, Sent, Trash...: the server's flags (RFC 6154 SPECIAL-USE) first, then well-known names in
//! many languages, as imapflow decides (NCMail's folder list comes from there). One folder per role; the better source
//! wins, then the shallower folder, then the path.

use crate::special_use_names::{GENERIC, NAMES};

/// The roles a server can flag.
const FLAGS: &[&str] = &["\\All", "\\Archive", "\\Drafts", "\\Flagged", "\\Junk", "\\Sent", "\\Trash"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    Extension,
    Name,
    NameGuess,
}

/// The role of one folder on its own: from its flags (when the server has SPECIAL-USE) or its name.
fn candidate(special_use_ext: bool, flags: &[String], name: &str) -> Option<(&'static str, Source)> {
    if special_use_ext
        && let Some(f) = FLAGS.iter().find(|f| flags.iter().any(|x| x.eq_ignore_ascii_case(f)))
    {
        return Some((f, Source::Extension));
    }
    let name = name.to_lowercase().replace(['\u{200e}', '\u{200f}'], "");
    let name = name.trim();
    let lookup = |n: &str| NAMES.iter().find(|(_, list)| list.contains(&n)).map(|(f, _)| *f);
    if let Some(f) = lookup(name) {
        return Some((f, Source::Name));
    }
    let split = |c: char| c.is_whitespace() || "-_/.,()[]".contains(c);
    let core: Vec<&str> = name.split(split).filter(|t| !t.is_empty() && !GENERIC.contains(t)).collect();
    if core.len() == 1 && core[0] != name {
        return lookup(core[0]).map(|f| (f, Source::NameGuess));
    }
    None
}

/// The role the server's own flag gives a folder (RFC 6154), whatever its name or namespace.
pub fn flagged(special_use_ext: bool, flags: &[String]) -> Option<&'static str> {
    candidate(special_use_ext, flags, "").filter(|(_, s)| *s == Source::Extension).map(|(f, _)| f)
}

/// The role a folder's name alone gives it ("Sent", "Sent Items", "Skickat"...).
pub fn named(name: &str) -> Option<&'static str> {
    candidate(false, &[], name).map(|(f, _)| f)
}

/// One listed folder, for [`resolve`].
pub struct Entry<'a> {
    pub path: &'a str,
    pub name: &'a str,
    pub flags: &'a [String],
    /// How deep it is (the number of parents).
    pub depth: usize,
}

/// The role of each entry (`None`: an ordinary folder), INBOX included.
pub fn resolve(special_use_ext: bool, entries: &[Entry<'_>]) -> Vec<Option<&'static str>> {
    let mut out: Vec<Option<&'static str>> = vec![None; entries.len()];
    let mut candidates: Vec<(Source, usize, &str, &'static str, usize)> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        if e.path.eq_ignore_ascii_case("INBOX") {
            candidates.push((Source::Name, e.depth, e.path, "\\Inbox", i));
            continue;
        }
        let nonexistent = e.flags.iter().any(|f| f.eq_ignore_ascii_case("\\NonExistent"));
        if let Some((flag, source)) = candidate(special_use_ext, e.flags, e.name)
            && (source == Source::Extension || !nonexistent)
        {
            candidates.push((source, e.depth, e.path, flag, i));
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(b.2)));
    let mut taken: Vec<&str> = Vec::new();
    for (_, _, _, flag, i) in candidates {
        if taken.contains(&flag) || out[i].is_some() {
            continue;
        }
        out[i] = Some(flag);
        taken.push(flag);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_first_then_names_one_folder_each() {
        let f = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (none, sent, junk) = (f(&[]), f(&["\\Sent"]), f(&["\\HasNoChildren"]));
        let entries = [
            Entry { path: "INBOX", name: "INBOX", flags: &none, depth: 0 },
            Entry { path: "Sent Mail", name: "Sent Mail", flags: &none, depth: 0 },
            Entry { path: "Outbox", name: "Outbox", flags: &sent, depth: 0 },
            Entry { path: "Skräppost", name: "Skräppost", flags: &junk, depth: 0 },
            Entry { path: "Work", name: "Work", flags: &none, depth: 0 },
            Entry { path: "Papierkorb", name: "Papierkorb", flags: &none, depth: 0 },
        ];
        let r = resolve(true, &entries);
        assert_eq!(r, vec![Some("\\Inbox"), None, Some("\\Sent"), Some("\\Junk"), None, Some("\\Trash")]);
        // without SPECIAL-USE the flag counts for nothing, and "Sent Mail" is the Sent folder by its name
        assert_eq!(resolve(false, &entries)[1], Some("\\Sent"));
    }

    #[test]
    fn a_role_from_the_flag_or_the_name_alone() {
        let sent = vec!["\\HasNoChildren".to_string(), "\\Sent".to_string()];
        assert_eq!(flagged(true, &sent), Some("\\Sent"));
        assert_eq!(flagged(false, &sent), None);
        assert_eq!(flagged(true, &[]), None);
        for n in ["Sent", "sent items", "Sent Messages", "Skickat"] {
            assert_eq!(named(n), Some("\\Sent"), "{n}");
        }
        assert_eq!(named("Support"), None);
    }
}
