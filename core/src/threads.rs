//! Conversations from Message-ID, In-Reply-To and References (NCMail's threads.ts, the JWZ idea done on sets): every
//! header value is a key; messages sharing any key belong to one thread, and threads that a new message bridges are
//! merged into the oldest. Keys are remembered in `thread_keys`, so a reply whose parent isn't here (yet) still ends up
//! with it. Mail without reply headers (some lists, older clients, forwarded tickets) is matched by subject instead,
//! carefully: see [`same_conversation`].
//!
//! Anyone can write any References into a message, so only a message from you, or one whose sender the account's own
//! server confirmed (senders.rs), may join conversations that are already here together. Any other message joins at
//! most one of them (the one it replies to, else the nearest one it names); the keys it names of the others are left
//! where they are. A muted key that belongs to no conversation counts as one of them, so mute (remembered by keys,
//! mute.rs) never spreads to a conversation through such a message either. A normal reply joins its conversation as
//! before.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::store::rusqlite::{self, Connection, params, params_from_iter};

/// Keys too long to be real ids are ignored.
const MAX_KEY_BYTES: usize = 500;
const WINDOW_MS: i64 = 60 * 86_400_000;
/// Which folders a person may read (shared folders by their rights).
pub(crate) const READABLE: &str =
    "((f.rights is null and (f.namespace = 'personal' or f.selectable)) or instr(f.rights, 'r') > 0)";

/// Reply and forward prefixes in common languages ("Re:", "AW:", "SV:", "Fwd:", "Re[2]:"...), repeated or not.
static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:(?:re|aw|sv|vs|antw|antwort|ref|réf|rif|r|fw|fwd|wg|tr|rv|enc|odp|vá|ynt|vl)\s*(?:\[\d+\])?\s*:\s*)+")
        .expect("a valid pattern")
});
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("a valid pattern"));

/// Subjects too short or too common to say that two messages belong together.
const GENERIC: &[&str] = &[
    "hello",
    "hi",
    "hej",
    "hallo",
    "hey",
    "question",
    "questions",
    "invoice",
    "meeting",
    "update",
    "test",
    "info",
    "information",
    "request",
    "thanks",
    "thank you",
    "report",
    "document",
    "documents",
    "file",
    "files",
    "photo",
    "photos",
    "fyi",
    "no subject",
    "(no subject)",
    "(kein betreff)",
    "(inget ämne)",
    "status",
    "reminder",
    "news",
    "newsletter",
    "agenda",
    "minutes",
];

pub fn has_reply_prefix(s: &str) -> bool {
    PREFIX.is_match(s)
}

/// The subject without reply and forward prefixes, spaces collapsed, lower case.
pub(crate) fn base_subject(s: &str) -> String {
    SPACES.replace_all(&PREFIX.replace(s, ""), " ").trim().to_lowercase()
}

fn usable_subject(base: &str) -> bool {
    base.chars().count() >= 6 && !GENERIC.contains(&base) && base.chars().any(char::is_alphabetic)
}

fn norm(s: &str) -> Option<String> {
    let k = s.trim().to_lowercase();
    (!k.is_empty() && k.len() <= MAX_KEY_BYTES).then_some(k)
}

#[derive(Debug, Clone)]
struct Meta {
    subject: String,
    date: i64,
    people: HashSet<String>,
    referenced: bool,
    thread: Option<i64>,
}

fn people_of(from: &str, to: &str, cc: &str) -> HashSet<String> {
    let addrs = |j: &str| -> Vec<String> {
        serde_json::from_str::<Vec<serde_json::Value>>(j)
            .unwrap_or_default()
            .iter()
            .map(|a| a.get("address").and_then(|v| v.as_str()).unwrap_or_default().to_string())
            .collect()
    };
    std::iter::once(from.to_string())
        .chain(addrs(to))
        .chain(addrs(cc))
        .map(|a| a.trim().to_lowercase())
        .filter(|a| a.contains('@'))
        .collect()
}

