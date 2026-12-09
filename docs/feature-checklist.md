# Brevduva feature checklist

What "the same features" means for the move to Rust and Tauri ([rust-tauri-plan.md](rust-tauri-plan.md), phase 0 step 2):
everything Brevduva 0.11.3 does, from its README, NCMail's [features.md](../ncmail/docs/features.md) (the parts a
desktop user sees; the "From Nextcloud" section is NCMail inside Nextcloud and not Brevduva's) and `src/main.ts`.

Each line says where the feature lives today, and so which phase has to carry it over:

- **page**: the React UI. It moves into Brevduva's own `ui/` unchanged (phase 0 step 4), so it needs no port, only a
  check that it still works in each webview.
- **service**: NCMail's Node service. Phase 2 rewrites it in the Rust core, on SQLite; until then (release A) the
  service runs as it is.
- **shell**: Electron's main process. Phase 1 rewrites it in Rust (the spike already has much of it).

The last column is what the webview spike ([webview-spike.md](webview-spike.md)) has shown working on macOS: ✅ seen
working, ➖ the page loads it but nobody has tried it, ⏳ not tried yet.

## Mail

| Feature | Lives in | Spike |
| --- | --- | --- |
| IMAP accounts, sync and IDLE, the window of synced months, older mail on request | service | ⏳ (needs a real account) |
| Sending over SMTP, undo send, send later (scheduled on the server) | service | ⏳ |
| Message list: virtual scrolling, sorting, filters (all, unread, starred, attachments) | page | ✅ 50,000 messages |
| Selecting: Cmd/Ctrl-click, Shift-click, Shift+arrows, select all, bulk actions | page + service | ➖ |
| Conversations by reply headers, and by subject under the stated rules | service | ⏳ |
| Search with operators, server search of older mail, search in bodies | service | ⏳ |
| Reader: sanitised HTML, remote images blocked, "Show original" in dark themes | page + service | ✅ 478 KB newsletter |
| Phishing cues, link checks, images from trusted senders | service + page | ✅ cues shown on the seeded newsletter |
| Read receipts: asking for one, answering one | service + page | ⏳ |
| Folders: create, rename, delete, empty Trash, mark all read | service | ⏳ |
| Shared folders and public folders (IMAP ACL), sharing your own | service | ⏳ |
| Labels (IMAP keywords), saved searches, All inboxes | service + page | ⏳ |
| Snooze | service | ⏳ |
| Filters and out-of-office (Sieve over ManageSieve) | service | ⏳ |
| Unsubscribe (RFC 8058 one-click, or mail), reply to list, forward as attachment | service | ⏳ |
| View source, print, download .eml, attachment previews | page + service | ⏳ print not tried in a webview |
| Right-click menus on messages, folders, labels, senders, attachments, recipients | page | ➖ (WebKit's own menu on text: finding 9) |
| Offline: last 30 days readable, changes queued and sent later | service | ⏳ |

## Writing

| Feature | Lives in | Spike |
| --- | --- | --- |
| Composer: rich text (TipTap), typing, paste | page | ✅ typing, 140 KB paste |
| Composer and Settings in windows of their own, always (handoff through localStorage and BroadcastChannel) | page + shell | ✅ macOS, Linux and Windows (`checks/own-windows.js`) |
| Movable, resizable composer and editors | page | ➖ |
| Drafts saved while writing, discard and discard changes | service + page | ⏳ |
| Attachments: picker, drag and drop, upload with progress | page + service + shell | ✅ drop and upload; picker ⏳ |
| Pictures in the text and in signatures (inline `cid:` parts) | page + service | ⏳ |
| Signatures: rich and HTML, per sender address | service + page | ⏳ |
| Sender addresses, Reply-To, choosing From | service + page | ⏳ |
| Templates | service + page | ⏳ |
| Forgotten-attachment warning, read-receipt request | page + service | ⏳ |
| Recipient suggestions (from mail, address books, groups, Nextcloud Teams) | service + page | ⏳ |
| Spelling as you type, with suggestions | shell (webview) | ✅ underlines; suggestions menu ⏳ |
| Input methods (Japanese, Chinese, dead keys) | webview | ✅ checked by hand (macOS) |

## Signing and encryption

| Feature | Lives in | Spike |
| --- | --- | --- |
| OpenPGP and S/MIME keys: import, sign, encrypt, decrypt, verify | service | ⏳ |
| People's certificates from the system store (Keychain, Windows store, NSS) | shell (cert store) + service | ⏳ |
| "Trust this certificate", encrypted drafts, Bcc copies encrypted one by one | service | ⏳ |

## Calendar

| Feature | Lives in | Spike |
| --- | --- | --- |
| Day, week, month and agenda views | page | ✅ 2,703 events |
| CalDAV accounts (Nextcloud and others), the cached copy, offline changes | service | ✅ cache read; sync ⏳ |
| Creating and editing events, repeating events | page + service | ⏳ |
| Invitations from mail into a calendar (iCalendar, vCalendar, winmail.dat), answers carried back | service | ⏳ |
| Online meetings: Join meeting, Teams and Google Meet details | page + service | ⏳ |

## Contacts

| Feature | Lives in | Spike |
| --- | --- | --- |
| CardDAV address books, search, view, create, edit, delete | service + page | ⏳ |
| Groups (CATEGORIES and group cards), Nextcloud Teams | service + page | ⏳ |

## Nextcloud

| Feature | Lives in | Spike |
| --- | --- | --- |
| Connect with Login Flow v2 (app password), reconnect | service + shell (opens the browser) | ⏳ |
| From Nextcloud (attach files), Save to Nextcloud | service + page | ⏳ |
| Talk links into Hubbub or the Nextcloud Talk app | shell (`talk.ts`) | ➖ the spike opens the browser |

## Desktop

| Feature | Lives in | Spike |
| --- | --- | --- |
| Native window: inset title bar, traffic lights, window position and size remembered | shell | ✅ title bar; position ⏳ |
| macOS, GNOME and KDE themes, system accent colour, light and dark | page + shell | ✅ macOS; GNOME and KDE on Linux ⏳ |
| Translucent sidebar (vibrancy) in the macOS theme | shell | ✅ |
| Menus: application menu, Settings (Cmd/Ctrl+,), View > Mail/Calendar/Contacts (Cmd/Ctrl+1/2/3), File > New Message | shell | ✅ menus reach the page; keystrokes ⏳ |
| Close to hide on macOS, single instance | shell | ✅ close to hide; single instance ⏳ |
| Dock badge (Windows taskbar overlay) | shell | ✅ |
| Menu bar or tray icon: unread count, next meeting, its menu, show or hide | shell | ✅ (finding 10) |
| Notifications for new mail that open the message, withdrawn once read | shell | ✅ click opens; withdrawal ⏳ |
| `mailto:` links, and making Brevduva the default mail app | shell | ✅ links; default app ⏳ |
| Downloads with a native save dialog | shell | ✅ |
| Updates: check, download, verify, install on quit, the notice in the window | shell | ⏳ |
| Keychain key (the stored secrets' key in the system keychain) | shell | ⏳ (the spike keeps it in a file) |
| Data folder, logs, Help > Show Data Folder and Open Logs Folder | shell | ⏳ |
| Moving data over from NCMail Desktop (older name) | shell | ⏳ |
| Splash screen while starting | shell | ✅ |
| Private by design: service on loopback with a token, PostgreSQL on a socket | shell + service | ✅ token and proxy; PostgreSQL goes in phase 2 |

## Platforms

| | macOS | Windows | Linux |
| --- | --- | --- | --- |
| Webview | WKWebView ✅ | WebView2 ✅ (ARM64 VM, finding 18) | WebKitGTK ✅ (in Docker, finding 17) |
| Packages | DMG, zip | installer | AppImage, deb |
