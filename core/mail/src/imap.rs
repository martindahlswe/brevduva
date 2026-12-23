//! IMAP connections (imap-next): connecting with TLS, STARTTLS or neither, signing in and reading the server's
//! capabilities. Sync builds on [`Session`] in step 3.

use imap_next::client::{Client, Event, Options};
use imap_next::imap_types::command::{Command, CommandBody};
use imap_next::imap_types::core::Tag;
use imap_next::imap_types::response::{Code, Data, Greeting, GreetingKind, Status, StatusBody, StatusKind};
use imap_next::{Interrupt, State};
use tokio::net::TcpStream;

use crate::wire::{Conn, Wire};
use crate::{CONNECT_TIMEOUT, Capabilities, Security, Server, tls};

pub use imap_next::imap_types::search::SearchKey;

/// SEARCH BEFORE a day.
pub fn before(day: brevduva_time::Date) -> SearchKey<'static> {
    SearchKey::Before(crate::imap_dates::search_day(day))
}

/// SEARCH SINCE a day.
pub fn since(day: brevduva_time::Date) -> SearchKey<'static> {
    SearchKey::Since(crate::imap_dates::search_day(day))
}

/// What a search asks the server, in plain terms (see [`Term::key`]).
#[derive(Debug, Clone, PartialEq)]
pub enum Term {
    From(String),
    To(String),
    Cc(String),
    Subject(String),
    /// headers and body
    Text(String),
    Seen(bool),
    Flagged,
    Answered,
    Keyword(String),
    Since(brevduva_time::Date),
    Before(brevduva_time::Date),
    Not(Box<Term>),
    /// any of these
    Or(Vec<Term>),
}

impl Term {
    fn one(&self) -> Option<SearchKey<'static>> {
        use imap_next::imap_types::core::{AString, Atom};
        let text = |s: &String| AString::try_from(s.clone()).ok();
        Some(match self {
            Term::From(v) => SearchKey::From(text(v)?),
            Term::To(v) => SearchKey::To(text(v)?),
            Term::Cc(v) => SearchKey::Cc(text(v)?),
            Term::Subject(v) => SearchKey::Subject(text(v)?),
            Term::Text(v) => SearchKey::Text(text(v)?),
            Term::Seen(true) => SearchKey::Seen,
            Term::Seen(false) => SearchKey::Unseen,
            Term::Flagged => SearchKey::Flagged,
            Term::Answered => SearchKey::Answered,
            Term::Keyword(k) => SearchKey::Keyword(Atom::try_from(k.clone()).ok()?),
            Term::Since(d) => since(*d),
            Term::Before(d) => before(*d),
            Term::Not(t) => SearchKey::Not(Box::new(t.one()?)),
            Term::Or(ts) => {
                let mut keys = ts.iter().map(Term::one).collect::<Option<Vec<_>>>()?.into_iter();
                let first = keys.next()?;
                keys.fold(first, |a, b| SearchKey::Or(Box::new(a), Box::new(b)))
            }
        })
    }

    /// All of these, as one search key (`None` when a value can't be sent, or there is nothing).
    pub fn key(all: &[Term]) -> Option<SearchKey<'static>> {
        let keys = all.iter().map(Term::one).collect::<Option<Vec<_>>>()?;
        match keys.len() {
            0 => None,
            1 => keys.into_iter().next(),
            _ => Some(SearchKey::And(imap_next::imap_types::core::Vec1::try_from(keys).ok()?)),
        }
    }
}

const WHAT: &str = "mail server";

/// Something went wrong with the mail server.
#[derive(Debug, thiserror::Error)]
pub enum ImapError {
    /// No connection (address, port, TLS, time).
    #[error("{0}")]
    Connect(String),
    /// The server said NO or BAD; the sentence is already in plain words.
    #[error("{0}")]
    Refused(String),
    /// The connection went away in the middle (the server hung up or crashed, the network changed, the laptop
    /// slept): usually back a moment later, so worth trying again.
    #[error("{0}")]
    Lost(String),
    /// The folder's UIDVALIDITY is not the one the UIDs at hand were learnt under (RFC 3501 / 9051 §2.3.1.1): they may
    /// name other messages now, so nothing was done with them. The folder must be mirrored afresh first.
    #[error("{0}")]
    UidsChanged(String),
}

/// Most untagged answers (FETCH, EXISTS, SEARCH, OK [code]...) taken for one command: 2 million. A server that
/// never sends the final answer would otherwise make the app keep every line until memory runs out. Real commands stay
/// well below: fetching the flags of a folder of 500,000 messages is 500,000 answers. Past the limit that one
/// command fails as a lost connection (the next sync connects again); the rest of the sync goes on.
const MAX_UNTAGGED: usize = 2_000_000;

/// Most bytes one answer line from the server may take, literals included: 256 MB. The largest single answer is a
/// whole message fetched for reading, saving or forwarding (one FETCH BODY.PEEK[] with the message as one literal).
/// Mail providers cap a message at 25 to 150 MB (Exchange Online's highest setting is 150 MB), so this never bites a
/// real message; without it imap-next's own default (100 MB) applied, below what some servers accept. A larger answer
/// fails that command with [`too_large_answer`].
const MAX_RESPONSE_BYTES: u32 = 256 * 1024 * 1024;

/// Most bytes the server may send while one command (or one pipelined group) runs: 1 GB. The most a real command
/// brings is the offline prefetch, which asks for up to 300 messages of under 3 MB each in one FETCH (about 900 MB at
/// the very worst; real batches are a small part of that), and the search index, which keeps its batches under 25 MB.
/// Fetching flags or headers for a folder of 500,000 messages is some tens of MB. A server that keeps sending past
/// this (like one that never sends the final OK) fails the command as a lost connection, as [`MAX_UNTAGGED`] does.
const MAX_COMMAND_BYTES: u64 = 1024 * 1024 * 1024;

/// Said when the server advertises LOGINDISABLED: it takes no password on an unencrypted connection.
pub(crate) const LOGIN_DISABLED: &str = "The mail server doesn't accept a password on an unencrypted connection. Choose TLS or STARTTLS for it under Security.";

/// Said when the server takes a password only in a way Brevduva doesn't offer (it disabled LOGIN and lists no
/// AUTH=PLAIN, even on an encrypted connection).
pub(crate) const NO_PASSWORD_WAY: &str =
    "The mail server doesn't accept a user name and password in a way Brevduva supports.";

/// Most answers in a row the server may send that can't be read (skipped one by one) before the connection is given
/// up as broken.
pub(crate) const MAX_UNREADABLE: usize = 100;

/// How a password goes to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignIn {
    /// AUTHENTICATE PLAIN (RFC 4616): UTF-8, and what servers list first.
    Plain,
    /// The classic LOGIN command.
    Login,
}

/// Whether the greeting's PREAUTH (already signed in) holds. Not with STARTTLS: that greeting came before the
/// encryption, so anyone on the way could have written it, and nothing after the upgrade says the same.
pub(crate) fn signed_in_by_greeting(preauth: bool, security: Security) -> bool {
    preauth && security != Security::Starttls
}

/// How to sign in, from what the server lists before signing in: AUTHENTICATE PLAIN where it lists AUTH=PLAIN, else
/// LOGIN. A server that says LOGINDISABLED takes no LOGIN (RFC 9051 §6.2.3), and on an unencrypted connection it is
/// asking for no password at all: nothing is sent then.
pub(crate) fn sign_in_way(caps: &[String], encrypted: bool) -> Result<SignIn, ImapError> {
    let has = |c: &str| caps.iter().any(|x| x == c);
    if has("LOGINDISABLED") {
        if !encrypted {
            return Err(ImapError::Refused(LOGIN_DISABLED.into()));
        }
        if !has("AUTH=PLAIN") {
            return Err(ImapError::Refused(NO_PASSWORD_WAY.into()));
        }
    }
    Ok(if has("AUTH=PLAIN") { SignIn::Plain } else { SignIn::Login })
}

/// The PLAIN message (RFC 4616): no separate identity to act as, then the user name and the password, each after a
/// NUL byte.
pub(crate) fn plain_message(user: &str, password: &str) -> Vec<u8> {
    let mut m = Vec::with_capacity(user.len() + password.len() + 2);
    m.push(0);
    m.extend_from_slice(user.as_bytes());
    m.push(0);
    m.extend_from_slice(password.as_bytes());
    m
}

/// The app's version, as released (the repository's package.json, which every release sets; the Rust crates keep a
/// version of their own). Said in ID.
pub(crate) fn app_version() -> String {
    let package = include_str!("../../../package.json");
    package
        .split_once("\"version\"")
        .and_then(|(_, rest)| rest.split('"').nth(1))
        .unwrap_or(env!("CARGO_PKG_VERSION"))
        .to_string()
}

