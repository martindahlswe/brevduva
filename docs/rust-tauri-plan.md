# Brevduva on Rust and Tauri: plan

Status: proposal, December 2026. Work starts after Brevduva 0.11.2 ships.

## Goal

- **Brevduva** becomes a desktop app of its own, built on Rust and Tauri, with the **same look and the same features** as
  the Electron build (0.11.2 is the reference).
- **No PostgreSQL** in the desktop app. Local data lives in SQLite in the data folder.
- **NCMail** stays a webmail component (Nextcloud app, Docker), with no desktop code in it.
- **Updating is seamless**: someone on an NCMail-based Brevduva updates as usual and finds their accounts, settings,
  passwords, pending changes and outbox in place, without being asked to do anything.

## Why Rust and Tauri

The stack is open. The bar is a lightweight, fast, good-looking app that fits in cleanly on macOS, Linux and Windows.
What decides it is that **mail is HTML**: message bodies, and a rich composer, need a web engine whatever draws the rest
of the window. Apple Mail, Outlook and Thunderbird all embed one.

| Stack | Size and memory | Looks | Fits each OS | HTML mail | Reuses today's work | Effort |
| --- | --- | --- | --- | --- | --- | --- |
| Electron + Rust core | heavy (~150 MB+, several hundred MB RAM) | identical everywhere | medium | built in | the whole UI | low |
| **Tauri + Rust core** (chosen) | light (~15–30 MB, low RAM) | good; small differences between engines | good | system web view | the whole UI and themes | medium |
| Native UI per OS + shared Rust core (SwiftUI, GTK4/libadwaita, WinUI 3) | lightest | best: truly native | best | an embedded web view per OS | none of the UI | very high: three mail, calendar and contacts apps |
| Qt/QML + Rust (cxx-qt) | medium; QtWebEngine is Chromium | native-ish; best on KDE | good | QtWebEngine | none of the UI | high |
| Rust GUI toolkit (Slint, iced, gpui) | light, very fast | custom, not native | weak (menus, accessibility, input methods still maturing) | still needs a web view, which these toolkits embed awkwardly | none | high, and immature for a rich composer |
| Flutter + Rust | medium | polished but not native | medium | web views on desktop are the weak spot | none | high |

Tauri wins because most of today's weight (Chromium, a bundled PostgreSQL, Node) goes away. The heavy work (sync, search,
MIME parsing) moves into native code. The finished UI and its macOS, GNOME and KDE themes are kept. Its cost is small
rendering differences in Safari's engine (macOS) and WebKitGTK (Linux). That's a CSS-and-testing problem, and a
**webview spike** (Phase 0) checks it before anything big is built.

### The core is a library, not a server

The Rust code is **`brevduva-core`**, a library with a typed API: accounts, sync, search, send, calendars, contacts,
events. It has no HTTP, no Tauri and no UI inside it. Thin adapters sit on top:

```text
              ┌──────────────── React UI (ui/) ────────────────┐
              │  today's fetch('/api/…')  │   Tauri invoke/events │
              └─────────────┬─────────────┴───────────┬──────────┘
                    adapter-http (axum)        adapter-tauri (commands, channels)
                            └──────────┬───────────────┘
                                 brevduva-core (Rust library)
                     store · mail · dav · secure · sieve · nextcloud
                                       │
                                SQLite + keychain
              (later, optional: adapter-uniffi → SwiftUI / GTK / WinUI front ends)
```

- **adapter-http** serves today's routes and JSON, so the UI works unchanged at first and ncmail's API tests can check
  the Rust side.
- **adapter-tauri** replaces it route by route with Tauri commands and event channels: no loopback port, no token, typed
  calls. Once every route has moved, adapter-http stays only for tests.
- **adapter-uniffi** (optional, later): UniFFI bindings let a native front end, such as a SwiftUI Mac app, use the same
  core. Mozilla's Firefox apps are built this way. Nothing commits to it now, but nothing rules it out.

The large investment, the core, doesn't depend on the UI decision. If WebKitGTK falls short on Linux, or a native Mac app
is wanted one day, only the layer on top changes.

## Where things are today

| Part | What it is | Size |
| --- | --- | --- |
| `src/*.ts` (Brevduva) | Electron shell: window, menus, tray, notifications, badge, `mailto:`, updater, keychain key, cert store, Talk, accent colours | ~1,900 lines |
| `ncmail/apps/api` | Fastify service: IMAP sync, SMTP, search, threads, CalDAV/CardDAV, Sieve, OpenPGP, S/MIME, Nextcloud, offline queue | ~13,400 dense lines, ~156 routes, 39 tables |
| `ncmail/apps/web` | React 19 UI (TipTap editor, virtual lists), macOS/GNOME/KDE themes | ~10,000 lines + 1,500 lines CSS |
| `ncmail/apps/api/test` | Vitest suite against Dovecot, Mailpit, Radicale (Docker) | ~9,900 lines, mostly over HTTP |
| Bundled PostgreSQL 17 | `pg_trgm` for search, `tsvector` for body index, arrays, `jsonb`, partial indexes | — |

Useful facts the plan relies on:

- The UI talks to the service only through `fetch('/api/...')` (`apps/web/src/api.ts`) and a server-sent event stream,
  plus the small `window.ncmailDesktop` bridge (`src/preload.ts` ↔ `apps/web/src/embed.ts`). The UI never needs to know
  what language the service is written in.
- The API tests use `fetch` against a running service, and none query the database directly. They can become a
  **conformance suite** for the Rust service, with small changes.
- No `LISTEN/NOTIFY`, and no other PostgreSQL feature that SQLite can't replace (see "Storage").
- Secrets are stored as `v1:` + AES-256-GCM, under a 32-byte key kept in the system keychain through Electron's
  `safeStorage`. Rust can read and write the same format (`aes-gcm`), so encrypted values move over byte for byte.

## Strategy: two releases, one risk each

Swapping the shell, the service, the storage engine and the update path in one release would make every bug ambiguous.
The plan splits the work in two, and each release carries one migration:

| Release | Shell | Service | Storage | Migration it carries |
| --- | --- | --- | --- | --- |
| 0.11.2 (now) | Electron | NCMail (Node) | PostgreSQL | — |
| **A: 0.12** | **Tauri** | NCMail (Node, as a sidecar) | PostgreSQL | Electron → Tauri: app bundle, installer, data folder, keychain key, page storage |
| **B: 1.0** | Tauri | **Rust** | **SQLite** | PostgreSQL → SQLite |

Release A proves the Tauri shell (webview rendering, windows, tray, updater, keychain) on real machines while the service
underneath stays exactly the same. Release B then swaps the service and storage, and the shell stays put.

**Release A is optional** (decision 1). It keeps the Electron → Tauri move out of 1.0. The price is packaging the Node
service as a single executable for one interim release. Without it there is a single, bigger 1.0, carrying both
migrations. The rest of the plan is the same either way.

**The alternative I don't recommend:** porting route by route behind a proxy while the Node service stays alive. The Rust
code would have to talk to PostgreSQL during the transition and then be rewritten for SQLite, so the storage layer gets
written twice. The core is better built against SQLite from day one, and checked against the conformance suite.

---

## Phase 0: groundwork (right after 0.11.2)

1. **Freeze a reference.** ✅ The release tag `v0.11.3` and the `ncmail` commit it builds (`064ef03`, NCMail 0.11.3).
   That pair defines "same visuals and features".
2. **Record baselines.**
   - Playwright screenshots of the Electron app in every theme (light/dark, macOS, GNOME, KDE, default) and every main
     view (mail list, reader, compose window, calendar day/week/month/agenda, contacts, every Settings page). They become
     the visual-regression baseline.
   - A **feature checklist** made from the README, `ncmail/docs/features.md` and the desktop extras in `src/main.ts`
     (badge, notifications with click-to-open, tray lines, `mailto:`, default mail app, Talk, accent colour, downloads,
     spellcheck menu, Cmd/Ctrl+1/2/3, window position, close-to-hide on macOS, updater notice).
   - A **data-folder corpus** (✅ made by `scripts/corpus.ts`, see [test-data-folders.md](test-data-folders.md), and
     ✅ a copy of a real one): data folders from 0.11.2 with several accounts, pending offline changes, a scheduled
     message in the outbox, snoozes, labels, templates, PGP/S/MIME keys, Nextcloud connected, on each OS. The migration
     tests run against them.
