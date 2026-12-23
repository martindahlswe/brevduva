//! The IMAP commands the mirror needs: the folder list (with namespaces and roles), counts, opening a folder (with
//! CONDSTORE where the server has it), searching UIDs and fetching headers and flags.

use std::collections::{HashMap, HashSet};
use std::num::{NonZeroU32, NonZeroU64};

use imap_next::imap_types::IntoStatic;
use imap_next::imap_types::body::BodyStructure;
use imap_next::imap_types::command::{CommandBody, FetchModifier, SelectParameter};
use imap_next::imap_types::core::{AString, IString, Vec1};
use imap_next::imap_types::fetch::{MacroOrMessageDataItemNames, MessageDataItem, MessageDataItemName, Section};
use imap_next::imap_types::flag::{Flag, FlagFetch, FlagNameAttribute, StoreResponse, StoreType};
use imap_next::imap_types::mailbox::{ListMailbox, Mailbox};
use imap_next::imap_types::response::{Code, Data};
use imap_next::imap_types::search::SearchKey;
use imap_next::imap_types::sequence::SequenceSet;
use imap_next::imap_types::status::{StatusDataItem, StatusDataItemName};

use crate::category::{Category, FIELDS as CATEGORY_FIELDS};
use crate::headers::{FIELDS, Fetched, Row, to_row};
use crate::imap::{ImapError, Session};
use crate::{special_use, utf7};

/// Which part of the server a folder is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Namespace {
    Personal,
    /// Another user's folders shared with you; the owner when the path says.
    Other(Option<String>),
    /// Public folders.
    Shared,
}

impl Namespace {
    pub fn kind(&self) -> &'static str {
        match self {
            Namespace::Personal => "personal",
            Namespace::Other(_) => "other",
            Namespace::Shared => "shared",
        }
    }
}

/// One folder of the list.
#[derive(Debug, Clone)]
pub struct Listed {
    pub path: String,
    pub name: String,
    pub delimiter: Option<String>,
    pub selectable: bool,
    pub special_use: Option<&'static str>,
    pub namespace: Namespace,
    /// The role the server's own flag gives it (RFC 6154 SPECIAL-USE), in any namespace: someone else's Sent says so
    /// here, while `special_use` is only ever yours.
    pub flagged: Option<&'static str>,
}

/// The role a folder's name alone gives it ("Sent", "Sent Items", "Skickat"...).
pub fn role_by_name(name: &str) -> Option<&'static str> {
    special_use::named(name)
}

/// A folder's counts.
#[derive(Debug, Clone, Copy, Default)]
pub struct Counts {
    pub messages: u32,
    pub unseen: u32,
}

/// An opened folder.
#[derive(Debug, Clone, Copy)]
pub struct Selected {
    pub exists: u32,
    pub uid_validity: u32,
    pub uid_next: u32,
    pub highest_modseq: Option<u64>,
}

impl Selected {
    /// UIDs learnt while the folder had the UIDVALIDITY `kept` still name the same messages (RFC 3501 / 9051
    /// §2.3.1.1: a UID means nothing without its UIDVALIDITY). Nothing known (`None`) has nothing to compare with.
    /// A kept 0 is no UIDVALIDITY at all (UIDs learnt from a server that gave none, or set aside when such a folder was
    /// found renumbered): those can never be shown to be the same, and a folder that has none now (0: the server left
    /// it out, or sent 0) can't show that UIDs learnt under a real one still hold.
    pub fn same_uids(&self, kept: Option<u32>) -> bool {
        match kept {
            None => true,
            Some(0) => false,
            Some(v) => v == self.uid_validity,
        }
    }

    /// [`Selected::same_uids`], or the error that says the folder must be mirrored afresh.
    pub fn check_uids(&self, path: &str, kept: Option<u32>) -> Result<(), ImapError> {
        if self.same_uids(kept) {
            return Ok(());
        }
        Err(ImapError::UidsChanged(format!(
            "The folder \"{path}\" was renumbered on the mail server (its UIDVALIDITY changed), so the messages Brevduva knows \
             there may now be others. Nothing was changed. The folder is being brought up to date; try again in a moment."
        )))
    }
}

/// A folder's path as plain UTF-8, the way a Sieve script names it (RFC 5228 2.7.2, RFC 5232): without the marks
/// Brevduva keeps on parts of a name the server sent as raw UTF-8 or with a bare "&". A name in modified UTF-7 is
/// already decoded; a raw one comes back as the server sent it.
pub fn plain_name(path: &str) -> String {
    utf7::display(path)
}

/// A folder path as a command's mailbox. A name that can't be sent (a NUL in it) is an error, never the Inbox.
fn mailbox(path: &str) -> Result<Mailbox<'static>, ImapError> {
    Mailbox::try_from(utf7::encode(path)).map_err(|_| {
        ImapError::Refused(format!(
            "The folder name \"{}\" can't be sent to the mail server. Nothing was changed.",
            utf7::display(path).replace('\0', "")
        ))
    })
}

fn mailbox_path(m: &Mailbox<'_>) -> String {
    match m {
        Mailbox::Inbox => "INBOX".into(),
        Mailbox::Other(o) => utf7::decode(&String::from_utf8_lossy(o.inner().as_ref())),
    }
}

fn istr(s: &IString<'_>) -> String {
    String::from_utf8_lossy(s.as_ref()).into_owned()
}

/// A namespace's prefix, decoded like a folder path.
fn prefix(s: &IString<'_>) -> String {
    utf7::decode(&istr(s))
}

/// UIDs as a command's set. A 0 (no message has it; only a damaged copy kept here could hold one) or no UIDs at all is
/// an error rather than a crash.
fn uid_set(uids: &[u32]) -> Result<SequenceSet, ImapError> {
    let text = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    SequenceSet::try_from(text.as_str()).map_err(|_| {
        ImapError::Refused("Brevduva has a message here without a valid number on the mail server, so nothing was done with it. Sync the folder and try again.".into())
    })
}

impl Session {
    /// The namespaces' prefixes and delimiters: other users' and shared ones, and the prefix of your own folders
    /// ("" when the server has none, or doesn't say).
    async fn namespaces(&mut self) -> (Vec<(String, Option<char>, Namespace)>, String) {
        if !self.has("NAMESPACE") {
            return (Vec::new(), String::new());
        }
        let Ok((data, _)) = self.run(CommandBody::Namespace).await else { return (Vec::new(), String::new()) };
        let mut out = Vec::new();
        let mut own = String::new();
        for d in data {
            if let Data::Namespace { personal, other, shared } = d {
                // prefixes are folder names, so in modified UTF-7 (RFC 2342 §5): decoded, as the paths they're
                // compared with are
                if let Some(n) = personal.first() {
                    own = prefix(&n.prefix);
                }
                for n in other {
                    out.push((prefix(&n.prefix), n.delimiter.map(|c| c.inner()), Namespace::Other(None)));
                }
                for n in shared {
                    out.push((prefix(&n.prefix), n.delimiter.map(|c| c.inner()), Namespace::Shared));
                }
            }
        }
        (out, own)
    }

    /// Every folder, with its role and namespace (LIST "" "*").
    pub async fn list(&mut self) -> Result<Vec<Listed>, ImapError> {
        Ok(self.list_with_prefix().await?.0)
    }

    /// Every folder (as [`Session::list`]), and the prefix your own folders sit under: "INBOX." on servers that keep
    /// every folder inside Inbox (Courier, Cyrus and many hosting setups), else "".
    pub async fn list_with_prefix(&mut self) -> Result<(Vec<Listed>, String), ImapError> {
        let (namespaces, own_prefix) = self.namespaces().await;
        let (data, _) = self
            .run(CommandBody::List {
                reference: Mailbox::try_from("").expect("an empty reference"),
                mailbox_wildcard: ListMailbox::try_from("*").expect("a wildcard"),
            })
            .await?;
        let mut rows: Vec<(String, String, Option<String>, Vec<String>)> = Vec::new();
        for d in data {
            if let Data::List { items, delimiter, mailbox } = d {
                let flags: Vec<String> = items.iter().map(flag_name).collect();
                let path = mailbox_path(&mailbox);
                let delim = delimiter.map(|c| c.inner().to_string());
                // the path stays as the server named it, a leading delimiter included ("/foo" on servers that name
                // folders from the root): it is what commands must use (RFC 9051 §6.3.9). The name shown is the
                // last part.
                let name = match &delim {
                    Some(dl) => path.rsplit(dl.as_str()).find(|p| !p.is_empty()).unwrap_or(&path).to_string(),
                    None => path.clone(),
                };
                rows.push((path, utf7::display(&name), delim, flags));
            }
        }
        let entries: Vec<special_use::Entry<'_>> = rows
            .iter()
            .map(|(path, name, delim, flags)| special_use::Entry {
                path,
                name,
                flags,
                depth: delim
                    .as_ref()
                    .map_or(0, |d| path.strip_prefix(d.as_str()).unwrap_or(path).matches(d.as_str()).count()),
            })
            .collect();
        // XLIST (Gmail's forerunner) is not SPECIAL-USE: its roles come only in answer to an XLIST command, never
        // sent here, so a plain LIST carries none of them
        let ext = self.has("SPECIAL-USE");
        let roles = special_use::resolve(ext, &entries);
        Ok((
            rows.into_iter()
                .zip(roles)
                .map(|((path, name, delimiter, flags), role)| {
                    let has = |f: &str| flags.iter().any(|x| x.eq_ignore_ascii_case(f));
                    let selectable = !has("\\Noselect") && !has("\\NonExistent");
                    let namespace = namespace_of(&namespaces, &path);
                    // someone else's folders never act as your Inbox, Sent, Trash...
                    let special_use = if namespace != Namespace::Personal {
                        None
                    } else if path.eq_ignore_ascii_case("INBOX") {
                        Some("\\Inbox")
                    } else {
                        role
                    };
                    let flagged = special_use::flagged(ext, &flags);
                    Listed { path, name, delimiter, selectable, special_use, namespace, flagged }
                })
                .collect(),
            own_prefix,
        ))
    }