/// A signed-in connection.
pub struct Session {
    stream: Wire,
    client: Counted,
    pub(crate) capabilities: Vec<String>,
    next_tag: u32,
    /// Response codes of untagged OKs (SELECT's UIDVALIDITY, UIDNEXT, HIGHESTMODSEQ), until read.
    pub(crate) untagged_codes: Vec<Code<'static>>,
    /// ENABLE QRESYNC was accepted (from then on the server reports deletions as VANISHED).
    pub(crate) qresync_on: bool,
    /// Flags the server reported, unasked, during the last [`Session::fetch_rows`] for messages it wasn't asked about
    /// (RFC 3501 §7): (UID, all its flags now), oldest first. See [`Session::take_flag_updates`].
    pub(crate) flag_updates: Vec<(u32, Vec<String>)>,
    /// The UIDVALIDITY of the folder the last copy or move went to, from its COPYUID (UIDPLUS).
    pub(crate) copied_into: Option<u32>,
    /// What the server asked to be shown to the user ([ALERT], RFC 9051 §7.1), until taken
    /// ([`Session::take_alerts`]).
    alerts: Vec<String>,
    /// [`MAX_UNTAGGED`]; lower in tests.
    max_untagged: usize,
    /// [`MAX_COMMAND_BYTES`]; lower in tests.
    max_command_bytes: u64,
    /// Most unreadable answers in a row: [`MAX_UNREADABLE`], or more while as many answers are asked for.
    pub(crate) max_unreadable: usize,
    /// Answers passed over since the last command was sent.
    pub(crate) passed_over: usize,
    /// Answers in a row that couldn't be read (see [`MAX_UNREADABLE`]).
    unreadable: usize,
    /// A command was sent and its final answer not read yet (also when the wait for it was dropped, by a timeout):
    /// the connection is in the middle of something, and is not used for anything else.
    in_flight: bool,
    /// The connection went away or was given up on (see [`ImapError::Lost`]).
    broken: bool,
    /// The last command was handed over whole (imap-next said so). False after a break means the server can't have
    /// all of it: see [`Session::broke_before_sent`].
    sent_whole: bool,
    /// A folder is open (SELECT or EXAMINE went through, no UNSELECT or CLOSE since).
    pub(crate) folder_open: bool,
    /// The start of the last answer that couldn't be read, to tell whether it was a command's final answer.
    skipped: Vec<u8>,
}

/// imap-next's client, counting the bytes the server has sent (for [`MAX_COMMAND_BYTES`]). Derefs to the client.
struct Counted {
    client: Client,
    received: u64,
}

impl State for Counted {
    type Event = Event;
    type Error = imap_next::client::Error;

    fn enqueue_input(&mut self, bytes: &[u8]) {
        self.received = self.received.saturating_add(bytes.len() as u64);
        self.client.enqueue_input(bytes);
    }

    fn next(&mut self) -> Result<Event, Interrupt<Self::Error>> {
        self.client.next()
    }
}

impl std::ops::Deref for Counted {
    type Target = Client;
    fn deref(&self) -> &Client {
        &self.client
    }
}

impl std::ops::DerefMut for Counted {
    fn deref_mut(&mut self) -> &mut Client {
        &mut self.client
    }
}

/// Signs in and says what the server supports, then signs out.
pub async fn check(server: &Server) -> Result<Capabilities, ImapError> {
    let s = Session::open(server).await?;
    let caps = s.capabilities();
    s.logout().await;
    Ok(caps)
}

impl Session {
    /// Connects and signs in, within [`CONNECT_TIMEOUT`].
    pub async fn open(server: &Server) -> Result<Session, ImapError> {
        tokio::time::timeout(CONNECT_TIMEOUT, Self::open_now(server))
            .await
            .map_err(|_| ImapError::Connect(format!("The {WHAT} {} did not answer in time.", server.host)))?
    }

    async fn open_now(server: &Server) -> Result<Session, ImapError> {
        let tcp = TcpStream::connect((server.host.as_str(), server.port))
            .await
            .map_err(|e| ImapError::Connect(crate::connect_error(WHAT, &server.host, server.port, &e)))?;
        // without encryption a password only goes to this computer or the local network: the address connected to
        let plain_ok =
            server.security != Security::None || tcp.peer_addr().is_ok_and(|a| crate::password_may_go_plain(a.ip()));
        let mut s = match server.security {
            Security::Tls => Session::new(Conn::Tls(Box::new(upgrade(tcp, &server.host).await?)), false),
            Security::Starttls | Security::None => Session::new(Conn::Plain(tcp), false),
        };
        let greeting = s.greeting().await?;
        s.take_capabilities_from(greeting.code.as_ref());
        if server.security == Security::Starttls {
            s.run(CommandBody::StartTLS).await?;
            let tcp = s
                .stream
                .into_tcp()
                .ok_or_else(|| ImapError::Connect(format!("The secure connection to the {WHAT} failed (STARTTLS).")))?;
            // after STARTTLS there's no second greeting; what was learnt before the upgrade can't be trusted
            s = Session::new(Conn::Tls(Box::new(upgrade(tcp, &server.host).await?)), true);
        }
        if !signed_in_by_greeting(greeting.kind == GreetingKind::PreAuth, server.security) {
            // what may be done before signing in: unknown when the greeting didn't say, and after STARTTLS
            if s.capabilities.is_empty() {
                s.ask_capabilities().await?;
            }
            let how = sign_in_way(&s.capabilities, server.security != Security::None)?;
            if !plain_ok {
                return Err(ImapError::Refused(crate::plain_password_refused(WHAT, &server.host)));
            }
            // what a server supports may change on signing in (RFC 9051 §7.1.2): learnt anew, from its OK or by asking
            let ok = match s.sign_in(how, &server.username, &server.password).await? {
                Ok(ok) => ok,
                Err(no) => {
                    let code = no.code.as_ref().map(code_name).unwrap_or_default();
                    // an alert sent just before the refusal is the reason when the refusal itself gives none
                    return Err(match s.alerts.pop() {
                        Some(alert) if code != "ALERT" && plain(&code).is_none() => login_refused("ALERT", &alert),
                        _ => login_refused(&code, no.text.inner()),
                    });
                }
            };
            s.capabilities.clear();
            s.take_capabilities_from(ok.code.as_ref());
        }
        if s.capabilities.is_empty() || !s.capabilities.iter().any(|c| c.starts_with("IMAP4")) {
            s.ask_capabilities().await?;
        }
        s.compress().await?;
        s.send_id().await?;
        Ok(s)
    }

    /// COMPRESS DEFLATE (RFC 4978), where the server lists COMPRESS=DEFLATE: from the server's OK on, everything both
    /// ways is deflated, over TLS too. Mail, headers and folder lists shrink to a third or so on the network. A
    /// refusal leaves the connection as it was.
    async fn compress(&mut self) -> Result<(), ImapError> {
        use imap_next::imap_types::extensions::compress::CompressionAlgorithm;
        if !self.has("COMPRESS=DEFLATE") || self.stream.compressed() {
            return Ok(());
        }
        // what comes right after the OK is compressed already: kept back from the client, for the inflater
        self.stream.line_by_line(true);
        let answer = self.run_status(CommandBody::Compress { algorithm: CompressionAlgorithm::Deflate }).await;
        self.stream.line_by_line(false);
        if answer?.is_ok() {
            self.stream.deflate();
        }
        Ok(())
    }

    /// Whether this connection is compressed (COMPRESS DEFLATE went through).
    pub fn compressed(&self) -> bool {
        self.stream.compressed()
    }

    /// Signs in the way chosen: the final answer, OK or the refusal.
    async fn sign_in(
        &mut self,
        how: SignIn,
        user: &str,
        password: &str,
    ) -> Result<Result<StatusBody<'static>, StatusBody<'static>>, ImapError> {
        if how == SignIn::Plain {
            match self.authenticate_plain(user, password).await? {
                // a server that lists AUTH=PLAIN but can't parse the command: the classic LOGIN is tried once
                Err(no) if no.kind == StatusKind::Bad && no.code.is_none() && !self.has("LOGINDISABLED") => {}
                done => return Ok(done),
            }
        }
        let login = CommandBody::login(user.to_string(), password.to_string()).map_err(|_| {
            ImapError::Refused("The user name or password has characters the mail server can't be sent.".into())
        })?;
        Ok(self.run_status(login).await?.map(|(_, ok)| ok))
    }

