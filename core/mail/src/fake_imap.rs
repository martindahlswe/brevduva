//! For tests: an IMAP server kept in memory, on 127.0.0.1 at a port of its own. Unlike [`crate::scripted`], which plays
//! back answers in a fixed order, it keeps folders and messages and answers whatever it is asked, so a test can change
//! the mailbox "elsewhere" between syncs (new mail, flags, deletions, a new UIDVALIDITY), cut a connection at a chosen
//! command, and then look at what the client did to the mailbox. Here and in other crates' tests (the `test-support`
//! feature), never in the app.
//!
//! It speaks enough IMAP4rev1 for Brevduva (UIDPLUS, MOVE, UNSELECT, IDLE, NAMESPACE, SPECIAL-USE, ENABLE, CONDSTORE and
//! QRESYNC), loosely: a command it doesn't know is answered OK, and nothing is checked that a real server would refuse.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::Server;

/// What the server offers unless told otherwise ([`FakeImap::with_capabilities`]).
pub const CAPABILITIES: &[&str] =
    &["UIDPLUS", "MOVE", "UNSELECT", "IDLE", "NAMESPACE", "SPECIAL-USE", "ENABLE", "CONDSTORE", "QRESYNC"];

/// A message in a folder.
#[derive(Debug, Clone)]
pub struct Message {
    pub uid: u32,
    pub flags: Vec<String>,
    pub raw: Vec<u8>,
    pub modseq: u64,
    pub internal_date: brevduva_time::Timestamp,
}

/// A folder: its UIDVALIDITY, next UID, highest mod-sequence, role, messages (by UID) and what was expunged when
/// (for QRESYNC's VANISHED).
#[derive(Debug, Clone)]
pub struct Folder {
    pub uid_validity: u32,
    pub uid_next: u32,
    pub highest_modseq: u64,
    pub special_use: Option<String>,
    pub messages: Vec<Message>,
    expunged: Vec<(u32, u64)>,
}

impl Folder {
    fn new(uid_validity: u32, special_use: Option<&str>) -> Folder {
        Folder {
            uid_validity,
            uid_next: 1,
            highest_modseq: 1,
            special_use: special_use.map(str::to_string),
            messages: Vec::new(),
            expunged: Vec::new(),
        }
    }

    fn add(&mut self, raw: &[u8], flags: Vec<String>, internal_date: brevduva_time::Timestamp) -> u32 {
        let uid = self.uid_next;
        self.uid_next += 1;
        self.highest_modseq += 1;
        self.messages.push(Message { uid, flags, raw: raw.to_vec(), modseq: self.highest_modseq, internal_date });
        uid
    }

    /// Removes the messages at these indexes; their (sequence number, UID), last first, as EXPUNGE responses go.
    fn remove(&mut self, mut at: Vec<usize>) -> Vec<(usize, u32)> {
        at.sort_unstable_by(|a, b| b.cmp(a));
        at.dedup();
        let mut out = Vec::new();
        for i in at {
            let m = self.messages.remove(i);
            self.highest_modseq += 1;
            self.expunged.push((m.uid, self.highest_modseq));
            out.push((i + 1, m.uid));
        }
        out
    }

    fn max_uid(&self) -> u32 {
        self.messages.last().map_or(0, |m| m.uid)
    }
}

#[derive(Default)]
struct State {
    caps: Vec<String>,
    folders: BTreeMap<String, Folder>,
    commands: Vec<String>,
    /// Command prefixes at which the server closes the connection without answering (each once).
    hang_ups: Vec<String>,
    /// Command prefixes the server answers NO, with this text (each once).
    refusals: Vec<(String, String)>,
    connections: usize,
}

/// The server. Clones share it.
#[derive(Clone)]
pub struct FakeImap {
    pub port: u16,
    state: Arc<Mutex<State>>,
    changed: Arc<tokio::sync::watch::Sender<u64>>,
}

impl FakeImap {
    /// A server with [`CAPABILITIES`] and an empty INBOX (UIDVALIDITY 1).
    pub async fn start() -> FakeImap {
        Self::with_capabilities(CAPABILITIES).await
    }

