# Brevduva feature checklist

What "the same features" means for the move to Rust and Tauri ([rust-tauri-plan.md](rust-tauri-plan.md), phase 0 step 2):
everything Brevduva 0.11.3 does, from its README, the mail service's feature list (the parts a desktop user sees) and
`src/main.ts`.

Each line says where the feature lives today, and so which phase has to carry it over:

- **page**: the React UI. It moves into Brevduva's own `ui/` unchanged (phase 0 step 4), so it needs no port, only a
  check that it still works in each webview.
- **service**: the Node mail service. Phase 2 rewrites it in the Rust core, on SQLite; until then (release A) the
  service runs as it is.
- **shell**: Electron's main process. Phase 1 rewrites it in Rust (the spike already has much of it).

The last column started as what the webview spike ([webview-spike.md](webview-spike.md)) showed working on macOS, and is
now what has been checked for 0.12 (release A's exit criteria, [rust-tauri-plan.md](rust-tauri-plan.md)): ✅ seen working
in the Tauri app, ☑️ the mail service's own suite (NCMail's API tests, 719 of them, against Dovecot, Mailpit and Radicale:
all pass, on 10 December 2026; the service runs unchanged in 0.12, and the page is 0.11's code, checked in each webview
by the spike's and the review's checks), ➖ the page loads it but nobody has tried it, ⏳ not tried yet.

## Mail