    /// AUTHENTICATE PLAIN (RFC 4616): the user name and password as UTF-8, in the command itself where the server
    /// takes that (SASL-IR, RFC 4959), else after its go-ahead.
    async fn authenticate_plain(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<Result<StatusBody<'static>, StatusBody<'static>>, ImapError> {
        use imap_next::imap_types::auth::{AuthMechanism, AuthenticateData};
        let message = plain_message(user, password);
        let at_once = self.has("SASL-IR");
        let body = if at_once {
            CommandBody::authenticate_with_ir(AuthMechanism::Plain, message.clone())
        } else {
            CommandBody::authenticate(AuthMechanism::Plain)
        };
        let tag = self.tag();
        self.client.enqueue_command(Command { tag, body });
        self.unreadable = 0;
        let mut sent = at_once;
        loop {
            let Some(event) = self.next_event().await? else { continue };
            match event {
                Event::AuthenticateContinuationRequestReceived { .. } => {
                    // the credentials once; a second go-ahead means the server wants something PLAIN doesn't have
                    let data =
                        if sent { AuthenticateData::Cancel } else { AuthenticateData::r#continue(message.clone()) };
                    sent = true;
                    let _ = self.client.set_authenticate_data(data);
                }
                Event::AuthenticateStatusReceived { status, .. } => {
                    let body = match status {
                        Status::Tagged(t) => t.body,
                        Status::Untagged(b) => b,
                        Status::Bye(b) => StatusBody { kind: StatusKind::No, code: b.code, text: b.text },
                    };
                    return Ok(if body.kind == StatusKind::Ok {
                        self.note_alert(body.code.as_ref(), body.text.inner());
                        Ok(body)
                    } else {
                        Err(body)
                    });
                }
                Event::StatusReceived { status: Status::Untagged(StatusBody { code: Some(c), text, .. }) } => {
                    self.note_alert(Some(&c), text.inner());
                }
                Event::StatusReceived { status: Status::Bye(b) } => {
                    return Err(ImapError::Lost(format!(
                        "The {WHAT} closed the connection: {}",
                        clean(b.text.inner())
                    )));
                }
                _ => {}
            }
        }
    }

    /// ID (RFC 2971), where the server has it: the app's name and version, nothing about the computer or the person.
    /// Some providers keep a folder closed to clients that never said who they are. A refusal changes nothing.
    async fn send_id(&mut self) -> Result<(), ImapError> {
        use imap_next::imap_types::core::{IString, NString};
        if !self.has("ID") {
            return Ok(());
        }
        let pair = |k: &str, v: &str| -> Option<(IString<'static>, NString<'static>)> {
            Some((IString::try_from(k.to_string()).ok()?, NString(Some(IString::try_from(v.to_string()).ok()?))))
        };
        let parameters =
            [pair("name", "Brevduva"), pair("version", &app_version())].into_iter().collect::<Option<Vec<_>>>();
        match self.run_status(CommandBody::Id { parameters }).await {
            Ok(_) | Err(ImapError::Refused(_)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// CAPABILITY: what the server supports now.
    async fn ask_capabilities(&mut self) -> Result<(), ImapError> {
        let (data, _) = self.run(CommandBody::Capability).await?;
        for d in data {
            if let Data::Capability(caps) = d {
                self.capabilities = caps.as_ref().iter().map(|c| c.to_string().to_ascii_uppercase()).collect();
            }
        }
        Ok(())
    }

    fn new(conn: Conn, discard_greeting: bool) -> Session {
        let mut options = Options::default();
        options.crlf_relaxed = true;
        options.discard_greeting = discard_greeting;
        options.max_response_size = MAX_RESPONSE_BYTES;
        let client = Counted { client: Client::new(options), received: 0 };
        Session {
            stream: Wire::new(conn),
            client,
            capabilities: Vec::new(),
            next_tag: 1,
            untagged_codes: Vec::new(),
            qresync_on: false,
            flag_updates: Vec::new(),
            copied_into: None,
            alerts: Vec::new(),
            max_untagged: MAX_UNTAGGED,
            max_command_bytes: MAX_COMMAND_BYTES,
            unreadable: 0,
            skipped: Vec::new(),
            max_unreadable: MAX_UNREADABLE,
            passed_over: 0,
            in_flight: false,
            broken: false,
            folder_open: false,
            sent_whole: false,
        }
    }

    /// Whether the connection can be used again for something else: nothing is half done on it and it didn't break.
    pub fn reusable(&self) -> bool {
        !self.in_flight && !self.broken
    }

    /// Leaves the open folder, if any, so the connection can be handed to the next job as a fresh one would be.
    /// False when that didn't work (or the server has no UNSELECT while a folder is open): the connection is then
    /// best not used again.
    pub async fn reset(&mut self) -> bool {
        if !self.reusable() {
            return false;
        }
        self.flag_updates.clear();
        self.untagged_codes.clear();
        self.copied_into = None;
        if !self.folder_open {
            return true;
        }
        if !self.has("UNSELECT") {
            return false;
        }
        matches!(self.run_status(CommandBody::Unselect).await, Ok(Ok(_)))
    }

    /// The last command failed because the connection broke before all of it was sent: the server can't have carried
    /// it out (it never had the end of it), so it may be sent again on another connection without being done twice.
    /// Never true when in doubt: a command imap-next counts as sent may still have been cut off in the network.
    pub fn broke_before_sent(&self) -> bool {
        self.broken && !self.sent_whole
    }

    /// A NOOP: whether the connection still answers.
    pub async fn alive(&mut self) -> bool {
        self.reusable() && matches!(self.run_status(CommandBody::Noop).await, Ok(Ok(_)))
    }

    fn tag(&mut self) -> Tag<'static> {
        let tag = Tag::try_from(format!("B{}", self.next_tag)).expect("a valid tag");
        self.next_tag += 1;
        tag
    }

    /// The next event from the server, or `None` for an answer that couldn't be read. imap-next has dropped that
    /// answer and goes on with the next one, so one unknown or broken line (an extension's answer the parser doesn't
    /// know, a server's quirk) costs only itself (RFC 9051 §7: a client ignores what it doesn't understand). Too many
    /// in a row end the connection.
    async fn next_event(&mut self) -> Result<Option<Event>, ImapError> {
        use crate::wire::Error;
        use imap_next::client::Error as E;
        match self.stream.next(&mut self.client).await {
            Ok(e) => {
                self.unreadable = 0;
                Ok(Some(e))
            }
            Err(Error::State(E::MalformedMessage { discarded_bytes } | E::ExpectedCrlfGotLf { discarded_bytes })) => {
                self.unreadable += 1;
                self.passed_over += 1;
                if self.unreadable > self.max_unreadable {
                    return Err(ImapError::Lost(format!(
                        "The {WHAT} sent answers that couldn't be read; the connection was dropped."
                    )));
                }
                let bytes = discarded_bytes.declassify();
                // only the first line, and only its start: enough for the tag and outcome of a final answer
                let end = bytes.iter().position(|b| *b == b'\r' || *b == b'\n').unwrap_or(bytes.len()).min(300);
                self.skipped = bytes[..end].to_vec();
                eprintln!(
                    "brevduva: skipped an answer from the mail server that couldn't be read ({} bytes)",
                    bytes.len()
                );
                Ok(None)
            }
            Err(e) => Err(lost(e)),
        }
    }

    /// The last skipped answer as the final answer of the command tagged `tag`, if that is what it was
    /// (`B12 OK [some code this parser doesn't know] done`): its outcome and words, without the code.
    fn skipped_final(&self, tag: &Tag<'_>) -> Option<StatusBody<'static>> {
        use imap_next::imap_types::core::Text;
        let line = String::from_utf8_lossy(&self.skipped);
        let rest = line.strip_prefix(tag.inner())?.strip_prefix(' ')?;
        let (word, words) = rest.split_once(' ').unwrap_or((rest, ""));
        let kind = match word.to_ascii_uppercase().as_str() {
            "OK" => StatusKind::Ok,
            "NO" => StatusKind::No,
            "BAD" => StatusKind::Bad,
            _ => return None,
        };
        // the words after a response code this parser couldn't read
        let words = match words.strip_prefix('[') {
            Some(w) => w.split_once(']').map_or(words, |(_, t)| t.trim_start()),
            None => words,
        };
        let text = Text::try_from(words.to_string()).or_else(|_| Text::try_from("done".to_string())).ok()?;
        Some(StatusBody { kind, code: None, text })
    }

    /// What the server asked to be shown to the user since last asked: its [ALERT]s, in plain text.
    pub fn take_alerts(&mut self) -> Vec<String> {
        std::mem::take(&mut self.alerts)
    }

    fn note_alert(&mut self, code: Option<&Code<'_>>, text: &str) {
        let text = clean(text);
        if matches!(code, Some(Code::Alert))
            && !text.is_empty()
            && !self.alerts.contains(&text)
            && self.alerts.len() < 10
        {
            self.alerts.push(text);
        }
    }

    /// What the server supports.
    pub fn capabilities(&self) -> Capabilities {
        let has = |c: &str| self.capabilities.iter().any(|x| x == c);
        Capabilities {
            condstore: has("CONDSTORE") || has("QRESYNC"),
            qresync: has("QRESYNC"),
            idle: has("IDLE"),
            move_: has("MOVE"),
        }
    }

    /// Signs out (politely: an error here changes nothing).
    pub async fn logout(mut self) {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), self.run(CommandBody::Logout)).await;
    }

    fn take_capabilities_from(&mut self, code: Option<&Code<'_>>) {
        if let Some(Code::Capability(caps)) = code {
            self.capabilities = caps.as_ref().iter().map(|c| c.to_string().to_ascii_uppercase()).collect();
        }
    }

    async fn greeting(&mut self) -> Result<Greeting<'static>, ImapError> {
        loop {
            match self.stream.next(&mut self.client).await.map_err(lost)? {
                Event::GreetingReceived { greeting } if greeting.kind == GreetingKind::Bye => {
                    return Err(ImapError::Refused(format!(
                        "The {WHAT} turned the connection away: {}",
                        greeting.text.inner()
                    )));
                }
                Event::GreetingReceived { greeting } => {
                    self.note_alert(greeting.code.as_ref(), greeting.text.inner());
                    return Ok(greeting);
                }
                _ => {}
            }
        }
    }

    /// Sends one command and waits for its answer: the untagged data that came with it and the final OK.
    pub async fn run(
        &mut self,
        body: CommandBody<'static>,
    ) -> Result<(Vec<Data<'static>>, StatusBody<'static>), ImapError> {
        match self.run_status(body).await? {
            Ok(done) => Ok(done),
            Err(no) => Err(refused(&no, "do this")),
        }
    }

    /// As [`Session::run`], but a refusal keeps the server's response code (RFC 5530: ALREADYEXISTS, NOPERM...) and
    /// its words, for callers that answer each code in their own way.
    pub async fn run_coded(&mut self, body: CommandBody<'static>) -> Result<Vec<Data<'static>>, Coded> {
        match self.run_status(body).await {
            Ok(Ok((data, _))) => Ok(data),
            Ok(Err(no)) => Err(Coded {
                code: no.code.as_ref().map(code_name).unwrap_or_default(),
                text: clean(no.text.inner()),
                error: refused(&no, "do this"),
            }),
            Err(e) => Err(Coded { code: String::new(), text: String::new(), error: e }),
        }
    }

    async fn run_status(
        &mut self,
        body: CommandBody<'static>,
    ) -> Result<Result<(Vec<Data<'static>>, StatusBody<'static>), StatusBody<'static>>, ImapError> {
        let opens = matches!(body, CommandBody::Select { .. } | CommandBody::Examine { .. });
        let leaves = matches!(body, CommandBody::Unselect | CommandBody::Close);
        self.in_flight = true;
        let r = self.run_status_now(body).await;
        self.in_flight = false;
        match &r {
            Ok(Ok(_)) if opens => self.folder_open = true,
            Ok(Ok(_)) if leaves => self.folder_open = false,
            // a refused SELECT or EXAMINE leaves no folder open (RFC 9051 §6.3.2)
            Ok(Err(_)) if opens => self.folder_open = false,
            Err(_) => self.broken = true,
            _ => {}
        }
        r
    }

    async fn run_status_now(
        &mut self,
        body: CommandBody<'static>,
    ) -> Result<Result<(Vec<Data<'static>>, StatusBody<'static>), StatusBody<'static>>, ImapError> {
        let tag = self.tag();
        let handle = self.client.enqueue_command(Command { tag: tag.clone(), body });
        self.sent_whole = false;
        let mut data = Vec::new();
        let codes_from = self.untagged_codes.len();
        // untagged answers taken so far for this command (see MAX_UNTAGGED)
        let mut untagged = 0usize;
        // bytes the server had sent before this command (see MAX_COMMAND_BYTES)
        let bytes_from = self.client.received;
        self.unreadable = 0;
        self.passed_over = 0;
        loop {
            let event = self.next_event().await?;
            // (what couldn't be read counts too)
            if self.client.received - bytes_from > self.max_command_bytes {
                self.untagged_codes.truncate(codes_from);
                return Err(too_much());
            }
            let Some(event) = event else {
                // an answer that couldn't be read is passed over, unless it was this command's final one
                if let Some(body) = self.skipped_final(&tag) {
                    return Ok(if body.kind == StatusKind::Ok { Ok((data, body)) } else { Err(body) });
                }
                continue;
            };
            if matches!(event, Event::DataReceived { .. } | Event::StatusReceived { status: Status::Untagged(_) }) {
                untagged += 1;
                if untagged > self.max_untagged {
                    self.untagged_codes.truncate(codes_from);
                    return Err(too_many());
                }
            }
            match event {
                Event::CommandSent { handle: h, .. } if h == handle => self.sent_whole = true,
                Event::DataReceived { data: d } => data.push(d),
                // opening a folder while another was open (RFC 7162 3.2.11): what came before CLOSED was about the
                // folder left (its deletions, flag changes, counts), never about the one opened
                Event::StatusReceived { status: Status::Untagged(StatusBody { code: Some(Code::Closed), .. }) } => {
                    data.clear();
                    self.untagged_codes.truncate(codes_from);
                }
                Event::StatusReceived { status: Status::Untagged(StatusBody { code: Some(c), text, .. }) } => {
                    self.note_alert(Some(&c), text.inner());
                    self.untagged_codes.push(c);
                }
                Event::StatusReceived { status: Status::Tagged(t) } if t.tag == tag => {
                    if t.body.kind == StatusKind::Ok {
                        self.note_alert(t.body.code.as_ref(), t.body.text.inner());
                    }
                    return Ok(match t.body.kind {
                        StatusKind::Ok => Ok((data, t.body)),
                        _ => Err(t.body),
                    });
                }
                Event::StatusReceived { status: Status::Bye(b) } => {
                    return Err(ImapError::Lost(format!(
                        "The {WHAT} closed the connection: {}",
                        clean(b.text.inner())
                    )));
                }
                Event::CommandRejected { handle: h, status, .. } if h == handle => {
                    let body = match status {
                        Status::Tagged(t) => t.body,
                        Status::Untagged(b) => b,
                        Status::Bye(b) => StatusBody { kind: StatusKind::Bad, code: b.code, text: b.text },
                    };
                    return Ok(Err(body));
                }
                _ => {}
            }
        }
    }
}

/// A refusal with the server's response code ("" when it gave none, or the connection failed) and its words.
#[derive(Debug)]
pub struct Coded {
    pub code: String,
    pub text: String,
    pub error: ImapError,
}

impl From<ImapError> for Coded {
    fn from(error: ImapError) -> Self {
        Coded { code: String::new(), text: String::new(), error }
    }
}

/// What ended an IDLE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleEnd {
    /// The server announced a change (new mail, a deletion, a flag).
    Changed,
    /// Nothing happened within the time asked for (servers end IDLE after 30 minutes; renew before).
    Quiet,
    /// Asked to stop.
    Stopped,
}