    /// A server offering these capabilities (besides IMAP4rev1), with an empty INBOX (UIDVALIDITY 1).
    pub async fn with_capabilities(caps: &[&str]) -> FakeImap {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let mut state = State { caps: caps.iter().map(|c| c.to_string()).collect(), ..State::default() };
        state.folders.insert("INBOX".into(), Folder::new(1, None));
        let fake =
            FakeImap { port, state: Arc::new(Mutex::new(state)), changed: Arc::new(tokio::sync::watch::channel(0).0) };
        let server = fake.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                server.lock().connections += 1;
                tokio::spawn(server.clone().serve(tcp));
            }
        });
        fake
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Wakes connections in IDLE, as a real server tells them of a change.
    fn touch(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// The server to connect to it with: no encryption, user "u", password "p".
    pub fn server(&self) -> Server {
        crate::scripted::server(self.port)
    }

    /// Adds a folder (a role such as "\\Sent" or none).
    pub fn add_folder(&self, path: &str, special_use: Option<&str>, uid_validity: u32) {
        self.lock().folders.insert(path.to_string(), Folder::new(uid_validity, special_use));
    }

    /// New mail in `path` (received now): its UID.
    pub fn deliver(&self, path: &str, raw: &[u8], flags: &[&str]) -> u32 {
        self.deliver_dated(path, raw, flags, brevduva_time::Timestamp::now())
    }

    /// New mail in `path`, received at `date`: its UID.
    pub fn deliver_dated(&self, path: &str, raw: &[u8], flags: &[&str], date: brevduva_time::Timestamp) -> u32 {
        let uid = self.lock().folders.get_mut(path).expect("a folder").add(
            raw,
            flags.iter().map(|f| f.to_string()).collect(),
            date,
        );
        self.touch();
        uid
    }

    /// Another client set a message's flags.
    pub fn set_flags(&self, path: &str, uid: u32, flags: &[&str]) {
        {
            let mut st = self.lock();
            let f = st.folders.get_mut(path).expect("a folder");
            f.highest_modseq += 1;
            let modseq = f.highest_modseq;
            let m = f.messages.iter_mut().find(|m| m.uid == uid).expect("a message");
            m.flags = flags.iter().map(|f| f.to_string()).collect();
            m.modseq = modseq;
        }
        self.touch();
    }

    /// Another client deleted a message for good.
    pub fn expunge(&self, path: &str, uid: u32) {
        {
            let mut st = self.lock();
            let f = st.folders.get_mut(path).expect("a folder");
            let at: Vec<usize> = f.messages.iter().position(|m| m.uid == uid).into_iter().collect();
            f.remove(at);
        }
        self.touch();
    }

    /// Another client deleted a folder.
    pub fn delete_folder(&self, path: &str) {
        self.lock().folders.remove(path);
        self.touch();
    }

    /// The folder was rebuilt on the server: a new UIDVALIDITY, and its messages numbered from 1 again.
    pub fn renumber(&self, path: &str, uid_validity: u32) {
        {
            let mut st = self.lock();
            let f = st.folders.get_mut(path).expect("a folder");
            f.uid_validity = uid_validity;
            f.highest_modseq += 1;
            f.expunged.clear();
            let modseq = f.highest_modseq;
            for (i, m) in f.messages.iter_mut().enumerate() {
                m.uid = i as u32 + 1;
                m.modseq = modseq;
            }
            f.uid_next = f.messages.len() as u32 + 1;
        }
        self.touch();
    }

    /// The UIDs in a folder, in order.
    pub fn uids(&self, path: &str) -> Vec<u32> {
        self.lock().folders.get(path).map(|f| f.messages.iter().map(|m| m.uid).collect()).unwrap_or_default()
    }

    /// A message's flags, if it is there.
    pub fn flags(&self, path: &str, uid: u32) -> Option<Vec<String>> {
        self.lock().folders.get(path)?.messages.iter().find(|m| m.uid == uid).map(|m| m.flags.clone())
    }

    /// The messages in a folder.
    pub fn messages(&self, path: &str) -> Vec<Message> {
        self.lock().folders.get(path).map(|f| f.messages.clone()).unwrap_or_default()
    }

    /// A folder's UIDVALIDITY, if there is such a folder.
    pub fn uid_validity(&self, path: &str) -> Option<u32> {
        self.lock().folders.get(path).map(|f| f.uid_validity)
    }

    /// Every command the server got, without its tag (a literal shown as `{size}`), oldest first.
    pub fn commands(&self) -> Vec<String> {
        self.lock().commands.clone()
    }

    pub fn clear_commands(&self) {
        self.lock().commands.clear();
    }

    /// How many connections were made to it.
    pub fn connections(&self) -> usize {
        self.lock().connections
    }

    /// The next command starting with `prefix` (such as "UID FETCH") makes the server close the connection without
    /// answering: a connection lost in the middle of something.
    pub fn hang_up_at(&self, prefix: &str) {
        self.lock().hang_ups.push(prefix.to_ascii_uppercase());
    }

    /// The next command starting with `prefix` is answered NO with `text` (which may start with a response code).
    pub fn refuse_next(&self, prefix: &str, text: &str) {
        self.lock().refusals.push((prefix.to_ascii_uppercase(), text.to_string()));
    }

    async fn serve(self, tcp: TcpStream) {
        let (r, mut w) = tcp.into_split();
        let mut r = BufReader::new(r);
        let greeting = format!("* OK [CAPABILITY {}] fake IMAP ready\r\n", self.capability_list());
        if w.write_all(greeting.as_bytes()).await.is_err() {
            return;
        }
        let mut conn = Conn::default();
        loop {
            let Some((text, literals)) = read_command(&mut r, &mut w).await else { return };
            let (tag, rest) = text.split_once(' ').unwrap_or((text.as_str(), ""));
            let (tag, rest) = (tag.to_string(), rest.to_string());
            let upper = rest.to_ascii_uppercase();
            let refusal = {
                let mut st = self.lock();
                st.commands.push(shown(&rest, &literals));
                if let Some(i) = st.hang_ups.iter().position(|p| upper.starts_with(p.as_str())) {
                    st.hang_ups.remove(i);
                    return;
                }
                st.refusals.iter().position(|(p, _)| upper.starts_with(p.as_str())).map(|i| st.refusals.remove(i).1)
            };
            if let Some(text) = refusal {
                if w.write_all(format!("{tag} NO {text}\r\n").as_bytes()).await.is_err() {
                    return;
                }
                continue;
            }
            if upper == "IDLE" {
                if !self.idle(&tag, &conn, &mut r, &mut w).await {
                    return;
                }
                continue;
            }
            let (out, close) = {
                let mut st = self.lock();
                let caps = self.capability_list_of(&st);
                answer(&mut st, &mut conn, &caps, &tag, &rest, &literals)
            };
            if w.write_all(&out).await.is_err() || close {
                return;
            }
        }
    }

    /// IDLE until DONE, saying how many messages the open folder has whenever the mailbox changes. Whether the
    /// connection is still there.
    async fn idle(
        &self,
        tag: &str,
        conn: &Conn,
        r: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
        w: &mut tokio::net::tcp::OwnedWriteHalf,
    ) -> bool {
        let mut changes = self.changed.subscribe();
        changes.borrow_and_update();
        if w.write_all(b"+ idling\r\n").await.is_err() {
            return false;
        }
        let mut line = Vec::new();
        loop {
            tokio::select! {
                n = r.read_until(b'\n', &mut line) => {
                    if !matches!(n, Ok(n) if n > 0) {
                        return false;
                    }
                    let done = String::from_utf8_lossy(&line).trim_end().to_string();
                    let hang_up = {
                        let mut st = self.lock();
                        st.commands.push(done.clone());
                        let at = st.hang_ups.iter().position(|p| done.to_ascii_uppercase().starts_with(p.as_str()));
                        at.map(|i| st.hang_ups.remove(i)).is_some()
                    };
                    if hang_up {
                        return false;
                    }
                    return w.write_all(format!("{tag} OK idle done\r\n").as_bytes()).await.is_ok();
                }
                c = changes.changed() => {
                    if c.is_err() {
                        return false;
                    }
                    let exists = conn.selected.as_ref().and_then(|p| self.lock().folders.get(p).map(|f| f.messages.len())).unwrap_or(0);
                    if w.write_all(format!("* {exists} EXISTS\r\n").as_bytes()).await.is_err() {
                        return false;
                    }
                }
            }
        }
    }

    fn capability_list(&self) -> String {
        self.capability_list_of(&self.lock())
    }

    fn capability_list_of(&self, st: &State) -> String {
        std::iter::once("IMAP4rev1".to_string()).chain(st.caps.iter().cloned()).collect::<Vec<_>>().join(" ")
    }
}