    /// Each folder's counts, asked all at once (pipelined STATUS). A folder the server refuses is left out.
    pub async fn counts(&mut self, paths: &[String]) -> Result<HashMap<String, Counts>, ImapError> {
        // a name that can't be sent is left out, like one the server refuses
        let bodies = paths
            .iter()
            .filter_map(|p| mailbox(p).ok())
            .map(|mailbox| CommandBody::Status {
                mailbox,
                item_names: vec![StatusDataItemName::Messages, StatusDataItemName::Unseen].into(),
            })
            .collect();
        let mut out = HashMap::new();
        for answer in self.run_many(bodies).await? {
            for d in answer.unwrap_or_default() {
                if let Data::Status { mailbox, items } = d {
                    let mut c = Counts::default();
                    for i in items.iter() {
                        match i {
                            StatusDataItem::Messages(n) => c.messages = *n,
                            StatusDataItem::Unseen(n) => c.unseen = *n,
                            _ => {}
                        }
                    }
                    out.insert(mailbox_path(&mailbox), c);
                }
            }
        }
        Ok(out)
    }

    /// Opens a folder (read-write), with CONDSTORE when the server has it.
    pub async fn select(&mut self, path: &str) -> Result<Selected, ImapError> {
        let condstore = self.has("CONDSTORE") || self.has("QRESYNC");
        let parameters = if condstore { vec![SelectParameter::CondStore] } else { Vec::new() };
        Ok(self.open_folder(path, parameters).await?.0)
    }

    /// Opens a folder (read-write) to act on UIDs learnt while it had the UIDVALIDITY `kept` (the mirror's, or the one
    /// a queued change was made under): refused with [`ImapError::UidsChanged`] when the folder has another one now,
    /// as the UIDs may name other messages (RFC 3501 / 9051 §2.3.1.1). `None`: nothing to compare with.
    pub async fn select_kept(&mut self, path: &str, kept: Option<u32>) -> Result<Selected, ImapError> {
        let sel = self.select(path).await?;
        sel.check_uids(path, kept)?;
        Ok(sel)
    }

    /// [`Session::select_kept`], read-only (EXAMINE): for reading messages by UIDs kept in the mirror.
    pub async fn examine_kept(&mut self, path: &str, kept: Option<u32>) -> Result<Selected, ImapError> {
        self.untagged_codes.clear();
        let (data, ok) = self.run(CommandBody::Examine { mailbox: mailbox(path)?, parameters: Vec::new() }).await?;
        let sel = self.selected_of(&data, ok.code.as_ref());
        sel.check_uids(path, kept)?;
        Ok(sel)
    }

    async fn open_folder(
        &mut self,
        path: &str,
        parameters: Vec<SelectParameter>,
    ) -> Result<(Selected, Vec<Data<'static>>), ImapError> {
        self.untagged_codes.clear();
        let (data, ok) = self.run(CommandBody::Select { mailbox: mailbox(path)?, parameters }).await?;
        Ok((self.selected_of(&data, ok.code.as_ref()), data))
    }

    /// What opening a folder said of it: its tagged OK's code, its EXISTS, and the untagged OKs' codes.
    fn selected_of(&mut self, data: &[Data<'static>], tagged: Option<&Code<'_>>) -> Selected {
        let mut s = Selected { exists: 0, uid_validity: 0, uid_next: 0, highest_modseq: None };
        let mut note = |c: &Code<'_>| match c {
            Code::UidValidity(v) => s.uid_validity = v.get(),
            Code::UidNext(v) => s.uid_next = v.get(),
            Code::HighestModSeq(v) => s.highest_modseq = Some(v.get()),
            Code::NoModSeq => s.highest_modseq = None,
            _ => {}
        };
        if let Some(c) = tagged {
            note(c);
        }
        for d in data {
            if let Data::Exists(n) = d {
                s.exists = *n;
            }
        }
        for c in self.untagged_codes.drain(..) {
            note(&c);
        }
        s
    }

    /// Turns QRESYNC on for this connection (once); whether it is on. From then on the server reports deletions in the
    /// open folder as VANISHED, which nothing here reads from EXPUNGE anyway.
    pub async fn enable_qresync(&mut self) -> bool {
        if self.qresync_on || !self.has("QRESYNC") {
            return self.qresync_on;
        }
        let Ok(cap) = imap_next::imap_types::extensions::enable::CapabilityEnable::try_from("QRESYNC") else {
            return false;
        };
        if let Ok((data, _)) = self.run(CommandBody::Enable { capabilities: Vec1::from(cap.into_static()) }).await {
            self.qresync_on = data.iter().any(|d| {
                matches!(d, Data::Enabled { capabilities } if capabilities.iter().any(|c| c.to_string().eq_ignore_ascii_case("QRESYNC")))
            });
        }
        self.qresync_on
    }

    /// Opens a folder with QRESYNC (RFC 7162): given what the last sync saw (its UIDVALIDITY and HIGHESTMODSEQ, and
    /// the UIDs mirrored), the server answers with the messages deleted since (VANISHED) and the flags changed since,
    /// in the same round trip. The second value is `None` when that didn't happen: the server has no QRESYNC, nothing
    /// is known yet, the folder's UIDVALIDITY changed (everything must be fetched afresh) or it keeps no mod-sequences.
    /// Then the caller does what it does without QRESYNC.
    pub async fn select_qresync(
        &mut self,
        path: &str,
        uid_validity: u32,
        modseq: u64,
        known: &[u32],
    ) -> Result<(Selected, Option<Resync>), ImapError> {
        let (Some(uv), Some(ms)) = (NonZeroU32::new(uid_validity), NonZeroU64::new(modseq)) else {
            return Ok((self.select(path).await?, None));
        };
        if known.is_empty() || !self.enable_qresync().await {
            return Ok((self.select(path).await?, None));
        }
        // a big folder with gaps makes a long list, and servers cap a command's length (Dovecot answers BAD "Too long
        // argument" at about 64 KB): above the cap the list is left out, and the server reports every deletion since
        // (only those among the known UIDs are kept, below)
        let set = compact(known);
        let known_uids = if set.len() > KNOWN_UIDS_CAP { None } else { SequenceSet::try_from(set.as_str()).ok() };
        let parameters = vec![SelectParameter::QResync {
            uid_validity: uv,
            mod_sequence_value: ms,
            known_uids,
            seq_match_data: None,
        }];
        let (sel, data) = match self.open_folder(path, parameters).await {
            Ok(v) => v,
            // refused (BAD or NO): opened the older way, which refuses again if it is the folder that can't be opened
            Err(ImapError::Refused(_)) => return Ok((self.select(path).await?, None)),
            Err(e) => return Err(e),
        };
        if sel.uid_validity != uid_validity || sel.highest_modseq.is_none() {
            return Ok((sel, None));
        }
        Ok((sel, Some(resync_of(data, known))))
    }

    /// Opens a folder read-only (EXAMINE): for watching it, and for checking someone else's folder can be opened.
    pub async fn examine(&mut self, path: &str) -> Result<(), ImapError> {
        self.run(CommandBody::Examine { mailbox: mailbox(path)?, parameters: Vec::new() }).await.map(|_| ())
    }

    /// Leaves the folder without expunging (UNSELECT where the server has it).
    pub async fn unselect(&mut self) {
        let body = if self.has("UNSELECT") { CommandBody::Unselect } else { return };
        let _ = self.run(body).await;
    }

    /// UID SEARCH.
    pub async fn uid_search(&mut self, key: SearchKey<'static>) -> Result<Vec<u32>, ImapError> {
        let (data, _) = self.run(CommandBody::Search { charset: None, criteria: Vec1::from(key), uid: true }).await?;
        let mut out = Vec::new();
        for d in data {
            if let Data::Search(uids, ..) = d {
                out.extend(uids.into_iter().map(NonZeroU32::get));
            }
        }
        Ok(out)
    }

    /// UID SEARCH with text in any language (CHARSET UTF-8).
    pub async fn uid_search_utf8(&mut self, key: SearchKey<'static>) -> Result<Vec<u32>, ImapError> {
        let charset = imap_next::imap_types::core::Charset::try_from("UTF-8").expect("a charset");
        let (data, _) =
            self.run(CommandBody::Search { charset: Some(charset), criteria: Vec1::from(key), uid: true }).await?;
        let mut out = Vec::new();
        for d in data {
            if let Data::Search(uids, ..) = d {
                out.extend(uids.into_iter().map(NonZeroU32::get));
            }
        }
        Ok(out)
    }

    /// UIDs from `from` on (`from:*`), only those really above it (a server answers `n:*` with the last one).
    pub async fn uids_from(&mut self, from: u32) -> Result<Vec<u32>, ImapError> {
        let set = SequenceSet::try_from(format!("{}:*", from.max(1)).as_str()).expect("a valid set");
        Ok(self.uid_search(SearchKey::Uid(set)).await?.into_iter().filter(|u| *u >= from).collect())
    }

    /// The headers, flags and size of these messages, for the mirror. Only the messages asked for, each with what was
    /// asked: a server may send FETCH responses at any time, about any message (RFC 3501 / 9051 §7), such as the new
    /// flags of one another client just changed, which hold no headers and must not become a (blank) message here.
    /// Those that hold flags are kept for [`Session::take_flag_updates`]; the rest are left out.
    ///
    /// A message whose structure can't be read (nested deeper than mail is, or described wrongly) is asked for again
    /// without it, so it is listed like the others, only without its attachment mark.
    pub async fn fetch_rows(&mut self, uids: &[u32]) -> Result<Vec<Row>, ImapError> {
        self.flag_updates.clear();
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        // one unreadable answer per message asked for is no reason to give the connection up
        self.max_unreadable = uids.len() + crate::imap::MAX_UNREADABLE;
        let r = self.fetch_all_rows(uids).await;
        self.max_unreadable = crate::imap::MAX_UNREADABLE;
        r
    }