impl Session {
    /// Waits in IDLE on the selected folder until the server announces a change, `max` passes, or `stop` is
    /// notified; then ends IDLE (DONE) and waits for the server's OK, so the session can be used again.
    pub async fn idle(&mut self, max: std::time::Duration, stop: &tokio::sync::Notify) -> Result<IdleEnd, ImapError> {
        self.in_flight = true;
        let r = self.idle_now(max, stop).await;
        self.in_flight = false;
        if r.is_err() {
            self.broken = true;
        }
        r
    }

    async fn idle_now(&mut self, max: std::time::Duration, stop: &tokio::sync::Notify) -> Result<IdleEnd, ImapError> {
        let tag = self.tag();
        let handle = self.client.enqueue_command(Command { tag: tag.clone(), body: CommandBody::Idle });
        self.unreadable = 0;
        // until the server says go ahead
        loop {
            let Some(event) = self.next_event().await? else { continue };
            match event {
                Event::IdleAccepted { handle: h, .. } if h == handle => break,
                Event::IdleRejected { handle: h, status } if h == handle => {
                    let body = match status {
                        Status::Tagged(t) => t.body,
                        Status::Untagged(b) => b,
                        Status::Bye(b) => StatusBody { kind: StatusKind::Bad, code: b.code, text: b.text },
                    };
                    return Err(refused(&body, "wait for new mail"));
                }
                Event::StatusReceived { status: Status::Bye(b) } => {
                    return Err(ImapError::Lost(format!(
                        "The {WHAT} closed the connection: {}",
                        clean(b.text.inner())
                    )));
                }
                _ => {}
            }
        }
        let deadline = tokio::time::sleep(max);
        tokio::pin!(deadline);
        let mut end = IdleEnd::Quiet;
        loop {
            tokio::select! {
                e = self.next_event() => match e? {
                    // something the parser couldn't read is still news from the server: looked at as a change
                    None | Some(Event::DataReceived { .. }) => { end = IdleEnd::Changed; break; }
                    Some(Event::StatusReceived { status: Status::Bye(b) }) => {
                        return Err(ImapError::Lost(format!("The {WHAT} closed the connection: {}", clean(b.text.inner()))));
                    }
                    // the server ended IDLE itself (its tagged answer came): no DONE, nothing more to wait for. What it
                    // saw isn't known, so it is looked at as a change
                    Some(Event::IdleRejected { handle: h, status }) if h == handle => {
                        return match status {
                            Status::Tagged(t) if t.body.kind == StatusKind::Ok => Ok(IdleEnd::Changed),
                            Status::Tagged(t) => Err(refused(&t.body, "wait for new mail")),
                            Status::Untagged(b) => Err(refused(&b, "wait for new mail")),
                            Status::Bye(b) => Err(ImapError::Lost(format!("The {WHAT} closed the connection: {}", clean(b.text.inner())))),
                        };
                    }
                    Some(_) => {}
                },
                _ = &mut deadline => break,
                _ = stop.notified() => { end = IdleEnd::Stopped; break; }
            }
        }
        self.client.set_idle_done();
        loop {
            let Some(event) = self.next_event().await? else {
                if self.skipped_final(&tag).is_some() {
                    return Ok(end);
                }
                continue;
            };
            match event {
                Event::DataReceived { .. } if end == IdleEnd::Quiet => end = IdleEnd::Changed,
                Event::StatusReceived { status: Status::Tagged(t) } if t.tag == tag => return Ok(end),
                Event::StatusReceived { status: Status::Bye(b) } => {
                    return Err(ImapError::Lost(format!(
                        "The {WHAT} closed the connection: {}",
                        clean(b.text.inner())
                    )));
                }
                _ => {}
            }
        }
    }
}

impl Session {
    /// Whether the server has `cap` (upper case, as CONDSTORE).
    pub fn has(&self, cap: &str) -> bool {
        self.capabilities.iter().any(|c| c == cap)
    }