/// Two messages belong together by subject: the new one has no reply headers, one of them is a reply or forward
/// ("Re: …"), the subjects match without those prefixes and aren't generic, they're at most 60 days apart, and they
/// share someone other than the account's own addresses. (A reply with reply headers is threaded by them; it is never
/// matched here as the reply side, so a real conversation isn't joined to an unrelated one by subject.)
fn same_conversation(a: &Meta, b: &Meta, own: &HashSet<String>) -> bool {
    let base = base_subject(&a.subject);
    if !usable_subject(&base) || base_subject(&b.subject) != base {
        return false;
    }
    if !(has_reply_prefix(&a.subject) || (has_reply_prefix(&b.subject) && !b.referenced)) {
        return false;
    }
    if (a.date - b.date).abs() > WINDOW_MS {
        return false;
    }
    a.people.iter().any(|p| !own.contains(p) && b.people.contains(p))
}

/// Which keys belong together. Some keys are anchors (an existing conversation, a muted key), which [`UnionFind::anchored`]
/// tells for a key's set. A mail sender picks the References headers, so the sets can be long chains of keys:
/// find() walks up in a loop (never recursion, which a chain of tens of thousands of keys could use to overflow the
/// stack and crash the app), and union() hangs the smaller set under the larger, so no chain grows long to begin with.
/// Which key ends up as a set's root does not matter: roots are only used to tell the sets apart.
#[derive(Default)]
struct UnionFind {
    parent: HashMap<String, String>,
    /// How many keys hang under each root (only roots are kept up to date).
    size: HashMap<String, usize>,
    /// Roots whose set holds an anchor (only roots are kept up to date).
    anchors: HashSet<String>,
}

impl UnionFind {
    fn find(&mut self, x: &str) -> String {
        if !self.parent.contains_key(x) {
            self.parent.insert(x.to_string(), x.to_string());
            self.size.insert(x.to_string(), 1);
            return x.to_string();
        }
        // walk up to the root
        let mut root = x.to_string();
        loop {
            let p = &self.parent[&root];
            if *p == root {
                break;
            }
            root = p.clone();
        }
        // then point every key on the way straight at the root, so the next find is one step
        let mut at = x.to_string();
        while at != root {
            let next = self.parent.insert(at, root.clone()).expect("a key on the way up");
            at = next;
        }
        root
    }
    fn union(&mut self, a: &str, b: &str) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra == rb {
            return;
        }
        let (sa, sb) = (self.size[&ra], self.size[&rb]);
        let (small, large) = if sa < sb { (ra, rb) } else { (rb, ra) };
        self.size.remove(&small);
        self.size.insert(large.clone(), sa + sb);
        if self.anchors.remove(&small) {
            self.anchors.insert(large.clone());
        }
        self.parent.insert(small, large);
    }
    /// Marks the set of `x` as holding an anchor.
    fn anchor(&mut self, x: &str) {
        let root = self.find(x);
        self.anchors.insert(root);
    }
    /// Whether the set of `x` holds an anchor.
    fn anchored(&mut self, x: &str) -> bool {
        let root = self.find(x);
        self.anchors.contains(&root)
    }
}

struct Msg {
    id: i64,
    keys: Vec<String>,
    /// The keys it replies to, nearest first (In-Reply-To, then References from the last), then its own Message-ID: the
    /// conversation it joins when it may join only one.
    parents: Vec<String>,
    /// From you, or its sender confirmed: it may join conversations together.
    trusted: bool,
    meta: Meta,
}

#[derive(Default)]
struct Comp {
    ids: Vec<i64>,
    keys: BTreeSet<String>,
    threads: BTreeSet<i64>,
}

