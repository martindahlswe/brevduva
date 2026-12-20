//! Crash reports, kept on this computer only: there is no server to send them to and none is ever asked. When the app
//! panics (the shell's main thread, or a background task on any thread) or the page's error boundary catches an error
//! that blanked it, a report is written to `logs/crashes/` in the data folder: the version, the system, the time, what
//! went wrong and where, a backtrace and the last lines of the core's own log (log.rs), with mail addresses, subjects,
//! links and server names taken out ([`redact`]). At the next start the page offers it (`/api/crash-report`): the person
//! can read the exact text, or open a GitHub issue with it filled in ([`github_url`]) in their browser and send it
//! themselves.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use regex::Regex;
use serde::Serialize;

static DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
static VERSION: OnceLock<String> = OnceLock::new();
/// Reports written by this run: a panic that repeats (or a page that keeps failing) writes a few, not hundreds.
static WRITTEN: Limits = Limits::new();
const MOST_PER_RUN: usize = 3;
/// Reports kept in the folder; older ones are removed.
const KEEP: usize = 10;
/// Lines of the log in a report.
pub const LOG_LINES: usize = 200;
/// GitHub's link to a new issue with its title and text filled in stops working well past about 8 KB.
pub const URL_MAX: usize = 8000;
/// Where an issue is opened.
pub const ISSUES: &str = "https://github.com/martindahlswe/brevduva/issues/new";
/// The names of the reports handled, one per line.
const HANDLED: &str = ".handled-reports";
/// Earlier versions: the name of the newest report handled (it and every one sorting before it were handled).
const HANDLED_BEFORE: &str = ".handled";

/// Reports per run, counted apart for panics and for the page's errors: a page that keeps failing doesn't use up
/// the room for a panic's report (or the other way round).
struct Limits {
    panics: AtomicUsize,
    pages: AtomicUsize,
}

impl Limits {
    const fn new() -> Limits {
        Limits { panics: AtomicUsize::new(0), pages: AtomicUsize::new(0) }
    }

    /// Whether one more report of this kind may be written.
    fn allow(&self, kind: Kind) -> bool {
        let n = if kind == Kind::Page { &self.pages } else { &self.panics };
        n.fetch_add(1, Ordering::SeqCst) < MOST_PER_RUN
    }
}

/// What kind of failure a report is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// A panic on the app's main thread: the app closed.
    Crash,
    /// A panic in a background task: that task stopped, the app went on.
    Background,
    /// The page's error boundary: the window showed "Something went wrong".
    Page,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Crash => "crash",
            Kind::Background => "background task",
            Kind::Page => "window",
        }
    }
}

/// What a report says, before it's written down.
#[derive(Debug, Clone)]
pub struct Report {
    pub kind: Kind,
    pub version: String,
    pub os: String,
    pub arch: String,
    /// UTC, as the log writes it.
    pub time: String,
    pub thread: Option<String>,
    pub message: String,
    pub location: Option<String>,
    pub backtrace: String,
    pub log_tail: Vec<String>,
}

/// The report the page offers: its file's name (to say it was handled), the exact text, and the link to report it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub name: String,
    pub kind: Kind,
    pub text: String,
    pub github_url: String,
}

/// Reports go to this folder from now on (made when the first one is written).
pub fn set_dir(dir: PathBuf) {
    *DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir);
}

fn dir() -> Option<PathBuf> {
    DIR.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Writes a report for every panic (after the usual message on stderr), on whichever thread. `version` is the app's.
pub fn install(version: &str) {
    let _ = VERSION.set(version.to_owned());
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".into());
        let location = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()));
        let thread = std::thread::current().name().map(str::to_owned);
        let kind = if thread.as_deref() == Some("main") { Kind::Crash } else { Kind::Background };
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        record(kind, thread, message, location, backtrace);
    }));
}

/// The page's error boundary caught this (its message and the stack of where it happened).
pub fn record_page_error(message: &str, stack: &str) -> bool {
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    record(Kind::Page, None, cut(message, 2000), None, cut(stack, 8000))
}

