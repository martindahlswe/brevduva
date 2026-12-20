//! The person's preferences (NCMail's `/api/prefs`), the add-account form's server list and lookup
//! (`/api/mail-presets`), the desktop app's Nextcloud address (`/api/desktop/nextcloud`), the unread count for its
//! dock badge (`/api/desktop/unread`) and its system-wide New Message shortcut (`/api/desktop/quick-compose`).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::store::rusqlite::{self, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::mail::discover::{Discovery, discover};
use crate::{Core, Error, Issue, Refusal, blocking, store};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Prefs {
    /// Notifications about new mail.
    pub notify_new_mail: bool,
    /// Read-receipt requests: offered ("ask") or never answered ("never").
    pub read_receipts: String,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrefsPatch {
    pub notify_new_mail: Option<bool>,
    pub read_receipts: Option<String>,
}

/// The add-account form's starting point. On the desktop there's no administrator's list: any server may be used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailPresets {
    pub allow_custom: bool,
    pub servers: Vec<serde_json::Value>,
    pub suggested: Option<String>,
    pub user: PresetUser,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PresetUser {
    pub uid: String,
    pub email: String,
    pub name: String,
}

/// The servers found for an address's domain (`found` is `None` when nothing was).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Lookup {
    pub domain: String,
    pub found: Option<Discovery>,
}

/// The unread count of `/api/desktop/unread`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unread {
    pub unread: u64,
}

/// The Nextcloud address, and the name it gave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Nextcloud {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

const LOOKUPS: usize = 20;
const LOOKUP_WINDOW: Duration = Duration::from_secs(10 * 60);
const KEEP_FOUND: Duration = Duration::from_secs(60 * 60);

/// Lookups started from the add-account form: a few at a time, and each domain's answer kept for an hour.
#[derive(Default)]
pub(crate) struct Lookups {
    recent: Vec<Instant>,
    found: HashMap<String, (Instant, Option<Discovery>)>,
}

pub(crate) const NEXTCLOUD_URL: &str = "nextcloud_url";
const QUICK_ON: &str = "quick_compose_enabled";
const QUICK_KEYS: &str = "quick_compose_shortcut";

/// The system-wide New Message shortcut's keys unless changed: Ctrl+Alt+N (⌃⌥N on a Mac).
pub const QUICK_COMPOSE_DEFAULT: &str = "Ctrl+Alt+KeyN";

/// The desktop app's system-wide shortcut that opens a new message (`/api/desktop/quick-compose`). The desktop app
/// registers it with the system; `shortcut` is in the form [`quick_combination`] gives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickCompose {
    pub enabled: bool,
    pub shortcut: String,
}

/// Keys a system-wide shortcut can end in, by their place on the keyboard (the browser's `KeyboardEvent.code`, which
/// the shortcut plugin also reads): letters and digits are `KeyA`…`KeyZ` and `Digit0`…`Digit9`.
pub const QUICK_NAMED_KEYS: &[&str] = &[
    "Backquote",
    "Backslash",
    "BracketLeft",
    "BracketRight",
    "Comma",
    "Equal",
    "Minus",
    "Period",
    "Quote",
    "Semicolon",
    "Slash",
    "Space",
    "Enter",
    "Backspace",
    "Tab",
    "Delete",
    "End",
    "Home",
    "Insert",
    "PageDown",
    "PageUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "ArrowUp",
    "Escape",
    "NumpadAdd",
    "NumpadDecimal",
    "NumpadDivide",
    "NumpadEnter",
    "NumpadEqual",
    "NumpadMultiply",
    "NumpadSubtract",
];