    /// Sends several commands at once (pipelined) and waits for all of them: each one's data and outcome, in order.
    /// Data that came while several were open goes to the last command that was still open when it came, which is
    /// right for commands whose answers name what they're about (STATUS, MYRIGHTS).
    pub async fn run_many(
        &mut self,
        bodies: Vec<CommandBody<'static>>,
    ) -> Result<Vec<Result<Vec<Data<'static>>, ImapError>>, ImapError> {
        self.in_flight = true;
        let r = self.run_many_now(bodies).await;
        self.in_flight = false;
        if r.is_err() {
            self.broken = true;
        }
        r
    }

    async fn run_many_now(
        &mut self,
        bodies: Vec<CommandBody<'static>>,
    ) -> Result<Vec<Result<Vec<Data<'static>>, ImapError>>, ImapError> {
        let mut tags = Vec::new();
        for body in bodies {
            let tag = self.tag();
            self.client.enqueue_command(Command { tag: tag.clone(), body });
            tags.push(tag);
        }
        let mut out: Vec<Option<Result<Vec<Data<'static>>, ImapError>>> = (0..tags.len()).map(|_| None).collect();
        let mut data: Vec<Vec<Data<'static>>> = (0..tags.len()).map(|_| Vec::new()).collect();
        // untagged answers taken so far for these commands together (see MAX_UNTAGGED)
        let mut untagged = 0usize;
        // bytes the server had sent before these commands (see MAX_COMMAND_BYTES)
        let bytes_from = self.client.received;
        self.unreadable = 0;
        while out.iter().any(Option::is_none) {
            let event = self.next_event().await?;
            if self.client.received - bytes_from > self.max_command_bytes {
                return Err(too_much());
            }
            let Some(event) = event else {
                // a final answer that couldn't be read still ends its command
                if let Some((i, body)) = tags.iter().enumerate().find_map(|(i, t)| Some((i, self.skipped_final(t)?))) {
                    out[i] = Some(match body.kind {
                        StatusKind::Ok => Ok(std::mem::take(&mut data[i])),
                        _ => Err(refused(&body, "do this")),
                    });
                }
                continue;
            };
            match event {
                Event::DataReceived { data: d } => {
                    untagged += 1;
                    if untagged > self.max_untagged {
                        return Err(too_many());
                    }
                    let open = out.iter().rposition(Option::is_none).unwrap_or(0);
                    data[open].push(d);
                }
                Event::StatusReceived { status: Status::Tagged(t) } => {
                    if let Some(i) = tags.iter().position(|x| *x == t.tag) {
                        out[i] = Some(match t.body.kind {
                            StatusKind::Ok => Ok(std::mem::take(&mut data[i])),
                            _ => Err(refused(&t.body, "do this")),
                        });
                    }
                }
                Event::StatusReceived { status: Status::Bye(b) } => {
                    return Err(ImapError::Lost(format!(
                        "The {WHAT} closed the connection: {}",
                        clean(b.text.inner())
                    )));
                }
                _ => {}
            }
        }
        Ok(out.into_iter().map(|o| o.expect("all answered")).collect())
    }
}

fn too_many() -> ImapError {
    ImapError::Lost(format!(
        "The {WHAT} sent more than {MAX_UNTAGGED} answers to one command; the connection was dropped."
    ))
}

fn too_much() -> ImapError {
    ImapError::Lost(format!(
        "The {WHAT} sent more than {} MB in answer to one command; the connection was dropped.",
        MAX_COMMAND_BYTES / (1024 * 1024)
    ))
}

fn too_large_answer() -> ImapError {
    ImapError::Lost(format!(
        "The {WHAT} sent an answer larger than {} MB (a message that big can't be opened here); the connection was dropped.",
        MAX_RESPONSE_BYTES / (1024 * 1024)
    ))
}

pub async fn upgrade(tcp: TcpStream, host: &str) -> Result<tokio_rustls::TlsStream<TcpStream>, ImapError> {
    let config = tls::config().map_err(ImapError::Connect)?;
    let name = rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|_| ImapError::Connect(format!("\"{host}\" is not a server address.")))?;
    let mut s = tokio_rustls::TlsConnector::from(config)
        .connect(name, tcp)
        .await
        .map_err(|e| ImapError::Connect(tls::handshake_error(WHAT, host, &e)))?;
    unlimited(s.get_mut().1);
    Ok(tokio_rustls::TlsStream::Client(s))
}

/// Lifts rustls's limit on what waits to be sent (64 KB by default). imap-next hands a whole command to rustls in one
/// write, and an APPEND carries the whole message: a draft or a copy in Sent with an attachment of more than about
/// 45 KB was more than rustls took, and the write failed as "failed to write whole buffer". imap-next sends what rustls
/// encrypted right away, so nothing piles up without the limit.
fn unlimited(c: &mut rustls::ClientConnection) {
    c.set_buffer_limit(None);
}

fn lost(e: crate::wire::Error<imap_next::client::Error>) -> ImapError {
    use crate::wire::Error;
    match e {
        Error::State(imap_next::client::Error::ResponseTooLong { .. }) => too_large_answer(),
        Error::Closed => ImapError::Lost(format!("The {WHAT} closed the connection.")),
        Error::Io(e) if e.get_ref().is_some_and(|inner| inner.is::<rustls::Error>()) => {
            ImapError::Lost(format!("The secure connection to the {WHAT} failed ({e})."))
        }
        Error::Io(e) => ImapError::Lost(format!("The connection to the {WHAT} was lost ({e}).")),
        Error::State(e) => ImapError::Connect(format!("The {WHAT} sent an answer that couldn't be read ({e}).")),
    }
}

/// A refused sign-in in plain words, from the refusal's response code ("" for none) and the server's words. Without
/// a reason it says to check the password. A reason the server gave (RFC 5530: the mailbox is unavailable, the
/// password expired...) is said instead, and an [ALERT]'s words are shown as they are (RFC 9051 §7.1: they are meant
/// for the user, as a provider's "app password required").
pub(crate) fn login_refused(code: &str, text: &str) -> ImapError {
    let failed = || ImapError::Refused(plain("AUTHENTICATIONFAILED").unwrap_or_default().into());
    let words = clean(text);
    match code {
        "ALERT" if !words.is_empty() => {
            ImapError::Refused(format!("The mail server did not accept the sign-in. It said: {words}"))
        }
        "" | "ALERT" | "AUTHENTICATIONFAILED" => failed(),
        c if plain(c).is_some() => describe(c, text, "sign in"),
        _ => failed(),
    }
}

/// Plain words for a server's reason (RFC 5530 response codes), as NCMail's `describeImapError`.
fn plain(code: &str) -> Option<&'static str> {
    Some(match code {
        "NOPERM" => "You do not have permission for this on the mail server.",
        "NONEXISTENT" => "This folder is no longer on the mail server.",
        "TRYCREATE" => "That folder does not exist on the mail server.",
        "ALREADYEXISTS" => "A folder with that name already exists there.",
        "OVERQUOTA" => "The mailbox is full: it is over its storage quota on the mail server.",
        "LIMIT" => "The mail server refused because a limit was reached (too many messages or folders at once).",
        "INUSE" => "The mail server says this folder is in use by something else right now. Try again in a moment.",
        "UNAVAILABLE" => "The mail server cannot reach this mailbox right now. Try again later.",
        "SERVERBUG" => {
            "The mail server had an internal error with this folder. Its administrator can find the details in the mail server's log."
        }
        "CORRUPTION" => "The mail server found this folder damaged. Its administrator can repair it.",
        "AUTHENTICATIONFAILED" => {
            "The mail server did not accept the sign-in. Check the password (or app password) in the account settings."
        }
        "AUTHORIZATIONFAILED" => "The mail server accepted the sign-in but does not let this account in.",
        "EXPIRED" => "The password for this account has expired on the mail server.",
        "PRIVACYREQUIRED" => {
            "The mail server requires an encrypted connection. Change the security setting of this account."
        }
        "CONTACTADMIN" => "The mail server asks you to contact its administrator.",
        "CANNOT" => "The mail server cannot do this.",
        "EXPUNGEISSUED" => "Some of these messages were deleted on the mail server meanwhile.",
        _ => return None,
    })
}

fn code_name(code: &Code<'_>) -> String {
    match code {
        Code::Alert => "ALERT".into(),
        Code::OverQuota => "OVERQUOTA".into(),
        Code::TryCreate => "TRYCREATE".into(),
        Code::Other(o) => {
            String::from_utf8_lossy(o.inner()).split_whitespace().next().unwrap_or("").to_ascii_uppercase()
        }
        _ => String::new(),
    }
}