    async fn fetch_all_rows(&mut self, uids: &[u32]) -> Result<Vec<Row>, ImapError> {
        let mut rows = self.fetch_rows_with(uids, true).await?;
        if self.passed_over > 0 {
            let came: HashSet<u32> = rows.iter().map(|r| r.uid).collect();
            let missing: Vec<u32> = uids.iter().copied().filter(|u| !came.contains(u)).collect();
            if !missing.is_empty() {
                rows.extend(self.fetch_rows_with(&missing, false).await?);
            }
        }
        Ok(rows)
    }

    /// `described`: with what the server says of each message (its structure, when it came), else only what every
    /// answer that can be read at all has.
    async fn fetch_rows_with(&mut self, uids: &[u32], described: bool) -> Result<Vec<Row>, ImapError> {
        let fields: Vec<AString<'static>> =
            FIELDS.iter().map(|f| AString::try_from(*f).expect("a header name")).collect();
        let mut items = vec![
            MessageDataItemName::Uid,
            MessageDataItemName::Flags,
            MessageDataItemName::Rfc822Size,
            MessageDataItemName::BodyExt {
                section: Some(Section::HeaderFields(None, Vec1::try_from(fields).expect("some fields"))),
                partial: None,
                peek: true,
            },
        ];
        if described {
            items.splice(3..3, [MessageDataItemName::BodyStructure, MessageDataItemName::InternalDate]);
        }
        let (data, _) = self
            .run(CommandBody::Fetch {
                sequence_set: uid_set(uids)?,
                macro_or_item_names: MacroOrMessageDataItemNames::MessageDataItemNames(items),
                uid: true,
                modifiers: Vec::new(),
            })
            .await?;
        let asked: HashSet<u32> = uids.iter().copied().collect();
        let mut rows: Vec<Row> = Vec::new();
        for d in data {
            if let Data::Fetch { items, .. } = d {
                let (mut uid, mut flags, mut size, mut att, mut invite, mut date, mut block) =
                    (0, None, 0, false, false, None, None);
                let mut encrypted = false;
                for i in items.into_iter() {
                    match i {
                        MessageDataItem::Uid(u) => uid = u.get(),
                        MessageDataItem::Flags(f) => flags = Some(f.iter().filter_map(fetch_flag).collect::<Vec<_>>()),
                        MessageDataItem::Rfc822Size(n) => size = n,
                        MessageDataItem::BodyStructure(b) | MessageDataItem::Body(b) => {
                            att = has_attachment(&b);
                            invite = has_invite(&b);
                            encrypted = is_encrypted(&b);
                        }
                        MessageDataItem::InternalDate(d) => date = Some(crate::imap_dates::internal_date_ms(&d)),
                        MessageDataItem::BodyExt { data, .. } => {
                            block = Some(data.0.map(|s| s.as_ref().to_vec()).unwrap_or_default())
                        }
                        _ => {}
                    }
                }
                if uid == 0 {
                    continue;
                }
                match (asked.contains(&uid), block) {
                    // what was asked for, about a message asked for (a later answer about it replaces an earlier one)
                    (true, Some(block)) => {
                        let mut row = to_row(Fetched {
                            uid,
                            flags: flags.unwrap_or_default(),
                            size,
                            has_attachments: att,
                            invite,
                            internal_date: date,
                            header_block: &block,
                        });
                        row.encrypted = encrypted;
                        rows.retain(|r| r.uid != uid);
                        rows.push(row);
                    }
                    // newer flags of a message whose row came already
                    (true, None) if rows.iter().any(|r| r.uid == uid) => {
                        if let (Some(f), Some(r)) = (flags, rows.iter_mut().find(|r| r.uid == uid)) {
                            r.flags = f.iter().map(|x| x.replace('\0', "")).collect();
                        }
                    }
                    // flags of a message asked for whose row is still to come (which has them too), or of one not
                    // asked for: only for the mirror's flag updates, never a message of its own
                    (_, _) => {
                        if let (false, Some(f)) = (asked.contains(&uid), flags) {
                            self.flag_updates.push((uid, f));
                        }
                    }
                }
            }
        }
        Ok(rows)
    }

    /// The flags the server reported, unasked, during the last [`Session::fetch_rows`] for messages it wasn't asked
    /// about (UID, all its flags now; oldest first): for messages already mirrored, never to make new ones.
    pub fn take_flag_updates(&mut self) -> Vec<(u32, Vec<String>)> {
        std::mem::take(&mut self.flag_updates)
    }