/// A system-wide shortcut in its one written form, or None when it isn't one: modifiers in the order Ctrl, Alt, Shift,
/// Super (⌘ on a Mac, the Windows key on Windows), then the key's `code`, joined by "+": "Ctrl+Alt+KeyN",
/// "Alt+Shift+Digit1", "Super+F5". At least one of Ctrl, Alt and Super, so typing alone never sets it off (Shift alone
/// is not enough); each modifier once.
pub fn quick_combination(s: &str) -> Option<String> {
    const MODS: [&str; 4] = ["Ctrl", "Alt", "Shift", "Super"];
    let mut parts: Vec<&str> = s.trim().split('+').map(str::trim).collect();
    let key = parts.pop()?;
    let mut has = [false; 4];
    for p in parts {
        let m = match p.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => 0,
            "alt" | "option" => 1,
            "shift" => 2,
            "super" | "cmd" | "command" | "meta" => 3,
            _ => return None,
        };
        if std::mem::replace(&mut has[m], true) {
            return None;
        }
    }
    if !(has[0] || has[1] || has[3]) {
        return None;
    }
    let one = |prefix: &str, ok: &dyn Fn(char) -> bool| {
        key.strip_prefix(prefix).filter(|r| r.chars().count() == 1 && r.chars().all(ok)).is_some()
    };
    let numbered = |prefix: &str, most: u32| {
        key.strip_prefix(prefix)
            .and_then(|n| if n.starts_with('0') { None } else { n.parse::<u32>().ok() })
            .is_some_and(|n| (1..=most).contains(&n))
    };
    let known = one("Key", &|c| c.is_ascii_uppercase())
        || one("Digit", &|c| c.is_ascii_digit())
        || one("Numpad", &|c| c.is_ascii_digit())
        || numbered("F", 24)
        || QUICK_NAMED_KEYS.contains(&key);
    if !known {
        return None;
    }
    let mut out: Vec<&str> = MODS.iter().zip(has).filter(|(_, h)| *h).map(|(m, _)| *m).collect();
    out.push(key);
    Some(out.join("+"))
}

impl Core {
    pub async fn prefs(&self) -> Result<Prefs, Error> {
        let store = self.store.clone();
        let row = blocking(move || {
            store.with(|c| {
                c.query_row("select notify_new_mail, read_receipts from prefs where id = 1", [], |r| {
                    Ok((r.get::<_, bool>(0)?, r.get::<_, String>(1)?))
                })
                .optional()
            })
        })
        .await?
        .map_err(store::StoreError::from)?;
        Ok(prefs(row))
    }

    /// Changes only what is sent.
    pub async fn set_prefs(&self, p: PrefsPatch) -> Result<Prefs, Error> {
        if p.read_receipts.as_deref().is_some_and(|r| r != "ask" && r != "never") {
            return Err(Error::Invalid(vec![Issue {
                path: vec!["readReceipts".into()],
                message: "Invalid enum value. Expected 'ask' | 'never'".into(),
            }]));
        }
        let store = self.store.clone();
        let row = blocking(move || {
            store.with(|c| {
                c.query_row(
                    "insert into prefs (id, notify_new_mail, read_receipts) values (1, coalesce(?1, 1), coalesce(?2, 'ask'))
                     on conflict (id) do update set notify_new_mail = coalesce(?1, notify_new_mail), read_receipts = coalesce(?2, read_receipts)
                     returning notify_new_mail, read_receipts",
                    rusqlite::params![p.notify_new_mail, p.read_receipts],
                    |r| Ok((r.get::<_, bool>(0)?, r.get::<_, String>(1)?)),
                )
            })
        })
        .await?
        .map_err(store::StoreError::from)?;
        // (step 3: turning notifications off also drops the ones not yet shown)
        Ok(prefs(Some(row)))
    }

    pub fn mail_presets(&self) -> MailPresets {
        MailPresets {
            allow_custom: true,
            servers: Vec::new(),
            suggested: None,
            user: PresetUser { uid: String::new(), email: String::new(), name: String::new() },
        }
    }