/// Gives these messages (of one account) their conversation, merging conversations they bridge. Runs inside the
/// caller's transaction.
pub(crate) fn assign(c: &Connection, account_id: &str, ids: &[i64]) -> rusqlite::Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut msgs = Vec::new();
    {
        let mut q = c.prepare(
            "select id, coalesce(message_id, ''), coalesce(in_reply_to, ''), refs, subject, date, from_addr, to_addrs, cc_addrs, not unverified
             from messages where id = ?1",
        )?;
        for id in ids {
            let row = q.query_row([id], |r| {
                let (mid, irt, refs): (String, String, String) = (r.get(1)?, r.get(2)?, r.get(3)?);
                let refs: Vec<String> = serde_json::from_str(&refs).unwrap_or_default();
                let mut keys = Vec::new();
                for k in [mid.clone(), irt.clone()].iter().chain(&refs).filter_map(|k| norm(k)) {
                    if !keys.contains(&k) {
                        keys.push(k);
                    }
                }
                let mut parents: Vec<String> = Vec::new();
                for k in
                    std::iter::once(&irt).chain(refs.iter().rev()).chain(std::iter::once(&mid)).filter_map(|k| norm(k))
                {
                    if !parents.contains(&k) {
                        parents.push(k);
                    }
                }
                Ok(Msg {
                    id: r.get(0)?,
                    keys,
                    parents,
                    trusted: r.get(9)?,
                    meta: Meta {
                        subject: r.get(4)?,
                        date: r.get(5)?,
                        people: people_of(&r.get::<_, String>(6)?, &r.get::<_, String>(7)?, &r.get::<_, String>(8)?),
                        referenced: !irt.is_empty() || !refs.is_empty(),
                        thread: None,
                    },
                })
            });
            match row {
                Ok(m) => msgs.push(m),
                Err(rusqlite::Error::QueryReturnedNoRows) => {}
                Err(e) => return Err(e),
            }
        }
    }
    // the account's own addresses never count as "someone in common"
    let own: HashSet<String> = {
        let mut q = c.prepare("select lower(email) from identities where account_id = ?1 union select lower(email) from accounts where id = ?1")?;
        q.query_map([account_id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<_>>()?
    };
    let mut known: HashMap<String, i64> = HashMap::new();
    {
        let mut q = c.prepare("select thread_id from thread_keys where account_id = ?1 and msgid = ?2")?;
        for k in msgs.iter().flat_map(|m| &m.keys) {
            if !known.contains_key(k)
                && let Some(t) = q.query_row(params![account_id, k], |r| r.get::<_, i64>(0)).map(Some).or_else(none)?
            {
                known.insert(k.clone(), t);
            }
        }
    }

    // muted keys that belong to no conversation (yet)
    let mut muted_loose: HashSet<String> = HashSet::new();
    {
        let mut q = c.prepare("select 1 from muted_keys where account_id = ?1 and msgid = ?2")?;
        for k in msgs.iter().flat_map(|m| &m.keys) {
            if !known.contains_key(k) && !muted_loose.contains(k) && q.exists(params![account_id, k])? {
                muted_loose.insert(k.clone());
            }
        }
    }

    // connect messages, keys and threads that exist into components: the threads (and muted keys of none) first, as
    // anchors; then what trusted messages say; then the others, each joining at most one anchored set
    let mut uf = UnionFind::default();
    for (k, t) in &known {
        uf.union(&format!("k:{k}"), &format!("t:{t}"));
        uf.anchor(&format!("t:{t}"));
    }
    for k in &muted_loose {
        uf.anchor(&format!("k:{k}"));
    }
    for m in msgs.iter().filter(|m| m.trusted) {
        let mk = format!("m:{}", m.id);
        uf.find(&mk);
        for k in &m.keys {
            uf.union(&mk, &format!("k:{k}"));
        }
    }
    // subject fallback within this batch: messages without reply headers that clearly belong together
    let bases: HashMap<i64, String> = msgs.iter().map(|m| (m.id, base_subject(&m.meta.subject))).collect();
    let loose: Vec<&Msg> = msgs.iter().filter(|m| !m.meta.referenced && usable_subject(&bases[&m.id])).collect();
    {
        // their subject without prefixes is kept (indexed), so later mail finds them without reading everything
        let mut q = c.prepare("update messages set base_subject = ?2 where id = ?1")?;
        for m in &loose {
            q.execute(params![m.id, bases[&m.id]])?;
        }
    }
    let mut by_subject: HashMap<&str, Vec<&Msg>> = HashMap::new();
    for m in &msgs {
        let b = bases[&m.id].as_str();
        if usable_subject(b) {
            by_subject.entry(b).or_default().push(m);
        }
    }
    for a in loose.iter().filter(|m| m.trusted) {
        for b in by_subject.get(bases[&a.id].as_str()).into_iter().flatten().filter(|m| m.trusted) {
            if a.id != b.id && same_conversation(&a.meta, &b.meta, &own) {
                uf.union(&format!("m:{}", a.id), &format!("m:{}", b.id));
            }
        }
    }
    let mut left_out: HashMap<i64, HashSet<String>> = HashMap::new();
    for m in msgs.iter().filter(|m| !m.trusted) {
        let mk = format!("m:{}", m.id);
        uf.find(&mk);
        // the sets its keys are in now, and which hold an anchor
        let roots: Vec<(String, bool)> = m
            .keys
            .iter()
            .map(|k| {
                let key = format!("k:{k}");
                (uf.find(&key), uf.anchored(&key))
            })
            .collect();
        let anchored: HashSet<&String> = roots.iter().filter(|(_, a)| *a).map(|(r, _)| r).collect();
        let chosen = if anchored.len() > 1 {
            m.parents
                .iter()
                .find_map(|p| m.keys.iter().position(|k| k == p).filter(|&i| roots[i].1).map(|i| roots[i].0.clone()))
                .or_else(|| roots.iter().find(|r| r.1).map(|r| r.0.clone()))
        } else {
            None
        };
        for (k, (root, is_anchored)) in m.keys.iter().zip(&roots) {
            if chosen.as_ref().is_some_and(|c| *is_anchored && root != c) {
                left_out.entry(m.id).or_default().insert(k.clone());
            } else {
                uf.union(&mk, &format!("k:{k}"));
            }
        }
    }
    for a in &loose {
        for b in by_subject.get(bases[&a.id].as_str()).into_iter().flatten() {
            if a.id == b.id || (a.trusted && b.trusted) || !same_conversation(&a.meta, &b.meta, &own) {
                continue;
            }
            let (ma, mb) = (format!("m:{}", a.id), format!("m:{}", b.id));
            // a message not trusted joins at most one anchored set, by subject too
            if uf.find(&ma) != uf.find(&mb) && uf.anchored(&ma) && uf.anchored(&mb) {
                continue;
            }
            uf.union(&ma, &mb);
        }
    }

    let mut comps: HashMap<String, Comp> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for m in &msgs {
        let root = uf.find(&format!("m:{}", m.id));
        if !comps.contains_key(&root) {
            order.push(root.clone());
        }
        let comp = comps.entry(root).or_default();
        comp.ids.push(m.id);
        let skip = left_out.get(&m.id);
        comp.keys.extend(m.keys.iter().filter(|k| !skip.is_some_and(|s| s.contains(*k))).cloned());
    }
    for (k, t) in &known {
        let root = uf.find(&format!("k:{k}"));
        if let Some(comp) = comps.get_mut(&root) {
            comp.threads.insert(*t);
        }
    }

    // subject fallback against earlier mail: a conversation that would start fresh may belong to one already here
    let by_id: HashMap<i64, &Msg> = msgs.iter().map(|m| (m.id, m)).collect();
    // (a set with a muted key of no conversation stays as it is: joining one by subject would mute it)
    let mut looking_roots: Vec<&String> = Vec::new();
    for r in &order {
        if comps[r].threads.is_empty() && !uf.anchored(r) {
            looking_roots.push(r);
        }
    }
    let looking: Vec<&Msg> = looking_roots
        .iter()
        .copied()
        .flat_map(|r| comps[r].ids.iter().map(|id| by_id[id]))
        .filter(|m| !m.meta.referenced && usable_subject(&bases[&m.id]))
        .collect();
    // a reply may join any earlier message with its subject; a first message only an earlier reply
    let any_for: HashSet<&str> =
        looking.iter().filter(|m| has_reply_prefix(&m.meta.subject)).map(|m| bases[&m.id].as_str()).collect();
    let replies_for: HashSet<&str> = looking
        .iter()
        .filter(|m| !has_reply_prefix(&m.meta.subject))
        .map(|m| bases[&m.id].as_str())
        .filter(|b| !any_for.contains(b))
        .collect();
    if !any_for.is_empty() || !replies_for.is_empty() {
        let lo = msgs.iter().map(|m| m.meta.date).min().unwrap_or(0) - WINDOW_MS;
        let hi = msgs.iter().map(|m| m.meta.date).max().unwrap_or(0) + WINDOW_MS;
        let mine: HashSet<i64> = msgs.iter().map(|m| m.id).collect();
        let mut earlier: HashMap<String, Vec<Meta>> = HashMap::new();
        let mut q = c.prepare(&format!(
            "select m.id, m.thread_id, m.subject, m.date, m.from_addr, m.to_addrs, m.cc_addrs from messages m join folders f on f.id = m.folder_id
             where m.base_subject = ?1 and f.account_id = ?2 and m.thread_id is not null and {READABLE} and m.date between ?3 and ?4
             limit 5000"
        ))?;
        for base in any_for.iter().chain(replies_for.iter()) {
            let reply_only = replies_for.contains(base);
            let rows = q.query_map(params![base, account_id, lo, hi], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    Meta {
                        thread: Some(r.get(1)?),
                        subject: r.get(2)?,
                        date: r.get(3)?,
                        people: people_of(&r.get::<_, String>(4)?, &r.get::<_, String>(5)?, &r.get::<_, String>(6)?),
                        referenced: false,
                    },
                ))
            })?;
            for row in rows {
                let (id, meta) = row?;
                if mine.contains(&id) || (reply_only && !has_reply_prefix(&meta.subject)) {
                    continue;
                }
                earlier.entry(base.to_string()).or_default().push(meta);
            }
        }
        for root in &looking_roots {
            let root = *root;
            if !comps[root].threads.is_empty() {
                continue;
            }
            let ids = comps[root].ids.clone();
            for id in ids {
                let m = by_id[&id];
                if m.meta.referenced {
                    continue;
                }
                let hit = earlier.get(&bases[&id]).and_then(|e| e.iter().find(|e| same_conversation(&m.meta, e, &own)));
                if let Some(t) = hit.and_then(|h| h.thread) {
                    comps.get_mut(root).expect("a component").threads.insert(t);
                    break;
                }
            }
        }
    }

    let mut set_thread = c.prepare("update messages set thread_id = ?2 where id = ?1")?;
    let mut set_key = c.prepare(
        "insert into thread_keys (account_id, msgid, thread_id) values (?1, ?2, ?3)
         on conflict (account_id, msgid) do update set thread_id = excluded.thread_id",
    )?;
    for root in &order {
        let comp = &comps[root];
        let canon = match comp.threads.first() {
            Some(t) => *t,
            None => {
                c.execute("insert into thread_ids default values", [])?;
                c.last_insert_rowid()
            }
        };
        let others: Vec<i64> = comp.threads.iter().skip(1).copied().collect();
        if !others.is_empty() {
            // this batch bridges separate threads: merge them into the oldest
            let marks = vec!["?"; others.len()].join(",");
            let mut args: Vec<i64> = vec![canon];
            args.extend(&others);
            c.execute(
                &format!(
                    "update messages set thread_id = ?1 where thread_id in ({marks}) and folder_id in (select id from folders where account_id = '{}')",
                    account_id.replace('\'', "''")
                ),
                params_from_iter(args.iter()),
            )?;
            let mut args: Vec<rusqlite::types::Value> = vec![canon.into(), account_id.to_string().into()];
            args.extend(others.iter().map(|o| (*o).into()));
            c.execute(
                &format!(
                    "update thread_keys set thread_id = ?1 where account_id = ?2 and thread_id in ({})",
                    vec!["?"; others.len()].join(",")
                ),
                params_from_iter(args),
            )?;
        }
        for id in &comp.ids {
            set_thread.execute(params![id, canon])?;
        }
        for k in &comp.keys {
            set_key.execute(params![account_id, k, canon])?;
        }
    }
    Ok(())
}