/// One connection's state.
#[derive(Default)]
struct Conn {
    selected: Option<String>,
    read_only: bool,
    qresync: bool,
}

/// One command: its line, a literal standing as "\0<index>\0", and the literals. None when the connection ended.
async fn read_command(
    r: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    w: &mut tokio::net::tcp::OwnedWriteHalf,
) -> Option<(String, Vec<Vec<u8>>)> {
    let (mut text, mut literals) = (String::new(), Vec::new());
    loop {
        let mut line = Vec::new();
        if r.read_until(b'\n', &mut line).await.ok()? == 0 {
            return None;
        }
        let line = String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string();
        let literal = line.strip_suffix('}').and_then(|l| l.rsplit_once('{')).and_then(|(before, n)| {
            let (n, plus) = n.strip_suffix('+').map_or((n, false), |n| (n, true));
            Some((before.strip_suffix('~').unwrap_or(before).to_string(), n.parse::<usize>().ok()?, plus))
        });
        let Some((before, n, plus)) = literal else {
            text.push_str(&line);
            return Some((text, literals));
        };
        text.push_str(&before);
        text.push_str(&format!("\0{}\0", literals.len()));
        if !plus {
            w.write_all(b"+ go ahead\r\n").await.ok()?;
        }
        let mut data = vec![0; n];
        r.read_exact(&mut data).await.ok()?;
        literals.push(data);
    }
}

/// A command as logged: its literals as `{size}`.
fn shown(text: &str, literals: &[Vec<u8>]) -> String {
    let mut out = String::new();
    for (i, part) in text.split('\0').enumerate() {
        if i % 2 == 1 {
            out.push_str(&format!(
                "{{{}}}",
                part.parse::<usize>().ok().and_then(|n| literals.get(n)).map_or(0, Vec::len)
            ));
        } else {
            out.push_str(part);
        }
    }
    out
}

#[derive(Debug, Clone)]
enum Tok {
    Atom(String),
    Str(Vec<u8>),
    List(Vec<Tok>),
}

impl Tok {
    fn text(&self) -> String {
        match self {
            Tok::Atom(a) => a.clone(),
            Tok::Str(s) => String::from_utf8_lossy(s).into_owned(),
            Tok::List(_) => String::new(),
        }
    }

    fn upper(&self) -> String {
        self.text().to_ascii_uppercase()
    }

    fn list(&self) -> &[Tok] {
        match self {
            Tok::List(l) => l,
            _ => std::slice::from_ref(self),
        }
    }
}

/// The words of a command: atoms (a `[...]` section kept whole), strings (quoted or literal) and lists.
fn tokens(b: &[u8], i: &mut usize, literals: &[Vec<u8>]) -> Vec<Tok> {
    let mut out = Vec::new();
    while *i < b.len() {
        match b[*i] {
            b' ' => *i += 1,
            b')' => {
                *i += 1;
                return out;
            }
            b'(' => {
                *i += 1;
                out.push(Tok::List(tokens(b, i, literals)));
            }
            b'"' => {
                *i += 1;
                let mut v = Vec::new();
                while *i < b.len() && b[*i] != b'"' {
                    if b[*i] == b'\\' {
                        *i += 1;
                    }
                    if *i < b.len() {
                        v.push(b[*i]);
                        *i += 1;
                    }
                }
                *i += 1;
                out.push(Tok::Str(v));
            }
            0 => {
                *i += 1;
                let start = *i;
                while *i < b.len() && b[*i] != 0 {
                    *i += 1;
                }
                let n: usize = String::from_utf8_lossy(&b[start..*i]).parse().unwrap_or(0);
                *i += 1;
                out.push(Tok::Str(literals.get(n).cloned().unwrap_or_default()));
            }
            _ => {
                let (start, mut depth) = (*i, 0);
                while *i < b.len() {
                    match b[*i] {
                        b'[' => depth += 1,
                        b']' => depth -= 1,
                        b' ' | b'(' | b')' if depth == 0 => break,
                        _ => {}
                    }
                    *i += 1;
                }
                out.push(Tok::Atom(String::from_utf8_lossy(&b[start..*i]).into_owned()));
            }
        }
    }
    out
}

fn folder_name(t: &Tok) -> String {
    let name = t.text();
    if name.eq_ignore_ascii_case("INBOX") { "INBOX".into() } else { name }
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Whether `n` is in a sequence set such as "1:4,7,9:*", `*` standing for `star`.
fn in_set(set: &str, n: u32, star: u32) -> bool {
    set.split(',').any(|part| {
        let (a, b) = part.split_once(':').unwrap_or((part, part));
        let v = |x: &str| if x == "*" { star } else { x.parse().unwrap_or(0) };
        let (a, b) = (v(a), v(b));
        (a.min(b)..=a.max(b)).contains(&n)
    })
}

/// The header (with its blank line) and the body of a message.
fn split_message(raw: &[u8]) -> (&[u8], &[u8]) {
    match raw.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(i) => (&raw[..i + 4], &raw[i + 4..]),
        None => (raw, &[]),
    }
}

