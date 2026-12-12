<p align="center"><img src="build/icon.png" width="128" height="128" alt=""></p>

# Brevduva

**Mail, calendar and contacts on your desktop, for Nextcloud and any IMAP server.** *Brevduva* is Swedish for carrier
pigeon.

Brevduva is a desktop app that runs on its own: no Nextcloud, server or Docker needed. Add your IMAP/SMTP accounts and go. If you use Nextcloud, connect it to attach and save files
there, use its contacts and calendars, and open Nextcloud Talk meetings in the Talk app you use.

- **Mail** from any IMAP/SMTP server: fast search over a local copy of your headers, threads, labels, filters and
  vacation replies (Sieve), shared folders, OpenPGP and S/MIME
- **Calendar** by day, week, month or agenda, from your Nextcloud or any CalDAV server (Fastmail, iCloud, mailbox.org,
  Posteo, Radicale, Baïkal…), with invitations you answer from the mail
- **Contacts** from your Nextcloud or any CardDAV address book: look people up, add and edit them, write to them, and
  get them suggested as you write
- **Signed mail you can trust**: S/MIME certificates of people you keep in your keychain (macOS), the Windows
  certificate store, or the shared NSS database on Linux count as trusted for their addresses
- **Works offline**: the last 30 days of mail and your calendars stay readable without a connection, and what you
  change meanwhile (read, star, move, delete, calendar edits) is sent once you are back online