fn none<T>(e: rusqlite::Error) -> rusqlite::Result<Option<T>> {
    match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        e => Err(e),
    }
}

/// Threads everything of an account that has no thread yet (rows left from an interrupted sync), 1000 at a time.
pub(crate) fn backfill(c: &mut Connection, account_id: &str) -> rusqlite::Result<usize> {
    let mut total = 0;
    loop {
        let ids: Vec<i64> = {
            let mut q = c.prepare(
                "select m.id from messages m join folders f on f.id = m.folder_id where f.account_id = ?1 and m.thread_id is null
                 order by m.id limit 1000",
            )?;
            q.query_map([account_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        if ids.is_empty() {
            return Ok(total);
        }
        let tx = c.transaction()?;
        assign(&tx, account_id, &ids)?;
        tx.commit()?;
        total += ids.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(subject: &str, days: i64, people: &[&str], referenced: bool) -> Meta {
        Meta {
            subject: subject.into(),
            date: days * 86_400_000,
            people: people.iter().map(|p| p.to_string()).collect(),
            referenced,
            thread: None,
        }
    }

    /// Joining 100,000 new keys one by one to the same message used to make a chain of
    /// 100,000 links, and find() recursed once per link until the stack overflowed and the app aborted.
    #[test]
    fn a_long_chain_of_references_does_not_overflow_the_stack() {
        let start = std::time::Instant::now();
        let mut uf = UnionFind::default();
        for i in 0..100_000 {
            uf.union("m:1", &format!("k:{i}"));
        }
        let root = uf.find("m:1");
        assert_eq!(uf.find("k:0"), root);
        assert_eq!(uf.find("k:99999"), root);
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
    }

    use crate::followups::tests::{add, db};

    /// Stores a message whose sender could (not) be confirmed, without threading it; returns its id.
    fn put(c: &Connection, uid: i64, mid: &str, irt: &str, refs: &[&str], unverified: bool) -> i64 {
        c.execute(
            "insert into messages (folder_id, uid, message_id, in_reply_to, refs, subject, from_name, from_addr, to_addrs, cc_addrs, date, flags, seen, flagged, size, has_attachments, search_text, unverified)
             values (1, ?1, ?2, nullif(?3, ''), ?4, 'Re: Offert', '', 'bo@y.test', '[]', '[]', 5000, '[]', 0, 0, 1, 0, '', ?5)",
            params![uid, mid, irt, serde_json::to_string(refs).unwrap(), unverified],
        )
        .unwrap();
        c.last_insert_rowid()
    }
    fn thread(c: &Connection, id: i64) -> i64 {
        c.query_row("select thread_id from messages where id = ?1", [id], |r| r.get(0)).unwrap()
    }
    fn key_thread(c: &Connection, key: &str) -> i64 {
        c.query_row("select thread_id from thread_keys where account_id = 'a' and msgid = ?1", [key], |r| r.get(0))
            .unwrap()
    }

    /// Two conversations already here: Ann's (<a1@y.test>) and Eva's (<e1@y.test>), and their message ids.
    fn two(c: &Connection) -> (i64, i64) {
        (
            add(c, 1, 1, "<a1@y.test>", "", &[], "ann@y.test", 1_000),
            add(c, 1, 2, "<e1@y.test>", "", &[], "eva@y.test", 1_000),
        )
    }

    #[test]
    fn an_unconfirmed_message_cannot_join_two_conversations() {
        let c = db();
        let (ann, eva) = two(&c);
        assert_ne!(thread(&c, ann), thread(&c, eva));
        // it names both, replying to Eva's: it joins Eva's, and Ann's stays apart, its key where it was
        let m = put(&c, 3, "<x1@forged.test>", "<e1@y.test>", &["<a1@y.test>", "<e1@y.test>"], true);
        assign(&c, "a", &[m]).unwrap();
        assert_eq!(thread(&c, m), thread(&c, eva));
        assert_ne!(thread(&c, ann), thread(&c, eva));
        assert_eq!(key_thread(&c, "<a1@y.test>"), thread(&c, ann));
        // without In-Reply-To, the nearest reference decides
        let n = put(&c, 4, "<x2@forged.test>", "", &["<e1@y.test>", "<a1@y.test>"], true);
        assign(&c, "a", &[n]).unwrap();
        assert_eq!(thread(&c, n), thread(&c, ann));
        assert_ne!(thread(&c, ann), thread(&c, eva));
    }

    #[test]
    fn a_confirmed_or_own_message_still_joins_them() {
        let c = db();
        let (ann, eva) = two(&c);
        let m = put(&c, 3, "<x1@y.test>", "<e1@y.test>", &["<a1@y.test>", "<e1@y.test>"], false);
        assign(&c, "a", &[m]).unwrap();
        assert_eq!(thread(&c, ann), thread(&c, eva));
        assert_eq!(thread(&c, m), thread(&c, ann));
    }

    #[test]
    fn an_unconfirmed_reply_threads_as_before() {
        let c = db();
        let (ann, _) = two(&c);
        let m = put(&c, 3, "<r1@y.test>", "<a1@y.test>", &["<a1@y.test>"], true);
        assign(&c, "a", &[m]).unwrap();
        assert_eq!(thread(&c, m), thread(&c, ann));
        // and a reply to that reply, whose own parent is new to the conversation
        let n = put(&c, 4, "<r2@y.test>", "<r1@y.test>", &["<a1@y.test>", "<r1@y.test>"], true);
        assign(&c, "a", &[n]).unwrap();
        assert_eq!(thread(&c, n), thread(&c, ann));
    }

    #[test]
    fn unconfirmed_messages_together_cannot_join_two_conversations() {
        let c = db();
        let (ann, eva) = two(&c);
        // each names one of them and a key they share, arriving in one batch
        let m = put(&c, 3, "<x1@forged.test>", "<a1@y.test>", &["<a1@y.test>", "<shared@forged.test>"], true);
        let n = put(&c, 4, "<x2@forged.test>", "<e1@y.test>", &["<shared@forged.test>", "<e1@y.test>"], true);
        assign(&c, "a", &[m, n]).unwrap();
        assert_ne!(thread(&c, ann), thread(&c, eva));
        assert_eq!(thread(&c, m), thread(&c, ann));
        assert_eq!(thread(&c, n), thread(&c, eva));
    }

    #[test]
    fn a_mute_does_not_spread_through_an_unconfirmed_message() {
        let c = db();
        let (ann, eva) = two(&c);
        // Ann's conversation is muted, and so is a key of no conversation
        c.execute_batch(
            "insert into muted_keys (account_id, msgid, muted_at) values ('a', '<a1@y.test>', 0), ('a', '<lone@y.test>', 0);",
        )
        .unwrap();
        let muted = |c: &Connection, t: i64| !crate::mute::muted_threads(c, "a", &[t]).unwrap().is_empty();
        assert!(muted(&c, thread(&c, ann)) && !muted(&c, thread(&c, eva)));
        let m = put(&c, 3, "<x1@forged.test>", "<e1@y.test>", &["<a1@y.test>", "<lone@y.test>", "<e1@y.test>"], true);
        assign(&c, "a", &[m]).unwrap();
        assert_eq!(thread(&c, m), thread(&c, eva));
        assert!(!muted(&c, thread(&c, eva)), "Eva's conversation was muted");
        // replying to the muted one, it is muted itself, and Eva's is still not
        let n = put(&c, 4, "<x2@forged.test>", "<a1@y.test>", &["<e1@y.test>", "<a1@y.test>"], true);
        assign(&c, "a", &[n]).unwrap();
        assert_eq!(thread(&c, n), thread(&c, ann));
        assert!(muted(&c, thread(&c, n)) && !muted(&c, thread(&c, eva)));
        // a key of no conversation joins one only through a message that may join them
        let o = put(&c, 5, "<x3@forged.test>", "<lone@y.test>", &["<lone@y.test>"], true);
        assign(&c, "a", &[o]).unwrap();
        assert!(muted(&c, thread(&c, o)));
        assert_ne!(thread(&c, o), thread(&c, eva));
    }

    #[test]
    fn subjects() {
        assert_eq!(base_subject("Re: AW:  Fwd[2]: Offert   till Bo"), "offert till bo");
        assert_eq!(base_subject("SV: Re[3]: Möte"), "möte");
        assert!(has_reply_prefix(" re : x") && !has_reply_prefix("Rebus"));
        assert!(
            !usable_subject("hej")
                && !usable_subject("meeting")
                && !usable_subject("123456")
                && usable_subject("offert till bo")
        );
        let own: HashSet<String> = ["me@x.test".to_string()].into();
        let first = meta("Offert till Bo", 0, &["me@x.test", "bo@y.test"], false);
        let reply = meta("Re: Offert till Bo", 3, &["bo@y.test", "me@x.test"], false);
        assert!(same_conversation(&reply, &first, &own));
        // only the account's own address in common
        assert!(!same_conversation(&meta("Re: Offert till Bo", 3, &["me@x.test", "eva@z.test"], false), &first, &own));
        // too far apart, or neither a reply
        assert!(!same_conversation(&meta("Re: Offert till Bo", 90, &["bo@y.test"], false), &first, &own));
        assert!(!same_conversation(&meta("Offert till Bo", 3, &["bo@y.test"], false), &first, &own));
        // a first message joins an earlier reply only when that reply had no reply headers
        assert!(same_conversation(&first, &meta("Re: Offert till Bo", 1, &["bo@y.test"], false), &own));
        assert!(!same_conversation(&first, &meta("Re: Offert till Bo", 1, &["bo@y.test"], true), &own));
    }
}