/// The header fields named (or, `not`, all but those), with a blank line after them.
fn header_fields(raw: &[u8], names: &[String], not: bool) -> Vec<u8> {
    let (header, _) = split_message(raw);
    let text = String::from_utf8_lossy(header);
    let mut fields: Vec<String> = Vec::new();
    for line in text.split("\r\n").filter(|l| !l.is_empty()) {
        match (line.starts_with([' ', '\t']), fields.last_mut()) {
            (true, Some(last)) => {
                last.push_str("\r\n");
                last.push_str(line);
            }
            _ => fields.push(line.to_string()),
        }
    }
    let mut out = String::new();
    for f in fields {
        let name = f.split(':').next().unwrap_or("").trim().to_ascii_uppercase();
        if names.contains(&name) != not {
            out.push_str(&f);
            out.push_str("\r\n");
        }
    }
    out.push_str("\r\n");
    out.into_bytes()
}

/// The value of a header field of a message, if it has it.
fn header_value(raw: &[u8], name: &str) -> Option<String> {
    let block = header_fields(raw, &[name.to_ascii_uppercase()], false);
    let text = String::from_utf8_lossy(&block).into_owned();
    let (_, value) = text.split_once(':')?;
    Some(value.replace("\r\n", "").trim().to_string())
}

fn flag_list(flags: &[String]) -> String {
    format!("({})", flags.join(" "))
}

fn imap_date(d: &brevduva_time::Timestamp) -> String {
    brevduva_time::format_utc(d.as_millisecond(), "%d-%b-%Y %H:%M:%S +0000")
}

/// The answer to one command (not IDLE), and whether the connection ends after it.
fn answer(st: &mut State, conn: &mut Conn, caps: &str, tag: &str, rest: &str, literals: &[Vec<u8>]) -> (Vec<u8>, bool) {
    let mut i = 0;
    let toks = tokens(rest.as_bytes(), &mut i, literals);
    let Some(first) = toks.first() else { return (format!("{tag} BAD empty\r\n").into_bytes(), false) };
    let verb = first.upper();
    let (uid, verb, args) =
        if verb == "UID" && toks.len() > 1 { (true, toks[1].upper(), &toks[2..]) } else { (false, verb, &toks[1..]) };
    let ok = |text: &str| format!("{tag} OK {text}\r\n").into_bytes();
    match verb.as_str() {
        "CAPABILITY" => (format!("* CAPABILITY {caps}\r\n{tag} OK done\r\n").into_bytes(), false),
        "LOGIN" | "AUTHENTICATE" => (ok(&format!("[CAPABILITY {caps}] signed in")), false),
        "LOGOUT" => (format!("* BYE see you\r\n{tag} OK bye\r\n").into_bytes(), true),
        "ID" => (format!("* ID NIL\r\n{tag} OK done\r\n").into_bytes(), false),
        "NAMESPACE" => (format!("* NAMESPACE ((\"\" \"/\")) NIL NIL\r\n{tag} OK done\r\n").into_bytes(), false),
        "ENABLE" => {
            let on: Vec<String> = args.iter().map(Tok::upper).filter(|c| st.caps.contains(c)).collect();
            conn.qresync |= on.iter().any(|c| c == "QRESYNC");
            (format!("* ENABLED {}\r\n{tag} OK done\r\n", on.join(" ")).into_bytes(), false)
        }
        "LIST" | "LSUB" => {
            let mut out = String::new();
            for (path, f) in &st.folders {
                let role = f.special_use.as_deref().map(|r| format!(" {r}")).unwrap_or_default();
                out.push_str(&format!("* {verb} (\\HasNoChildren{role}) \"/\" {}\r\n", quoted(path)));
            }
            out.push_str(&format!("{tag} OK done\r\n"));
            (out.into_bytes(), false)
        }
        "STATUS" => {
            let Some(f) = args.first().map(folder_name).and_then(|p| st.folders.get(&p).map(|f| (p, f))) else {
                return (format!("{tag} NO [NONEXISTENT] no such folder\r\n").into_bytes(), false);
            };
            let (path, f) = f;
            let items: Vec<String> = args.get(1).map(|l| l.list().iter().map(Tok::upper).collect()).unwrap_or_default();
            let said: Vec<String> = items
                .iter()
                .filter_map(|i| {
                    let n = match i.as_str() {
                        "MESSAGES" => f.messages.len() as u64,
                        "UIDNEXT" => u64::from(f.uid_next),
                        "UIDVALIDITY" => u64::from(f.uid_validity),
                        "UNSEEN" => f.messages.iter().filter(|m| !m.flags.iter().any(|x| x == "\\Seen")).count() as u64,
                        "HIGHESTMODSEQ" => f.highest_modseq,
                        "RECENT" => 0,
                        _ => return None,
                    };
                    Some(format!("{i} {n}"))
                })
                .collect();
            (format!("* STATUS {} ({})\r\n{tag} OK done\r\n", quoted(&path), said.join(" ")).into_bytes(), false)
        }
        "CREATE" => {
            let path = args.first().map(folder_name).unwrap_or_default();
            if st.folders.contains_key(&path) {
                return (format!("{tag} NO [ALREADYEXISTS] it exists\r\n").into_bytes(), false);
            }
            let uv = 1000 + st.folders.len() as u32;
            st.folders.insert(path, Folder::new(uv, None));
            (ok("created"), false)
        }
        "DELETE" => {
            let path = args.first().map(folder_name).unwrap_or_default();
            st.folders.remove(&path);
            (ok("deleted"), false)
        }
        "SELECT" | "EXAMINE" => (select(st, conn, &verb, tag, args), false),
        "UNSELECT" => {
            conn.selected = None;
            (ok("done"), false)
        }
        "CLOSE" => {
            let out = expunge(st, conn, None, true);
            conn.selected = None;
            (format!("{out}{tag} OK closed\r\n").into_bytes(), false)
        }
        "APPEND" => (append(st, tag, args), false),
        "NOOP" | "CHECK" => (ok("done"), false),
        _ => {
            // the rest acts on the open folder
            let Some(path) = conn.selected.clone() else {
                return (format!("{tag} BAD no folder open\r\n").into_bytes(), false);
            };
            if !st.folders.contains_key(&path) {
                return (b"* BYE the folder went away\r\n".to_vec(), true);
            }
            let out = match verb.as_str() {
                "SEARCH" => search(st.folders.get(&path).expect("open"), uid, tag, args),
                "FETCH" => fetch(st.folders.get_mut(&path).expect("open"), conn, uid, tag, args),
                "STORE" => store(st.folders.get_mut(&path).expect("open"), conn, uid, tag, args),
                "COPY" | "MOVE" => copy(st, conn, &path, verb == "MOVE", uid, tag, args),
                "EXPUNGE" => {
                    let set = if uid { args.first().map(Tok::text) } else { None };
                    format!("{}{tag} OK expunged\r\n", expunge(st, conn, set.as_deref(), false)).into_bytes()
                }
                _ => ok("done"),
            };
            (out, false)
        }
    }
}