    /// The kind of these messages from their sender and list headers only ([`crate::category`]): for mail mirrored
    /// before the kind was kept. Messages no longer in the folder are left out, and so are FETCH responses the server
    /// sent unasked (RFC 3501 §7): about other messages, or without the headers.
    pub async fn fetch_categories(&mut self, uids: &[u32]) -> Result<Vec<(u32, Category)>, ImapError> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let fields: Vec<AString<'static>> = std::iter::once(&"FROM")
            .chain(CATEGORY_FIELDS)
            .map(|f| AString::try_from(*f).expect("a header name"))
            .collect();
        let items = vec![
            MessageDataItemName::Uid,
            MessageDataItemName::BodyExt {
                section: Some(Section::HeaderFields(None, Vec1::try_from(fields).expect("some fields"))),
                partial: None,
                peek: true,
            },
        ];
        let (data, _) = self
            .run(CommandBody::Fetch {
                sequence_set: uid_set(uids)?,
                macro_or_item_names: MacroOrMessageDataItemNames::MessageDataItemNames(items),
                uid: true,
                modifiers: Vec::new(),
            })
            .await?;
        let asked: HashSet<u32> = uids.iter().copied().collect();
        let mut out = Vec::new();
        for d in data {
            if let Data::Fetch { items, .. } = d {
                let (mut uid, mut block) = (0, None);
                for i in items.into_iter() {
                    match i {
                        MessageDataItem::Uid(u) => uid = u.get(),
                        MessageDataItem::BodyExt { data, .. } => {
                            block = Some(data.0.map(|s| s.as_ref().to_vec()).unwrap_or_default())
                        }
                        _ => {}
                    }
                }
                if let (true, Some(block)) = (asked.contains(&uid), block) {
                    let row = to_row(Fetched {
                        uid,
                        flags: Vec::new(),
                        size: 0,
                        has_attachments: false,
                        invite: false,
                        internal_date: Some(0),
                        header_block: &block,
                    });
                    out.push((uid, row.category));
                }
            }
        }
        Ok(out)
    }

    /// These header fields of each message (without marking it read), as one header block per UID. Messages no longer
    /// in the folder are left out, and so are FETCH responses the server sent unasked.
    pub async fn fetch_header_fields(
        &mut self,
        uids: &[u32],
        fields: &[&str],
    ) -> Result<Vec<(u32, Vec<u8>)>, ImapError> {
        if uids.is_empty() || fields.is_empty() {
            return Ok(Vec::new());
        }
        let fields: Vec<AString<'static>> =
            fields.iter().map(|f| AString::try_from(f.to_string()).expect("a header name")).collect();
        let items = vec![
            MessageDataItemName::Uid,
            MessageDataItemName::BodyExt {
                section: Some(Section::HeaderFields(None, Vec1::try_from(fields).expect("some fields"))),
                partial: None,
                peek: true,
            },
        ];
        let (data, _) = self
            .run(CommandBody::Fetch {
                sequence_set: uid_set(uids)?,
                macro_or_item_names: MacroOrMessageDataItemNames::MessageDataItemNames(items),
                uid: true,
                modifiers: Vec::new(),
            })
            .await?;
        let asked: HashSet<u32> = uids.iter().copied().collect();
        let mut out = Vec::new();
        for d in data {
            if let Data::Fetch { items, .. } = d {
                let (mut uid, mut block) = (0, None);
                for i in items.into_iter() {
                    match i {
                        MessageDataItem::Uid(u) => uid = u.get(),
                        MessageDataItem::BodyExt { data, .. } => {
                            block = Some(data.0.map(|s| s.as_ref().to_vec()).unwrap_or_default())
                        }
                        _ => {}
                    }
                }
                if let (true, Some(block)) = (asked.contains(&uid), block) {
                    out.push((uid, block));
                }
            }
        }
        Ok(out)
    }

    /// The Message-ID of each of these messages (as the mirror keeps it; None for one that has none), to tell whether
    /// their UIDs still name the same messages in a folder whose server gives no UIDVALIDITY. Messages no longer in the
    /// folder are left out.
    pub async fn fetch_message_ids(&mut self, uids: &[u32]) -> Result<Vec<(u32, Option<String>)>, ImapError> {
        let blocks = self.fetch_header_fields(uids, &["Message-ID"]).await?;
        Ok(blocks
            .into_iter()
            .map(|(uid, block)| {
                let row = to_row(Fetched {
                    uid,
                    flags: Vec::new(),
                    size: 0,
                    has_attachments: false,
                    invite: false,
                    internal_date: Some(0),
                    header_block: &block,
                });
                (uid, row.message_id)
            })
            .collect())
    }

    /// A message's whole source (without marking it read), or None when it's no longer in the folder.
    pub async fn fetch_raw(&mut self, uid: u32) -> Result<Option<Vec<u8>>, ImapError> {
        Ok(self.fetch_raws(&[uid]).await?.into_iter().find(|(u, _)| *u == uid).map(|(_, b)| b))
    }

    /// The whole sources of these messages (without marking them read); ones no longer there are left out.
    pub async fn fetch_raws(&mut self, uids: &[u32]) -> Result<Vec<(u32, Vec<u8>)>, ImapError> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let (data, _) = self
            .run(CommandBody::Fetch {
                sequence_set: uid_set(uids)?,
                macro_or_item_names: MacroOrMessageDataItemNames::MessageDataItemNames(vec![
                    MessageDataItemName::Uid,
                    MessageDataItemName::BodyExt { section: None, partial: None, peek: true },
                ]),
                uid: true,
                modifiers: Vec::new(),
            })
            .await?;
        let mut out = Vec::new();
        for d in data {
            if let Data::Fetch { items, .. } = d {
                let (mut got, mut body) = (0, None);
                for i in items.into_iter() {
                    match i {
                        MessageDataItem::Uid(u) => got = u.get(),
                        MessageDataItem::BodyExt { section: None, data, .. } => {
                            body = Some(data.0.map(|s| s.as_ref().to_vec()).unwrap_or_default())
                        }
                        _ => {}
                    }
                }
                // only messages asked for: a server may send FETCH responses about others at any time (RFC 3501 §7)
                if let (true, Some(body)) = (uids.contains(&got), body) {
                    out.push((got, body));
                }
            }
        }
        Ok(out)
    }

    /// Adds and removes flags (system flags like "\\Seen", or keywords) on one message, in the open folder.
    pub async fn store_flags(&mut self, uid: u32, add: &[&str], remove: &[&str]) -> Result<(), ImapError> {
        for (kind, names) in [(StoreType::Add, add), (StoreType::Remove, remove)] {
            let flags: Vec<Flag<'static>> =
                names.iter().filter_map(|f| Flag::try_from(*f).ok().map(IntoStatic::into_static)).collect();
            if flags.is_empty() {
                continue;
            }
            self.run(CommandBody::Store {
                sequence_set: uid_set(&[uid])?,
                kind,
                response: StoreResponse::Silent,
                flags,
                uid: true,
                modifiers: Vec::new(),
            })
            .await?;
        }
        Ok(())
    }

    /// Adds a message to `path` with `flags`; its new UID when the server says (UIDPLUS), else None.
    pub async fn append(&mut self, path: &str, flags: &[&str], raw: &[u8]) -> Result<Option<u32>, ImapError> {
        let flags: Vec<Flag<'static>> =
            flags.iter().filter_map(|f| Flag::try_from(*f).ok().map(IntoStatic::into_static)).collect();
        let body = CommandBody::append(mailbox(path)?, flags, None, raw.to_vec()).map_err(|_| {
            ImapError::Refused("The message could not be saved on the mail server (it isn't valid mail).".into())
        })?;
        let (_, status) = self.run(body.into_static()).await?;
        Ok(match status.code {
            Some(Code::AppendUid { uid, .. }) => Some(uid.get()),
            _ => None,
        })
    }

    /// The UIDs in the open folder whose Message-ID header contains `id`.
    pub async fn uids_with_message_id(&mut self, id: &str) -> Result<Vec<u32>, ImapError> {
        let value = AString::try_from(id.to_string()).map_err(|_| ImapError::Refused("Not a Message-ID".into()))?;
        self.uid_search(SearchKey::Header(AString::try_from("Message-ID").expect("an atom"), value)).await
    }

    /// Adds and removes flags on many messages of the open folder (a few hundred UIDs per command).
    pub async fn store_flags_many(&mut self, uids: &[u32], add: &[&str], remove: &[&str]) -> Result<(), ImapError> {
        for part in uids.chunks(500) {
            for (kind, names) in [(StoreType::Add, add), (StoreType::Remove, remove)] {
                let flags: Vec<Flag<'static>> =
                    names.iter().filter_map(|f| Flag::try_from(*f).ok().map(IntoStatic::into_static)).collect();
                if flags.is_empty() {
                    continue;
                }
                self.run(CommandBody::Store {
                    sequence_set: uid_set(part)?,
                    kind,
                    response: StoreResponse::Silent,
                    flags,
                    uid: true,
                    modifiers: Vec::new(),
                })
                .await?;
            }
        }
        Ok(())
    }

    /// Where copied or moved messages landed (COPYUID, where the server has UIDPLUS): (source UID, new UID) pairs.
    /// `sent` is how many UIDs the command named: the server can't have copied more than that, so a COPYUID naming
    /// more (a range such as 1:4294967295 would be 4 billion UIDs, 2 x 17 GB) is ignored, as if the server had not
    /// said where they landed, instead of being written out in memory.
    fn landed(&mut self, tagged: Option<Code<'static>>, sent: usize) -> Vec<(u32, u32)> {
        use imap_next::imap_types::extensions::uidplus::{UidElement, UidSet};
        // how many UIDs a set names, counted without writing them out
        let count = |s: &UidSet| -> u64 {
            s.0.as_ref()
                .iter()
                .map(|e| match e {
                    UidElement::Single(_) => 1,
                    UidElement::Range(a, b) => u64::from(a.get().abs_diff(b.get())) + 1,
                })
                .sum()
        };
        let expand = |s: &UidSet| -> Vec<u32> {
            s.0.as_ref()
                .iter()
                .flat_map(|e| match e {
                    UidElement::Single(u) => vec![u.get()],
                    UidElement::Range(a, b) => {
                        let (lo, hi) = (a.get().min(b.get()), a.get().max(b.get()));
                        (lo..=hi).collect()
                    }
                })
                .collect()
        };
        let mut out = Vec::new();
        for c in self.untagged_codes.drain(..).chain(tagged) {
            if let Code::CopyUid { uid_validity, source, destination } = c {
                self.copied_into = Some(uid_validity.get());
                let room = (sent - out.len().min(sent)) as u64;
                if count(&source) > room || count(&destination) > room {
                    eprintln!("brevduva: the mail server's COPYUID names more UIDs than were copied; ignored");
                    continue;
                }
                out.extend(expand(&source).into_iter().zip(expand(&destination)));
            }
        }
        out
    }

    /// Copies messages of the open folder to `dest`: where they landed.
    pub async fn copy_many(&mut self, uids: &[u32], dest: &str) -> Result<Vec<(u32, u32)>, ImapError> {
        self.copied_into = None;
        let mut out = Vec::new();
        for part in uids.chunks(500) {
            self.untagged_codes.clear();
            let (_, status) = self
                .run(CommandBody::Copy { sequence_set: uid_set(part)?, mailbox: mailbox(dest)?, uid: true })
                .await?;
            out.extend(self.landed(status.code.map(IntoStatic::into_static), part.len()));
        }
        Ok(out)
    }

    /// Moves messages of the open folder to `dest` (MOVE, else a copy and a delete): where they landed.
    pub async fn move_many(&mut self, uids: &[u32], dest: &str) -> Result<Vec<(u32, u32)>, ImapError> {
        self.copied_into = None;
        if !self.has("MOVE") {
            let out = self.copy_many(uids, dest).await?;
            self.delete_many(uids).await?;
            return Ok(out);
        }
        let mut out = Vec::new();
        for part in uids.chunks(500) {
            self.untagged_codes.clear();
            let (_, status) = self
                .run(CommandBody::Move { sequence_set: uid_set(part)?, mailbox: mailbox(dest)?, uid: true })
                .await?;
            out.extend(self.landed(status.code.map(IntoStatic::into_static), part.len()));
        }
        Ok(out)
    }

    /// The UIDVALIDITY of the folder the last [`Session::copy_many`] or [`Session::move_many`] put messages in, as its
    /// COPYUID said (UIDPLUS): what the UIDs it gave are valid under. None when the server didn't say.
    pub fn copied_into(&self) -> Option<u32> {
        self.copied_into
    }

    /// Deletes messages of the open folder for good: marks them `\Deleted` and expunges only them (UID EXPUNGE, RFC 4315
    /// §2.1). A server without UIDPLUS can only expunge every `\Deleted` message of the folder at once, which would also
    /// remove ones another client marked and means to keep until it expunges them itself (RFC 6851 §3.3). There, the
    /// folder is expunged only when no other message is marked; otherwise these stay marked `\Deleted` (gone for any
    /// client that hides those, and removed by the next expunge, whoever makes it). Returns whether they were expunged.
    pub async fn delete_many(&mut self, uids: &[u32]) -> Result<bool, ImapError> {
        if uids.is_empty() {
            return Ok(true);
        }
        self.store_flags_many(uids, &["\\Deleted"], &[]).await?;
        if self.has("UIDPLUS") {
            for part in uids.chunks(500) {
                self.run(CommandBody::ExpungeUid { sequence_set: uid_set(part)? }).await?;
            }
            return Ok(true);
        }
        let ours: HashSet<u32> = uids.iter().copied().collect();
        let marked = self.uid_search(SearchKey::Deleted).await?;
        if marked.iter().any(|u| !ours.contains(u)) {
            return Ok(false);
        }
        self.run(CommandBody::Expunge).await?;
        Ok(true)
    }

    /// Makes a folder.
    pub async fn create_folder(&mut self, path: &str) -> Result<(), ImapError> {
        self.run(CommandBody::Create { mailbox: mailbox(path)? }).await?;
        Ok(())
    }

    /// Makes a folder, keeping the server's response code when it refuses.
    pub async fn create_coded(&mut self, path: &str) -> Result<(), crate::imap::Coded> {
        self.run_coded(CommandBody::Create { mailbox: mailbox(path)? }).await.map(|_| ())
    }

    /// Renames (or moves) a folder; its subfolders come along.
    pub async fn rename_coded(&mut self, from: &str, to: &str) -> Result<(), crate::imap::Coded> {
        self.run_coded(CommandBody::Rename { from: mailbox(from)?, to: mailbox(to)? }).await.map(|_| ())
    }

    /// Deletes one folder (not what's inside it).
    pub async fn delete_coded(&mut self, path: &str) -> Result<(), crate::imap::Coded> {
        self.run_coded(CommandBody::Delete { mailbox: mailbox(path)? }).await.map(|_| ())
    }

    /// The prefix and delimiter of your own folders (NAMESPACE): ("", None) when the server doesn't say.
    pub async fn personal_namespace(&mut self) -> (String, Option<char>) {
        if !self.has("NAMESPACE") {
            return (String::new(), None);
        }
        let Ok((data, _)) = self.run(CommandBody::Namespace).await else { return (String::new(), None) };
        for d in data {
            if let Data::Namespace { personal, .. } = d
                && let Some(n) = personal.first()
            {
                return (prefix(&n.prefix), n.delimiter.map(|c| c.inner()));
            }
        }
        (String::new(), None)
    }

    /// Moves a message from the open folder to `dest`: MOVE where the server has it, else a copy and a delete.
    pub async fn move_to(&mut self, uid: u32, dest: &str) -> Result<(), ImapError> {
        if self.has("MOVE") {
            self.run(CommandBody::Move { sequence_set: uid_set(&[uid])?, mailbox: mailbox(dest)?, uid: true }).await?;
            return Ok(());
        }
        self.run(CommandBody::Copy { sequence_set: uid_set(&[uid])?, mailbox: mailbox(dest)?, uid: true }).await?;
        self.delete(uid).await
    }

    /// Deletes a message from the open folder for good: marks it deleted and expunges only it (see
    /// [`Session::delete_many`]: without UIDPLUS it may be left marked `\Deleted`).
    pub async fn delete(&mut self, uid: u32) -> Result<(), ImapError> {
        self.delete_many(&[uid]).await.map(|_| ())
    }

    /// The flags of every message (or, with `changed_since`, of those changed since that modseq).
    pub async fn fetch_flags(&mut self, changed_since: Option<u64>) -> Result<Vec<(u32, Vec<String>)>, ImapError> {
        let modifiers = changed_since.and_then(NonZeroU64::new).map(FetchModifier::ChangedSince).into_iter().collect();
        let (data, _) = self
            .run(CommandBody::Fetch {
                sequence_set: SequenceSet::try_from("1:*").expect("all"),
                macro_or_item_names: MacroOrMessageDataItemNames::MessageDataItemNames(vec![
                    MessageDataItemName::Uid,
                    MessageDataItemName::Flags,
                ]),
                uid: true,
                modifiers,
            })
            .await?;
        let mut out = Vec::new();
        for d in data {
            if let Data::Fetch { items, .. } = d {
                let (mut uid, mut flags) = (0, None);
                for i in items.into_iter() {
                    match i {
                        MessageDataItem::Uid(u) => uid = u.get(),
                        MessageDataItem::Flags(f) => flags = Some(f.iter().filter_map(fetch_flag).collect()),
                        _ => {}
                    }
                }
                if let (true, Some(flags)) = (uid > 0, flags) {
                    out.push((uid, flags));
                }
            }
        }
        Ok(out)
    }
}