- **Nextcloud Talk**: meeting links open in [Hubbub](https://github.com/tobberydberg/hubbub) or the Nextcloud Talk
  desktop app, whichever you have, or in the browser
- **Looks at home** on macOS, KDE and GNOME (native window, system accent colour, light and dark), or in one of the
  other themes
- **Desktop extras**: a dock badge with unread mail, notifications for new mail, `mailto:` links, native save dialogs,
  Settings where your system has them (Brevduva > Settings… with Cmd+, on a Mac, File > Settings on Windows, Edit >
  Preferences on Linux, both Ctrl+,) and View > Mail, Calendar and Contacts (Cmd/Ctrl+1, 2, 3)

## Download

Packages for macOS, Windows and Linux are attached to each
[release](https://github.com/martindahlswe/brevduva/releases). The macOS app is not notarized yet: open it with
right-click > Open the first time.

On Linux:

- **Debian and Ubuntu:** `sudo apt install ./Brevduva-<version>-amd64.deb`
- **Fedora:** `sudo dnf install ./Brevduva-<version>-x86_64.rpm`
- **NixOS and Nix:** `nix run github:martindahlswe/brevduva`, or add the flake's package (`packages.x86_64-linux.brevduva`,
  or `overlays.default`) to your configuration. Nix updates it, not the app.
- **Anything else:** the AppImage.

Brevduva updates itself from the latest release here: it checks a minute after it starts and every six hours, downloads
the package for your system, checks that it is signed with Brevduva's release key for that version, and installs it
when you quit (or choose **Restart now** in the notice under the update button in the header). On macOS keep the app in
a folder you can write to, such as Applications. After an update the window says once what changed. Switch the checks
off with **Check for Updates Automatically** in the Brevduva menu (Help on Windows and Linux).

## Private by design

Everything runs on your computer and only for you:

- **One local database** (SQLite, in the app's data folder) keeps your settings, accounts and the searchable copy of
  your headers. Nothing else runs beside the window: no database server and no background service.
- **No network port**: the page talks to the app's Rust core inside the app itself, over the app's own scheme, so
  other programs and web pages on the machine cannot reach your mail through it.
- **Passwords and cached mail** are encrypted with a key kept in the system keychain (the login keychain on macOS, the
  Credential Manager on Windows, the Secret Service on Linux).

## Nextcloud (optional)

Under **Settings > Nextcloud**, enter the address you open your Nextcloud at and choose **Connect to Nextcloud**:
Nextcloud opens in your browser, you approve there, and Brevduva gets an app password (never your own password; revoke
it any time in Nextcloud under Settings > Security). Then:

- **From Nextcloud** in the composer attaches files from your Nextcloud, next to Attach for files on your computer
- **Save to Nextcloud** on an attachment puts it in a Nextcloud folder, next to Download for your computer
- your Nextcloud calendars and address books are connected by themselves, and can be switched on and off under
  **Settings > Calendars and contacts**

Plain `http://` is accepted only for a Nextcloud on your own machine or local network.

## How it is built

Brevduva is a [Tauri](https://tauri.app) app: a Rust shell (`src-tauri/`) around its own UI (`ui/`, React) in the
system's web view. Mail, calendars and contacts are handled by the Rust core (`core/`) on SQLite, which runs inside the
app: the page's requests go to it over the app's own scheme (`adapters/tauri`), with no port and no separate process.
`migrate/` moves a 0.12 install's PostgreSQL data into SQLite once, on the first start of 1.0 or later; the PostgreSQL
binaries ship only for that move ([docs/rust-tauri-plan.md](docs/rust-tauri-plan.md)). The UI talks to the shell through
the bridge in `ui/src/embed.ts`.

| | |
| --- | --- |
| `src-tauri/src/main.rs` | opens the windows, menus, `mailto:` links, default mail app |
| `src-tauri/src/service.rs`, `adapters/tauri/` | starts the Rust core and answers the page's requests in-process |
| `core/` | mail (IMAP, SMTP), calendars and contacts (CalDAV, CardDAV), filters (Sieve), OpenPGP and S/MIME, the SQLite store |
| `migrate/` | the one-time move from 0.12's PostgreSQL |
| `src-tauri/src/notify.rs`, `tray.rs`, `menubar.rs` | notifications, the tray and menu bar icon, the dock badge |
| `src-tauri/src/updater.rs` | updates from the latest GitHub release ([docs/releasing-tauri.md](docs/releasing-tauri.md)) |
| `src-tauri/src/keystore.rs` | the data key in the system keychain |
| `src-tauri/src/pagestore.rs`, `leftovers.rs`, `src-tauri/legacy/safestorage.mjs` | moving over from the Electron app (0.11 and earlier) |
| `src-tauri/stage.mjs` | stages the resources and builds the app and its release files |

## Build

You need Node.js 22 or later, pnpm, git and Rust, plus what [Tauri needs on your
system](https://tauri.app/start/prerequisites/).

```bash
git clone --recurse-submodules https://github.com/martindahlswe/brevduva.git
cd brevduva
pnpm install
pnpm build
node src-tauri/stage.mjs --bundle   # a test build, "Brevduva Test", that sits beside the installed app
```

`node src-tauri/stage.mjs --release` builds the real app and its release files into `release/tauri/`; it needs the
release key ([docs/releasing-tauri.md](docs/releasing-tauri.md)). The macOS build is signed ad hoc.

`pnpm test` runs Brevduva's own tests, and `cargo test` the Rust ones (the core's mail, calendar and contacts tests
among them).

## Where things are

| | |
| --- | --- |
| Data, database and key | `~/Library/Application Support/Brevduva` on macOS, `%APPDATA%\Brevduva` on Windows, `~/.config/Brevduva` on Linux (Help > Show Data Folder) |
| Logs | the `logs` folder in there (Help > Open Logs Folder) |
| Development builds | `Brevduva (development)`, kept apart from the installed app |

Back up the data folder to keep your settings. The mail itself stays on your mail servers; if the folder is lost, add
the accounts again and they sync back. The key in the keychain is needed to read the stored passwords, so a copy of the
folder on another computer asks for the passwords again.

## License

Brevduva is licensed under the [Apache License 2.0](LICENSE); see [NOTICE](NOTICE) for the software it includes.
Nextcloud and Nextcloud Talk are trademarks of Nextcloud GmbH; Brevduva is an independent project and is not
affiliated with or endorsed by Nextcloud GmbH.