fn record(kind: Kind, thread: Option<String>, message: String, location: Option<String>, backtrace: String) -> bool {
    let Some(dir) = dir() else { return false };
    if !WRITTEN.allow(kind) {
        return false;
    }
    let now = chrono::Utc::now();
    let report = Report {
        kind,
        version: VERSION.get().cloned().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned()),
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        time: now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        thread,
        message,
        location,
        backtrace,
        log_tail: crate::log::path().map(|p| tail(&p, LOG_LINES)).unwrap_or_default(),
    };
    let text = format(&report);
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let stamp = now.format("%Y%m%dT%H%M%S%3fZ").to_string();
    let mut path = dir.join(format!("crash-{stamp}.txt"));
    for n in 1.. {
        if !path.exists() {
            break;
        }
        path = dir.join(format!("crash-{stamp}-{n}.txt"));
    }
    let ok = write_private(&path, &text).is_ok();
    prune(&dir);
    ok
}

/// Writes a new file that only this user can read (0600 on unix): a report holds a backtrace and the log's last lines.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)?.write_all(text.as_bytes())
}

/// The last `n` lines of a file (only its last 256 KB are read).
pub fn tail(path: &Path, n: usize) -> Vec<String> {
    let Ok(mut f) = std::fs::File::open(path) else { return Vec::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let from = len.saturating_sub(256 * 1024);
    if f.seek(SeekFrom::Start(from)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if from > 0 && !lines.is_empty() {
        lines.remove(0); // cut in the middle
    }
    lines[lines.len().saturating_sub(n)..].iter().map(|s| (*s).to_owned()).collect()
}

/// A report's name in order: its time, then the number added when that millisecond had one already (none first).
fn name_key(name: &str) -> (String, u32) {
    let stem = name.strip_prefix("crash-").and_then(|n| n.strip_suffix(".txt")).unwrap_or(name);
    match stem.rsplit_once('-') {
        Some((stamp, n)) if n.bytes().all(|b| b.is_ascii_digit()) && !n.is_empty() => {
            (stamp.to_owned(), n.parse().unwrap_or(u32::MAX))
        }
        _ => (stem.to_owned(), 0),
    }
}

/// The reports, oldest first: by when the file was written (the clock may have been set back since a name was made),
/// then by name.
fn reports(dir: &Path) -> Vec<String> {
    let mut found: Vec<(std::time::SystemTime, (String, u32), String)> = std::fs::read_dir(dir)
        .map(|r| {
            r.filter_map(|e| e.ok())
                .filter_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    if !(name.starts_with("crash-") && name.ends_with(".txt")) {
                        return None;
                    }
                    let when = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                    Some((when, name_key(&name), name))
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found.into_iter().map(|(_, _, n)| n).collect()
}

fn prune(dir: &Path) {
    let names = reports(dir);
    for old in &names[..names.len().saturating_sub(KEEP)] {
        let _ = std::fs::remove_file(dir.join(old));
    }
}

/// The reports handled, of those in `names`.
fn handled_of(dir: &Path, names: &[String]) -> std::collections::HashSet<String> {
    let list = std::fs::read_to_string(dir.join(HANDLED)).unwrap_or_default();
    let mut done: std::collections::HashSet<String> =
        list.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect();
    let before = std::fs::read_to_string(dir.join(HANDLED_BEFORE)).unwrap_or_default();
    let before = before.trim();
    if !before.is_empty() {
        let key = name_key(before);
        done.extend(names.iter().filter(|n| name_key(n) <= key).cloned());
    }
    done.retain(|n| names.contains(n));
    done
}

/// The newest report not yet handled (viewed and put away, or reported), if any.
pub fn pending() -> Option<Pending> {
    let dir = dir()?;
    pending_in(&dir)
}

fn pending_in(dir: &Path) -> Option<Pending> {
    let names = reports(dir);
    let done = handled_of(dir, &names);
    let name = names.into_iter().rev().find(|n| !done.contains(n))?;
    let text = std::fs::read_to_string(dir.join(&name)).ok()?;
    let kind = if text.contains("\nKind: window") {
        Kind::Page
    } else if text.contains("\nKind: background task") {
        Kind::Background
    } else {
        Kind::Crash
    };
    Some(Pending { github_url: github_url(&text), name, kind, text })
}

/// The report `name` (and every one written before it) was handled: not offered again.
pub fn handled(name: &str) {
    if let Some(dir) = dir() {
        handled_in(&dir, name);
    }
}

fn handled_in(dir: &Path, name: &str) {
    let names = reports(dir);
    let Some(at) = names.iter().position(|n| n == name) else { return };
    let mut done = handled_of(dir, &names);
    done.extend(names[..=at].iter().cloned());
    let mut list: Vec<&String> = names.iter().filter(|n| done.contains(*n)).collect();
    list.dedup();
    let text: String = list.iter().map(|n| format!("{n}\n")).collect();
    if std::fs::write(dir.join(HANDLED), text).is_ok() {
        let _ = std::fs::remove_file(dir.join(HANDLED_BEFORE));
    }
}

// ------------------------------------------------------------------ the text

const BACKTRACE: &str = "Backtrace:";
const LOG: &str = "Last lines of the log (addresses, subjects, links and server names removed):";

/// The report as it is written and shown: everything that came from mail, the log or the panic is redacted.
pub fn format(r: &Report) -> String {
    let title = match r.kind {
        Kind::Crash => "Brevduva closed unexpectedly.",
        Kind::Background => "A background task in Brevduva stopped unexpectedly.",
        Kind::Page => "A Brevduva window showed \"Something went wrong\".",
    };
    let mut out = format!(
        "{title}\n\nVersion: {}\nSystem: {} {}\nTime: {}\nKind: {}",
        r.version,
        r.os,
        r.arch,
        r.time,
        r.kind.word()
    );
    if let Some(t) = &r.thread {
        out.push_str(&format!(" (thread '{}')", redact(t)));
    }
    out.push('\n');
    if let Some(l) = &r.location {
        // the same on every system: Windows gives the file with backslashes
        out.push_str(&format!("Where: {}\n", redact(&l.replace('\\', "/"))));
    }
    let message = redact(r.message.trim());
    out.push_str(&format!("Message: {}\n", message.replace('\n', "\n  ")));
    out.push_str(&format!("\n{BACKTRACE}\n"));
    let bt = redact(r.backtrace.trim_end());
    out.push_str(if bt.trim().is_empty() { "(none)" } else { &bt });
    out.push_str(&format!("\n\n{LOG}\n"));
    if r.log_tail.is_empty() {
        out.push_str("(empty)\n");
    }
    for l in &r.log_tail {
        out.push_str(&redact(l));
        out.push('\n');
    }
    out
}

struct Patterns {
    url: Regex,
    secret: Regex,
    scheme: Regex,
    login: Regex,
    named: Regex,
    email: Regex,
    subject: Regex,
    quoted: Regex,
    curly: Regex,
    ticked: Regex,
    ip: Regex,
    ipv6: Regex,
    host: Regex,
}

/// A mail address's characters, any script ("åsa@brevlåda.se").
const ADDRESS: &str = r"[\p{L}\p{M}\p{N}._%+\-]+@[\p{L}\p{M}\p{N}\-]+(?:\.[\p{L}\p{M}\p{N}\-]+)*";

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        url: Regex::new(r#"\b[a-zA-Z][a-zA-Z0-9+.\-]*://[^\s"'<>()\[\]{}]+"#).unwrap(),
        secret: Regex::new(r"(?i)\b(password|passwd|pwd|pass|token|secret|api[_\-]?key)(\s*[:=]\s*)\S+").unwrap(),
        scheme: Regex::new(r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=\-]+").unwrap(),
        // IMAP's LOGIN command (upper case, or after a command tag): everything after it is the user name and password
        login: Regex::new(r"\b(LOGIN|[A-Za-z]*\d+[A-Za-z0-9.]*\s+(?i:login))\s+\S+.*").unwrap(),
        // "Anna Berg <anna@example.com>", "\"Berg, Anna\" <anna@example.com>": the name goes with the address
        named: Regex::new(&format!(r#"(?:"[^"\n]*"\s*|(?:\p{{Lu}}[\p{{L}}\p{{M}}'.\-]*\s+){{1,4}})?<\s*{ADDRESS}\s*>"#)).unwrap(),
        email: Regex::new(ADDRESS).unwrap(),
        subject: Regex::new(r"(?i)\b(subject|title|summary)(\s*[:=]\s*).*").unwrap(),
        quoted: Regex::new(r#""[^"\n]*""#).unwrap(),
        curly: Regex::new(r"[“”][^“”\n]*[“”]").unwrap(),
        ticked: Regex::new(r"`([^`\n]*)`").unwrap(),
        ip: Regex::new(r"\b\d{1,3}(?:\.\d{1,3}){3}\b|\[[0-9A-Fa-f:]{2,}(?:%[A-Za-z0-9]+)?\]").unwrap(),
        // full (eight groups) or with "::" (checked further in redact: it has a digit, and isn't part of a word)
        ipv6: Regex::new(r"(?:[0-9A-Fa-f]{1,4}:){7}[0-9A-Fa-f]{1,4}|(?:[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4})*)?::(?:[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4})*)?(?:%[A-Za-z0-9]+)?").unwrap(),
        host: Regex::new(r"\b(?:[\p{L}\p{N}](?:[\p{L}\p{M}\p{N}\-]{0,61}[\p{L}\p{M}\p{N}])?\.)+(\p{L}{2,63})\b").unwrap(),
    })
}

/// Endings that make a word a file, not a server ("service.log").
const FILE_ENDINGS: &[&str] = &[
    "js",
    "mjs",
    "cjs",
    "ts",
    "tsx",
    "jsx",
    "json",
    "log",
    "txt",
    "toml",
    "lock",
    "html",
    "css",
    "dylib",
    "dll",
    "exe",
    "pem",
    "db",
    "sqlite",
    "plist",
    "framework",
    "wasm",
    "map",
    "eml",
    "ics",
    "vcf",
    "png",
    "jpg",
    "svg",
];
/// Endings that are also real top-level domains (Serbia, Somalia, Google's .app): a file only in a path ("src/sync.rs",
/// "/usr/lib/libssl.so") or with a line number ("sync.rs:12"); otherwise a server.
const FILE_OR_SERVER: &[&str] = &["rs", "so", "app"];

/// Backtick-quoted text is code ("`Option::unwrap()`"), unless it is long, has spaces or non-ASCII letters: then it
/// came from the data (a panic about a string quotes the string: "… of `Hej på dig`").
const CODE_MAX: usize = 40;

/// Takes out what could say who the person is or whom they write with: mail addresses (with the name before them),
/// links, subjects (and quoted text, as the log quotes subjects and names), passwords and tokens, IP addresses and
/// server names. The home folder becomes "~".
pub fn redact(s: &str) -> String {
    let p = patterns();
    let mut out = s.to_owned();
    if let Some(home) =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).and_then(|h| h.into_string().ok())
        && home.len() > 1
    {
        out = out.replace(&home, "~");
    }
    out = p.url.replace_all(&out, "<link>").into_owned();
    out = p.login.replace_all(&out, "$1 <removed>").into_owned();
    out = p.scheme.replace_all(&out, "$1 <removed>").into_owned();
    out = p.secret.replace_all(&out, "$1$2<removed>").into_owned();
    out = p.named.replace_all(&out, "<address>").into_owned();
    out = p.email.replace_all(&out, "<address>").into_owned();
    out = p.subject.replace_all(&out, "$1$2<removed>").into_owned();
    out = p.quoted.replace_all(&out, "\"…\"").into_owned();
    out = p.curly.replace_all(&out, "“…”").into_owned();
    out = p
        .ticked
        .replace_all(&out, |c: &regex::Captures| {
            let inner = &c[1];
            let data = inner.chars().count() > CODE_MAX || inner.chars().any(|ch| ch.is_whitespace() || !ch.is_ascii());
            if data { "`…`".to_owned() } else { c[0].to_owned() }
        })
        .into_owned();
    out = p.ip.replace_all(&out, "<server>").into_owned();
    let src = out.clone();
    out = p
        .ipv6
        .replace_all(&src, |c: &regex::Captures| {
            let m = c.get(0).unwrap();
            let word = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == ':';
            let alone = !src[..m.start()].chars().next_back().is_some_and(word)
                && !src[m.end()..].chars().next().is_some_and(word);
            let address = m.as_str().chars().any(|ch| ch.is_ascii_digit())
                && (m.as_str().contains("::") || m.as_str().matches(':').count() == 7);
            if alone && address { "<server>".to_owned() } else { m.as_str().to_owned() }
        })
        .into_owned();
    let src = out.clone();
    out = p
        .host
        .replace_all(&src, |c: &regex::Captures| {
            let m = c.get(0).unwrap();
            let end = c[1].to_lowercase();
            let file = FILE_ENDINGS.contains(&end.as_str())
                || (FILE_OR_SERVER.contains(&end.as_str()) && {
                    let in_path = src[..m.start()].ends_with(['/', '\\']);
                    let after = &src[m.end()..];
                    let line = after.strip_prefix(':').is_some_and(|a| a.starts_with(|ch: char| ch.is_ascii_digit()));
                    in_path || line
                });
            if file { m.as_str().to_owned() } else { "<server>".to_owned() }
        })
        .into_owned();
    out
}

/// The link to a new GitHub issue with the report filled in, kept under [`URL_MAX`]: the oldest log lines go first,
/// then the end of the backtrace, then the end of the message.
pub fn github_url(text: &str) -> String {
    let (head, bt, log) = split(text);
    let title = {
        let first = head.lines().find_map(|l| l.strip_prefix("Message: ")).unwrap_or("Brevduva stopped unexpectedly");
        let mut t: String = first.chars().take(80).collect();
        if first.chars().count() > 80 {
            t.push('…');
        }
        format!("Crash report: {t}")
    };
    let make = |head: &str, bt: &[&str], log: &[&str]| {
        let mut body = String::from(
            "<!-- Written by Brevduva on your computer. Read it before you submit: addresses, subjects, links and server names were removed, but check that nothing private is left. -->\n\nWhat were you doing when it happened?\n\n\n```\n",
        );
        body.push_str(head.trim_end());
        body.push_str(&format!("\n\n{BACKTRACE}\n"));
        body.push_str(&bt.join("\n"));
        body.push_str(&format!("\n\n{LOG}\n"));
        body.push_str(&log.join("\n"));
        body.push_str("\n```\n");
        format!("{ISSUES}?title={}&body={}", enc(&title), enc(&body))
    };
    let (mut nb, mut nl) = (bt.len(), log.len());
    // the log first (oldest lines), then the backtrace (from its end)
    loop {
        let url = make(&head, &bt[..nb], &log[log.len() - nl..]);
        if url.len() <= URL_MAX {
            return url;
        }
        let over = url.len() - URL_MAX;
        if nl > 0 {
            nl = nl.saturating_sub(lines_for(over, &log[log.len() - nl..], false));
        } else if nb > 0 {
            nb = nb.saturating_sub(lines_for(over, &bt[..nb], true));
        } else {
            break;
        }
    }
    // only the head is left and still too long: shorten it
    let mut head = head;
    while !head.is_empty() {
        let url = make(&head, &[], &[]);
        if url.len() <= URL_MAX {
            return url;
        }
        let keep = head.chars().count().saturating_sub((url.len() - URL_MAX) / 3 + 1);
        head = head.chars().take(keep).collect();
    }
    make("", &[], &[])
}

/// How many lines (from the start, or from the end) to drop to save `over` bytes of the link, at least one.
fn lines_for(over: usize, lines: &[&str], from_end: bool) -> usize {
    let mut saved = 0;
    let mut n = 0;
    let iter: Box<dyn Iterator<Item = &&str>> =
        if from_end { Box::new(lines.iter().rev()) } else { Box::new(lines.iter()) };
    for l in iter {
        saved += enc(l).len() + 3; // its line break, encoded
        n += 1;
        if saved >= over {
            break;
        }
    }
    n.max(1)
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// A report's head (up to the backtrace), its backtrace lines and its log lines.
fn split(text: &str) -> (String, Vec<&str>, Vec<&str>) {
    let (head, rest) = text.split_once(&format!("\n{BACKTRACE}\n")).unwrap_or((text, ""));
    let (bt, log) = rest.split_once(&format!("\n{LOG}\n")).unwrap_or((rest, ""));
    (head.to_owned(), bt.trim_end().lines().collect(), log.trim_end().lines().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_written_for_this_user_only() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("crash-x.txt");
        write_private(&p, "report").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "report");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert!(write_private(&p, "again").is_err(), "a report already there is never written over");
    }

    fn report(log: Vec<String>, backtrace: String) -> Report {
        Report {
            kind: Kind::Crash,
            version: "1.2.0".into(),
            os: "macos".into(),
            arch: "aarch64".into(),
            time: "2026-12-12T10:00:00.000Z".into(),
            thread: Some("main".into()),
            message: "called `Option::unwrap()` on a `None` value for anna@example.com".into(),
            location: Some("src-tauri/src/main.rs:12:5".into()),
            backtrace,
            log_tail: log,
        }
    }

    #[test]
    fn redaction_takes_out_addresses_subjects_links_and_servers() {
        let r = redact(
            "2026-12-12T10:00:00Z background sync failed: connecting to imap.example.com:993 for Anna <anna.b@mail.example.org>: timed out",
        );
        assert_eq!(
            r,
            "2026-12-12T10:00:00Z background sync failed: connecting to <server>:993 for <address>: timed out"
        );
        assert_eq!(
            redact("queued message 12 \"Lunch on Friday?\" could not be sent"),
            "queued message 12 \"…\" could not be sent"
        );
        assert_eq!(redact("Subject: Salary review 2027"), "Subject: <removed>");
        assert_eq!(redact("the event “Dentist” was moved"), "the event “…” was moved");
        assert_eq!(
            redact("reminders of https://cloud.example.com/remote.php/dav/calendars/anna/ skipped"),
            "reminders of <link> skipped"
        );
        assert_eq!(redact("smtp to 192.168.1.20 refused"), "smtp to <server> refused");
        // files and code stay readable
        assert_eq!(
            redact("at core/src/sync.rs:12:5 in brevduva_core::sync::run"),
            "at core/src/sync.rs:12:5 in brevduva_core::sync::run"
        );
        assert_eq!(redact("logs/service.log is 10 MB"), "logs/service.log is 10 MB");
        if let Some(home) = std::env::var_os("HOME").and_then(|h| h.into_string().ok()) {
            assert_eq!(redact(&format!("{home}/Library/x.rs")), "~/Library/x.rs");
        }
    }

    #[test]
    fn text_quoted_in_backticks_is_taken_out_when_it_is_not_code() {
        // Rust's message for a string cut inside a letter quotes the whole string
        let m = "byte index 7 is not a char boundary; it is inside 'å' (bytes 6..8) of `Hej Anna, vi ses på fredag`";
        assert_eq!(redact(m), "byte index 7 is not a char boundary; it is inside 'å' (bytes 6..8) of `…`");
        assert_eq!(redact("of `Lönesamtal`"), "of `…`");
        assert_eq!(redact(&format!("of `{}`", "x".repeat(41))), "of `…`");
        assert_eq!(
            redact("called `Option::unwrap()` on a `None` value"),
            "called `Option::unwrap()` on a `None` value"
        );
    }

    #[test]
    fn addresses_in_any_script_go_whole_with_their_names() {
        assert_eq!(redact("from åsa@exempel.se today"), "from <address> today");
        assert_eq!(redact("to björn.öberg@brevlåda.se"), "to <address>");
        assert_eq!(redact("server brevlåda.se refused"), "server <server> refused");
        assert_eq!(redact("from Anna Berg <anna@example.com>: ok"), "from <address>: ok");
        assert_eq!(redact("from \"Berg, Anna\" <anna@example.com>"), "from <address>");
        assert_eq!(redact("from Åsa Öberg <asa@example.com>"), "from <address>");
    }

    #[test]
    fn ipv6_addresses_go_but_times_and_paths_stay() {
        assert_eq!(redact("connect to 2001:db8::1 failed"), "connect to <server> failed");
        assert_eq!(redact("connect to fe80::1%en0 failed"), "connect to <server> failed");
        assert_eq!(redact("listening on ::1 port 3000"), "listening on <server> port 3000");
        assert_eq!(redact("peer 2001:0db8:0000:0000:0000:ff00:0042:8329"), "peer <server>");
        assert_eq!(
            redact("at 10:00:00.000Z in f64::NAN and Bad::Thing"),
            "at 10:00:00.000Z in f64::NAN and Bad::Thing"
        );
    }

    #[test]
    fn rs_so_and_app_are_files_only_in_paths_or_with_a_line() {
        assert_eq!(redact("at core/src/sync.rs:12:5"), "at core/src/sync.rs:12:5");
        assert_eq!(redact("in sync.rs:12"), "in sync.rs:12");
        assert_eq!(redact("loading /usr/lib/libssl.so"), "loading /usr/lib/libssl.so");
        assert_eq!(redact("/Applications/Brevduva.app/Contents"), "/Applications/Brevduva.app/Contents");
        assert_eq!(redact("connecting to mail.example.rs"), "connecting to <server>");
        assert_eq!(redact("connecting to posta.so and calendar.app"), "connecting to <server> and <server>");
    }

    #[test]
    fn passwords_tokens_and_logins_go() {
        assert_eq!(redact("Authorization: Bearer eyJhbGciOi.abc-123"), "Authorization: Bearer <removed>");
        assert_eq!(redact("header Basic YW5uYTpodW50ZXIy sent"), "header Basic <removed> sent");
        assert_eq!(redact("url had password=hunter2&x=1"), "url had password=<removed>");
        assert_eq!(redact("token: abc123"), "token: <removed>");
        assert_eq!(redact("C: a1 LOGIN anna hunter2"), "C: a1 LOGIN <removed>");
        assert_eq!(redact("a1 login \"anna\" \"hunter 2\""), "a1 login <removed>");
        assert_eq!(
            redact("Login failed: the server did not accept the LOGIN"),
            "Login failed: the server did not accept the LOGIN"
        );
    }

    #[test]
    fn a_report_says_what_where_and_when_and_is_redacted() {
        let text = format(&report(
            vec!["2026 sync failed for bob@example.net on mail.example.net".into()],
            "   0: brevduva::main\n   1: std::rt::lang_start".into(),
        ));
        assert!(text.starts_with("Brevduva closed unexpectedly.\n\nVersion: 1.2.0\nSystem: macos aarch64\nTime: 2026-12-12T10:00:00.000Z\nKind: crash (thread 'main')\nWhere: src-tauri/src/main.rs:12:5\n"), "{text}");
        assert!(text.contains("Message: called `Option::unwrap()` on a `None` value for <address>\n"), "{text}");
        assert!(text.contains("\nBacktrace:\n   0: brevduva::main\n   1: std::rt::lang_start\n"), "{text}");
        assert!(text.ends_with(&format!("{LOG}\n2026 sync failed for <address> on <server>\n")), "{text}");
        let (head, bt, log) = split(&text);
        assert!(head.contains("Message: "));
        assert_eq!(bt.len(), 2);
        assert_eq!(log, vec!["2026 sync failed for <address> on <server>"]);
    }

    #[test]
    fn the_github_link_is_filled_in_and_kept_short_log_first() {
        let short = format(&report(vec!["one line".into()], "   0: main".into()));
        let url = github_url(&short);
        assert!(url.starts_with(&format!("{ISSUES}?title=Crash+report%3A+called+%60Option%3A%3Aunwrap")), "{url}");
        assert!(url.contains("one+line") && url.contains("0%3A+main"));
        assert!(!url.contains("example.com"));

        let log: Vec<String> = (0..LOG_LINES)
            .map(|i| format!("2026-12-12T10:00:{i:02}Z line number {i} of the log, with some words"))
            .collect();
        let bt: String = (0..20)
            .map(|i| format!("  {i:3}: some::module::function_{i}\n             at ./src/file_{i}.rs:{i}:5\n"))
            .collect();
        let long = format(&report(log, bt));
        let url = github_url(&long);
        assert!(url.len() <= URL_MAX, "{}", url.len());
        // the newest log lines and the start of the backtrace are kept; the oldest log lines went first
        assert!(url.contains("line+number+199+"), "the last log line is kept");
        assert!(!url.contains("line+number+0+"), "the oldest went");
        assert!(url.contains("function_0%0A"), "the backtrace's start is kept");

        // a huge backtrace: the log is gone entirely, the backtrace cut from its end
        let bt: String = (0..2000).map(|i| format!("  {i}: frame_{i}\n")).collect();
        let url = github_url(&format(&report(vec!["only line".into()], bt)));
        assert!(
            url.len() <= URL_MAX
                && url.contains("frame_0%0A")
                && !url.contains("frame_1999")
                && !url.contains("only+line")
        );

        // and a message too long for any link still gives one
        let mut r = report(vec![], String::new());
        r.message = "x".repeat(20_000);
        let url = github_url(&format(&r));
        assert!(url.len() <= URL_MAX && url.starts_with(ISSUES));
    }

    #[test]
    fn the_newest_unhandled_report_is_offered_once() {
        let d = tempfile::tempdir().unwrap();
        assert!(pending_in(d.path()).is_none());
        std::fs::write(d.path().join("crash-20261211T100000000Z.txt"), "old").unwrap();
        std::fs::write(d.path().join("crash-20261212T100000000Z.txt"), format(&report(vec![], String::new()))).unwrap();
        let p = pending_in(d.path()).unwrap();
        assert_eq!(p.name, "crash-20261212T100000000Z.txt");
        assert_eq!(p.kind, Kind::Crash);
        assert!(p.text.starts_with("Brevduva closed unexpectedly."));
        handled_in(d.path(), &p.name);
        assert!(pending_in(d.path()).is_none());
        handled_in(d.path(), "crash-20261211T100000000Z.txt"); // an older one changes nothing
        assert!(pending_in(d.path()).is_none());
        std::fs::write(d.path().join("crash-20261213T100000000Z.txt"), "Kind: window").unwrap();
        assert_eq!(pending_in(d.path()).unwrap().name, "crash-20261213T100000000Z.txt");
        for i in 0..15 {
            std::fs::write(d.path().join(format!("crash-20261214T1000000{i:02}Z.txt")), "x").unwrap();
        }
        prune(d.path());
        assert_eq!(reports(d.path()).len(), KEEP);
    }

    fn written_at(path: &Path, secs: u64) {
        let f = std::fs::File::options().write(true).open(path).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
    }

    #[test]
    fn a_second_report_in_the_same_millisecond_is_the_newer() {
        let d = tempfile::tempdir().unwrap();
        for (name, at) in [
            ("crash-20261212T100000000Z.txt", 1_000),
            ("crash-20261212T100000000Z-1.txt", 1_000),
            ("crash-20261212T100000000Z-2.txt", 1_000),
        ] {
            std::fs::write(d.path().join(name), "x").unwrap();
            written_at(&d.path().join(name), at);
        }
        assert_eq!(
            reports(d.path()),
            ["crash-20261212T100000000Z.txt", "crash-20261212T100000000Z-1.txt", "crash-20261212T100000000Z-2.txt"]
        );
        assert_eq!(pending_in(d.path()).unwrap().name, "crash-20261212T100000000Z-2.txt");
        handled_in(d.path(), "crash-20261212T100000000Z-2.txt");
        assert!(pending_in(d.path()).is_none(), "and every one before it");
    }

    #[test]
    fn a_report_written_after_the_clock_went_back_is_still_offered() {
        let d = tempfile::tempdir().unwrap();
        let (later_name, earlier_name) = ("crash-20261213T100000000Z.txt", "crash-20261212T090000000Z.txt");
        std::fs::write(d.path().join(later_name), "x").unwrap();
        written_at(&d.path().join(later_name), 1_000);
        handled_in(d.path(), later_name);
        assert!(pending_in(d.path()).is_none());
        // the clock was set back a day: the next report's name sorts first, but it was written after
        std::fs::write(d.path().join(earlier_name), "x").unwrap();
        written_at(&d.path().join(earlier_name), 2_000);
        assert_eq!(pending_in(d.path()).unwrap().name, earlier_name);
        handled_in(d.path(), earlier_name);
        assert!(pending_in(d.path()).is_none());
    }

    #[test]
    fn what_an_earlier_version_marked_handled_stays_handled() {
        let d = tempfile::tempdir().unwrap();
        for (i, name) in
            ["crash-20261211T100000000Z.txt", "crash-20261212T100000000Z.txt", "crash-20261213T100000000Z.txt"]
                .iter()
                .enumerate()
        {
            std::fs::write(d.path().join(name), "x").unwrap();
            written_at(&d.path().join(name), 1_000 + i as u64);
        }
        std::fs::write(d.path().join(HANDLED_BEFORE), "crash-20261212T100000000Z.txt").unwrap();
        assert_eq!(pending_in(d.path()).unwrap().name, "crash-20261213T100000000Z.txt");
        handled_in(d.path(), "crash-20261213T100000000Z.txt");
        assert!(pending_in(d.path()).is_none());
        assert!(!d.path().join(HANDLED_BEFORE).exists());
    }

    #[test]
    fn page_errors_and_panics_have_room_of_their_own() {
        let limits = Limits::new();
        for _ in 0..MOST_PER_RUN {
            assert!(limits.allow(Kind::Page));
        }
        assert!(!limits.allow(Kind::Page), "a page that keeps failing writes a few");
        assert!(limits.allow(Kind::Crash), "a panic after them is still written");
        assert!(limits.allow(Kind::Background));
        assert!(limits.allow(Kind::Crash));
        assert!(!limits.allow(Kind::Background));
    }

    #[test]
    fn a_panic_on_another_thread_leaves_a_report() {
        let d = tempfile::tempdir().unwrap();
        set_dir(d.path().to_path_buf());
        install("9.9.9");
        let _ = std::thread::Builder::new()
            .name("worker".into())
            .spawn(|| panic!("sync of ann@example.com broke"))
            .unwrap()
            .join();
        let _ = std::panic::take_hook(); // the default hook again for the other tests
        *DIR.lock().unwrap() = None;
        let p = pending_in(d.path()).expect("a report");
        assert_eq!(p.kind, Kind::Background);
        assert!(p.text.contains("Version: 9.9.9\n"), "{}", p.text);
        assert!(p.text.contains("Kind: background task (thread 'worker')\n"), "{}", p.text);
        assert!(p.text.contains("Message: sync of <address> broke\n"), "{}", p.text);
        assert!(p.text.contains("Where: core/src/crash.rs:"), "{}", p.text);
    }

    #[test]
    fn the_tail_is_the_last_lines() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("service.log");
        std::fs::write(&p, (0..300).map(|i| format!("line {i}\n")).collect::<String>()).unwrap();
        let t = tail(&p, LOG_LINES);
        assert_eq!(t.len(), LOG_LINES);
        assert_eq!(t[0], "line 100");
        assert_eq!(t[199], "line 299");
        assert!(tail(&d.path().join("none"), 5).is_empty());
    }
}