3. **Webview spike (one week, the first gate).** Before anything else gets built, run the current UI in a bare Tauri
   window, talking to today's Node service, on macOS (WKWebView), Windows (WebView2), and Linux (WebKitGTK on GNOME and
   KDE). Compare it against the baselines on the heaviest screens:
   - mail list scrolling 50,000 messages (virtual list), the reader with a heavy HTML newsletter
   - calendar week view with many events, the composer (TipTap: typing, IME, paste, drag-and-drop of attachments)
   - each theme in light and dark, the macOS inset title bar and vibrancy, the GNOME header bar drawn by the UI

   Measure memory, cold start, scroll smoothness and frame time next to Electron. The outcome is one of three:
   - **go:** differences can be fixed with CSS
   - **go, but Linux later:** macOS and Windows are fine, WebKitGTK isn't. Linux stays on Electron, around the same
     Rust core, until WebKitGTK catches up. That's possible because the core is a library (see "The core is a library").
   - **stop:** revisit the stack choice before investing in the core
4. **Bring the UI into Brevduva.** ✅ Brought in with its history (`ui/` from `apps/web`, `ui/shared/` from
   `packages/shared` as `@brevduva/shared`, at NCMail 0.11.3); the build was byte-for-byte the one NCMail makes. The
   NCMail-only code is gone (the Nextcloud frame's handoff, the sign-in gate and "Signed in as", attaching from
   Nextcloud Files); `checks/navigate.js` checks what the shell asks of the page. Copy `ncmail/apps/web` and `ncmail/packages/shared` into `ui/` and `ui/shared/`,
   keeping their history (`git subtree` or `git filter-repo`). From then on Brevduva builds its UI from its own tree.
   - Remove the code only NCMail needs: the Nextcloud iframe handoff (`inFrame`, `setParentOrigin`, the parent-window
     messages), the multi-user login and session screens.
   - Keep `window.ncmailDesktop` as the bridge (renaming it to `brevduva` can happen later; there's no need to now).
     ✅ Renamed on 10 December 2026 (decision 6): `window.brevduvaDesktop`, the `X-Brevduva-Desktop` header (the Node
     service reads it through a build-time patch, `scripts/build.mjs`) and `brevduva:*` events.
5. **Repository layout** (Cargo workspace next to the UI). ✅ The workspace is at the root (`Cargo.toml`, one `target/`),
   with every crate below as a stub that says what it's for; `adapters/uniffi` and `testing/` come when they're needed.
   The `core/` crates know nothing about HTTP, Tauri or the UI (`scripts/check-core.sh` checks it). Only `adapters/` and
   `src-tauri/` do:

   ```text
   brevduva/
     ui/                    React UI (from ncmail/apps/web), built by Vite
     src-tauri/             the Tauri app: windows, menus, tray, notifications, updater, keychain
     core/                  brevduva-core: the public API (crate `brevduva-core`), re-exporting:
       store/               SQLite schema, migrations, encryption of stored secrets
       mail/                IMAP sync, SMTP, MIME, threads, search, offline queue, outbox
       dav/                 CalDAV/CardDAV, iCalendar, vCard, invitations, TNEF
       secure/              OpenPGP, S/MIME, certificate trust
       sieve/               ManageSieve client and scripts
       nextcloud/           login flow, files, Talk links
     adapters/
       http/                today's /api routes and JSON over axum (first for the UI, later for tests only)
       tauri/               Tauri commands and event channels (replaces http, route by route)
       uniffi/              (later, optional) bindings for native front ends
     migrate/               PostgreSQL importer, Electron profile and keychain importer
     testing/               Docker test servers (from ncmail/testing)
   ```

## Phase 1: the Tauri shell (release A, 0.12)

**What runs:** a Tauri v2 app. It starts the same bundled PostgreSQL, and runs NCMail's service as a sidecar: the
esbuild bundle `scripts/build.mjs` already makes, packaged as a Node single-executable app. The window loads the service
on loopback with the token, as today. Everything in `src/*.ts` gets ported to Rust in `src-tauri/`:

| Electron today | Tauri / Rust |
| --- | --- |
| `BrowserWindow`, `hiddenInset`, traffic-light position, vibrancy | `WebviewWindow` with `titleBarStyle: Overlay`, `trafficLightPosition`, `window-vibrancy` |
| GNOME header bar (`titleBarOverlay`) | no equivalent: `decorations: false`, and the UI's GNOME theme draws the window buttons (**risk**, see below) |
| Window position and size | `tauri-plugin-window-state`, or our own `config.json` code (same file, same keys) |
| Single instance, `mailto:` | `tauri-plugin-single-instance`, `tauri-plugin-deep-link` |
| Make default mail app | `LSSetDefaultHandlerForURLScheme` (macOS), the registry and Settings' default apps (Windows), `xdg-mime` (Linux; the .deb's desktop file lists `mailto`) ✅ Windows (chosen in Settings); ✅ Linux, an AppImage under GNOME and under KDE in the container (`run.sh default-mail`): mailto: is Brevduva's, and a link opened by the desktop starts a new message |
| Tray / menu bar with title and count | Tauri `TrayIcon` (`set_title` on macOS), the same PNGs from `build/tray` |
| Dock badge, Windows overlay icon | `set_badge_count`, `set_overlay_icon` |
| Notifications that open the message on click | UNUserNotificationCenter (macOS), `notify-rust` (Linux), WinRT toasts that open a `brevduva:message/<id>` link (Windows; the toast's own click event fires only while the app holds it); ✅ click checked on all three, and withdrawn when read |
| `safeStorage` key | `keyring` crate (Keychain, Credential Manager, Secret Service) |
| Accent colour (`systemPreferences`, `linuxlook.ts`) | `NSColor.controlAccentColor` (objc2), `UISettings` (windows-rs), the XDG portal on Linux |
| Cert store (`certstore.ts`) | `security-framework`, the Windows cert store, NSS via `certutil`, writing the same `trusted-certs.pem`; for now the launcher runs `certstore.ts` itself (at the start, every 10 minutes and when the window comes to the front; on Linux straight from `cert9.db` when `certutil` isn't installed) ✅ on macOS, ✅ Windows (in the VM), ✅ Linux with and without `certutil` (`run.sh certstore`). 1.0 reads them in the shell (`certstore.rs`), and without `certutil` straight from `cert9.db` as 0.12 did (rusqlite, read-only) |
| Talk app detection (`talk.ts`) | ported as is |
| Updater (`update.ts`, `updater.ts`) | `tauri-plugin-updater` with a signed `latest.json` in each GitHub release (`updater.rs`, [releasing-tauri.md](releasing-tauri.md)), built by the release workflow; ✅ 0.12.0 → 0.12.1 on all three systems |
| Update notice (`noticeview.ts` from preload) | the same TypeScript, injected as an initialization script (`src/notice.js`) ✅ |
| Downloads (`will-download`) | Tauri has no download hook: the UI's download links go through a command that opens the save dialog and writes the file |
| Spellcheck context menu | ✅ The webview's own menu, trimmed to Electron's items (spelling suggestions, Copy Link, editing): macOS keeps WebKit's (no browser items); WebView2's `ContextMenuRequested` and WebKitGTK's `context-menu` drop Back, Reload, Print, Inspect and the like (`trim_context_menu`). WebKitGTK checks spelling only once turned on, in the user's language. Checked on Linux (`run.sh context-menu`) and by hand on Windows |
| Splash screen | a local HTML page in the bundle |

### Moving people over from Electron (in release A)

1. **The update itself.** The last Electron updater (0.11.x) downloads whatever is attached to the release. Release A
   ships, next to the Tauri packages, assets the old updater understands:
   - macOS: a zip of `Brevduva.app` (the Tauri bundle, with the same bundle ID `io.github.martindahlswe.brevduva`). The
     old updater swaps the bundle as before.
   - Windows: Tauri's NSIS installer, set to install per user in the same folder as electron-builder's installer, with an
     installer hook that removes the old uninstall entry and shortcuts. Test before shipping: an old install updates in
     place, and a new install leaves nothing behind.
   - AppImage: swapped as before. .deb: same package name, `Replaces/Conflicts` set.
   - Safety net: a small **0.11.3 Electron release** first, which can recognise and install the Tauri packages, if the
     0.11.2 updater turns out not to handle them.
   - ✅ macOS, checked on 9 December 2026: the installed 0.11.3's own updater swapped a copy of itself for the Tauri
     0.12.0 (`stage.mjs --release`), which started on a copy of a real data folder and said it was updated.
   - ✅ Windows, checked on 10 December 2026: an installed 0.11.3 (x64, with IMAP and Nextcloud accounts) updated itself
     to 0.12.0, whose installer removed the Electron app and kept the data; both accounts worked in 0.12.1.
   - ✅ Linux, checked on 9 December 2026 in the container: an AppImage updated by 0.11's updater to 0.12.0, then by
     the plugin to 0.12.1. The .deb is the same package name (`brevduva`), so it installs over the Electron one.
2. **The data folder.** Tauri would normally use a folder named after the bundle ID. The app keeps the old path instead
   (`~/Library/Application Support/Brevduva`, `%APPDATA%\Brevduva`, `~/.config/Brevduva`), so `config.json`, `postgres/`,
   `uploads/`, `logs/` and `trusted-certs.pem` stay where they are.
3. **The keychain key.** `secret-key.enc` is encrypted with Chromium's `os_crypt`. The Rust shell decrypts it once and
   stores the key under its own `keyring` entry:
   - macOS: "Brevduva Safe Storage" item → PBKDF2 → AES-128-CBC `v10`. `migrate.ts` already does this for the NCMail
     name, so it's a port.
   - Windows: DPAPI-unprotect `os_crypt.encrypted_key` from `Local State` → AES-256-GCM `v10`.
   - Linux: Secret Service password (`v11`), or the fixed fallback key (`v10`).
   - `secret-key` (the plain file, no keychain) stays as it is.
   Each path gets a test with blobs that the real Electron 45 wrote (made in Phase 0). ✅ All three read by the
   launcher (`legacy/safestorage.mjs`): macOS and Windows from real installs, Linux from keys the real Electron 45 wrote
   in the container (GNOME Keyring and without one). ✅ The key then moves to the app's own entry (`keystore.rs`: the login
   keychain, the Credential Manager, the Secret Service through `secret-tool`), with `secret-key.check` so a stale
   entry is never used; `secret-key.enc` stays for Electron. Checked in the Linux container (`run.sh keystore`).
   1.0 reads it in Rust (`migrate/src/safestorage.rs`, step 12), so a 0.11 folder, and a Linux one whose key could
   never move to the app's own entry, still opens. Tested with the blobs the real Electron 45 wrote in the Linux
   container (GNOME Keyring and without one) and, on macOS, the keychain lookup with a throwaway item; Windows only by
   unit tests (DPAPI through PowerShell, as the launcher did).
4. **What the page remembered.** Layout, last folder and reader settings are in the page's `localStorage` (46 uses),
   inside Chromium's profile, and a new webview starts empty. Read `Local Storage/leveldb` from the old profile once and
   hand the entries to the new page on first load. The cache in IndexedDB is dropped; it refills by itself.
5. **Cleanup.** Once the Tauri app has started cleanly twice, the Chromium profile folders (`Cache`, `GPUCache`,
   `Local Storage`, `Session Storage` and so on) are deleted. ✅ `leftovers.rs`: on the second start whose mail service came
   up, only names Chromium writes are deleted, and not while an Electron Brevduva holds the folder (its `SingletonLock`
   points at a live process, or on Windows its `lockfile` is open). `Local State` always stays, as does `secret-key.enc`
   (decided 11 December 2026): on Windows it holds the DPAPI-wrapped key `secret-key.enc` needs, so if the app's own key
   entry is lost (a moved profile, cleared credentials) the next start reads the key from there again and keeps it again
   (`data_key` in service.rs), where before the stored passwords would have been lost. It's a few hundred bytes. Checked
   by unit tests and in the Linux container (`run.sh leftovers`).

### Visual parity in the webview (the biggest risk in phase 1)

Tauri uses the system's webview, not Chromium:

- **Windows: WebView2** is Chromium, so nearly the same as today.
- **macOS: WKWebView** is Safari's engine. Check fonts and anti-aliasing, `backdrop-filter`, scrollbars, `<dialog>`,
  focus rings, the TipTap editor (selection, IME, paste), print, and drag and drop of attachments.
- **Linux: WebKitGTK** is the weakest: slower on long virtual lists, and with CSS gaps. The GNOME and KDE themes need
  real testing on both desktops.

Visual regression: the same screens as the Phase 0 baselines, captured from the Tauri build. On Windows and Linux,
`tauri-driver` (WebDriver) can drive the app. macOS has no WebDriver for WKWebView, so there the screenshots come from
a debug-only capture command, plus a manual pass. Differences get fixed in `ui/` CSS (scoped to the engine if needed),
never by redesigning.

**Exit criteria for release A:** every item on the feature checklist works on all three systems, the screenshots match
within agreed tolerances, and the corpus data folders update and keep all their data. ✅ Met with 0.12.2: the checklist on all three systems; the
screenshots (`checks/capture-themes.mjs`, `checks/review.js`); the corpus folders and a copy of a real one start twice
and keep every row (`checks/corpus-update.sh`). (A beta channel was dropped on 10 December 2026: there are few users.)

## Phase 2: brevduva-core on SQLite, and its adapters (release B, 1.0)

Built in the background while release A is in users' hands.

### Core API and adapters

`brevduva-core` exposes plain Rust types and async functions (`Core::open(data_dir, key)`, `core.accounts()`,
`core.sync()`, `core.search(query)`, `core.send(draft)`, and `core.events()` as a stream). It takes no HTTP request and
returns no HTTP response. The JSON types the UI uses are defined once, with `serde` and `ts-rs` (or `specta`), so the
TypeScript types in `ui/` are generated from Rust instead of written by hand.

1. **adapter-http first.** axum serves **the same routes, JSON and event stream** as NCMail's service, by calling the
   core, on loopback with the same token check. The UI doesn't change, and the conformance suite runs against it.
2. **adapter-tauri next** ✅ (11 December 2026, in 1.0). Built differently from the first idea (`invoke` route by
   route, with a transport switch in `ui/src/api.ts`): the page is loaded from a URI scheme of the app's own
   (`brevduva-app://localhost`, on Windows `http://brevduva-app.localhost`), and everything it asks there, by `fetch` or
   by address (attachments, pictures, downloads, uploads), is answered by adapter-http's router called in-process
   (`adapters/tauri`). The same routes and JSON the conformance runs test, no socket and no token, and the UI unchanged.
   The event stream can't be answered whole, so it comes over a Tauri `Channel` (the `events` command), which the
   shell's bridge script reads as an `EventSource` for `/api/events`. The loopback proxy (`proxy.rs`) stays only for
   `BREVDUVA_BACKEND=node`. What the page remembered moves once from the loopback origin to the scheme (`pagemove.rs`).
   Two things a scheme does differently from a socket: WKWebView hands the handler no body for a `FormData` with a file
   in it or a `Blob` (they're streamed), so the bridge script makes such bodies into bytes first, with the same multipart
   type; and WebKit makes no download from a load on a custom scheme, so an `/api/…` address the page goes to (not
   `?inline=1`) is fetched in-process by the shell and saved through the Save dialog (`service::download`).
3. **adapter-uniffi** is not part of 1.0. Keeping the core free of HTTP and Tauri is what keeps it possible.

Rule for the core: no `axum`, `tauri`, `http` or UI types in any `core/` crate's public API. A CI check
(`scripts/check-core.sh`, on `cargo tree -e normal`) enforces it.

What a single-user desktop app no longer needs, and doesn't get ported: multi-user `owner` scoping, `sessions`,
`handoff_used`, `deleted_owners`, `service_instances`, admin presets, metrics, and the Nextcloud iframe auth.

### Libraries

| Area | Today (Node) | Rust |
| --- | --- | --- |
| HTTP server | Fastify | `axum`, `tower-http` (compression, ETag) |
| IMAP (IDLE, CONDSTORE/QRESYNC, ACL, namespaces) | imapflow | `imap-next`/`imap-codec` (fullest extension coverage) or `async-imap`; check QRESYNC/VANISHED first (`sync.ts` relies on them) |
| SMTP | nodemailer | `lettre` |
| MIME parse / build | mailparser, nodemailer | `mail-parser`, `mail-builder` (Stalwart) |
| HTML sanitising | sanitize-html | `ammonia`, configured to the same allow-list (**golden tests**) |
| HTML → text | html-to-text | `html2text` |
| iCalendar / vCard | ical.js, own code | `calcard` (Stalwart) or `icalendar` + own vCard code |
| CalDAV / CardDAV | own client + fast-xml-parser | own client on `reqwest` + `quick-xml` (today's is ~230 lines) |
| OpenPGP | openpgp.js | ✅ `pgp` (rPGP 0.21, pure Rust, without `bzip2`) |
| S/MIME | node-forge | ✅ own DER/X.509/CMS on RustCrypto (`rsa`, `p256`/`p384`/`p521`, `ed25519-dalek`, `aes`, `aes-gcm`, `cbc`, `des`, `rc2`, `pbkdf2`), roots from `webpki-root-certs` |
| ManageSieve | own (~160 lines) | own, on tokio |
| TNEF (winmail.dat) | own (~240 lines) | own port |
| Stored secrets | node:crypto AES-GCM | `aes-gcm`, `hkdf`: the same `v1:` format |
| SQLite | — | `sqlx` (async, compile-checked queries) or `rusqlite` + a writer thread |

### Storage: from PostgreSQL to SQLite

One `brevduva.sqlite` in the data folder, in WAL mode. Schema changes are numbered migrations in `core/store`.

| PostgreSQL feature | SQLite |
| --- | --- |
| `pg_trgm` GIN index on `search_text`, contact names | FTS5 table with the `trigram` tokenizer (the same substring matching) |
| `tsvector` body index (`message_text`) | FTS5 with `unicode61` (+ prefix indexes) |
| `text[]` (`flags`, `phones`, `categories`, `members`) | JSON columns, or a join table where they're filtered (flags: `\Seen`, `\Flagged`) |
| `jsonb` (outbox copies, dav data, threads) | JSON text + `json_extract` |
| partial indexes (unseen, flagged, due) | supported as they are |
| `timestamptz` | integer milliseconds UTC |
| `uuid` | text |
| `bytea` (sealed bodies) | blob |
| autovacuum tuning | `PRAGMA optimize`, incremental vacuum |

Performance check before going further: search and list queries on a corpus of 500,000 headers must be at least as fast
as PostgreSQL. That's the case to prove in the first weeks of phase 2 (see "Order of work").

Done (11 December 2026), with `adapters/http/conformance/speed.mjs`: the same 500,000-message Inbox in 0.12 (NCMail on
PostgreSQL, from `legacy/seed.mjs`) and 1.0 (the release Rust service, filled by `seed.rs` in a `bench` build, which
isn't in release builds), the same 17 list and search requests over HTTP, median of 9. All 17 are at least as fast in
1.0. It took migration 14:
- the indexes NCMail had for the list's other sorts, starred mail and conversations, with the list query's own
  expressions and `collate text` (without them, sorting by sender or subject read the whole folder);
- an FTS5 trigram index on the header search text (`detail='none'`, about 20 MB at 500,000), used for terms of three
  or more characters; the search starts from its hits (`+m.folder_id` keeps SQLite off the folder's date index);
- the conversation index covers what the list counts (unread, flags, senders), and the counts are one grouped query
  for the page's conversations instead of reading every message of each, some thousands long.

| request (500,000 messages) | 0.12 (PostgreSQL) | 1.0 (SQLite) |
|---|---|---|
| Inbox, first page / 40 pages down | 1.1 / 1.0 ms | 0.5 / 0.6 ms |
| by sender, first page / 10 pages down | 0.8 / 0.9 ms | 0.6 / 1.2 ms (within the 2 ms slack) |
| conversations | 25.3 ms | 17.3 ms |
| search: a word in many / a number / nothing matches | 388 / 2.9 / 3.2 ms | 188 / 1.1 / 0.8 ms |
| search: `from:` / this folder only | 649 / 278 ms | 111 / 190 ms |

Filling the store goes through the triggers, so seeding 500,000 took 110 s against 75 s without the trigram index.

### Order of work inside phase 2

Each step ends with the matching conformance tests passing against the Rust service:

1. `store` (schema, migrations, secrets) + the core's skeleton + adapter-http with health, token, events stream ✅
   (10 December 2026): `core/store` (`brevduva.sqlite` in WAL mode, numbered migrations on `user_version`, a newer
   schema refused; secrets in NCMail's `v1:` form, read back from a value NCMail wrote), `Core::open(data_dir, key)` with
   `health()`, settings and `events()`, and `adapters/http` (`/api/health`, `/api/auth/me`, `/api/events` behind the
   `X-Brevduva-Desktop` token, 10 streams at most, then a 429), run on its own as `brevduva-service`.
   `adapters/http/conformance/compare.mjs` sends the same requests to NCMail's service and the Rust one: all 11 answers
   the same. The conformance checks grow with each step.
2. Accounts, identities, discovery, prefs, desktop settings ✅ (10 December 2026): store migration 2 (accounts with
   their passwords sealed, identities, prefs); the core's accounts and identities with NCMail's rules (a blank password
   kept only for the same server and login, the login address following the account's email, one default identity, at
   least one left, 20 accounts at most); signing in to test an account (IMAP on imap-next with TLS, STARTTLS or
   neither; SMTP on lettre; rustls with ring and the system's certificates); server lookup (autoconfig, SRV records,
   Thunderbird's list); signature cleaning on ammonia with sanitize-html's rules; the Nextcloud address checked against
   its `status.php`. `compare.mjs` now runs step 2 as one story against the test stack's Dovecot and Mailpit: all 53
   answers the same (`supportsAcl` is left out until the first sync, step 3). The core may now use an HTTP client
   (reqwest); `scripts/check-core.sh` still bans axum and Tauri.
3. **IMAP sync** ✅ (folders, headers, flags, IDLE, the window of synced months, shared folders): the hardest and most
   important part, so it starts early. First part ✅ (10 December 2026): store migration 3 (folders, messages); the
   folder list with NCMail's roles (SPECIAL-USE flags, then imapflow's names in many languages, generated from
   imapflow 2.12.2's `special-use.js` into `core/mail/src/special_use_names.rs`), modified UTF-7 names, namespaces,
   counts by pipelined STATUS; each folder's mirror as NCMail's `syncFolderWith` does it (new UIDs newest first in
   chunks of 500, flags by CHANGEDSINCE where the server has CONDSTORE, deletions by a count check then a UID diff, a
   new UIDVALIDITY drops the copy, the first sync of a folder over 500 messages limited to the window of months);
   headers decoded by mail-parser; an account's first sync starts when it's added; the routes for syncing, the folder
   list, one folder, the sync window and the message list (orders, filters, keyset pages; text sorts by a collation
   that puts accents with their letters, as PostgreSQL did). `compare.mjs` seeds a mailbox (u02), syncs it in both,
   changes it on the server and syncs again: all 87 answers the same, two known differences reported apart
   (conversations wait for step 5; a malformed cursor is a 400 where NCMail fails with a 500). Second part ✅
   (10 December 2026): someone else's folders get your rights (MYRIGHTS, over a small line client of its own,
   `core/mail/src/acl.rs`, because imap-next has no ACL commands; step 9's sharing will use it too), and those the
   server refuses counts for or won't open are marked (migration 4) and left out of the list while nothing of them is
   mirrored; mail of a folder you may no longer read is dropped. One IDLE connection per account on the Inbox, with
   reconnects and a catch-up sync each time; the background cycle (folder list, counts and Inbox every 3 minutes while
   IDLE is up, every minute otherwise, then Sent and Drafts); loading older mail (`sync-older`, the sync window's
   `loadNow`); imports of over 1000 messages take turns, two at a time, ten minutes at most each (`/api/sync/status`);
   `/api/idle`. The comparison adds a folder shared by another user (readable) and one only visible, new mail delivered
   over IDLE with no sync asked for, and a folder of 520 messages whose first sync leaves 510 on the server, then loaded
   in two goes: all 106 answers the same. Third part, step 3 done ✅ (10 December 2026): a sync whose connection drops
   midway is tried again (a folder twice more, 15 and 30 seconds later, counting as syncing meanwhile, before its
   error shows; an account's at once on a new connection); someone else's folder whose server closes the connection
   twice in a day while asked about it (MYRIGHTS, STATUS, opening it) isn't asked again for a week, keeping its last
   known rights or read-only (unit-tested; the test server can't be made to crash). Signing in over TLS and STARTTLS
   is checked against a real Dovecot with TLS on (`core/mail/tests/tls/run.sh`: a throwaway certificate authority,
   trusted by the test build only; both the IMAP session and the ACL client sign in both ways, an unknown authority
   is refused in plain words). Two differences from NCMail, on purpose: a sync announced by IDLE runs on a new
   connection, not on the IDLE one; and the turns for big imports aren't reached by the comparison (it stays under
   1000 messages).
4. Message reading ✅ (10 December 2026): bodies, parts, sanitising, remote images, phishing banner, link check,
   unsubscribe: a message opens from its source, parsed with mailparser's rules (text and HTML put together
   the same way, `cid:` pictures written in, attachments numbered the same) and kept sealed in the database, bound to
   its message, so it opens again without the server; 30 days of bodies are kept ahead of opening after each sync, as
   the desktop app had them. The HTML is cleaned with ammonia under NCMail's rules (the same tags, attributes, style
   properties and link schemes; remote images held back by the page until allowed). The sender checks are NCMail's:
   the receiving server's SPF, DKIM and DMARC results, look-alike domains, an address in the name, a known name from
   another address; sync now records the people you write with for them (and for suggestions later). Unsubscribe
   offers (one click only with a covering DKIM signature, else mail or the list's page), List-Post, read-receipt
   offers, image senders, "View source" and `.eml`, attachments (download and safe preview), and marking read,
   starring, moving and deleting (offline too, since step 7). The link check is the page's own. Store
   migration 5 also makes folders and messages again with ids that are never reused (as NCMail's sequences): a
   removed account's folder id was handed to the next account's Archive, and a late sync of the old id synced it.
   Large messages (over 2 MB) open part by part, as in NCMail: from the server's
   structure, only the text, the MIME headers and the pictures the HTML shows are fetched, put back together and
   parsed as usual (the other attachments' sizes are the server's, marked as estimates), and one attachment downloads
   alone. Side by side with NCMail: 153 answers, all the same (a 4 MB message with both services limited to 3 MB opens,
   and its files download, only that way), with two more known differences (the text made from HTML-only mail; a 500
   for an id that isn't a number). Step 4 is done ✅. Waiting for later steps: unsubscribing by mail and sending read receipts
   (step 6, with sending), signed and encrypted mail (step 10 ✅), saving attachments
   to Nextcloud (step 11).
5. Search (FTS5) and threads ✅ (10 December 2026): conversations are NCMail's: every Message-ID, In-Reply-To and
   References value is a key, messages sharing one are a conversation, a message that links two merges them into the
   older, and the keys are kept (`thread_keys`) so a reply whose parent comes later still joins it; mail without reply
   headers joins by subject only when it's a reply, within 60 days, with someone in common who isn't you. Sync threads
   new rows as it stores them (leftovers at start). The list shows one row per conversation with its count, unread
   count and senders across the account (Trash, Junk and Drafts left out unless you're in them), and
   `/api/threads/:id` the whole conversation, Sent included. Search has NCMail's operators (`from:`, `to:`, `cc:`,
   `subject:`, `has:attachment`, `is:`, `label:`, `before:`, `after:`, `in:`, quotes, `-`) over subject, people and,
   when the account has it on, the local index of message text (FTS5, `unicode61`, every word a prefix; filled in the
   background, newest first, without marking anything read; off deletes it). Older mail still on the server is
   searched there in the background, the newest matches come into the mirror (40 a folder, 100 a search) and a
   `search` event tells the page; a newer search drops an older one. `text=1` asks the server's SEARCH TEXT. Store
   migration 6: `thread_keys`, a thread id counter that never reuses one, the FTS5 table (emptied with its messages).
   Side by side with NCMail: 226 answers, all the same; known differences: an account id that isn't a UUID (NCMail
   fails with a 500, PostgreSQL refusing the type) and a conversation id that isn't a number (the same). Small
   differences by design: SQLite tokenises text a little differently from PostgreSQL's `simple` configuration (an
   address is several words, not one), and a quoted phrase in the text index needs its words together but not in
   order.
6. Compose and send: drafts, uploads, outbox, scheduled send, MDN, templates ✅ (10 December 2026): messages are built
   as NCMail builds them (one canonical address per recipient; rich text as multipart/alternative with its plain text
   made from it, the signature's own plain text while unchanged; pictures in the text as inline parts, the same one
   once; attachments as multipart/mixed; Bcc only in drafts), sent over SMTP with lettre (Bcc in the envelope only),
   then a copy in Sent unless the provider files one. Undo send and send later wait in the outbox, sealed for their
   account in NCMail's own form (`seal_for("outbox")`, HKDF subkeys), so the migration copies waiting mail as it is;
   one delivery per account at a time, two minutes each, an interrupted one marked failed with a word to check Sent.
   Drafts live in the server's Drafts folder (saved, replaced, opened again with their attachments, removed when
   sent). Uploads wait encrypted with a key kept only in memory, for a day. Templates, read receipts (sent by hand)
   and unsubscribing by mail are here too. Store migration 7: `outbox`, `templates`. Side by side with NCMail: 289
   answers, all the same, the mail itself compared as Mailpit reads it (headers, text, HTML, pictures, attachments,
   Bcc, read-receipt requests, receipts). Signing and encrypting came with step 10 ✅.
7. Offline queue (pending changes and failures), snoozes, labels, saved searches, bulk actions ✅ (10 December 2026):
   a flag change, move or delete that can't reach the mail server (refused or dropped connections, or no answer in 8
   seconds) is made in the mirror at once and kept in `pending_changes`, then sent before the account's next sync,
   oldest first (every 15 seconds while any wait). A moved message keeps its row, with a placeholder UID until the
   server has moved it, and then the UID the server gave it (COPYUID), so its cached body stays with it. A change the
   server refuses is tried five times, then given up and reported once (`/api/pending`). Bulk actions (read, star,
   label, move, copy, delete, spam, snooze; chosen messages, conversations or a whole folder) use one connection and
   one command per few hundred messages; moves remember where the messages landed, so Undo (five minutes) moves
   exactly those back. Snoozing moves messages to a "Snoozed" folder on the server and brings them back unread.
   Labels are IMAP keywords (`$ncl_<slug>`) with names and colours kept here; saved searches; the combined inbox. A
   sync's flag writes and the app's flag changes take turns per folder, so a sync never puts old flags back. Store
   migration 8: `pending_changes`, `pending_failures`, `labels`, `saved_searches`, `snoozes`. Side by side with
   NCMail: 372 answers, all the same, including an offline story through a proxy the test cuts and joins again
   (queued, shown here at once, then made on the server).
8. CalDAV/CardDAV, calendar views, invitations (iMIP, TNEF), contacts and groups ✅ (10 December 2026): any CalDAV or
   CardDAV server is found the standard way (RFC 6764), and the password never goes to another origin than the one it
   was entered for. Address books are copied here (cards sealed), with groups in both forms (vCard 4 KIND:group and
   Apple's X-ADDRESSBOOKSERVER). Calendars are copied too (objects sealed, with the time range they cover), brought up
   to date at most every 5 minutes or when the calendar view asks (all calendars together wait at most 4 seconds; a
   calendar never copied is waited for). Events are expanded by a hand port of ical.js 2.2.1, the library NCMail uses,
   quirks included: 7,800 random calendar objects and 4,400 random changes, expanded in three time zones, give the
   same answers as ical.js (a rule ical.js hangs on stops here after 200,000 steps). A change that can't reach the
   server is kept in `pending_dav_changes` and sent at the next sync. Invitations by mail: iCalendar, vCalendar 1.0
   (.vcs) and Outlook's winmail.dat (TNEF) are read by ports of NCMail's readers; 4,800 random invitations of each kind
   are turned into the same iCalendar as NCMail's. New mail that may hold one (seen in BODYSTRUCTURE during the sync)
   is queued (`invite_queue`) and put in the account's calendar as a tentative entry, tried again with growing waits
   when the calendar or mail server is out of reach; an update only by its organizer, proven by the receiving server.
   Your answer in the calendar comes back to the mail (read, and moved from the inbox to Trash, as Outlook does; Archive without a Trash). Store migration 9: DAV
   accounts, collections, objects, contacts, pending changes, calendar links, imports and the invitation queue. Side
   by side with NCMail: 508 answers, all the same. Differences on purpose: answering an invitation marks the mail read
   (in NCMail's desktop app its own internal request for that is refused for want of the desktop token); an unknown
   account is "not found" (404) rather than a server error. Not tested against a server: the offline queue for
   calendar changes (Radicale stayed reachable), and the older kind of invitation link that names a Nextcloud server,
   user and password of its own (Nextcloud only; "use my Nextcloud connection" came with step 11).
9. Sieve filters and vacation, ACL sharing ✅ (11 December 2026): filters and the out-of-office reply are a Sieve
   script on the mail server, written from the settings as NCMail writes it and with them inside it (so either app
   reads what the other saved; the script keeps NCMail's name), reached over ManageSieve (`core/sieve`: STARTTLS,
   AUTHENTICATE PLAIN, literals; at most 2 MB a reply, within 60 seconds) with the mail login, or a login of its own
   for another server (the mail password never goes to a server it wasn't entered for). The server checks a script
   before it is saved. Folders are created, renamed, moved and deleted (to Trash first) here too, with NCMail's
   rules for names and special folders; the mirror follows at once and keeps its ids. A renamed folder takes its
   filters along (they would otherwise make the old one again), within 3 seconds or in the background; a deleted one
   says how many filters still file into it. Sharing a folder with another user of the same server (GETACL, SETACL,
   DELETEACL): to read or to change. Store migration 10: `sieve_settings`. Side by side with NCMail (Dovecot with
   Pigeonhole): 583 answers, all the same, among them the scripts themselves.
10. OpenPGP, S/MIME, trusted certificates ✅ (11 December 2026): `core/secure` reads, imports, signs, encrypts,
   decrypts and checks mail as NCMail's `secure/` does, word for word in what it tells you. OpenPGP is rPGP 0.21
   (pure Rust), with a key's validity judged as openpgp.js judges it; S/MIME is written here on RustCrypto pieces (DER,
   X.509, CMS signed and enveloped data, AES-GCM AuthEnvelopedData, PKCS#8 and PKCS#12 with node-forge's limits: RSA
   only, single DES refused). A signer is trusted when you pinned the certificate, when the system's keychain holds it
   (the file the launcher writes, `NCMAIL_TRUSTED_CERTS`), or when it chains to a root in `webpki-root-certs`. Keys and
   certificates are imported from any mix of files (told apart by content, as NCMail does), kept with the private part
   sealed, and saved from a signed message's own certificate. Sending: signed, encrypted or both, to everyone's key and
   your own; with Bcc each Bcc recipient gets a copy encrypted only for them, sent on its own, also from the outbox
   (stored sealed). Drafts of an encrypted message are kept encrypted to your own key and reopen with encryption on.
   Reading: the decrypted message is shown and its attachments served, never cached; encrypted mail that no valid
   signature vouches for shows no remote content. Store migration 11: `crypto_keys`. Side by side with NCMail: 651
   answers, all the same. The keys, certificates and mail are made fresh for every run with NCMail's own libraries, and
   what each service sends is opened by NCMail's own code to see who can read it and whether its signature checks out.
   Checked against OpenSSL too (`cms -verify`, `cms -decrypt` of what the Rust side makes). Not covered: OpenPGP mail
   compressed with BZip2 (rare; GnuPG uses ZIP or ZLIB) can't be read, since rPGP's `bzip2` feature needs a crate
   that wasn't downloaded.
11. Nextcloud: login flow, files, attach and save, Talk ✅ (11 December 2026): `core/nextcloud` connects to the
   Nextcloud under Settings with its login flow (the user approves in Nextcloud and an app password comes back; the
   addresses Nextcloud answers with must be its own) or a pasted app password, kept sealed (store migration 12:
   `nextcloud_link`, one row). Settings show whether Nextcloud still takes it (asked at most once a minute); a
   refusal at any time shows at once. Disconnecting, or changing or forgetting the address, takes the app password back
   at Nextcloud. Connecting adds Nextcloud's calendars and address books under Calendars and contacts by itself, signed in
   with the connection, and an account's invitations can go to a calendar through it ("use my Nextcloud connection").
   Files: browse (folders first, names in natural order), attach (up to 20 files of 100 MB, as ordinary uploads) and
   save a message's attachments without replacing anything ("name (1).pdf"). Talk: the conversations, a message shared
   into one (nothing taken from the mail can mention anyone), and meetings made, read, changed and deleted with
   password, lobby and description as that Talk allows. A message as a task or an event in one of the user's own
   calendars, linking back to it. Contacts: whether a sender is known, saving one, and Nextcloud Teams with their
   members. Your email address in Nextcloud counts as yours for invitations. Side by side with NCMail: 742 answers,
   all the same, against a fake Nextcloud for each service (`conformance/fake-nextcloud.mjs`: login flow, OCS, Files,
   Talk, Teams; calendars and contacts passed on to the test stack's Radicale), and what each service wrote there
   (files, Talk calls, tasks and events, chat messages, app passwords taken back) compared too. Against a real
   Nextcloud (33.0.11 in the local test containers, a test user, brevduva-service from e0ff143; 11 December 2026), all
   29 checks pass with no code changes. They cover the address, a wrong app password refused, connecting with an app
   password, the status, the login flow started and polled, the integrations, files at the top and in a folder, a file
   attached (the same bytes), a path outside the user's files refused, calendars and task lists, a contact known, added
   and not added twice, an attachment saved twice ("kvitto (1).pdf"), an event and a task from a mail (found by a
   REPORT), and disconnecting (the app password revoked). Not covered: approving the login flow in a browser, and Talk
   (not installed there). Known, and the same in NCMail: a user with no "contacts" book yet (never logged in to the web
   page) gets "Nextcloud refused the contact (404)" when adding one, because books[0] is then Nextcloud's read-only
   system book (`z-server-generated--system`). Skipping `z-server-generated`/`z-app-generated` books would give "You
   have no address book" instead. NCMail's start-up step that connects the calendars of users linked before 0.7 isn't
   needed here (the data move copies `dav_accounts`).
12. The app runs the Rust core 🔧 (11 December 2026): `src-tauri/src/service.rs` replaces 0.12's launcher
   (`legacy/backend.mjs`, still there with `BREVDUVA_BACKEND=node`). The core runs inside the app, with adapter-http on
   loopback and the same token, so the page, the proxy, the tray and the notifications don't change; the routes now
   also serve the page (`adapters/http/src/web.rs`: NCMail's caching, pre-compressed copies, single-page fallback, and
   its security headers on every answer). On the first start after 0.12 the data move runs before the core opens
   (`brevduva_migrate::run`, "Moving your settings to the new storage…" in the window); a failed move leaves
   `postgres/` as it was and the window says so. The data key comes from the app's keychain entry, 0.12's plain
   file, or Electron's `secret-key.enc` (`migrate/src/safestorage.rs`, a port of `legacy/safestorage.mjs`, then kept in
   the app's own entry where there is one); a new folder gets a new one; people's certificates from the certificate store are read by the app
   (`src-tauri/src/certstore.rs`, from `src/certstore.ts`) and handed to the core (`set_trusted_certs`). Checked: the
   app's smoke check (`BREVDUVA_EXE=target/debug/brevduva node src-tauri/checks/smoke.mjs`) and
   `move.mjs --app`: a 0.12 folder opened by the app, moved, and the page's answers the same as NCMail's.
   The test app (`stage.mjs --bundle`, bundle ID ending in `.test`) has a data folder of its own ("Brevduva Test")
   and doesn't update itself. The core logs what fails in the background to `logs/service.log` (`core/src/log.rs`,
   10 MB, then `.1`, as the launcher did); the routes' answers are compressed (brotli or gzip over 1 KB) and carry
   `@fastify/etag`'s SHA-1 ETags with 304s (`adapters/http/src/compress.rs`); the bundle carries only the web build and
   PostgreSQL (for the move), no Node and no NCMail service (`stage.mjs`). The page is on the app's own scheme
   (adapter-tauri, above): no port and no token. Checked on macOS: `move.mjs --app` (all the same, through the scheme)
   and `checks/page-memory.mjs` (0.12's page on the loopback proxy, then 1.0 twice: the page's memory moved once, live
   updates over the channel, a request's body), and `checks/scheme-files.mjs` (2 MB up as a dropped file goes, fetched
   back and downloaded, the same bytes); the same three in the Linux container (WebKitGTK, `linux/inside.sh scheme`).
   The 1.0 app of c1eb166 (before adapter-tauri, still on the loopback port) on an Ubuntu 26.04 ARM64 VM: start, sync,
   an Outlook signature with no gaps, attachments, both real Electron key files (no keyring v10 and GNOME Keyring v11,
   the keys match), the app keeping its own key entry, the move of a seeded 0.12 folder, and certutil certificates.
   Windows 11 VM, f337157 built for x86_64 (11 December 2026). On an empty folder: the page on the app's own scheme
   (`http://brevduva-app.localhost`), a test user synced (3 messages in 1.0 s), an Outlook signature with no gaps, an
   attachment intact, and the list drawn 307 ms after the mail came. On a copy of a real 0.12 folder:
   - start 1 read Electron's key with DPAPI, kept it in Credential Manager, moved the data (486 folders) and moved the
     page's 8 remembered things to the scheme;
   - start 2 took the key from its own entry and removed Electron's leftovers, keeping `Local State` and
     `secret-key.enc`;
   - with the Credential Manager entry deleted, start 3 read `secret-key.enc` through `Local State` again, kept the key
     again, and the account synced.
   Linux certificates without `certutil` are read straight from `cert9.db` again, as 0.12 did (`certstore.rs`,
   `run.sh certstore`: the test certificate reaches `trusted-certs.pem` with and without `certutil`).
   The heavy screens with the Rust core pass in the container (WebKitGTK), on an Inbox of 50,000 filled by `seed.rs`
   through the core's own `store_rows` (`inside.sh run`, a `bench` build with `BREVDUVA_BENCH_SEED`): first rows in
   295 ms, scrolling at 60 frames a second (median 17 ms, p95 19 ms), a jump in 52 ms, the 400-story newsletter
   loaded in 203 ms and drawn in 354 ms. The 500,000-header speed check passes too (see "Storage").
   The update path to 1.0 on Linux (11 December 2026, `linux/inside.sh update1`, in the container with no network):
   "release 1.0.0" is an AppImage (`stage.mjs --bundles appimage`: the .deb makes Tauri download a GStreamer plugin)
   signed with the throwaway key. Tauri's AppImage tools (linuxdeploy, AppRun, the appimage plugin, and the AppImage
   runtime through `LDAI_RUNTIME_FILE`) are kept in the container's volume: `inside.sh tools` is the one step with
   network. Results:
   - 0.11's updater installed 1.0.0; 1.0 read the key from `secret-key.enc` (Chromium's fixed key, no keyring) and moved
     the data: accounts 1, folders 6, dav_accounts 1, dav_collections 3;
   - 0.12.4 (`OLD=0.12.4`, what users run now), 0.12.2 (the default) and 0.12.1 each found 1.0.0 through the updater
     plugin, installed it over its AppImage and restarted; 1.0 drew the "updated" notice, read `secret-key.enc` and
     moved the data (accounts 1, identities 1, folders 6, dav_accounts 1, dav_collections 3); `postgres-before-1.0`
     kept beside `brevduva.sqlite`. 0.12.2 and 0.12.4 are built from their tags (ncmail at the pinned commit) as they
     were released, with `--bench --config insecure.json` (the check's update server is `http`), throwaway keys, and
     only the AppImage (their `stage.mjs` always adds the .deb, which needs a download): the parts on the Mac
     (`pnpm install --offline`, the UI, `scripts/build.mjs --stage`, `legacy/build.mjs`), then `inside.sh release`
     from that tree.
   Still to do:
   - adapter-tauri on the Ubuntu VM.

### Testing the Rust service

- **Conformance:** `testing/` (Dovecot, Mailpit, Radicale) and the ported API suite, pointed at a base URL, run against
  the Node service (to prove the tests) and the Rust service. The Node service is the oracle until 1.0.
- **Golden files:** a corpus of real-world messages (HTML newsletters, broken MIME, winmail.dat, signed, encrypted,
  calendar invites) goes through both services, and their JSON output (sanitised HTML, parts, text, invite data) is
  diffed. Sanitiser differences show up as visual differences in the reader, so this matters for parity.
- **Rust unit tests** in each crate, `cargo test` in CI on all three systems (✅ the store, the core, adapter-http, mail and nextcloud).
- **Side by side** (`adapters/http/conformance/compare.mjs`): until NCMail's suite is ported to a base URL, each step's
  routes are asked of both services and their answers compared.

## Moving data from PostgreSQL to SQLite (release B)

The first start of 1.0 finds `postgres/` in the data folder and moves its data into SQLite, before the window shows the
mail. Approach: **release B still carries the PostgreSQL binaries**, starts the old database one last time, read-only
(`default_transaction_read_only`), on a socket in a private folder of its own (TCP on 127.0.0.1 with the password file on
Windows, as 0.12 runs it), and copies. No exporter has to be shipped in advance, and nothing depends on the user having
run a particular version before. ✅ Built in `migrate/` (`brevduva-migrate`): `brevduva-service` runs it when
`BREVDUVA_PG_BIN` is set; the app calls the same `brevduva_migrate::run` at the cutover (step 12). Checked by
`adapters/http/conformance/move.mjs`: a 0.12 data folder filled through NCMail's API, moved, and every answer about it the
same from the Rust service, ids included; the scheduled mail is sent, your own key signs and the Nextcloud link answers.

The copy needs no `tokio-postgres`: `migrate/src/pg.rs` is a small client of its own (the simple query protocol, text
results; no password on the socket, SCRAM-SHA-256 over TCP, MD5 and a plain password too), from crates already in the
build. Each table is read as JSON (`row_to_json`), with times as milliseconds, arrays and `jsonb` as JSON text and
`bytea` as base64, so the conversion to SQLite's types is one function. Everything is read first, then written in one
transaction into a new store in `moving/`, which is put in place only when complete.

Only the user's data is copied (decided on 10 December 2026: required data only). Caches are not: the mail, contacts
and calendars resync from their servers, and the user sees the mailboxes fill again.

1. **Required: the user's data.** If any of it fails, the migration stops, PostgreSQL's data stays untouched, and the
   app says so and offers to send the log.
   `accounts` (with `password_enc`, copied as is), `identities` and signatures, `desktop_settings` (into `settings`),
   `user_prefs` (the desktop user's row, into `prefs`), `nextcloud_links` (the desktop user's row, into `nextcloud_link`),
   `dav_accounts`, `dav_collections` (settings, not contents), `calendar_links`, `sieve_settings`, `labels`,
   `saved_searches`, `templates`, `snoozes`, `image_senders`, **`crypto_keys`** (step 10's keys and certificates), and
   everything waiting to be sent: **`outbox`, `pending_changes`, `pending_dav_changes`, `calendar_imports`**, with
   `pending_failures` and `pending_dav_failures` (shown once). Only the desktop user's rows (owner `''`).
   Not copied, and said in the log: `mail_server_config` (presets of a Nextcloud install; the desktop app has none),
   `invite_queue` (the first sync queues the last two weeks' invitations again), offline changes to a message that was
   itself moved while offline (its new place was only in the old mirror).
2. ~~**Best effort: caches.**~~ Not copied: `messages`, `thread_keys`, `message_bodies`, `message_text`, `contacts`,
   `nc_contacts`, `dav_contacts`, `dav_objects` start empty and resync from the servers. **`folders` is copied without
   its sync state** (ids, paths, names, special use, namespace and rights), so what names a folder (pending changes,
   snoozes, the outbox's account) still does, and the first sync fills them as new. What names a message is matched
   again: a pending change works by folder and UID, so its message id is left empty; an imported invitation keeps where
   its mail was (`moved_imports`: folder path, UIDVALIDITY, UID and Message-ID) and finds the message again after the
   sync (`rematch_moved_imports`).

Rules:

- The secret key stays the same (it moved to the new keychain entry in release A), so encrypted columns move without
  being decrypted.
- IDs of the copied rows are kept (bigint → integer); rows that point into the caches are matched again as above.
- Progress shows in the splash ("Moving your settings to the new storage…"). With only the required data it takes
  seconds; the resync afterwards is the long part, shown as the first sync is.
- When it's done, `postgres/` is renamed `postgres-before-1.0/`, and SQLite records the migration (the setting
  `moved_from_postgres`). A start that finds both the record and `postgres/` (stopped in between) only renames; one that
  finds `postgres/` beside a store that didn't come from it leaves both alone.
- **Downgrading:** 0.12 still starts from `postgres-before-1.0/` if renamed back, but without what changed since. The
  release notes say so, and the app removes the folder 90 days after the move ✅ (`brevduva_migrate::remove_kept`, at each start; the time is the setting `moved_from_postgres_ms`).
- **Users skipping versions:** a 0.11.x user updating straight to 1.0 goes through both migrations in one start
  (Electron profile and keychain, then PostgreSQL). The corpus tests cover that path.
- PostgreSQL binaries leave the bundle in **1.2**. Someone updating from 0.x after that keeps the required tier through a
  small JSON export path: `migrate` can also read a `brevduva-export.json` that 1.0–1.1 can write. Otherwise they add
  their accounts again. Decide in 1.1 whether that path is worth keeping.

## NCMail after the split

**Brevduva makes no further changes to NCMail** (decided 2026-12-09, after NCMail 0.11.4). Its last release with
Brevduva's fixes is 0.11.4; from then on Brevduva only reads NCMail's code, and the decoupling happens entirely on
Brevduva's side:

- Bugs found in NCMail's code are fixed in Brevduva's own copy (`ui/`, and the Rust core in phase 2), not upstream.
- What NCMail keeps for the desktop (`apps/api/src/desktop.ts`, `/api/desktop/*`, `NCMAIL_DESKTOP_TOKEN`, the
  `window.ncmailDesktop` bridge in `embed.ts`, the macOS/GNOME/KDE themes, the README's mentions of Brevduva) stays
  there. Whether NCMail ever removes it is up to NCMail, not part of this plan.
- Until release B, Brevduva builds from the `ncmail` submodule pinned at 0.11.4 (or Brevduva's `ui/` fork once phase 0
  step 4 is done).

Brevduva removes the `ncmail` submodule, the `@ncmail/*` workspace packages, `pg`, `@embedded-postgres/*` (in 1.2),
Electron and electron-builder.

From then on, improvements don't flow between the two by themselves. Changes are ported by hand when both want them. The
UIs are free to drift apart.

## Risks and how to handle them

| Risk | Impact | Handling |
| --- | --- | --- |
| WKWebView and WebKitGTK render differently from Chromium | visual parity | webview spike as the first gate, baselines in phase 0, engine-scoped CSS fixes; fallback: Linux on Electron around the same core |
| The core picks up UI or transport concerns | lose the option of other front ends | adapters only; CI check on the core's dependencies |
| GNOME header bar has no Tauri equivalent | Linux GNOME theme | window buttons drawn by the UI; test on GNOME 46+; accept KDE/server-side decorations as fallback |
| Notification click → open message | desktop feature | per-OS notification crates instead of the plugin |
| Spellcheck suggestions in the context menu | editor feature | native webview menu where the custom one can't be rebuilt; noted in release notes if it differs |
| Electron updater can't install the Tauri package | users stuck on 0.11 | 0.11.3 bridge release; test the update on all OSes before 0.12 |
| IMAP QRESYNC/CONDSTORE coverage in Rust crates | sync correctness | evaluate crates in week 1 of phase 2; contribute upstream or wrap `imap-codec` |
| S/MIME in pure Rust | signed/encrypted mail | `openssl` crate as fallback |
| Sanitiser differences | message rendering, security | golden-file diffs, same allow-list, security review before 1.0 |
| SQLite search slower than pg_trgm on large mailboxes | speed | benchmark early, FTS5 trigram + covering indexes |
| Migration fails for someone | data loss fear | required/best-effort tiers, old data kept, log + clear message |
| Scope: ~13k dense lines of service code in a new language | timeline | Node service stays the oracle; release A ships value early; no new features until 1.0 |

## Rough effort

For one developer working with Claude. These are ranges to plan around, not promises:

| Phase | Effort |
| --- | --- |
| 0. Baselines, webview spike, UI fork, workspace | 2–3 weeks |
| 1. Tauri shell, Electron migration, release A | 4–6 weeks |
| 2. Rust service (steps 1–11) | 4–6 months |
| Migration PostgreSQL → SQLite + corpus tests | 3–4 weeks (overlaps phase 2) |
| Beta of 1.0, fixes, NCMail cleanup | 3–4 weeks |

## Decisions for you

The webview spike decided first: **go** (9 December 2026), on macOS, Windows and Linux; see
[webview-spike.md](webview-spike.md). After that:

1. ~~**Release A (Tauri + Node service + PostgreSQL): ship it to users, keep it internal, or skip it for one bigger 1.0?**~~
   Settled: shipped, as 0.12.0 (10 December 2026).
2. ~~**Migration fidelity:** required data plus best-effort caches, or required data only?~~ Settled (10 December
   2026): required data only; the caches resync.
3. ~~**Version numbers:** 0.12 for the Tauri shell and 1.0 for the Rust service, or something else?~~ Settled (10
   December 2026): 0.12 for the Tauri shell, 1.0 for the Rust service.
4. ~~**Linux webview:** is WebKitGTK acceptable, or should Linux get extra time (or a later release) if it can't reach
   parity?~~ Settled (10 December 2026): WebKitGTK is acceptable; Linux ships with the others.
5. ~~**macOS/GNOME/KDE themes in NCMail:** keep them in webmail, or move them to Brevduva only?~~ Settled: NCMail isn't
   changed any more, so they stay there as they are, and Brevduva keeps its own copy in `ui/`.
6. ~~**Renaming the bridge** (`window.ncmailDesktop`, `X-Ncmail-Desktop`, `ncmail:*` IPC names) to Brevduva names?~~
   Settled (10 December 2026): renamed (`window.brevduvaDesktop`, `X-Brevduva-Desktop`, `brevduva:*`). The Rust
   service takes `X-Brevduva-Desktop` from the start.
7. ~~**Signing:** a paid Apple Developer ID (and a Windows code-signing certificate)?~~ Settled (10 December 2026): no
   paid accounts for now. Releases go to GitHub signed ad hoc on macOS (right-click > Open the first time) and unsigned
   on Windows (SmartScreen warns), as 0.11 was; a Developer ID may come later if an employer pays for one.
8. ~~**adapter-tauri in 1.0 or later?**~~ Settled (11 December 2026): in 1.0. 1.0 has no loopback port and no token;
   the page's saved settings (`localStorage`, kept by the same port until now) move to the new origin once.