| Feature | Lives in | Spike |
| --- | --- | --- |
| IMAP accounts, sync and IDLE, the window of synced months, older mail on request | service | ☑️; ✅ with a real account (a copy of a real data folder synced its new mail in 0.12) |
| Sending over SMTP, undo send, send later (scheduled on the server) | service | ☑️ |
| Message list: virtual scrolling, sorting, filters (all, unread, starred, attachments) | page | ✅ 50,000 messages |
| Selecting: Cmd/Ctrl-click, Shift-click, Shift+arrows, select all, bulk actions | page + service | ➖ |
| Conversations by reply headers, and by subject under the stated rules | service | ☑️ |
| Search with operators, server search of older mail, search in bodies | service | ☑️ |
| Reader: sanitised HTML, remote images blocked, "Show original" in dark themes | page + service | ✅ 478 KB newsletter |
| Phishing cues, link checks, images from trusted senders | service + page | ✅ cues shown on the seeded newsletter |
| Read receipts: asking for one, answering one | service + page | ☑️ |
| Folders: create, rename, delete, empty Trash, mark all read | service | ☑️ |
| Shared folders and public folders (IMAP ACL), sharing your own | service | ☑️ |
| Labels (IMAP keywords), saved searches, All inboxes | service + page | ☑️ |
| Snooze | service | ☑️ |
| Filters and out-of-office (Sieve over ManageSieve) | service | ☑️ |
| Unsubscribe (RFC 8058 one-click, or mail), reply to list, forward as attachment | service | ☑️ |
| View source, print, download .eml, attachment previews | page + service | ☑️; ✅ print on macOS (in a window of its own: WKWebView ignores `print()`); ➖ print on Windows and Linux (the page prints itself) |
| Right-click menus on messages, folders, labels, senders, attachments, recipients | page | ➖ (WebKit's own menu on text: finding 9) |
| Offline: last 30 days readable, changes queued and sent later | service | ☑️ |

## Writing

| Feature | Lives in | Spike |
| --- | --- | --- |
| Composer: rich text (TipTap), typing, paste | page | ✅ typing, 140 KB paste |
| Composer and Settings in windows of their own, always (handoff through localStorage and BroadcastChannel) | page + shell | ✅ macOS, Linux and Windows (`checks/own-windows.js`) |
| Movable, resizable composer and editors | page | ➖ |
| Drafts saved while writing, discard and discard changes | service + page | ☑️ |
| Attachments: picker, drag and drop, upload with progress | page + service + shell | ✅ drop and upload; ☑️ upload; picker ➖ |
| Pictures in the text and in signatures (inline `cid:` parts) | page + service | ☑️ |
| Signatures: rich and HTML, per sender address | service + page | ☑️ |
| Sender addresses, Reply-To, choosing From | service + page | ☑️ |
| Templates | service + page | ☑️ |
| Forgotten-attachment warning, read-receipt request | page + service | ☑️ |
| Recipient suggestions (from mail, address books, groups, Nextcloud Teams) | service + page | ☑️ |
| Spelling as you type, with suggestions | shell (webview) | ✅ underlines and suggestions (Linux: `run.sh context-menu`; Windows by hand) |
| Input methods (Japanese, Chinese, dead keys) | webview | ✅ checked by hand (macOS) |

## Signing and encryption

| Feature | Lives in | Spike |
| --- | --- | --- |
| OpenPGP and S/MIME keys: import, sign, encrypt, decrypt, verify | service | ☑️ |
| People's certificates from the system store (Keychain, Windows store, NSS) | shell (cert store) + service | ✅ macOS, Windows (VM), Linux with and without `certutil` (`run.sh certstore`); ☑️ trust |
| "Trust this certificate", encrypted drafts, Bcc copies encrypted one by one | service | ☑️ |

## Calendar

| Feature | Lives in | Spike |
| --- | --- | --- |
| Day, week, month and agenda views | page | ✅ 2,703 events |
| CalDAV accounts (Nextcloud and others), the cached copy, offline changes | service | ✅ cache read; ✅ sync with Nextcloud 33 |
| Creating and editing events, repeating events | page + service | ✅ creating; ☑️ |
| New events in your time zone (TZID and VTIMEZONE), a time zone chosen per event | page + core | ⏳ new in 1.1.2: the Rust core's tests only (a weekly 09:00 stays 09:00 across both DST changes) |
| Reminders: chosen per event (one VALARM), a default for new events, others' alarms kept | page + core | ⏳ new in 1.1.2: the Rust core's tests only |
| People invited to an event (ATTENDEE, ORGANIZER) and told: by a server with scheduling (RFC 6638: Nextcloud, Fastmail, iCloud), else by mail from your account (iTIP REQUEST and CANCEL) | page + core | ⏳ 1.0.0's Rust core dropped the list (nobody was invited); written again in 1.1.2, the core's tests only, not yet tried against Nextcloud or Radicale |
| Invitations from mail into a calendar (iCalendar, vCalendar, winmail.dat), answers carried back | service | ☑️ |
| Online meetings: Join meeting, Teams and Google Meet details | page + service | ☑️ |

## Contacts

| Feature | Lives in | Spike |
| --- | --- | --- |
| CardDAV address books, search, view, create, edit, delete | service + page | ☑️ |
| Groups (CATEGORIES and group cards), Nextcloud Teams | service + page | ☑️ |

## Nextcloud

| Feature | Lives in | Spike |
| --- | --- | --- |
| Connect with Login Flow v2 (app password), reconnect | service + shell (opens the browser) | ☑️ |
| From Nextcloud (attach files), Save to Nextcloud | service + page | ☑️ |
| Talk links into Hubbub or the Nextcloud Talk app | shell (`talk.ts`) | ➖ the spike opens the browser |

## Desktop

| Feature | Lives in | Spike |
| --- | --- | --- |
| Native window: inset title bar, traffic lights, window position and size remembered | shell | ✅ title bar, traffic lights level with the header; ✅ position and size restored |
| macOS, GNOME and KDE themes, system accent colour, light and dark | page + shell | ✅ every theme light and dark on macOS (`checks/review.js`); ✅ GNOME and KDE on Linux (`run.sh themes`) |
| Translucent sidebar (vibrancy) in the macOS theme | shell | ✅ |
| Menus: application menu, Settings (Cmd/Ctrl+,), View > Mail/Calendar/Contacts (Cmd/Ctrl+1/2/3), File > New Message | shell | ✅ menus reach the page; ✅ Cmd/Ctrl+N and the menu bar's Alt on Windows |
| Close to hide on macOS, single instance | shell | ✅ close to hide; ✅ single instance (a second start hands its mailto: link over: `run.sh default-mail`) |
| Dock badge (Windows taskbar overlay) | shell | ✅ |
| Menu bar or tray icon: unread count, next meeting, its menu, show or hide | shell | ✅ (finding 10) |
| Notifications for new mail that open the message, withdrawn once read | shell | ✅ click opens and withdrawn when read, on all three |
| `mailto:` links, and making Brevduva the default mail app | shell | ✅ links; ✅ default app: macOS, Windows (Settings), Linux under GNOME and KDE (`run.sh default-mail`) |
| Downloads with a native save dialog | shell | ✅ |
| Updates: check, download, verify, install on quit, the notice in the window | shell | ✅ 0.11 → 0.12.0 → 0.12.1 on all three (releasing-tauri.md) |
| Keychain key (the stored secrets' key in the system keychain) | shell | ✅ moved from Electron's storage to Brevduva's own entry on all three (`keystore.rs`) |
| Data folder, logs, Help > Show Data Folder and Open Logs Folder | shell | ✅ the same folder as 0.11; ✅ logs written; menu items ➖ |
| Splash screen while starting | shell | ✅ |
| Private by design: service on loopback with a token, PostgreSQL on a socket | shell + service | ✅ token and proxy; PostgreSQL goes in phase 2 |

## Platforms

| | macOS | Windows | Linux |
| --- | --- | --- | --- |
| Webview | WKWebView ✅ | WebView2 ✅ (ARM64 VM, finding 18) | WebKitGTK ✅ (in Docker, finding 17) |
| Packages | DMG, zip | installer | AppImage, deb |
