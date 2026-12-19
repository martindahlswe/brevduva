# Brevduva on Rust and Tauri: decisions

> **History.** This page records the move from Electron to Tauri and a Rust core (December 2026). How the app works
> today is in [../architecture.md](../architecture.md).

Brevduva 0.11 was an Electron app around NCMail's Node service and a bundled PostgreSQL. In December 2026 it moved to
Tauri (0.12) and then to a Rust core on SQLite (1.0). This page records what was decided and why. Code comments point
at its sections, so keep the headings.

## Why Rust and Tauri

The goal was a light, fast app that fits in on macOS, Windows and Linux, with the same look and features as 0.11, and no
PostgreSQL. Mail is HTML, so the window needs a web engine whatever draws the rest of it.

| Stack | Why not / why |
| --- | --- |
| Electron + Rust core | heavy (~150 MB and several hundred MB of memory) |
| **Tauri + Rust core** (chosen) | light (~10–30 MB), keeps the whole React UI and its themes; the cost is small differences between web engines |
| Native UI per OS (SwiftUI, GTK, WinUI) | best fit, but three mail, calendar and contacts apps to write |
| Qt/QML, Flutter, Rust GUI toolkits | none of the UI reused, and HTML mail or a rich composer is awkward in them |

The engine risk was checked first, in the [webview spike](webview-spike.md): Tauri matched Electron on every system at
about half the memory.

## Two releases, one migration each

Changing the shell, the service, the storage and the update path at once would make every bug ambiguous, so:

| Release | Shell | Service | Storage | Migration it carried |
| --- | --- | --- | --- | --- |
| 0.11 | Electron | NCMail (Node) | PostgreSQL | — |
| 0.12 | Tauri | NCMail (Node, as a sidecar) | PostgreSQL | Electron → Tauri: bundle, installer, keychain key, page storage |
| 1.0 | Tauri | Rust core | SQLite | PostgreSQL → SQLite |

The Rust core was built against SQLite from the start and checked against the Node service, answer by answer, rather
than ported route by route behind a proxy (which would have meant writing the storage layer twice).

## Repository layout

One Cargo workspace at the root, next to the UI. See [../architecture.md](../architecture.md).

## Core API and adapters

`brevduva-core` is a library with plain Rust types: no HTTP, Tauri or UI types in any `core/` crate's public API.
`scripts/check-core.sh` enforces this in CI. On top of it:

- **adapter-http** (axum) serves the same routes and JSON as NCMail's service did, so the UI didn't have to change and
  the two services could be compared (`adapters/http/conformance/compare.mjs`).
- **adapter-tauri** puts those routes inside the app: the page loads from the app's own URI scheme
  (`brevduva-app://localhost`, on Windows `http://brevduva-app.localhost`) and its requests are answered in-process.
  No port and no token. The event stream comes over a Tauri `Channel`. Two WebKit quirks: a `FormData` with a file is
  turned into bytes by the bridge script first, and downloads are fetched and saved by the shell, as WebKit makes no
  download from a custom scheme.
- **adapter-uniffi** (bindings for a native front end) was left out, but keeping the core free of HTTP and Tauri keeps
  it possible.

A single-user desktop app doesn't need NCMail's multi-user parts (owners, sessions, admin presets, metrics, the
Nextcloud iframe sign-in), so they weren't ported.

## Libraries

| Area | Rust |
| --- | --- |
| HTTP server | `axum`, `tower-http` |
| IMAP | `imap-next` / `imap-codec`, plus a small client of our own for ACL commands |
| SMTP | `lettre` |
| MIME | `mail-parser`, `mail-builder` |
| HTML cleaning | `ammonia`, with NCMail's allow-list |
| CalDAV, CardDAV | our own client on `reqwest` and `quick-xml`; repeat rules a port of ical.js |
| OpenPGP | `pgp` (rPGP), pure Rust |
| S/MIME | our own DER, X.509 and CMS on RustCrypto crates |
| ManageSieve, TNEF | our own |
| Stored secrets | `aes-gcm`, `hkdf`, in NCMail's `v1:` format, so encrypted values moved over byte for byte |
| SQLite | `rusqlite`, SQLite compiled in |

## Storage: from PostgreSQL to SQLite

One `brevduva.sqlite` in the data folder, in WAL mode, with numbered migrations in `core/store`. PostgreSQL features
were replaced like this: `pg_trgm` by FTS5 with the trigram tokenizer, `tsvector` by FTS5 `unicode61`, arrays and
`jsonb` by JSON text, `timestamptz` by integer milliseconds.

Search and list speed was the risk, so it was measured early (with a script, `speed.mjs`, no longer in the repository): 17 list and search
requests on a 500,000-message Inbox. All 17 are at least as fast on SQLite as on PostgreSQL, for example a search for a
common word 188 ms against 388 ms.

## How it was done