    /// The servers for `email`, from its domain's autoconfig file, Thunderbird's list, its DNS records, its autodiscover
    /// file or, failing those, mail servers that answer at the usual names (discover.rs).
    pub async fn lookup_servers(&self, email: &str) -> Result<Lookup, Error> {
        let email = email.trim().to_lowercase();
        let domain = match email.rsplit_once('@') {
            Some((_, d)) if !d.is_empty() => d.to_string(),
            _ => return Err(Error::Refused(Refusal::BadInput, "Enter your email address first.".into())),
        };
        {
            let mut l = self.lookups.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((at, found)) = l.found.get(&domain)
                && at.elapsed() < KEEP_FOUND
            {
                return Ok(Lookup { domain, found: found.clone() });
            }
            l.recent.retain(|t| t.elapsed() < LOOKUP_WINDOW);
            if l.recent.len() >= LOOKUPS {
                return Err(Error::Refused(
                    Refusal::TooMany,
                    "Too many lookups. Try again in a few minutes, or enter the servers yourself.".into(),
                ));
            }
            l.recent.push(Instant::now());
        }
        let found = discover(&domain, Some(&email), true)
            .await
            .map_err(|e| Error::Refused(Refusal::BadInput, e.to_string()))?;
        let mut l = self.lookups.lock().unwrap_or_else(|p| p.into_inner());
        if l.found.len() > 5000 {
            l.found.retain(|_, (at, _)| at.elapsed() < KEEP_FOUND);
        }
        l.found.insert(domain.clone(), (Instant::now(), found.clone()));
        Ok(Lookup { domain, found })
    }

    /// Unread mail in the inboxes of the person's own accounts, for the dock badge, the taskbar overlay and the tray
    /// (NCMail's `/api/desktop/unread`): the folders' unseen counts, as the server last reported them. Shared and
    /// public folders don't count. With the split inbox on, only Important mail counts (screener.rs), from the mirror.
    pub async fn desktop_unread(&self) -> Result<Unread, Error> {
        let n = self
            .read(|c| {
                let inboxes = "(upper(f.path) = 'INBOX' or f.special_use = '\\Inbox') and f.namespace = 'personal'";
                if crate::screener::split_on(c)? {
                    // the split inbox: only Important mail
                    let important = crate::screener::tab_sql("m", crate::screener::Tab::Important);
                    return c.query_row(
                        &format!("select count(*) from messages m join folders f on f.id = m.folder_id where {inboxes} and not m.seen and {important}"),
                        [],
                        |r| r.get::<_, i64>(0),
                    );
                }
                c.query_row(&format!("select coalesce(sum(unseen), 0) from folders f where {inboxes}"), [], |r| r.get::<_, i64>(0))
            })
            .await?;
        Ok(Unread { unread: n.max(0) as u64 })
    }

    /// The Nextcloud address the user entered ("" when none).
    pub async fn nextcloud(&self) -> Result<Nextcloud, Error> {
        let url = self.setting(NEXTCLOUD_URL).await?.unwrap_or_default();
        Ok(Nextcloud { url: url.trim_end_matches('/').to_string(), name: None })
    }

    /// Checks the address answers like a Nextcloud and keeps it.
    pub async fn set_nextcloud(&self, input: &str) -> Result<Nextcloud, Error> {
        if input.is_empty() || input.encode_utf16().count() > 500 {
            return Err(Error::Invalid(vec![Issue { path: vec!["url".into()], message: "Invalid url".into() }]));
        }
        let bad = |e: crate::nextcloud::BadAddress| Error::Refused(Refusal::BadInput, e.0);
        let url = crate::nextcloud::address(input).map_err(bad)?;
        let name = crate::nextcloud::probe(&url).await.map_err(bad)?;
        // a connection made to another Nextcloud doesn't carry over: forget it (and take its app password back), along
        // with sign-ins still waiting and calendars still being connected. After the new address is kept, so nothing
        // started for the old one can be saved in between.
        let changed = url != self.nextcloud().await?.url;
        self.set_setting(NEXTCLOUD_URL, Some(&url)).await?;
        if changed {
            self.nextcloud_disconnect_main().await?;
        }
        Ok(Nextcloud { url, name: Some(name) })
    }