fn select(st: &mut State, conn: &mut Conn, verb: &str, tag: &str, args: &[Tok]) -> Vec<u8> {
    let path = args.first().map(folder_name).unwrap_or_default();
    let Some(f) = st.folders.get(&path) else {
        conn.selected = None;
        return format!("{tag} NO [NONEXISTENT] no such folder\r\n").into_bytes();
    };
    let condstore = st.caps.iter().any(|c| c == "CONDSTORE" || c == "QRESYNC");
    let mut out = format!(
        "* FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft)\r\n* {} EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY {}] ok\r\n* OK [UIDNEXT {}] ok\r\n",
        f.messages.len(),
        f.uid_validity,
        f.uid_next
    );
    if condstore {
        out.push_str(&format!("* OK [HIGHESTMODSEQ {}] ok\r\n", f.highest_modseq));
    }
    // QRESYNC (uidvalidity modseq [known UIDs]): what was expunged and what changed since, when the UIDVALIDITY is the same
    let params: Vec<Tok> = args.get(1).map(|l| l.list().to_vec()).unwrap_or_default();
    if let Some(q) = params.iter().position(|t| t.upper() == "QRESYNC").and_then(|i| params.get(i + 1)) {
        let q = q.list();
        let (uv, since) = (
            q.first().map(Tok::text).and_then(|v| v.parse::<u32>().ok()),
            q.get(1).map(Tok::text).and_then(|v| v.parse::<u64>().ok()),
        );
        let known = q.get(2).map(Tok::text);
        if let (Some(uv), Some(since)) = (uv, since)
            && uv == f.uid_validity
        {
            let gone: Vec<String> = f
                .expunged
                .iter()
                .filter(|(u, m)| *m > since && known.as_deref().is_none_or(|k| in_set(k, *u, u32::MAX)))
                .map(|(u, _)| u.to_string())
                .collect();
            if !gone.is_empty() {
                out.push_str(&format!("* VANISHED (EARLIER) {}\r\n", gone.join(",")));
            }
            for (i, m) in f.messages.iter().enumerate().filter(|(_, m)| m.modseq > since) {
                out.push_str(&format!(
                    "* {} FETCH (UID {} FLAGS {} MODSEQ ({}))\r\n",
                    i + 1,
                    m.uid,
                    flag_list(&m.flags),
                    m.modseq
                ));
            }
        }
    }
    conn.selected = Some(path);
    conn.read_only = verb == "EXAMINE";
    let access = if conn.read_only { "READ-ONLY" } else { "READ-WRITE" };
    out.push_str(&format!("{tag} OK [{access}] opened\r\n"));
    out.into_bytes()
}

fn append(st: &mut State, tag: &str, args: &[Tok]) -> Vec<u8> {
    let path = args.first().map(folder_name).unwrap_or_default();
    let Some(f) = st.folders.get_mut(&path) else {
        return format!("{tag} NO [TRYCREATE] no such folder\r\n").into_bytes();
    };
    let flags: Vec<String> = args
        .iter()
        .skip(1)
        .find_map(|t| if let Tok::List(l) = t { Some(l.iter().map(Tok::text).collect()) } else { None })
        .unwrap_or_default();
    let Some(Tok::Str(raw)) = args.last() else { return format!("{tag} BAD no message\r\n").into_bytes() };
    let uid = f.add(raw, flags, brevduva_time::Timestamp::now());
    format!("{tag} OK [APPENDUID {} {uid}] saved\r\n", f.uid_validity).into_bytes()
}