/// What a QRESYNC open reported since the last sync.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resync {
    /// Messages deleted since (only ones among the UIDs given).
    pub vanished: Vec<u32>,
    /// Messages whose flags changed since, with all their flags now.
    pub flags: Vec<(u32, Vec<String>)>,
}

/// The longest known-UID list sent with a QRESYNC open; above it the list is left out.
const KNOWN_UIDS_CAP: usize = 8 * 1024;

/// The VANISHED (EARLIER) and FETCH answers of a QRESYNC open; of the deletions, only those among `known` (a server
/// may report any range, "1:4000000000" included, when it wasn't given the known UIDs).
pub fn resync_of(data: Vec<Data<'_>>, known: &[u32]) -> Resync {
    let mut known = known.to_vec();
    known.sort_unstable();
    known.dedup();
    let mut out = Resync::default();
    for d in data {
        match d {
            // only the resync's own answer: a plain VANISHED is an expunge in the folder that was open before
            Data::Vanished { earlier: true, known_uids } => out.vanished.extend(expand(&known_uids, &known)),
            Data::Fetch { items, .. } => {
                let (mut uid, mut flags) = (0, None);
                for i in items.into_iter() {
                    match i {
                        MessageDataItem::Uid(u) => uid = u.get(),
                        MessageDataItem::Flags(f) => flags = Some(f.iter().filter_map(fetch_flag).collect()),
                        _ => {}
                    }
                }
                if let (true, Some(flags)) = (uid > 0, flags) {
                    out.flags.push((uid, flags));
                }
            }
            _ => {}
        }
    }
    out
}

/// UIDs as a short set: "1:5,7,9:12" (any order in; duplicates and 0 ignored).
pub fn compact(uids: &[u32]) -> String {
    let mut v: Vec<u32> = uids.iter().copied().filter(|u| *u > 0).collect();
    v.sort_unstable();
    v.dedup();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let start = v[i];
        while i + 1 < v.len() && v[i + 1] == v[i] + 1 {
            i += 1;
        }
        out.push(if v[i] == start { start.to_string() } else { format!("{start}:{}", v[i]) });
        i += 1;
    }
    out.join(",")
}

/// The UIDs of a set without "*" (which a server never sends in VANISHED) that are among `known` (sorted, no
/// duplicates): never more than those, however wide a range the server sent.
fn expand(set: &SequenceSet, known: &[u32]) -> Vec<u32> {
    use imap_next::imap_types::sequence::{SeqOrUid, Sequence};
    let mut out = Vec::new();
    for s in set.0.as_ref() {
        match s {
            Sequence::Single(SeqOrUid::Value(v)) => {
                if known.binary_search(&v.get()).is_ok() {
                    out.push(v.get());
                }
            }
            Sequence::Range(SeqOrUid::Value(a), SeqOrUid::Value(b)) => {
                let (lo, hi) = (a.get().min(b.get()), a.get().max(b.get()));
                let from = known.partition_point(|u| *u < lo);
                let to = known.partition_point(|u| *u <= hi);
                out.extend_from_slice(&known[from..to]);
            }
            _ => {}
        }
    }
    out
}

fn flag_name(f: &FlagNameAttribute<'_>) -> String {
    f.to_string()
}

fn fetch_flag(f: &FlagFetch<'_>) -> Option<String> {
    match f {
        FlagFetch::Flag(f) => Some(f.to_string()),
        FlagFetch::Recent => None,
    }
}

/// A part is an attachment anywhere in the message (its disposition says so).
fn has_attachment(b: &BodyStructure<'_>) -> bool {
    let attachment = |d: Option<&imap_next::imap_types::body::Disposition<'_>>| {
        d.and_then(|d| d.disposition.as_ref()).is_some_and(|(kind, _)| istr(kind).eq_ignore_ascii_case("attachment"))
    };
    match b {
        BodyStructure::Single { extension_data, .. } => {
            attachment(extension_data.as_ref().and_then(|e| e.tail.as_ref()))
        }
        BodyStructure::Multi { bodies, .. } => bodies.as_ref().iter().any(has_attachment),
    }
}