**Phase 0, groundwork:**

1. A reference: the `v0.11.3` tag and the `ncmail` commit it builds.
2. Baselines: screenshots of every theme and view, a feature checklist, and a corpus of data folders
   (made with the Electron app until 1.3, which removed the scripts).
3. The [webview spike](webview-spike.md): go, on all three systems.
4. The UI brought into Brevduva's own `ui/`, with its history.
5. The Cargo workspace.

**Phase 1, the Tauri shell (0.12):** everything in Electron's `src/*.ts` ported to `src-tauri/`, with NCMail's service
still running beside it. Release 0.12 shipped when every checklist item worked on all three systems, the screenshots
matched, and the corpus folders updated without losing a row.

**Phase 2, the Rust core (1.0):** built in twelve steps, each ending with the Rust service answering as NCMail's did:
(1) store and skeleton, (2) accounts, (3) IMAP sync, (4) reading, (5) search and conversations, (6) composing and
sending, (7) the offline queue, (8) calendars, contacts and invitations, (9) Sieve and folder sharing, (10) OpenPGP and
S/MIME, (11) Nextcloud, (12) the app running the core in-process, with the data move on first start.

## Moving people over from Electron

0.12 had to take over a 0.11 install without the user doing anything:

1. **The update.** 0.11's own updater downloads files by name, so each release still carries files with those names
   holding the Tauri app (see [electron-to-tauri-updates.md](electron-to-tauri-updates.md)). The Windows installer removes the Electron app
   and keeps its data.
2. **The data folder** keeps its old path, so nothing has to move.
3. **The keychain key.** Electron kept it in `secret-key.enc`, encrypted by Chromium. The shell reads it once (macOS
   Keychain, Windows DPAPI, Linux Secret Service or Chromium's fixed key) and keeps it under its own keychain entry
   (`keystore.rs`). 1.0 can still read it (`src-tauri/src/safestorage.rs`), so a 0.11 folder opens.
4. **What the page remembered** in Chromium's `localStorage` is read once from the old profile and handed to the new
   page (`pagestore.rs`).
5. **Cleanup.** On the second clean start, Chromium's leftover folders are deleted (`leftovers.rs`). `Local State` and
   `secret-key.enc` stay: on Windows they hold the key a lost keychain entry can be recovered from.

## Moving data from PostgreSQL to SQLite

From 1.0 to 1.2.x, the first start finds `postgres/` in the data folder, starts the bundled PostgreSQL one last time,
read-only, and copies the data into a new SQLite store. From 1.2.9 it reads a database from an older 0.x through the last
0.x's tables, in a transaction it rolls back, so tables and columns that version lacked read as empty.

- **Only the user's data is copied:** accounts, identities, settings, the Nextcloud link, calendar and address book
  accounts, filters, labels, saved searches, templates, snoozes, keys, and everything waiting to be sent. Mail,
  contacts and calendar contents are caches: they sync again from the servers.
- If any of it fails, nothing is changed and the window says so.
- When done, `postgres/` becomes `postgres-before-1.0/`, removed 90 days later. Renamed back, 0.12 can still start from
  it, without what changed since.
- The secret key stays the same, so encrypted values are copied without being decrypted.

PostgreSQL left the packages in 1.3 (the macOS app went from 181 MB to 44 MB). A 0.x folder that was never moved gets a
screen instead (`src-tauri/src/oldfolder.rs`): a button downloads Brevduva 1.2.9 for this system, which moves the
accounts on its first start; "Start fresh instead" makes an empty store and leaves `postgres/` as it is.

## NCMail after the split

Brevduva makes no more changes to NCMail (decided 9 December 2026). Fixes to code that came from NCMail are made in
Brevduva's own copy. The `ncmail/` submodule left the repository in 1.3: the comparison tests hold the Rust service to
the answers NCMail 0.11.3 gave, recorded once (`adapters/http/conformance/`).

## Settled questions

| Question | Decision |
| --- | --- |
| Ship 0.12 (Tauri on the Node service) to users, or one bigger 1.0? | Shipped as 0.12.0 |
| Copy caches in the data move, or only the user's data? | Only the user's data |
| Is WebKitGTK good enough for Linux? | Yes; Linux ships with the others |
| Rename the bridge from NCMail names? | Yes: `window.brevduvaDesktop`, `X-Brevduva-Desktop`, `brevduva:*` |
| Pay for an Apple Developer ID and a Windows signing certificate? | Not for now: macOS builds are signed ad hoc, Windows ones unsigned |
| adapter-tauri in 1.0 or later? | In 1.0: no loopback port and no token |

## Not yet checked against a real server

Added in 1.1.2 and so far covered only by the core's tests: new events saved with a time zone (TZID and VTIMEZONE),
reminders (VALARM), and invitations sent to the people on an event, by the server (RFC 6638) or by mail (iTIP).