    /// `GET /api/desktop/quick-compose`: whether the system-wide New Message shortcut is on (it is unless turned off),
    /// and its keys. Keys kept by an older version that are no longer understood count as the default.
    pub async fn quick_compose(&self) -> Result<QuickCompose, Error> {
        let enabled = self.setting(QUICK_ON).await?.as_deref() != Some("false");
        let shortcut = self
            .setting(QUICK_KEYS)
            .await?
            .and_then(|s| quick_combination(&s))
            .unwrap_or_else(|| QUICK_COMPOSE_DEFAULT.into());
        Ok(QuickCompose { enabled, shortcut })
    }

    /// `PATCH /api/desktop/quick-compose` `{ enabled?, shortcut? }`: changes only what is sent; `shortcut: null` puts
    /// the default back.
    pub async fn set_quick_compose(&self, input: serde_json::Value) -> Result<QuickCompose, Error> {
        let mut i = crate::compose::In::new(&input);
        let enabled = i.bool("enabled");
        let reset = i.get("shortcut").is_some_and(serde_json::Value::is_null);
        let shortcut = if reset { None } else { i.string("shortcut") };
        let shortcut = match shortcut {
            Some(s) => match quick_combination(&s) {
                Some(c) => Some(c),
                None => {
                    i.issue(&["shortcut"], "Not a shortcut: use Ctrl, Alt, ⌘ or the Windows key, with one other key");
                    None
                }
            },
            None => None,
        };
        i.done()?;
        if let Some(e) = enabled {
            self.set_setting(QUICK_ON, Some(if e { "true" } else { "false" })).await?;
        }
        if reset {
            self.set_setting(QUICK_KEYS, None).await?;
        } else if let Some(s) = shortcut {
            self.set_setting(QUICK_KEYS, (s != QUICK_COMPOSE_DEFAULT).then_some(s.as_str())).await?;
        }
        self.quick_compose().await
    }

    /// Forgets the Nextcloud address and the connection to it. When other Nextclouds are connected, the first of them
    /// becomes the main one (its address the one here).
    pub async fn forget_nextcloud(&self) -> Result<(), Error> {
        self.nextcloud_disconnect(None).await?;
        let conns = self.nc_conns().await?;
        if conns.iter().any(|c| c.main) {
            return Ok(());
        }
        match conns.first() {
            Some(c) => self.set_setting(NEXTCLOUD_URL, Some(c.link.base.trim_end_matches('/'))).await,
            None => self.set_setting(NEXTCLOUD_URL, None).await,
        }
    }
}

fn prefs(row: Option<(bool, String)>) -> Prefs {
    match row {
        Some((n, r)) => Prefs { notify_new_mail: n, read_receipts: if r == "never" { r } else { "ask".into() } },
        None => Prefs { notify_new_mail: true, read_receipts: "ask".into() },
    }
}

/// The data key stays in a plain file in the data folder (the desktop app couldn't keep it in the keychain this start).
const KEY_IN_FILE: &str = "data_key_in_file";
/// The window has said so once.
const KEY_NOTICE_SEEN: &str = "data_key_notice_seen";

/// Whether the window should say that the data key stays in a file.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataKeyNotice {
    pub show: bool,
}

impl Core {
    /// Where the desktop app keeps the data key this start: in a plain file (`true`, the keychain couldn't be used) or
    /// in the keychain. In a file, the window says so once ([`Core::data_key_notice`]); once the key is in the
    /// keychain that is forgotten, so a later fall back to the file is said again.
    pub async fn set_data_key_in_file(&self, in_file: bool) -> Result<(), Error> {
        if in_file {
            self.set_setting(KEY_IN_FILE, Some("true")).await
        } else {
            self.set_setting(KEY_IN_FILE, None).await?;
            self.set_setting(KEY_NOTICE_SEEN, None).await
        }
    }