/// The message as a whole is encrypted: OpenPGP/MIME (multipart/encrypted) or S/MIME (application/pkcs7-mime, which
/// also covers the rarer opaque-signed kind: treated as encrypted, the safe side). Inline OpenPGP isn't seen here.
fn is_encrypted(b: &BodyStructure<'_>) -> bool {
    use imap_next::imap_types::body::SpecificFields;
    match b {
        BodyStructure::Multi { subtype, .. } => istr(subtype).eq_ignore_ascii_case("encrypted"),
        BodyStructure::Single { body, .. } => match &body.specific {
            SpecificFields::Basic { r#type, subtype } => {
                istr(r#type).eq_ignore_ascii_case("application")
                    && matches!(istr(subtype).to_ascii_lowercase().as_str(), "pkcs7-mime" | "x-pkcs7-mime")
            }
            _ => false,
        },
    }
}

/// A part (or one inside an attached message) may hold a calendar invitation, by its type or file name (NCMail's
/// hasInvite: the disposition's filename, else the type's name parameter).
fn has_invite(b: &BodyStructure<'_>) -> bool {
    use imap_next::imap_types::body::SpecificFields;
    match b {
        BodyStructure::Single { body, extension_data } => {
            let ty = match &body.specific {
                SpecificFields::Basic { r#type, subtype } => format!("{}/{}", istr(r#type), istr(subtype)),
                SpecificFields::Message { .. } => "message/rfc822".into(),
                SpecificFields::Text { subtype, .. } => format!("text/{}", istr(subtype)),
            };
            let param = |list: &[(IString<'_>, IString<'_>)], key: &str| -> Option<String> {
                let mut parts: Vec<(String, String)> = list
                    .iter()
                    .map(|(k, v)| (istr(k).to_ascii_lowercase(), istr(v)))
                    .filter(|(k, _)| k == key || k.starts_with(&format!("{key}*")))
                    .collect();
                if parts.is_empty() {
                    return None;
                }
                // RFC 2231 continuations (filename*0*, filename*1): in order, the charset'' prefix left out
                parts.sort_by(|a, b| a.0.cmp(&b.0));
                let joined: String = parts.into_iter().map(|(_, v)| v).collect();
                Some(joined.split_once("''").map(|(_, rest)| rest.to_string()).unwrap_or(joined))
            };
            let disposition =
                extension_data.as_ref().and_then(|e| e.tail.as_ref()).and_then(|d| d.disposition.as_ref());
            let name = disposition
                .and_then(|(_, ps)| param(ps, "filename"))
                .or_else(|| param(&body.basic.parameter_list, "name"))
                .unwrap_or_default();
            if crate::invite::may_hold_invite(&ty.to_ascii_lowercase(), &name) {
                return true;
            }
            match &body.specific {
                SpecificFields::Message { body_structure, .. } => has_invite(body_structure),
                _ => false,
            }
        }
        BodyStructure::Multi { bodies, .. } => bodies.as_ref().iter().any(has_invite),
    }
}

/// The namespace a path is in: the longest matching prefix of the server's other-users' and shared namespaces.
fn namespace_of(namespaces: &[(String, Option<char>, Namespace)], path: &str) -> Namespace {
    let mut best: Option<&(String, Option<char>, Namespace)> = None;
    for n in namespaces {
        let p = &n.0;
        if p.is_empty() {
            continue;
        }
        let bare = p.trim_end_matches(['.', '/']);
        if (path == bare || path.starts_with(p.as_str())) && best.is_none_or(|b| p.len() > b.0.len()) {
            best = Some(n);
        }
    }
    match best {
        None => Namespace::Personal,
        Some((prefix, delim, Namespace::Other(_))) => {
            let rest = path.get(prefix.len()..).unwrap_or("");
            let d = delim.unwrap_or('/');
            Namespace::Other(
                rest.split(d).next().filter(|s| !s.is_empty() && path.len() > prefix.len()).map(str::to_string),
            )
        }
        Some((_, _, ns)) => ns.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scripted::{scripted, server};

    #[test]
    fn uid_sets_are_compact() {
        assert_eq!(compact(&[9, 1, 2, 3, 5, 3, 10, 11, 12, 0]), "1:3,5,9:12");
        assert_eq!(compact(&[7]), "7");
        assert_eq!(compact(&[]), "");
        let all: Vec<u32> = (1..=20).collect();
        assert_eq!(expand(&SequenceSet::try_from("2:3,7,12:10").unwrap(), &all), vec![2, 3, 7, 10, 11, 12]);
    }

    /// A server may report a range far wider than what is mirrored: only the known UIDs come out, without walking it.
    #[test]
    fn vanished_ranges_are_cut_to_the_known_uids() {
        assert_eq!(expand(&SequenceSet::try_from("1:20,40").unwrap(), &[2, 5, 30, 40]), vec![2, 5, 40]);
        let t = std::time::Instant::now();
        assert_eq!(
            expand(&SequenceSet::try_from("1:4000000000").unwrap(), &[3, 3_999_999_999]),
            vec![3, 3_999_999_999]
        );
        assert!(t.elapsed() < std::time::Duration::from_secs(1));
    }

    /// A big folder with gaps: the known-UID list is left out (it would pass a server's command-length cap), and
    /// the deletions the server then reports are cut to what is mirrored.
    #[tokio::test]
    async fn a_long_known_uid_list_is_left_out() {
        let port = scripted(script(vec![
            ("ENABLE QRESYNC", vec!["* ENABLED QRESYNC", "{tag} OK Enabled"]),
            (
                "SELECT QTest (QRESYNC (1796982001 11))",
                vec![
                    "* 8 EXISTS",
                    "* OK [UIDVALIDITY 1796982001] ok",
                    "* OK [HIGHESTMODSEQ 16] ok",
                    "* VANISHED (EARLIER) 1:4000000000",
                    "{tag} OK done",
                ],
            ),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        let known: Vec<u32> = (1..20_000).step_by(2).collect();
        assert!(compact(&known).len() > KNOWN_UIDS_CAP);
        let (_, r) = s.select_qresync("QTest", 1796982001, 11, &known).await.unwrap();
        assert_eq!(r.expect("resynced").vanished, known);
    }

    /// Encrypted mail is told by its body structure, for the mirror (OpenPGP/MIME, S/MIME; not a plain message).
    #[tokio::test]
    async fn encrypted_mail_is_marked_in_the_mirror() {
        let port = scripted(script(vec![(
            "UID FETCH 7:9",
            vec![
                r#"* 1 FETCH (UID 7 FLAGS () RFC822.SIZE 100 BODYSTRUCTURE (("application" "pgp-encrypted" NIL NIL NIL "7bit" 12)("application" "octet-stream" NIL NIL NIL "7bit" 300) "encrypted") BODY[HEADER.FIELDS (DATE)] "")"#,
                r#"* 2 FETCH (UID 8 FLAGS () RFC822.SIZE 100 BODYSTRUCTURE ("application" "pkcs7-mime" ("smime-type" "enveloped-data") NIL NIL "base64" 300) BODY[HEADER.FIELDS (DATE)] "")"#,
                r#"* 3 FETCH (UID 9 FLAGS () RFC822.SIZE 100 BODYSTRUCTURE ("text" "plain" ("charset" "utf-8") NIL NIL "7bit" 10 1) BODY[HEADER.FIELDS (DATE)] "")"#,
                "{tag} OK done",
            ],
        )]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        let rows = s.fetch_rows(&[7, 8, 9]).await.unwrap();
        assert_eq!(
            rows.iter().map(|r| (r.uid, r.encrypted)).collect::<Vec<_>>(),
            vec![(7, true), (8, true), (9, false)]
        );
    }

    /// A refused QRESYNC open (Dovecot: BAD "Too long argument") is followed by the older one, not by an error.
    #[tokio::test]
    async fn a_refused_qresync_open_falls_back() {
        let port = scripted(script(vec![
            ("ENABLE QRESYNC", vec!["* ENABLED QRESYNC", "{tag} OK Enabled"]),
            (
                "SELECT QTest (QRESYNC (1796982001 11 1:2))",
                vec!["{tag} BAD Error in IMAP command SELECT: Too long argument"],
            ),
            (
                "SELECT QTest (CONDSTORE)",
                vec!["* 8 EXISTS", "* OK [UIDVALIDITY 1796982001] ok", "* OK [HIGHESTMODSEQ 16] ok", "{tag} OK done"],
            ),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        let (sel, r) = s.select_qresync("QTest", 1796982001, 11, &[1, 2]).await.unwrap();
        assert_eq!((sel.exists, sel.highest_modseq), (8, Some(16)));
        assert!(r.is_none());
    }

    const SIGN_IN: [(&str, &[&str]); 2] = [
        ("LOGIN", &["{tag} OK in"]),
        ("CAPABILITY", &["* CAPABILITY IMAP4rev1 IDLE CONDSTORE QRESYNC UIDPLUS ENABLE", "{tag} OK done"]),
    ];

    fn script(rest: Vec<(&'static str, Vec<&'static str>)>) -> Vec<(&'static str, Vec<&'static str>)> {
        SIGN_IN.iter().map(|(c, a)| (*c, a.to_vec())).chain(rest).collect()
    }

    /// A raw 8-bit name (a server that doesn't encode) still names that folder in commands, never the Inbox.
    #[test]
    fn raw_names_are_sent_as_they_came() {
        let m = mailbox(&utf7::decode("Räkningar")).unwrap();
        assert_ne!(m, Mailbox::Inbox);
        assert_eq!(mailbox_path(&m), utf7::decode("Räkningar"));
        assert_eq!(utf7::display(&mailbox_path(&m)), "Räkningar");
    }

    /// A name that can't be sent is an error, so a move or copy never lands in the Inbox instead.
    #[test]
    fn a_name_that_cannot_be_sent_is_not_the_inbox() {
        // a NUL kept as the server sent it is the one thing a command can't carry
        assert!(matches!(mailbox("Bad\u{E000}\0name"), Err(ImapError::Refused(m)) if m.contains("\"Badname\"")));
        assert_eq!(mailbox("INBOX").unwrap(), Mailbox::Inbox);
    }

    /// A UID 0 kept from a damaged row is an error, not a crash.
    #[test]
    fn uid_zero_is_an_error() {
        assert!(matches!(uid_set(&[0]), Err(ImapError::Refused(_))));
        assert!(matches!(uid_set(&[4, 0, 7]), Err(ImapError::Refused(_))));
        assert!(matches!(uid_set(&[]), Err(ImapError::Refused(_))));
        assert_eq!(uid_set(&[4, 7]).unwrap(), SequenceSet::try_from("4,7").unwrap());
    }

    /// The folder list as servers with their own habits send it: a path from the root ("/Archive" with "/") keeps its
    /// leading delimiter for commands and shows as "Archive"; XLIST in the capabilities isn't SPECIAL-USE (only the
    /// names count then); a shared namespace whose prefix has non-ASCII letters is matched decoded; a name written
    /// oddly by another program is sent back exactly as it came.
    #[tokio::test]
    async fn folder_lists_with_quirks() {
        let port = scripted(vec![
            ("LOGIN", vec!["{tag} OK in"]),
            ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1 NAMESPACE XLIST", "{tag} OK done"]),
            ("NAMESPACE", vec![r#"* NAMESPACE (("" "/")) NIL (("Gemensamma &AOQ-renden/" "/"))"#, "{tag} OK"]),
            (
                "LIST \"\" *",
                vec![
                    r#"* LIST (\HasNoChildren) "/" INBOX"#,
                    r#"* LIST (\HasNoChildren \Sent) "/" "/Archive""#,
                    r#"* LIST (\HasNoChildren \Trash) "/" Papierkorb"#,
                    r#"* LIST (\HasNoChildren) "/" "Gemensamma &AOQ-renden/Support""#,
                    r#"* LIST (\HasNoChildren) "/" "Foo&bar""#,
                    "{tag} OK",
                ],
            ),
            ("SELECT /Archive", vec!["* 1 EXISTS", "* OK [UIDVALIDITY 5] ok", "{tag} OK done"]),
            ("STATUS Foo&bar (MESSAGES UNSEEN)", vec!["* STATUS Foo&bar (MESSAGES 2 UNSEEN 1)", "{tag} OK"]),
        ])
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        let list = s.list().await.unwrap();
        let get = |p: &str| list.iter().find(|f| f.path == p).unwrap_or_else(|| panic!("{p} in {list:?}"));
        let archive = get("/Archive");
        assert_eq!(archive.name, "Archive");
        // no SPECIAL-USE: the \Sent attribute in a plain LIST of an XLIST server isn't trusted, the name is
        assert_eq!(archive.flagged, None);
        assert_eq!(get("Papierkorb").special_use, Some("\\Trash"));
        assert_eq!(get("Gemensamma ärenden/Support").namespace, Namespace::Shared);
        let odd = list.iter().find(|f| f.name == "Foo&bar").expect("the odd name");
        assert_eq!(s.select(&archive.path).await.unwrap().exists, 1);
        let counts = s.counts(std::slice::from_ref(&odd.path)).await.unwrap();
        assert_eq!(counts.get(&odd.path).map(|c| c.messages), Some(2));
    }

    /// A Courier or Cyrus style server keeps every folder under "INBOX." (Dovecot with `prefix = INBOX.`, recorded):
    /// the special folders are found under it, the prefix comes along for the folder list, and the folders' names are
    /// the last part only.
    #[tokio::test]
    async fn folders_under_an_inbox_prefix() {
        let port = scripted(vec![
            ("LOGIN", vec!["{tag} OK in"]),
            ("CAPABILITY", vec!["* CAPABILITY IMAP4rev1 NAMESPACE SPECIAL-USE", "{tag} OK done"]),
            ("NAMESPACE", vec![r#"* NAMESPACE (("INBOX." ".")) NIL NIL"#, "{tag} OK"]),
            (
                "LIST \"\" *",
                vec![
                    r#"* LIST (\HasChildren) "." INBOX"#,
                    r#"* LIST (\HasNoChildren \Drafts) "." INBOX.Drafts"#,
                    r#"* LIST (\HasNoChildren \Sent) "." INBOX.Sent"#,
                    r#"* LIST (\HasNoChildren \Trash) "." INBOX.Trash"#,
                    r#"* LIST (\HasNoChildren \Junk) "." INBOX.Junk"#,
                    r#"* LIST (\HasNoChildren \Archive) "." INBOX.Archive"#,
                    r#"* LIST (\HasChildren) "." INBOX.Customers"#,
                    r#"* LIST (\HasNoChildren) "." INBOX.Customers.Acme"#,
                    r#"* LIST (\HasNoChildren) "." "INBOX.Kunder &AOUA5AD2-""#,
                    "{tag} OK",
                ],
            ),
        ])
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        let (list, prefix) = s.list_with_prefix().await.unwrap();
        assert_eq!(prefix, "INBOX.");
        let get = |p: &str| list.iter().find(|f| f.path == p).unwrap_or_else(|| panic!("{p} in {list:?}"));
        assert_eq!(get("INBOX").special_use, Some("\\Inbox"));
        for (path, role) in [
            ("INBOX.Drafts", "\\Drafts"),
            ("INBOX.Sent", "\\Sent"),
            ("INBOX.Trash", "\\Trash"),
            ("INBOX.Junk", "\\Junk"),
            ("INBOX.Archive", "\\Archive"),
        ] {
            assert_eq!(get(path).special_use, Some(role), "{path}");
            assert_eq!(get(path).namespace, Namespace::Personal);
        }
        assert_eq!(get("INBOX.Customers.Acme").name, "Acme");
        assert_eq!(get("INBOX.Kunder åäö").name, "Kunder åäö");
        assert_eq!(get("INBOX.Kunder åäö").namespace, Namespace::Personal);
    }

    /// Dovecot 2.3's answer after 2 of 10 messages were deleted and 2 changed flags (recorded).
    #[tokio::test]
    async fn qresync_open_reports_deletions_and_flag_changes() {
        let port = scripted(script(vec![
            ("ENABLE QRESYNC", vec!["* ENABLED QRESYNC", "{tag} OK Enabled"]),
            (
                "SELECT QTest (QRESYNC (1796982001 11 1:10))",
                vec![
                    "* FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft $Work)",
                    "* OK [PERMANENTFLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft $Work \\*)] Flags permitted.",
                    "* 8 EXISTS",
                    "* 0 RECENT",
                    "* OK [UNSEEN 1] First unseen.",
                    "* OK [UIDVALIDITY 1796982001] UIDs valid",
                    "* OK [UIDNEXT 11] Predicted next UID",
                    "* OK [HIGHESTMODSEQ 16] Highest",
                    "* VANISHED (EARLIER) 2:3",
                    "* 3 FETCH (UID 5 FLAGS (\\Seen) MODSEQ (14))",
                    "* 5 FETCH (UID 7 FLAGS (\\Flagged $Work) MODSEQ (16))",
                    "{tag} OK [READ-WRITE] Select completed",
                ],
            ),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        let (sel, r) = s.select_qresync("QTest", 1796982001, 11, &(1..=10).collect::<Vec<_>>()).await.unwrap();
        assert_eq!((sel.exists, sel.uid_next, sel.highest_modseq), (8, 11, Some(16)));
        let r = r.expect("resynced");
        assert_eq!(r.vanished, vec![2, 3]);
        assert_eq!(
            r.flags,
            vec![(5, vec!["\\Seen".to_string()]), (7, vec!["\\Flagged".to_string(), "$Work".to_string()])]
        );
    }

    /// Opening a folder while another is open (no UNSELECT): what the server says of the folder left, before CLOSED,
    /// is not taken for the one opened (its deletions, flag changes and counts); nor is a plain VANISHED, which is
    /// an expunge in the folder left, from a server that doesn't send CLOSED.
    #[tokio::test]
    async fn what_came_before_closed_is_about_the_folder_left() {
        let port = scripted(script(vec![
            (
                "SELECT Other (CONDSTORE)",
                vec!["* 30 EXISTS", "* OK [UIDVALIDITY 5] ok", "* OK [HIGHESTMODSEQ 70] ok", "{tag} OK done"],
            ),
            ("ENABLE QRESYNC", vec!["* ENABLED QRESYNC", "{tag} OK Enabled"]),
            (
                "SELECT QTest (QRESYNC (1796982001 11 1:10))",
                vec![
                    "* VANISHED 4",
                    "* 2 FETCH (UID 6 FLAGS (\\Deleted) MODSEQ (71))",
                    "* 29 EXISTS",
                    "* OK [HIGHESTMODSEQ 71] old",
                    "* OK [CLOSED] Previous mailbox closed.",
                    "* 8 EXISTS",
                    "* OK [UIDVALIDITY 1796982001] UIDs valid",
                    "* OK [UIDNEXT 11] next",
                    "* OK [HIGHESTMODSEQ 16] Highest",
                    "* VANISHED (EARLIER) 2",
                    "* 3 FETCH (UID 5 FLAGS (\\Seen) MODSEQ (14))",
                    "{tag} OK [READ-WRITE] Select completed",
                ],
            ),
            (
                "SELECT Third (QRESYNC (1796982001 16 1:10))",
                vec![
                    "* VANISHED 9",
                    "* 8 EXISTS",
                    "* OK [UIDVALIDITY 1796982001] ok",
                    "* OK [HIGHESTMODSEQ 17] ok",
                    "{tag} OK done",
                ],
            ),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        s.select("Other").await.unwrap();
        let known: Vec<u32> = (1..=10).collect();
        let (sel, r) = s.select_qresync("QTest", 1796982001, 11, &known).await.unwrap();
        assert_eq!((sel.exists, sel.highest_modseq), (8, Some(16)));
        let r = r.expect("resynced");
        assert_eq!((r.vanished, r.flags), (vec![2], vec![(5, vec!["\\Seen".to_string()])]));
        let (_, r) = s.select_qresync("Third", 1796982001, 16, &known).await.unwrap();
        assert!(r.expect("resynced").vanished.is_empty());
    }

    /// A new UIDVALIDITY: the server ignores what was known, so nothing of its answer may be trusted as a delta.
    #[tokio::test]
    async fn a_new_uidvalidity_means_no_delta() {
        let port = scripted(script(vec![
            ("ENABLE QRESYNC", vec!["* ENABLED QRESYNC", "{tag} OK Enabled"]),
            (
                "SELECT QTest (QRESYNC (1796982001 11 1:10))",
                vec![
                    "* 4 EXISTS",
                    "* OK [UIDVALIDITY 1800000000] UIDs valid",
                    "* OK [UIDNEXT 5] next",
                    "* OK [HIGHESTMODSEQ 3] Highest",
                    "{tag} OK Select completed",
                ],
            ),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        let (sel, r) = s.select_qresync("QTest", 1796982001, 11, &(1..=10).collect::<Vec<_>>()).await.unwrap();
        assert_eq!(sel.uid_validity, 1800000000);
        assert!(r.is_none());
    }

    /// FETCH responses the server sends unasked during a header fetch (RFC 3501 §7) never become messages: one about a
    /// message not asked for (another client changed its flags; with QRESYNC it carries its UID) goes to the flag
    /// updates; flags of a message asked for, sent before its row, are left to the row; sent after it, they are newer.
    #[tokio::test]
    async fn unsolicited_fetches_are_not_messages() {
        let port = scripted(script(vec![(
            "UID FETCH",
            vec![
                r#"* 1 FETCH (UID 7 FLAGS () RFC822.SIZE 100 BODYSTRUCTURE ("text" "plain" ("charset" "utf-8") NIL NIL "7bit" 10 1) BODY[HEADER.FIELDS (SUBJECT)] {12}"#,
                "Subject: a",
                ")",
                r#"* 9 FETCH (UID 20 FLAGS (\Seen) MODSEQ (40))"#,
                r#"* 2 FETCH (UID 8 FLAGS (\Flagged))"#,
                r#"* 2 FETCH (UID 8 FLAGS () RFC822.SIZE 50 BODYSTRUCTURE ("text" "plain" ("charset" "utf-8") NIL NIL "7bit" 10 1) BODY[HEADER.FIELDS (SUBJECT)] {12}"#,
                "Subject: b",
                ")",
                r#"* 1 FETCH (UID 7 FLAGS (\Seen \Answered))"#,
                r#"* 10 FETCH (UID 21 RFC822.SIZE 9)"#,
                "{tag} OK done",
            ],
        )]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        let rows = s.fetch_rows(&[7, 8]).await.unwrap();
        let got: Vec<(u32, String, Vec<String>, u32)> =
            rows.iter().map(|r| (r.uid, r.subject.clone(), r.flags.clone(), r.size)).collect();
        assert_eq!(
            got,
            vec![
                (7, "a".to_string(), vec!["\\Seen".to_string(), "\\Answered".to_string()], 100),
                (8, "b".to_string(), vec![], 50)
            ]
        );
        assert_eq!(s.take_flag_updates(), vec![(20, vec!["\\Seen".to_string()])]);
        assert!(s.take_flag_updates().is_empty());
    }

    /// The kinds and sources fetched are only those of the messages asked for.
    #[tokio::test]
    async fn unsolicited_fetches_are_left_out_of_kinds_and_sources() {
        let port = scripted(script(vec![
            (
                "UID FETCH",
                vec![
                    r#"* 4 FETCH (UID 30 FLAGS (\Seen))"#,
                    r#"* 5 FETCH (UID 31 BODY[HEADER.FIELDS (FROM)] {9}"#,
                    "From: x",
                    ")",
                    r#"* 1 FETCH (UID 7 BODY[HEADER.FIELDS (FROM)] {9}"#,
                    "From: y",
                    ")",
                    "{tag} OK done",
                ],
            ),
            ("UID FETCH", vec![r#"* 5 FETCH (UID 31 BODY[] "x")"#, r#"* 1 FETCH (UID 7 BODY[] "y")"#, "{tag} OK done"]),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        let kinds = s.fetch_categories(&[7]).await.unwrap();
        assert_eq!(kinds.iter().map(|k| k.0).collect::<Vec<_>>(), vec![7]);
        let raws = s.fetch_raws(&[7]).await.unwrap();
        assert_eq!(raws.iter().map(|r| r.0).collect::<Vec<_>>(), vec![7]);
    }

    const SIGN_IN_PLAIN: [(&str, &[&str]); 2] =
        [("LOGIN", &["{tag} OK in"]), ("CAPABILITY", &["* CAPABILITY IMAP4rev1", "{tag} OK done"])];

    fn plain_script(rest: Vec<(&'static str, Vec<&'static str>)>) -> Vec<(&'static str, Vec<&'static str>)> {
        SIGN_IN_PLAIN.iter().map(|(c, a)| (*c, a.to_vec())).chain(rest).collect()
    }

    /// Without UIDPLUS, a message another client marked \Deleted (and means to keep until it expunges) is never
    /// expunged with ours: ours stay marked, and no EXPUNGE is sent (the script ends: one would find no answer).
    #[tokio::test]
    async fn without_uidplus_another_clients_deleted_mail_is_not_expunged() {
        let port = scripted(plain_script(vec![
            ("UID STORE 5", vec!["{tag} OK stored"]),
            ("UID SEARCH DELETED", vec!["* SEARCH 3 5", "{tag} OK done"]),
            ("NOOP", vec!["{tag} OK still here"]),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        assert!(!s.delete_many(&[5]).await.unwrap());
        s.run(CommandBody::Noop).await.unwrap();
    }

    /// Without UIDPLUS, when only our messages are marked \Deleted, the folder is expunged.
    #[tokio::test]
    async fn without_uidplus_only_ours_marked_means_expunge() {
        let port = scripted(plain_script(vec![
            ("UID STORE 5", vec!["{tag} OK stored"]),
            ("UID SEARCH DELETED", vec!["* SEARCH 5 6", "{tag} OK done"]),
            ("EXPUNGE", vec!["* 2 EXPUNGE", "* 1 EXPUNGE", "{tag} OK expunged"]),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        assert!(s.delete_many(&[5, 6]).await.unwrap());
    }

    /// With UIDPLUS, only our messages are expunged (UID EXPUNGE), without a search; the move fallback too.
    #[tokio::test]
    async fn with_uidplus_only_ours_are_expunged() {
        let port = scripted(script(vec![
            ("UID STORE 5", vec!["{tag} OK stored"]),
            ("UID EXPUNGE 5", vec!["* 1 EXPUNGE", "{tag} OK expunged"]),
            ("UID COPY 6 Archive", vec!["{tag} OK [COPYUID 77 6 900] copied"]),
            ("UID STORE 6", vec!["{tag} OK stored"]),
            ("UID EXPUNGE 6", vec!["* 1 EXPUNGE", "{tag} OK expunged"]),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        s.delete(5).await.unwrap();
        assert_eq!(s.move_many(&[6], "Archive").await.unwrap(), vec![(6, 900)]);
        assert_eq!(s.copied_into(), Some(77));
    }

    /// A COPYUID of 1:4294967295 made the app write out 4 billion UIDs twice (about
    /// 2 x 17 GB) from one short line. Now a COPYUID naming more UIDs than were copied is ignored.
    #[tokio::test]
    async fn a_copyuid_wider_than_the_copy_is_ignored() {
        let start = std::time::Instant::now();
        let port = scripted(script(vec![
            ("UID COPY 6:7 Archive", vec!["{tag} OK [COPYUID 77 1:4294967295 1:4294967295] copied"]),
            ("UID COPY 6:7 Archive", vec!["{tag} OK [COPYUID 77 6:7 900:901] copied"]),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        assert_eq!(s.copy_many(&[6, 7], "Archive").await.unwrap(), vec![]);
        assert_eq!(s.copy_many(&[6, 7], "Archive").await.unwrap(), vec![(6, 900), (7, 901)]);
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
    }

    /// UIDs kept from an earlier sync are acted on only while the folder keeps its UIDVALIDITY (RFC 3501 §2.3.1.1).
    #[tokio::test]
    async fn kept_uids_need_the_same_uidvalidity() {
        let port = scripted(script(vec![
            ("SELECT Box (CONDSTORE)", vec!["* 3 EXISTS", "* OK [UIDVALIDITY 1800000000] ok", "{tag} OK done"]),
            ("SELECT Box (CONDSTORE)", vec!["* 3 EXISTS", "* OK [UIDVALIDITY 1800000000] ok", "{tag} OK done"]),
            ("EXAMINE Box", vec!["* 3 EXISTS", "* OK [UIDVALIDITY 1800000000] ok", "{tag} OK [READ-ONLY] done"]),
            ("EXAMINE Box", vec!["* 3 EXISTS", "{tag} OK [UIDVALIDITY 1800000000] done"]),
            ("SELECT Box (CONDSTORE)", vec!["* 3 EXISTS", "* OK [UIDVALIDITY 1800000000] ok", "{tag} OK done"]),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        assert!(matches!(s.select_kept("Box", Some(1796982001)).await, Err(ImapError::UidsChanged(_))));
        assert_eq!(s.select_kept("Box", Some(1800000000)).await.unwrap().uid_validity, 1800000000);
        assert!(matches!(s.examine_kept("Box", Some(1796982001)).await, Err(ImapError::UidsChanged(_))));
        assert_eq!(s.examine_kept("Box", Some(1800000000)).await.unwrap().exists, 3);
        // nothing known yet: nothing to compare with
        assert!(s.select_kept("Box", None).await.is_ok());
    }

    /// A folder whose server leaves UIDVALIDITY out, or sends 0 (which the parser can't take), still opens; UIDs kept
    /// under a real UIDVALIDITY, or set aside as 0, are not trusted with it.
    #[tokio::test]
    async fn a_folder_without_uidvalidity_opens_but_proves_nothing() {
        let port = scripted(script(vec![
            ("SELECT Box (CONDSTORE)", vec!["* 3 EXISTS", "* OK [UIDNEXT 4] ok", "{tag} OK done"]),
            (
                "SELECT Box (CONDSTORE)",
                vec!["* 3 EXISTS", "* OK [UIDVALIDITY 0] ok", "* OK [UIDNEXT 4] ok", "{tag} OK done"],
            ),
            ("SELECT Box (CONDSTORE)", vec!["* 3 EXISTS", "* OK [UIDVALIDITY 0] ok", "{tag} OK [READ-WRITE] done"]),
            ("SELECT Box (CONDSTORE)", vec!["* 3 EXISTS", "* OK [UIDVALIDITY 7] ok", "{tag} OK done"]),
            (
                "UID FETCH 1:2 (UID BODY.PEEK[HEADER.FIELDS (Message-ID)])",
                vec![
                    "* 1 FETCH (UID 1 BODY[HEADER.FIELDS (MESSAGE-ID)] {21}\r\nMessage-ID: <a@b>\r\n\r\n)",
                    "* 2 FETCH (UID 2 BODY[HEADER.FIELDS (MESSAGE-ID)] {2}\r\n\r\n)",
                    "{tag} OK done",
                ],
            ),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        let sel = s.select("Box").await.unwrap();
        assert_eq!((sel.exists, sel.uid_validity, sel.uid_next), (3, 0, 4));
        assert!(matches!(s.select_kept("Box", Some(1800000000)).await, Err(ImapError::UidsChanged(_))));
        assert!(s.select_kept("Box", None).await.is_ok());
        // set aside as 0: never the same again, whatever the folder says now
        assert!(matches!(s.select_kept("Box", Some(0)).await, Err(ImapError::UidsChanged(_))));
        assert_eq!(s.fetch_message_ids(&[1, 2]).await.unwrap(), vec![(1, Some("<a@b>".to_string())), (2, None)]);
    }

    /// A server without QRESYNC (or one refusing ENABLE) gets a plain CONDSTORE open.
    #[tokio::test]
    async fn refused_enable_falls_back_to_condstore() {
        let port = scripted(script(vec![
            ("ENABLE QRESYNC", vec!["{tag} NO not now"]),
            (
                "SELECT QTest (CONDSTORE)",
                vec!["* 8 EXISTS", "* OK [UIDVALIDITY 1796982001] ok", "* OK [HIGHESTMODSEQ 16] ok", "{tag} OK done"],
            ),
        ]))
        .await;
        let mut s = Session::open(&server(port)).await.unwrap();
        let (sel, r) = s.select_qresync("QTest", 1796982001, 11, &[1, 2]).await.unwrap();
        assert_eq!(sel.highest_modseq, Some(16));
        assert!(r.is_none());
    }

    /// Answers that can't be read cost only what is in them: the messages are asked for again without their
    /// structure. A server that sends nothing but such answers is still given up on.
    #[tokio::test]
    async fn unreadable_structures_are_asked_for_again_without() {
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let row = |n: u32, more: &str| {
            leak(format!("* {n} FETCH (UID {n} FLAGS () RFC822.SIZE 9{more} BODY[HEADER.FIELDS (DATE)] \"\")"))
        };
        let mut first: Vec<&'static str> = (1..=150).map(|n| row(n, " BODYSTRUCTURE (((oops")).collect();
        first.push(row(151, ""));
        first.push("{tag} OK done");
        let mut again: Vec<&'static str> = (1..=150).map(|n| row(n, "")).collect();
        again.push("{tag} OK done");
        let port = scripted(script(vec![("UID FETCH 1:151", first), ("UID FETCH 1:150", again)])).await;
        let mut s = Session::open(&server(port)).await.unwrap();
        let mut uids: Vec<u32> =
            s.fetch_rows(&(1..=151).collect::<Vec<_>>()).await.unwrap().iter().map(|r| r.uid).collect();
        uids.sort_unstable();
        assert_eq!(uids, (1..=151).collect::<Vec<_>>());

        let mut endless = vec!["* 1 FETCH (((oops"; 1000];
        endless.push("{tag} OK done");
        let port = scripted(script(vec![("UID FETCH", endless)])).await;
        let mut s = Session::open(&server(port)).await.unwrap();
        assert!(matches!(s.fetch_rows(&[1, 2]).await, Err(ImapError::Lost(_))));
    }
}