/// The server's words without protocol noise: Dovecot's timings and timestamps.
fn clean(text: &str) -> String {
    let mut out = text.to_string();
    if let Some(i) = out.find(" (0.") {
        out.truncate(i);
    }
    if out.starts_with('[')
        && let Some(i) = out.find("] ")
        && out[1..i].chars().all(|c| c.is_ascii_digit() || " -:".contains(c))
    {
        out = out[i + 2..].to_string();
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect()
}

pub(crate) fn refused(body: &StatusBody<'_>, what: &str) -> ImapError {
    let code = body.code.as_ref().map(code_name).unwrap_or_default();
    describe(&code, body.text.inner(), what)
}

/// A refusal in plain words from its response code ("" for none) and the server's text (NCMail's describeImapError).
pub(crate) fn describe(code: &str, text: &str, what: &str) -> ImapError {
    let text = clean(text);
    if let Some(p) = plain(code) {
        let generic = text.is_empty()
            || text.to_lowercase().contains("internal error")
            || text.to_lowercase().contains("refer to server log")
            || code == "AUTHENTICATIONFAILED";
        return ImapError::Refused(if generic { p.into() } else { format!("{p} (The mail server said: {text})") });
    }
    if !text.is_empty() && !text.eq_ignore_ascii_case("command failed") && !text.eq_ignore_ascii_case("command failed.")
    {
        return ImapError::Refused(format!("The {WHAT} refused to {what}: {text}"));
    }
    ImapError::Refused(format!("The {WHAT} refused to {what}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preauth_before_starttls_is_not_trusted() {
        assert!(signed_in_by_greeting(true, Security::Tls));
        assert!(signed_in_by_greeting(true, Security::None));
        assert!(!signed_in_by_greeting(true, Security::Starttls));
        assert!(!signed_in_by_greeting(false, Security::Tls));
        assert!(!signed_in_by_greeting(false, Security::Starttls));
    }

    #[test]
    fn words_for_refusals() {
        assert_eq!(clean("[2026-11-27 21:45:47] Mailbox is busy (0.011 + 0.000 + 0.010 secs)."), "Mailbox is busy");
        assert_eq!(
            plain("OVERQUOTA").unwrap(),
            "The mailbox is full: it is over its storage quota on the mail server."
        );
    }

    /// A draft or sent copy with a 152 KB attachment failed over TLS with "failed to write whole buffer": imap-next
    /// writes a whole APPEND to rustls at once, and rustls took only 64 KB. A TLS connection made for mail takes it all.
    #[test]
    fn a_large_command_fits_in_tls() {
        use std::io::Write;
        #[allow(deprecated)]
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
        let config = std::sync::Arc::new(config);
        let name = || rustls::pki_types::ServerName::try_from("mail.example.test").unwrap();
        // an APPEND of a message with a 152 KB attachment (base64: about 210 KB)
        let append = vec![b'A'; 210_000];
        let mut as_it_was = rustls::ClientConnection::new(config.clone(), name()).unwrap();
        let e = as_it_was.writer().write_all(&append).expect_err("rustls's own limit");
        assert_eq!(e.kind(), std::io::ErrorKind::WriteZero, "{e}");
        let mut c = rustls::ClientConnection::new(config, name()).unwrap();
        unlimited(&mut c);
        c.writer().write_all(&append).unwrap();
        c.writer().write_all(&vec![b'A'; 25 * 1024 * 1024]).unwrap();
    }

    /// A server that answers a command with untagged lines and never the final OK made
    /// the app keep every line until memory ran out. Past the limit (lowered here so the test is quick) the command
    /// fails as a lost connection.
    #[tokio::test]
    async fn endless_untagged_answers_fail_the_command() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let start = std::time::Instant::now();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut io = BufReader::new(tcp);
            io.get_mut().write_all(b"* PREAUTH [CAPABILITY IMAP4rev1] ready\r\n").await.unwrap();
            let mut line = String::new();
            io.read_line(&mut line).await.unwrap();
            // "* 1 EXISTS" for ever, never the tagged OK
            let chunk = "* 1 EXISTS\r\n".repeat(1000);
            while io.get_mut().write_all(chunk.as_bytes()).await.is_ok() {}
        });
        let mut s = Session::open(&crate::scripted::server(port)).await.unwrap();
        s.max_untagged = 20_000;
        let e = s.run(CommandBody::Noop).await.expect_err("fails");
        assert!(matches!(e, ImapError::Lost(ref m) if m.contains("answers to one command")), "{e}");
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "{:?}", start.elapsed());
    }

    /// A server that sends big answers for ever (here one FETCH with a 64 KB literal after another, never the final
    /// OK) fails the command once it has sent more than the byte limit for one command (lowered here), well before the
    /// count of answers would.
    #[tokio::test]
    async fn endless_large_answers_fail_the_command() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let start = std::time::Instant::now();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut io = BufReader::new(tcp);
            io.get_mut().write_all(b"* PREAUTH [CAPABILITY IMAP4rev1] ready\r\n").await.unwrap();
            let mut line = String::new();
            io.read_line(&mut line).await.unwrap();
            let body = "x".repeat(64 * 1024);
            let answer = format!("* 1 FETCH (UID 1 BODY[] {{{}}}\r\n{body})\r\n", body.len());
            while io.get_mut().write_all(answer.as_bytes()).await.is_ok() {}
        });
        let mut s = Session::open(&crate::scripted::server(port)).await.unwrap();
        s.max_command_bytes = 4 * 1024 * 1024;
        let e = s.run(CommandBody::Noop).await.expect_err("fails");
        assert!(matches!(e, ImapError::Lost(ref m) if m.contains("MB in answer to one command")), "{e}");
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "{:?}", start.elapsed());
    }

    /// One answer larger than the most one answer may take (lowered here) fails with a plain message, without the
    /// app keeping it.
    #[tokio::test]
    async fn an_answer_over_the_size_limit_fails_plainly() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut io = BufReader::new(tcp);
            io.get_mut().write_all(b"* PREAUTH [CAPABILITY IMAP4rev1] ready\r\n").await.unwrap();
            let mut line = String::new();
            io.read_line(&mut line).await.unwrap();
            let body = "x".repeat(200 * 1024);
            let answer = format!("* 1 FETCH (UID 1 BODY[] {{{}}}\r\n{body})\r\n", body.len());
            let _ = io.get_mut().write_all(answer.as_bytes()).await;
            let _ = io.read_line(&mut line).await;
        });
        let mut s = Session::open(&crate::scripted::server(port)).await.unwrap();
        let mut options = Options::default();
        options.crlf_relaxed = true;
        options.discard_greeting = true;
        options.max_response_size = 64 * 1024;
        s.client.client = Client::new(options);
        let e = s.run(CommandBody::Noop).await.expect_err("fails");
        assert!(matches!(e, ImapError::Lost(ref m) if m.contains("an answer larger than")), "{e}");
    }

    /// LOGINDISABLED (RFC 9051 §6.2.3): no password is sent; asked for first when the greeting doesn't list it.
    #[tokio::test]
    async fn no_password_when_login_is_disabled() {
        use crate::scripted::{scripted_from, server};
        let port = scripted_from("* OK [CAPABILITY IMAP4rev1 STARTTLS LOGINDISABLED] ready", vec![]).await;
        assert!(matches!(Session::open(&server(port)).await, Err(ImapError::Refused(m)) if m == LOGIN_DISABLED));
        let port = scripted_from(
            "* OK ready",
            vec![("CAPABILITY", vec!["* CAPABILITY IMAP4rev1 LOGINDISABLED", "{tag} OK done"])],
        )
        .await;
        assert!(matches!(Session::open(&server(port)).await, Err(ImapError::Refused(m)) if m == LOGIN_DISABLED));
        let port = scripted_from("* OK [CAPABILITY IMAP4rev1 STARTTLS LOGINDISABLED] ready", vec![]).await;
        let acl = crate::acl::AclSession::open(&server(port)).await;
        assert!(matches!(acl, Err(ImapError::Refused(m)) if m == LOGIN_DISABLED));
    }

    /// Signing in may change what the server supports (RFC 9051 §7.1.2): the short list of the greeting is not kept.
    #[tokio::test]
    async fn capabilities_are_learnt_again_after_signing_in() {
        use crate::scripted::{scripted_from, server};
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN SASL-IR] ready",
            vec![
                ("AUTHENTICATE PLAIN", vec!["{tag} OK in"]),
                ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1 IDLE MOVE QRESYNC UIDPLUS", "{tag} OK done"]),
            ],
        )
        .await;
        let s = Session::open(&server(port)).await.unwrap();
        assert!(s.has("UIDPLUS") && s.capabilities().move_ && s.capabilities().qresync);
        // the OK's own list counts, without asking
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1] ready",
            vec![("LOGIN", vec!["{tag} OK [CAPABILITY IMAP4rev1 IDLE] in"])],
        )
        .await;
        assert!(Session::open(&server(port)).await.unwrap().capabilities().idle);
    }

    fn caps(list: &str) -> Vec<String> {
        list.split_whitespace().map(str::to_string).collect()
    }

    /// AUTHENTICATE PLAIN where the server lists AUTH=PLAIN, LOGIN otherwise; LOGINDISABLED stops a password on an
    /// unencrypted connection, and over TLS leaves PLAIN as the only way.
    #[test]
    fn the_way_to_sign_in() {
        assert_eq!(sign_in_way(&caps("IMAP4rev1 AUTH=PLAIN SASL-IR"), true).unwrap(), SignIn::Plain);
        assert_eq!(sign_in_way(&caps("IMAP4rev1 AUTH=PLAIN AUTH=LOGIN"), false).unwrap(), SignIn::Plain);
        assert_eq!(sign_in_way(&caps("IMAP4rev1 AUTH=LOGIN AUTH=XOAUTH2"), true).unwrap(), SignIn::Login);
        assert_eq!(sign_in_way(&caps("IMAP4rev1"), true).unwrap(), SignIn::Login);
        assert_eq!(sign_in_way(&caps("IMAP4rev1 LOGINDISABLED AUTH=PLAIN"), true).unwrap(), SignIn::Plain);
        assert!(
            matches!(sign_in_way(&caps("IMAP4rev1 STARTTLS LOGINDISABLED AUTH=PLAIN"), false), Err(ImapError::Refused(m)) if m == LOGIN_DISABLED)
        );
        assert!(
            matches!(sign_in_way(&caps("IMAP4rev1 LOGINDISABLED AUTH=GSSAPI"), true), Err(ImapError::Refused(m)) if m == NO_PASSWORD_WAY)
        );
        assert_eq!(plain_message("u", "p"), b"\0u\0p");
    }

    /// With SASL-IR the user name and password go in the AUTHENTICATE command itself ("\0u\0p" in base64).
    #[tokio::test]
    async fn plain_sign_in_in_one_go() {
        use crate::scripted::{scripted_from, server};
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN AUTH=LOGIN] ready",
            vec![("AUTHENTICATE PLAIN AHUAcA==", vec!["{tag} OK [CAPABILITY IMAP4rev1 IDLE MOVE] Logged in"])],
        )
        .await;
        let s = Session::open(&server(port)).await.unwrap();
        assert!(s.capabilities().idle && s.capabilities().move_);
    }

    /// Without SASL-IR the credentials follow the server's go-ahead; a password in UTF-8 is sent as UTF-8.
    #[tokio::test]
    async fn plain_sign_in_after_the_go_ahead() {
        use crate::scripted::{scripted_from, server};
        use base64::Engine;
        let expected: &'static str = Box::leak(
            format!("={}", base64::engine::general_purpose::STANDARD.encode("\0anna@example.test\0lösenord✓"))
                .into_boxed_str(),
        );
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN] ready",
            vec![
                ("AUTHENTICATE PLAIN", vec!["+ "]),
                (expected, vec!["* OK [ALERT] Welcome back", "{tag} OK Logged in"]),
                ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1 QRESYNC", "{tag} OK done"]),
            ],
        )
        .await;
        let mut s = Session::open(&Server {
            username: "anna@example.test".into(),
            password: "lösenord✓".into(),
            ..server(port)
        })
        .await
        .unwrap();
        assert!(s.capabilities().qresync);
        assert_eq!(s.take_alerts(), ["Welcome back"]);
    }

    /// A refused PLAIN sign-in says why, as a refused LOGIN does; a server that couldn't parse AUTHENTICATE gets
    /// LOGIN once.
    #[tokio::test]
    async fn plain_sign_in_refused_or_not_understood() {
        use crate::scripted::{scripted_from, server};
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN] ready",
            vec![("AUTHENTICATE PLAIN", vec!["{tag} NO [AUTHENTICATIONFAILED] Authentication failed."])],
        )
        .await;
        let e = Session::open(&server(port)).await.err().expect("refused").to_string();
        assert_eq!(e, plain("AUTHENTICATIONFAILED").unwrap());
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN] ready",
            vec![
                ("AUTHENTICATE PLAIN", vec!["{tag} BAD Unknown command"]),
                ("LOGIN u p", vec!["{tag} OK [CAPABILITY IMAP4rev1] in"]),
            ],
        )
        .await;
        assert!(Session::open(&server(port)).await.is_ok());
        // a second go-ahead (the server wants more than PLAIN has): the exchange is called off
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN] ready",
            vec![
                ("AUTHENTICATE PLAIN", vec!["+ "]),
                ("=AHUAcA==", vec!["+ more"]),
                ("=*", vec!["{tag} BAD Authentication canceled"]),
            ],
        )
        .await;
        assert!(Session::open(&server(port)).await.is_err());
    }

    /// ID (RFC 2971) after signing in, where the server lists it: the app's name and version and nothing else. The
    /// server's own `* ID (...)` answer is read, and a refusal changes nothing.
    #[tokio::test]
    async fn the_app_says_who_it_is() {
        use crate::scripted::{scripted_from, server};
        assert!(
            app_version().starts_with(|c: char| c.is_ascii_digit()) && app_version().contains('.'),
            "{}",
            app_version()
        );
        let id: &'static str =
            Box::leak(format!("ID (\"name\" \"Brevduva\" \"version\" \"{}\")", app_version()).into_boxed_str());
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN SASL-IR] ready",
            vec![
                ("AUTHENTICATE PLAIN", vec!["{tag} OK [CAPABILITY IMAP4rev1 ID IDLE] in"]),
                (id, vec![r#"* ID ("name" "Dovecot" "version" "2.3.21")"#, "{tag} OK ID completed."]),
                ("NOOP", vec!["{tag} OK done"]),
            ],
        )
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        s.run(CommandBody::Noop).await.unwrap();
        let port = scripted_from(
            "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN SASL-IR] ready",
            vec![
                ("AUTHENTICATE PLAIN", vec!["{tag} OK [CAPABILITY IMAP4rev1 ID] in"]),
                ("ID", vec!["{tag} NO not now"]),
            ],
        )
        .await;
        assert!(Session::open(&server(port)).await.is_ok());
    }

    /// The server's OK to COMPRESS and its first compressed bytes in one read: those bytes are inflated with the rest,
    /// not read as text.
    #[tokio::test]
    async fn compressed_bytes_in_the_same_read_as_the_ok_are_kept() {
        use flate2::{Compress, Compression, FlushCompress};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut io = BufReader::new(tcp);
            io.get_mut().write_all(b"* OK [CAPABILITY IMAP4rev1] ready\r\n").await.unwrap();
            let mut line = String::new();
            io.read_line(&mut line).await.unwrap();
            let tag = line.split(' ').next().unwrap().to_string();
            io.get_mut()
                .write_all(format!("{tag} OK [CAPABILITY IMAP4rev1 COMPRESS=DEFLATE] in\r\n").as_bytes())
                .await
                .unwrap();
            line.clear();
            io.read_line(&mut line).await.unwrap();
            assert!(line.contains("COMPRESS DEFLATE"), "{line}");
            let tag = line.split(' ').next().unwrap().to_string();
            let mut first = Vec::with_capacity(256);
            Compress::new(Compression::default(), false)
                .compress_vec(b"* OK [ALERT] Maintenance tonight\r\n", &mut first, FlushCompress::Sync)
                .unwrap();
            let mut answer = format!("{tag} OK compressing\r\n").into_bytes();
            answer.extend(first);
            io.get_mut().write_all(&answer).await.unwrap();
            // from here on both ways compressed (new blocks after the flushed ones)
            let mut z = BufReader::new(crate::wire::Deflate::new(io.into_inner(), &[]));
            line.clear();
            z.read_line(&mut line).await.unwrap();
            let tag = line.split(' ').next().unwrap().to_string();
            z.get_mut().write_all(format!("{tag} OK done\r\n").as_bytes()).await.unwrap();
            z.get_mut().flush().await.unwrap();
        });
        let mut s = Session::open(&crate::scripted::server(port)).await.unwrap();
        assert!(s.compressed());
        tokio::time::timeout(std::time::Duration::from_secs(5), s.run(CommandBody::Noop))
            .await
            .expect("not stalled")
            .unwrap();
        assert_eq!(s.take_alerts(), vec!["Maintenance tonight".to_string()]);
    }

    /// A server that ends IDLE itself (its tagged OK, as on its own timeout) ends the wait at once: no DONE is sent
    /// and the session goes on.
    #[tokio::test]
    async fn an_idle_the_server_ends_is_noticed() {
        use crate::scripted::scripted;
        let port = scripted(vec![
            ("LOGIN", vec!["{tag} OK [CAPABILITY IMAP4rev1 IDLE] in"]),
            ("IDLE", vec!["+ idling", "{tag} OK Idle timed out"]),
            ("NOOP", vec!["{tag} OK done"]),
        ])
        .await;
        let mut s = Session::open(&crate::scripted::server(port)).await.unwrap();
        let stop = tokio::sync::Notify::new();
        let end =
            tokio::time::timeout(std::time::Duration::from_secs(5), s.idle(std::time::Duration::from_secs(60), &stop))
                .await;
        assert_eq!(end.expect("not left waiting").unwrap(), IdleEnd::Changed);
        assert!(s.run(CommandBody::Noop).await.is_ok());
        // refused after the go-ahead: an error, not a wait
        let port = scripted(vec![
            ("LOGIN", vec!["{tag} OK [CAPABILITY IMAP4rev1 IDLE] in"]),
            ("IDLE", vec!["+ idling", "{tag} NO no more"]),
        ])
        .await;
        let mut s = Session::open(&crate::scripted::server(port)).await.unwrap();
        let end =
            tokio::time::timeout(std::time::Duration::from_secs(5), s.idle(std::time::Duration::from_secs(60), &stop))
                .await;
        assert!(matches!(end.expect("not left waiting"), Err(ImapError::Refused(_))));
    }

    /// An answer the parser can't read is passed over and the command goes on; a final answer it can't read still
    /// ends its command with the right outcome.
    #[tokio::test]
    async fn an_unreadable_answer_is_skipped() {
        use crate::scripted::scripted;
        let port = scripted(vec![
            ("LOGIN", vec!["{tag} OK [CAPABILITY IMAP4rev1] in"]),
            ("NOOP", vec!["* 3 EXISTS", "* XFOO (((broken", "* 4 EXISTS", "{tag} OK done"]),
            ("NOOP", vec!["{tag} OK [READ-WRITE done"]),
            ("NOOP", vec!["{tag} NO [READ-WRITE mailbox locked"]),
            ("NOOP", vec!["{tag} OK still here"]),
        ])
        .await;
        let mut s = Session::open(&crate::scripted::server(port)).await.unwrap();
        let (data, _) = s.run(CommandBody::Noop).await.unwrap();
        assert_eq!(data, vec![Data::Exists(3), Data::Exists(4)]);
        assert!(s.skipped.starts_with(b"* XFOO"));
        assert!(s.run(CommandBody::Noop).await.is_ok());
        assert!(s.skipped.ends_with(b"[READ-WRITE done"));
        let e = s.run(CommandBody::Noop).await.expect_err("refused").to_string();
        assert!(e.contains("mailbox locked"), "{e}");
        assert!(s.run(CommandBody::Noop).await.is_ok());
        // a server sending nothing but unreadable answers is given up on
        let mut garbage = vec!["* XFOO ((("; MAX_UNREADABLE + 1];
        garbage.push("{tag} OK done");
        let port = scripted(vec![("LOGIN", vec!["{tag} OK [CAPABILITY IMAP4rev1] in"]), ("NOOP", garbage)]).await;
        let mut s = Session::open(&crate::scripted::server(port)).await.unwrap();
        assert!(matches!(s.run(CommandBody::Noop).await, Err(ImapError::Lost(m)) if m.contains("couldn't be read")));
    }

    async fn refusal(answer: Vec<&'static str>) -> String {
        let port = crate::scripted::scripted(vec![("LOGIN", answer)]).await;
        Session::open(&crate::scripted::server(port)).await.err().expect("refused").to_string()
    }

    /// The server's reason for refusing a sign-in reaches the user: its alert as it was written, or the plain words
    /// for its response code. Only a refusal without a reason says to check the password.
    #[tokio::test]
    async fn a_refused_sign_in_says_why() {
        let check = plain("AUTHENTICATIONFAILED").unwrap();
        assert_eq!(refusal(vec!["{tag} NO [AUTHENTICATIONFAILED] Authentication failed."]).await, check);
        assert_eq!(refusal(vec!["{tag} NO Login failed"]).await, check);
        assert_eq!(
            refusal(vec!["{tag} NO [ALERT] Application-specific password required: https://example.test/apppasswords"])
                .await,
            "The mail server did not accept the sign-in. It said: Application-specific password required: https://example.test/apppasswords"
        );
        // an alert just before a refusal that gives no reason of its own
        assert_eq!(
            refusal(vec!["* NO [ALERT] Please sign in with your web browser first", "{tag} NO Login failed"]).await,
            "The mail server did not accept the sign-in. It said: Please sign in with your web browser first"
        );
        assert_eq!(
            refusal(vec!["{tag} NO [UNAVAILABLE] Temporary authentication failure."]).await,
            format!("{} (The mail server said: Temporary authentication failure.)", plain("UNAVAILABLE").unwrap())
        );
        assert_eq!(
            refusal(vec!["{tag} NO [EXPIRED] Password expired"]).await,
            format!("{} (The mail server said: Password expired)", plain("EXPIRED").unwrap())
        );
        assert!(
            refusal(vec!["{tag} NO [CONTACTADMIN] Account locked"]).await.starts_with(plain("CONTACTADMIN").unwrap())
        );
        // a code the client doesn't know is no reason
        assert_eq!(refusal(vec!["{tag} NO [XSOMETHING] nope"]).await, check);
    }

    /// Alerts on a connection that works are kept for the user: from the greeting, the sign-in and later answers,
    /// each once.
    #[tokio::test]
    async fn alerts_are_kept_for_the_user() {
        use crate::scripted::{scripted_from, server};
        let port = scripted_from(
            "* OK [ALERT] Maintenance tonight at 22:00",
            vec![
                ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1", "{tag} OK done"]),
                ("LOGIN", vec!["{tag} OK [ALERT] Your password expires in 3 days"]),
                ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1", "{tag} OK done"]),
                (
                    "NOOP",
                    vec![
                        "* OK [ALERT] Your mailbox is almost full",
                        "* OK [ALERT] Your mailbox is almost full",
                        "* OK still here",
                        "{tag} OK done",
                    ],
                ),
            ],
        )
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        assert_eq!(s.take_alerts(), ["Maintenance tonight at 22:00", "Your password expires in 3 days"]);
        assert!(s.take_alerts().is_empty());
        s.run(CommandBody::Noop).await.unwrap();
        assert_eq!(s.take_alerts(), ["Your mailbox is almost full"]);
    }
}