    /// Whether the window should say now that the data key stays in a file: only once.
    pub async fn data_key_notice(&self) -> Result<DataKeyNotice, Error> {
        let in_file = self.setting(KEY_IN_FILE).await?.is_some();
        let seen = self.setting(KEY_NOTICE_SEEN).await?.is_some();
        Ok(DataKeyNotice { show: in_file && !seen })
    }

    /// The window has said it.
    pub async fn data_key_notice_seen(&self) -> Result<DataKeyNotice, Error> {
        self.set_setting(KEY_NOTICE_SEEN, Some("true")).await?;
        self.data_key_notice().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn prefs_change_only_what_is_sent() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert_eq!(core.prefs().await.unwrap(), Prefs { notify_new_mail: true, read_receipts: "ask".into() });
        core.set_prefs(PrefsPatch { read_receipts: Some("never".into()), ..Default::default() }).await.unwrap();
        let p = core.set_prefs(PrefsPatch { notify_new_mail: Some(false), ..Default::default() }).await.unwrap();
        assert_eq!(p, Prefs { notify_new_mail: false, read_receipts: "never".into() });
        assert!(
            core.set_prefs(PrefsPatch { read_receipts: Some("always".into()), ..Default::default() }).await.is_err()
        );
        assert!(matches!(core.lookup_servers("no-at-sign").await, Err(Error::Refused(Refusal::BadInput, _))));
    }

    #[test]
    fn system_wide_shortcuts_are_written_one_way() {
        assert_eq!(quick_combination("Ctrl+Alt+KeyN").as_deref(), Some("Ctrl+Alt+KeyN"));
        assert_eq!(quick_combination(" alt + control + KeyN ").as_deref(), Some("Ctrl+Alt+KeyN"));
        assert_eq!(quick_combination("Shift+Cmd+Digit1").as_deref(), Some("Shift+Super+Digit1"));
        assert_eq!(quick_combination("Super+F12").as_deref(), Some("Super+F12"));
        assert_eq!(quick_combination("Ctrl+F24").as_deref(), Some("Ctrl+F24"));
        assert_eq!(quick_combination("Alt+Space").as_deref(), Some("Alt+Space"));
        assert_eq!(quick_combination("Ctrl+Numpad5").as_deref(), Some("Ctrl+Numpad5"));
        // a modifier that types (Shift) is not enough, and a key alone never
        assert_eq!(quick_combination("Shift+KeyN"), None);
        assert_eq!(quick_combination("KeyN"), None);
        // each modifier once, keys the plugin knows only
        assert_eq!(quick_combination("Ctrl+Ctrl+KeyN"), None);
        assert_eq!(quick_combination("Ctrl+Alt"), None);
        assert_eq!(quick_combination("Ctrl+Alt+N"), None);
        assert_eq!(quick_combination("Ctrl+Alt+Keyn"), None);
        assert_eq!(quick_combination("Ctrl+F25"), None);
        assert_eq!(quick_combination("Ctrl+F0"), None);
        assert_eq!(quick_combination("Ctrl+F05"), None);
        assert_eq!(quick_combination("Hyper+KeyN"), None);
        assert_eq!(quick_combination("Ctrl+AudioVolumeUp"), None);
        assert_eq!(quick_combination(""), None);
    }