/// Whether the message at index `i` matches all these search keys.
fn matches(f: &Folder, i: usize, uid_star: u32, keys: &[Tok]) -> bool {
    let m = &f.messages[i];
    let has = |flag: &str| m.flags.iter().any(|x| x.eq_ignore_ascii_case(flag));
    let day = |t: Option<&Tok>| t.and_then(|t| brevduva_time::Date::strptime("%d-%b-%Y", t.text()).ok());
    let mut k = 0;
    while k < keys.len() {
        let key = keys[k].upper();
        k += 1;
        let ok = match key.as_str() {
            "ALL" => true,
            "CHARSET" => {
                k += 1;
                true
            }
            "UID" => {
                k += 1;
                in_set(&keys[k - 1].text(), m.uid, uid_star)
            }
            "DELETED" => has("\\Deleted"),
            "SEEN" => has("\\Seen"),
            "FLAGGED" => has("\\Flagged"),
            "ANSWERED" => has("\\Answered"),
            "DRAFT" => has("\\Draft"),
            "UNDELETED" => !has("\\Deleted"),
            "UNSEEN" => !has("\\Seen"),
            "UNFLAGGED" => !has("\\Flagged"),
            "HEADER" => {
                k += 2;
                let (name, value) = (keys[k - 2].text(), keys[k - 1].text().to_ascii_lowercase());
                header_value(&m.raw, &name).is_some_and(|v| v.to_ascii_lowercase().contains(&value))
            }
            "FROM" | "TO" | "CC" | "BCC" | "SUBJECT" => {
                k += 1;
                let want = keys[k - 1].text().to_lowercase();
                header_value(&m.raw, &key).is_some_and(|v| v.to_lowercase().contains(&want))
            }
            "TEXT" | "BODY" => {
                k += 1;
                let want = keys[k - 1].text().to_lowercase();
                let (_, body) = split_message(&m.raw);
                String::from_utf8_lossy(if key == "TEXT" { &m.raw } else { body }).to_lowercase().contains(&want)
            }
            "KEYWORD" | "UNKEYWORD" => {
                k += 1;
                has(&keys[k - 1].text()) == (key == "KEYWORD")
            }
            "SINCE" => {
                k += 1;
                day(keys.get(k - 1))
                    .is_some_and(|d| brevduva_time::utc_date(m.internal_date.as_millisecond()).is_some_and(|x| x >= d))
            }
            "BEFORE" => {
                k += 1;
                day(keys.get(k - 1))
                    .is_some_and(|d| brevduva_time::utc_date(m.internal_date.as_millisecond()).is_some_and(|x| x < d))
            }
            "NOT" => {
                k += 1;
                !matches(f, i, uid_star, std::slice::from_ref(&keys[k - 1]))
            }
            "OR" => {
                k += 2;
                matches(f, i, uid_star, std::slice::from_ref(&keys[k - 2]))
                    || matches(f, i, uid_star, std::slice::from_ref(&keys[k - 1]))
            }
            _ if matches!(keys[k - 1], Tok::List(_)) => matches(f, i, uid_star, keys[k - 1].list()),
            // a sequence set
            _ if key.starts_with(|c: char| c.is_ascii_digit() || c == '*') => {
                in_set(&key, i as u32 + 1, f.messages.len() as u32)
            }
            _ => true,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn search(f: &Folder, uid: bool, tag: &str, args: &[Tok]) -> Vec<u8> {
    let found: Vec<String> = (0..f.messages.len())
        .filter(|i| matches(f, *i, f.max_uid(), args))
        .map(|i| if uid { f.messages[i].uid } else { i as u32 + 1 }.to_string())
        .collect();
    let list = if found.is_empty() { String::new() } else { format!(" {}", found.join(" ")) };
    format!("* SEARCH{list}\r\n{tag} OK done\r\n").into_bytes()
}

/// The messages (indexes) a set names: by UID or by sequence number.
fn named(f: &Folder, uid: bool, set: &str) -> Vec<usize> {
    let (star, n) = (if uid { f.max_uid() } else { f.messages.len() as u32 }, f.messages.len());
    (0..n).filter(|i| in_set(set, if uid { f.messages[*i].uid } else { *i as u32 + 1 }, star)).collect()
}

/// (A message that starts with `X-Structure-Depth: n` is described as that many multiparts in each other.)
fn bodystructure(raw: &[u8]) -> String {
    let (_, body) = split_message(raw);
    let lines = body.split(|b| *b == b'\n').count();
    let depth = raw.strip_prefix(b"X-Structure-Depth: ").and_then(|r| r.first()).map_or(0, |d| d.saturating_sub(b'0'));
    let text = format!("(\"text\" \"plain\" (\"charset\" \"utf-8\") NIL NIL \"7bit\" {} {lines})", body.len());
    (0..depth).fold(text, |inner, _| format!("({inner} \"mixed\")"))
}

fn fetch(f: &mut Folder, conn: &Conn, uid: bool, tag: &str, args: &[Tok]) -> Vec<u8> {
    let set = args.first().map(Tok::text).unwrap_or_default();
    let mut items: Vec<String> = args.get(1).map(|t| t.list().iter().map(Tok::text).collect()).unwrap_or_default();
    let modifiers: Vec<String> = args.get(2).map(|t| t.list().iter().map(Tok::upper).collect()).unwrap_or_default();
    let since = modifiers
        .iter()
        .position(|m| m == "CHANGEDSINCE")
        .and_then(|i| modifiers.get(i + 1))
        .and_then(|n| n.parse::<u64>().ok());
    if items.len() == 1 {
        match items[0].to_ascii_uppercase().as_str() {
            "FAST" => items = vec!["FLAGS".into(), "INTERNALDATE".into(), "RFC822.SIZE".into()],
            "ALL" | "FULL" => {
                items = vec!["FLAGS".into(), "INTERNALDATE".into(), "RFC822.SIZE".into(), "BODYSTRUCTURE".into()]
            }
            _ => {}
        }
    }
    let mut out: Vec<u8> = Vec::new();
    for i in named(f, uid, &set) {
        if since.is_some_and(|s| f.messages[i].modseq <= s) {
            continue;
        }
        // reading a message's body (not PEEK) marks it read
        if items.iter().any(|x| x.to_ascii_uppercase().starts_with("BODY["))
            && !f.messages[i].flags.iter().any(|x| x == "\\Seen")
            && !conn.read_only
        {
            f.highest_modseq += 1;
            f.messages[i].flags.push("\\Seen".into());
            f.messages[i].modseq = f.highest_modseq;
        }
        let m = &f.messages[i];
        let mut parts: Vec<Vec<u8>> = Vec::new();
        let mut said_uid = false;
        let mut said_modseq = false;
        for item in &items {
            let upper = item.to_ascii_uppercase();
            match upper.as_str() {
                "UID" => {
                    said_uid = true;
                    parts.push(format!("UID {}", m.uid).into_bytes());
                }
                "FLAGS" => parts.push(format!("FLAGS {}", flag_list(&m.flags)).into_bytes()),
                "RFC822.SIZE" => parts.push(format!("RFC822.SIZE {}", m.raw.len()).into_bytes()),
                "INTERNALDATE" => parts.push(format!("INTERNALDATE \"{}\"", imap_date(&m.internal_date)).into_bytes()),
                "BODYSTRUCTURE" | "BODY" => parts.push(format!("{upper} {}", bodystructure(&m.raw)).into_bytes()),
                "MODSEQ" => {
                    said_modseq = true;
                    parts.push(format!("MODSEQ ({})", m.modseq).into_bytes());
                }
                _ if upper.starts_with("BODY") || upper.starts_with("BINARY") || upper.starts_with("RFC822") => {
                    let name = item.replace(".PEEK", "").replace(".peek", "");
                    let (name, data) = section(&name, &m.raw);
                    let mut p = format!("{name} {{{}}}\r\n", data.len()).into_bytes();
                    p.extend_from_slice(&data);
                    parts.push(p);
                }
                _ => {}
            }
        }
        if uid && !said_uid {
            parts.insert(0, format!("UID {}", m.uid).into_bytes());
        }
        if since.is_some() && !said_modseq {
            parts.push(format!("MODSEQ ({})", m.modseq).into_bytes());
        }
        out.extend_from_slice(format!("* {} FETCH (", i + 1).as_bytes());
        for (n, p) in parts.iter().enumerate() {
            if n > 0 {
                out.push(b' ');
            }
            out.extend_from_slice(p);
        }
        out.extend_from_slice(b")\r\n");
    }
    out.extend_from_slice(format!("{tag} OK done\r\n").as_bytes());
    out
}

/// A body section's name as answered and its content: "BODY[]", "BODY[HEADER]", "BODY[TEXT]",
/// "BODY[HEADER.FIELDS (...)]", "RFC822.HEADER", with a partial `<start.length>` cut out.
fn section(name: &str, raw: &[u8]) -> (String, Vec<u8>) {
    let upper = name.to_ascii_uppercase();
    let (header, body) = split_message(raw);
    let (base, partial) = match upper.rfind('<') {
        Some(i) if upper.ends_with('>') => (&name[..i], Some(&upper[i + 1..upper.len() - 1])),
        _ => (name, None),
    };
    let inner = base.find('[').map(|i| base[i + 1..base.len() - 1].to_ascii_uppercase()).unwrap_or_default();
    let data: Vec<u8> = if upper.starts_with("RFC822.HEADER") {
        header.to_vec()
    } else if upper.starts_with("RFC822.TEXT") {
        body.to_vec()
    } else if inner.is_empty() {
        raw.to_vec()
    } else if inner == "HEADER" {
        header.to_vec()
    } else if inner == "TEXT" || inner == "1" {
        // a message of one part: its part 1 is its text
        body.to_vec()
    } else if let Some(fields) =
        inner.strip_prefix("HEADER.FIELDS.NOT ").or_else(|| inner.strip_prefix("HEADER.FIELDS "))
    {
        let names: Vec<String> =
            fields.trim_matches(['(', ')']).split_whitespace().map(|s| s.trim_matches('"').to_string()).collect();
        header_fields(raw, &names, inner.starts_with("HEADER.FIELDS.NOT"))
    } else {
        Vec::new()
    };
    match partial.and_then(|p| p.split_once('.').map(|(a, b)| (a.parse::<usize>().ok(), b.parse::<usize>().ok()))) {
        Some((Some(start), Some(len))) => {
            let cut = data.get(start.min(data.len())..(start + len).min(data.len())).unwrap_or_default().to_vec();
            (format!("{base}<{start}>"), cut)
        }
        _ => (base.to_string(), data),
    }
}

fn store(f: &mut Folder, conn: &Conn, uid: bool, tag: &str, args: &[Tok]) -> Vec<u8> {
    if conn.read_only {
        return format!("{tag} NO read-only\r\n").into_bytes();
    }
    let set = args.first().map(Tok::text).unwrap_or_default();
    // UNCHANGEDSINCE, if given, is a list before the operation
    let rest: Vec<&Tok> = args
        .iter()
        .skip(1)
        .filter(|t| !matches!(t, Tok::List(l) if l.first().is_some_and(|x| x.upper() == "UNCHANGEDSINCE")))
        .collect();
    let op = rest.first().map(|t| t.upper()).unwrap_or_default();
    let flags: Vec<String> = rest.iter().skip(1).flat_map(|t| t.list().iter().map(Tok::text)).collect();
    let silent = op.ends_with(".SILENT");
    let mut out = String::new();
    for i in named(f, uid, &set) {
        let before = f.messages[i].flags.clone();
        let mut now = before.clone();
        match op.trim_end_matches(".SILENT") {
            "+FLAGS" => {
                for fl in &flags {
                    if !now.iter().any(|x| x.eq_ignore_ascii_case(fl)) {
                        now.push(fl.clone());
                    }
                }
            }
            "-FLAGS" => now.retain(|x| !flags.iter().any(|fl| fl.eq_ignore_ascii_case(x))),
            _ => now = flags.clone(),
        }
        if now != before {
            f.highest_modseq += 1;
            f.messages[i].flags = now;
            f.messages[i].modseq = f.highest_modseq;
        }
        if !silent {
            let m = &f.messages[i];
            out.push_str(&format!("* {} FETCH (UID {} FLAGS {})\r\n", i + 1, m.uid, flag_list(&m.flags)));
        }
    }
    out.push_str(&format!("{tag} OK stored\r\n"));
    out.into_bytes()
}

fn copy(st: &mut State, conn: &Conn, path: &str, moving: bool, uid: bool, tag: &str, args: &[Tok]) -> Vec<u8> {
    let set = args.first().map(Tok::text).unwrap_or_default();
    let dest = args.get(1).map(folder_name).unwrap_or_default();
    if !st.folders.contains_key(&dest) {
        return format!("{tag} NO [TRYCREATE] no such folder\r\n").into_bytes();
    }
    let src = st.folders.get(path).expect("open");
    let at = named(src, uid, &set);
    let taken: Vec<Message> = at.iter().map(|i| src.messages[*i].clone()).collect();
    if taken.is_empty() {
        return format!("{tag} OK nothing to {}\r\n", if moving { "move" } else { "copy" }).into_bytes();
    }
    let d = st.folders.get_mut(&dest).expect("there");
    let landed: Vec<u32> = taken.iter().map(|m| d.add(&m.raw, m.flags.clone(), m.internal_date)).collect();
    let join = |v: Vec<u32>| v.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let code = format!("[COPYUID {} {} {}]", d.uid_validity, join(taken.iter().map(|m| m.uid).collect()), join(landed));
    if !moving {
        return format!("{tag} OK {code} copied\r\n").into_bytes();
    }
    let gone = st.folders.get_mut(path).expect("open").remove(at);
    let mut out = format!("* OK {code} moved\r\n");
    for (seq, u) in gone {
        out.push_str(&if conn.qresync { format!("* VANISHED {u}\r\n") } else { format!("* {seq} EXPUNGE\r\n") });
    }
    out.push_str(&format!("{tag} OK done\r\n"));
    out.into_bytes()
}

/// Expunges the open folder's messages marked \Deleted (only those in `set`, for UID EXPUNGE): the untagged answers
/// (none when `quiet`, as for CLOSE).
fn expunge(st: &mut State, conn: &Conn, set: Option<&str>, quiet: bool) -> String {
    let Some(f) = conn.selected.as_ref().and_then(|p| st.folders.get_mut(p)) else { return String::new() };
    if conn.read_only {
        return String::new();
    }
    let star = f.max_uid();
    let at: Vec<usize> = (0..f.messages.len())
        .filter(|i| {
            f.messages[*i].flags.iter().any(|x| x == "\\Deleted")
                && set.is_none_or(|s| in_set(s, f.messages[*i].uid, star))
        })
        .collect();
    let gone = f.remove(at);
    if quiet {
        return String::new();
    }
    gone.into_iter()
        .map(|(seq, u)| if conn.qresync { format!("* VANISHED {u}\r\n") } else { format!("* {seq} EXPUNGE\r\n") })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imap::Session;

    fn mail(n: u32) -> Vec<u8> {
        format!("From: Ann <ann@example.test>\r\nTo: me@example.test\r\nSubject: Note {n}\r\nMessage-ID: <n{n}@example.test>\r\n\r\nHello {n}\r\n").into_bytes()
    }

    /// The fake server answers the client's own commands as a server would: what the sync, the offline queue and the
    /// outbox use, so tests of those can trust it.
    #[tokio::test]
    async fn the_fake_server_answers_the_clients_commands() {
        let fake = FakeImap::start().await;
        fake.add_folder("Trash", Some("\\Trash"), 7);
        fake.deliver("INBOX", &mail(1), &[]);
        fake.deliver("INBOX", &mail(2), &["\\Seen"]);
        let mut s = Session::open(&fake.server()).await.unwrap();
        assert!(s.has("QRESYNC") && s.has("MOVE"));
        let sel = s.select("INBOX").await.unwrap();
        assert_eq!((sel.exists, sel.uid_validity, sel.uid_next, sel.highest_modseq), (2, 1, 3, Some(3)));
        assert_eq!(s.uids_from(2).await.unwrap(), [2]);
        let rows = s.fetch_rows(&[1, 2]).await.unwrap();
        assert_eq!(
            rows.iter().map(|r| (r.uid, r.subject.as_str(), r.from_addr.as_str())).collect::<Vec<_>>(),
            [(1, "Note 1", "ann@example.test"), (2, "Note 2", "ann@example.test")]
        );
        assert_eq!(rows[1].flags, ["\\Seen"]);
        assert_eq!(s.fetch_message_ids(&[2]).await.unwrap(), [(2, Some("<n2@example.test>".to_string()))]);
        assert_eq!(s.uids_with_message_id("n1@example.test").await.unwrap(), [1]);
        s.store_flags(1, &["\\Flagged"], &[]).await.unwrap();
        assert_eq!(fake.flags("INBOX", 1).unwrap(), ["\\Flagged"]);
        assert_eq!(s.fetch_flags(Some(3)).await.unwrap(), [(1, vec!["\\Flagged".to_string()])]);
        assert_eq!(s.move_many(&[1], "Trash").await.unwrap(), [(1, 1)]);
        assert_eq!(s.copied_into(), Some(7));
        assert_eq!(fake.uids("INBOX"), [2]);
        s.delete(2).await.unwrap();
        assert!(fake.uids("INBOX").is_empty());
        assert_eq!(s.append("Trash", &["\\Seen"], &mail(3)).await.unwrap(), Some(2));
        assert_eq!(s.fetch_raw(1).await.unwrap(), None);
        s.select("Trash").await.unwrap();
        assert_eq!(s.fetch_raw(2).await.unwrap().unwrap(), mail(3));
        s.logout().await;
    }

    /// Opening a folder with QRESYNC brings what was deleted and what changed elsewhere since; a new UIDVALIDITY
    /// brings nothing (the client starts again).
    #[tokio::test]
    async fn a_qresync_open_brings_the_changes_since() {
        let fake = FakeImap::start().await;
        for n in 1..=3 {
            fake.deliver("INBOX", &mail(n), &[]);
        }
        let mut s = Session::open(&fake.server()).await.unwrap();
        let since = s.select("INBOX").await.unwrap().highest_modseq.unwrap();
        s.unselect().await;
        fake.set_flags("INBOX", 2, &["\\Seen"]);
        fake.expunge("INBOX", 3);
        let (sel, resync) = s.select_qresync("INBOX", 1, since, &[1, 2, 3]).await.unwrap();
        assert_eq!(sel.exists, 2);
        let resync = resync.unwrap();
        assert_eq!((resync.vanished, resync.flags), (vec![3], vec![(2, vec!["\\Seen".to_string()])]));
        s.unselect().await;
        fake.renumber("INBOX", 9);
        let (sel, resync) = s.select_qresync("INBOX", 1, since, &[1, 2]).await.unwrap();
        assert_eq!((sel.uid_validity, resync), (9, None));
    }

    /// A connection cut at a command fails that command as lost; the next connection works.
    #[tokio::test]
    async fn a_hang_up_loses_the_connection() {
        let fake = FakeImap::start().await;
        fake.deliver("INBOX", &mail(1), &[]);
        fake.hang_up_at("UID FETCH");
        let mut s = Session::open(&fake.server()).await.unwrap();
        s.select("INBOX").await.unwrap();
        let e = s.fetch_rows(&[1]).await.unwrap_err();
        assert!(matches!(e, crate::imap::ImapError::Lost(_)), "{e:?}");
        let mut s = Session::open(&fake.server()).await.unwrap();
        s.select("INBOX").await.unwrap();
        assert_eq!(s.fetch_rows(&[1]).await.unwrap().len(), 1);
        assert_eq!(fake.connections(), 2);
    }
}