/// Signing in over TLS against a real server (IMAP, and SMTP to its mail submission): run by core/mail/tests/tls/run.sh,
/// which starts a Dovecot with TLS on and passes its throwaway authority in BREVDUVA_TLS_TEST_CA.
#[cfg(test)]
mod tls_tests {
    use super::*;
    use rustls::pki_types::{CertificateDer, pem::PemObject};

    fn server(port: u16, security: Security, host: &str) -> Server {
        Server { host: host.into(), port, security, username: "u@example.test".into(), password: "test".into() }
    }

    /// A made-up mail of about `size` bytes: a base64 "attachment" in lines of 76.
    fn big_message(size: usize) -> Vec<u8> {
        let mut m = b"From: a@example.test\r\nTo: b@example.test\r\nSubject: Big\r\nMIME-Version: 1.0\r\nContent-Type: application/pdf\r\nContent-Transfer-Encoding: base64\r\n\r\n".to_vec();
        while m.len() < size {
            m.extend_from_slice(&[b'A'; 76]);
            m.extend_from_slice(b"\r\n");
        }
        m
    }

    #[tokio::test]
    #[ignore = "needs the TLS Dovecot of core/mail/tests/tls/run.sh"]
    async fn tls_against_dovecot() {
        // before any trust is added: the server's certificate comes from an authority nobody trusts
        let untrusted = Session::open(&server(12993, Security::Tls, "localhost")).await.err().expect("refused");
        println!("unknown authority: {untrusted}");
        assert!(untrusted.to_string().contains("isn't trusted"), "{untrusted}");
        // the outgoing server is judged the same way, over TLS and after STARTTLS
        for (port, security) in [(12465, Security::Tls), (12587, Security::Starttls)] {
            let e = crate::smtp::check(&server(port, security, "localhost")).await.expect_err("refused");
            println!("SMTP {security:?}, unknown authority: {}", e.0);
            assert!(e.0.contains("isn't trusted") && e.1 == crate::smtp::Failure::Permanent, "{security:?}: {}", e.0);
        }

        let ca = std::env::var("BREVDUVA_TLS_TEST_CA").expect("BREVDUVA_TLS_TEST_CA");
        // run.sh runs this twice: with the server as it is, then with COMPRESS=DEFLATE on too
        let compress = std::env::var("BREVDUVA_TLS_TEST_COMPRESS").is_ok_and(|v| v == "1");
        let roots: Vec<CertificateDer<'static>> =
            CertificateDer::pem_file_iter(&ca).expect("the CA file").map(|c| c.expect("a certificate")).collect();
        crate::tls::TEST_ROOTS.set(roots).expect("set once");

        for (port, security, host) in [
            (12993, Security::Tls, "localhost"),
            (12143, Security::Starttls, "localhost"),
            (12993, Security::Tls, "127.0.0.1"),
        ] {
            let s = Session::open(&server(port, security, host))
                .await
                .unwrap_or_else(|e| panic!("{security:?} {host}: {e}"));
            assert!(s.has("IMAP4REV1"), "{:?}", s.capabilities);
            assert_eq!(s.compressed(), compress, "{:?}", s.capabilities);
            println!(
                "{security:?} to {host}:{port}: signed in, {} capabilities, compressed: {}",
                s.capabilities.len(),
                s.compressed()
            );
            s.logout().await;
            let mut a = crate::acl::AclSession::open(&server(port, security, host))
                .await
                .unwrap_or_else(|e| panic!("ACL {security:?}: {e}"));
            assert_eq!(a.compressed(), compress);
            assert!(a.run(&["NOOP"]).await.is_ok());
            a.logout().await;
            println!("{security:?} to {host}:{port}: the ACL client signed in too");
        }
        // a message larger than rustls's 64 KB send buffer, as a draft or a sent copy with an attachment: saved whole
        // (it used to fail with "failed to write whole buffer" over TLS)
        for (port, security) in [(12993, Security::Tls), (12143, Security::Starttls)] {
            let mut s = Session::open(&server(port, security, "localhost"))
                .await
                .unwrap_or_else(|e| panic!("{security:?}: {e}"));
            assert_eq!(s.compressed(), compress);
            for size in [10_000, 200_000, 1_200_000, 25 * 1024 * 1024] {
                let raw = big_message(size);
                let uid = s
                    .append("INBOX", &["\\Seen"], &raw)
                    .await
                    .unwrap_or_else(|e| panic!("{security:?}, {size} bytes: {e}"));
                println!("{security:?}: saved a message of {} bytes (UID {uid:?}, compressed: {compress})", raw.len());
                // and read back whole
                s.examine("INBOX").await.unwrap();
                let back = s.fetch_raw(uid.expect("UIDPLUS")).await.unwrap().expect("the message");
                assert!(back == raw, "{security:?}, {size} bytes: read back {} bytes", back.len());
            }
            s.logout().await;
        }
        for (port, security, host) in [
            (12465, Security::Tls, "localhost"),
            (12587, Security::Starttls, "localhost"),
            (12465, Security::Tls, "127.0.0.1"),
        ] {
            crate::smtp::check(&server(port, security, host))
                .await
                .unwrap_or_else(|e| panic!("SMTP {security:?} {host}: {}", e.0));
            println!("SMTP {security:?} to {host}:{port}: signed in");
        }
        let bad =
            crate::smtp::check(&Server { password: "wrong".into(), ..server(12587, Security::Starttls, "localhost") })
                .await
                .expect_err("refused");
        assert!(bad.0.contains("did not accept the sign-in"), "{}", bad.0);
        // without TLS the server won't take the password
        // Dovecot says LOGINDISABLED without TLS: the password is never sent (RFC 9051 §6.2.3)
        let plain = Session::open(&server(12143, Security::None, "localhost")).await.err().expect("refused");
        assert_eq!(plain.to_string(), LOGIN_DISABLED);
        let plain =
            crate::acl::AclSession::open(&server(12143, Security::None, "localhost")).await.err().expect("refused");
        assert_eq!(plain.to_string(), LOGIN_DISABLED);
        println!("no TLS: {plain}");
        let bad = Session::open(&Server { password: "wrong".into(), ..server(12993, Security::Tls, "localhost") })
            .await
            .err()
            .expect("refused");
        assert!(bad.to_string().contains("did not accept the sign-in"), "{bad}");
        println!("wrong password: {bad}");
    }
}