    #[tokio::test]
    async fn the_quick_compose_shortcut_is_on_with_ctrl_alt_n_until_changed() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let default = QuickCompose { enabled: true, shortcut: QUICK_COMPOSE_DEFAULT.into() };
        assert_eq!(core.quick_compose().await.unwrap(), default);
        let q = core.set_quick_compose(serde_json::json!({ "shortcut": "Alt+Shift+Ctrl+KeyM" })).await.unwrap();
        assert_eq!(q, QuickCompose { enabled: true, shortcut: "Ctrl+Alt+Shift+KeyM".into() });
        let q = core.set_quick_compose(serde_json::json!({ "enabled": false })).await.unwrap();
        assert_eq!(q, QuickCompose { enabled: false, shortcut: "Ctrl+Alt+Shift+KeyM".into() });
        assert!(matches!(
            core.set_quick_compose(serde_json::json!({ "shortcut": "KeyM" })).await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            core.set_quick_compose(serde_json::json!({ "enabled": "yes" })).await,
            Err(Error::Invalid(_))
        ));
        assert_eq!(core.quick_compose().await.unwrap().shortcut, "Ctrl+Alt+Shift+KeyM");
        let q = core.set_quick_compose(serde_json::json!({ "enabled": true, "shortcut": null })).await.unwrap();
        assert_eq!(q, default);
        // something kept that isn't a shortcut counts as the default
        core.set_setting(QUICK_KEYS, Some("nonsense")).await.unwrap();
        assert_eq!(core.quick_compose().await.unwrap(), default);
    }

    #[tokio::test]
    async fn the_badge_counts_unread_mail_in_own_inboxes_only() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert_eq!(core.desktop_unread().await.unwrap(), Unread { unread: 0 });
        core.read(|c| {
            c.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values
                   ('a', 'A', 'a@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 0),
                   ('b', 'B', 'b@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 0);
                 insert into folders (account_id, path, name, special_use, unseen, namespace) values
                   ('a', 'INBOX', 'Inbox', '\\Inbox', 3, 'personal'),
                   ('a', 'Archive', 'Archive', '\\Archive', 40, 'personal'),
                   ('a', 'Lists', 'Lists', null, 7, 'personal'),
                   ('b', 'INBOX', 'Inbox', null, 2, 'personal'),
                   ('b', 'shared/team/INBOX', 'Team', '\\Inbox', 9, 'other');",
            )
        })
        .await
        .unwrap();
        assert_eq!(core.desktop_unread().await.unwrap(), Unread { unread: 5 });
    }

    #[tokio::test]
    async fn with_the_split_inbox_the_badge_counts_important_mail_only() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.read(|c| {
            c.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values ('a', 'A', 'a@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 0);
                 insert into folders (id, account_id, path, name, special_use, unseen, namespace) values (1, 'a', 'INBOX', 'Inbox', '\\Inbox', 5, 'personal');
                 insert into contacts (account_id, email, to_count) values ('a', 'bo@y.test', 1);
                 insert into messages (folder_id, uid, from_addr, date, seen, category) values
                   (1, 1, 'bo@y.test', 0, 0, 'people'), (1, 2, 'new@y.test', 0, 0, 'people'), (1, 3, 'news@y.test', 0, 0, 'newsletter'),
                   (1, 4, 'eva@y.test', 0, 0, null), (1, 5, 'bo@y.test', 0, 1, 'people');",
            )
        })
        .await
        .unwrap();
        assert_eq!(core.desktop_unread().await.unwrap(), Unread { unread: 5 });
        core.set_split_inbox(serde_json::json!({ "splitInbox": true })).await.unwrap();
        // Bo (known) and Eva (mirrored before kinds were kept); not the Screener's or the newsletter
        assert_eq!(core.desktop_unread().await.unwrap(), Unread { unread: 2 });
    }

    /// The window says once that the data key stays in a file; once the key is in the keychain that is forgotten, so
    /// falling back to the file later is said again.
    #[tokio::test]
    async fn the_key_in_a_file_is_said_once() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert!(!core.data_key_notice().await.unwrap().show);
        core.set_data_key_in_file(true).await.unwrap();
        assert!(core.data_key_notice().await.unwrap().show);
        assert!(!core.data_key_notice_seen().await.unwrap().show);
        core.set_data_key_in_file(true).await.unwrap();
        assert!(!core.data_key_notice().await.unwrap().show, "said once only");
        core.set_data_key_in_file(false).await.unwrap();
        assert!(!core.data_key_notice().await.unwrap().show);
        core.set_data_key_in_file(true).await.unwrap();
        assert!(core.data_key_notice().await.unwrap().show, "a new fall back is said again");
    }
}
