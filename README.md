<p align="center"><img src="build/icon.png" width="128" height="128" alt=""></p>

# Brevduva

**Mail, calendar, contacts and tasks on your desktop, for Nextcloud and any IMAP server.** *Brevduva* is Swedish for
carrier pigeon.

Brevduva runs on its own: no server, no Docker and no Nextcloud needed. Add your IMAP/SMTP accounts and go. If you use
Nextcloud, connect it to attach and save files there and to use its calendars, contacts, tasks and Talk.

- **Mail** from any IMAP/SMTP server: fast local search, conversations, a split inbox with a Screener for new
  senders, labels, VIPs, filters and vacation replies (Sieve), shared folders, OpenPGP and S/MIME
- **Calendar** by day, week, month, year or agenda, from Nextcloud or any CalDAV server (Fastmail, iCloud,
  mailbox.org, Posteo, Radicale, Baïkal…), with invitations you answer from the mail
- **Contacts and tasks** from Nextcloud or any CardDAV and CalDAV server
- **Works offline**: the last 30 days of mail and your calendars stay readable, and what you change meanwhile is sent
  once you are back online
- **Smart features on your own computer** (off by default): summaries, to-do lists and searches in plain words from
  a local language model; your mail never leaves the computer
- **Looks at home** on macOS, KDE and GNOME (system accent colour, light and dark), or in one of the other themes; in
  English or Swedish
- **Desktop extras**: unread count on the dock or taskbar and in the tray, notifications you can answer, `mailto:`
  links, a command palette (Cmd/Ctrl+K) and shortcuts you can change

See [CHANGELOG.md](CHANGELOG.md) for everything in each release.

## Install

Download the package for your system from the [latest release](https://github.com/martindahlswe/brevduva/releases/latest).
Releases are built for Apple silicon Macs, 64-bit Windows and 64-bit (x86_64) Linux.

- **macOS:** the `.dmg`. The app is not notarized, so open it with right-click > Open the first time. Keep it in a
  folder you can write to, such as Applications, so it can update itself.
- **Windows:** the `-setup.exe`. It installs for your user only. The installer is not signed, so SmartScreen may warn.
- **Debian and Ubuntu:** `sudo apt install ./Brevduva-<version>-amd64.deb`
- **Fedora:** `sudo dnf install ./Brevduva-<version>-x86_64.rpm`
- **NixOS and Nix:** `nix run github:martindahlswe/brevduva`, or add the flake's package
  (`packages.x86_64-linux.brevduva`, or `overlays.default`) to your configuration.
- **Any other Linux:** the AppImage.

### Updates

Brevduva updates itself from the latest release. It checks a minute after it starts and every six hours, downloads the
package for your system, checks that it is signed with Brevduva's release key, and installs it when you quit (or when
you choose **Restart now**). Turn the checks off with **Check for Updates Automatically** in the Brevduva menu (the Help
menu on Windows and Linux). A Nix install is updated by Nix, not by the app.

## Private by design

Everything runs on your computer and only for you:

- **One local database** (SQLite, in the data folder) holds your settings, accounts and the searchable copy of your
  mail. No database server or background service runs beside the window.
- **No network port.** The window talks to the app's Rust core inside the app, so other programs and web pages on the
  machine cannot reach your mail through it.
- **Passwords and cached mail are encrypted** with a key kept in the system keychain (the login keychain on macOS, the
  Credential Manager on Windows, the Secret Service on Linux).

## Nextcloud (optional)

Under **Settings > Nextcloud**, enter your Nextcloud's address and choose **Connect to Nextcloud**. Nextcloud opens in
your browser; approve there, and Brevduva gets an app password (never your own password; revoke it any time in
Nextcloud under Settings > Security). Then:

- **From Nextcloud** in the composer attaches files from your Nextcloud, and **Save to Nextcloud** saves an attachment
  there.
- Your calendars, address books and task lists are added by themselves. Switch them on and off under **Settings >
  Calendars and contacts**.
- Talk meeting links open in [Hubbub](https://github.com/tobberydberg/hubbub) or the Nextcloud Talk desktop app,
  whichever you have, or in the browser.

Plain `http://` is accepted only for a Nextcloud on your own machine or local network.

## Your data

| | |
| --- | --- |
| Data folder | `~/Library/Application Support/Brevduva` on macOS, `%APPDATA%\Brevduva` on Windows, `~/.config/Brevduva` on Linux (Help > Show Data Folder) |
| Logs | the `logs` folder in there (Help > Open Logs Folder) |

Back up the data folder to keep your settings. The mail itself stays on your mail servers: if the folder is lost, add
the accounts again and they sync back. Stored passwords need the key in the keychain, so a copy of the folder on
another computer asks for the passwords again.

## Build from source

You need Node.js 22 or later, pnpm, git and Rust, plus what [Tauri needs on your
system](https://tauri.app/start/prerequisites/).

```bash
git clone --recurse-submodules https://github.com/martindahlswe/brevduva.git
cd brevduva
pnpm install
pnpm build
node src-tauri/stage.mjs --bundle
```

The last step builds a test app, **Brevduva Test**, with a data folder of its own, so it can sit beside an installed
Brevduva without touching its data. [CONTRIBUTING.md](CONTRIBUTING.md) explains development builds, the checks to run
and how the code is laid out.

## More

- [CONTRIBUTING.md](CONTRIBUTING.md): setting up, checks, pull requests and releases
- [SECURITY.md](SECURITY.md): reporting a security problem
- [docs/releasing-tauri.md](docs/releasing-tauri.md): the updater, the release key and the release files
- [docs/rust-tauri-plan.md](docs/rust-tauri-plan.md): why Brevduva is built the way it is

## License

Brevduva is licensed under the [Apache License 2.0](LICENSE); see [NOTICE](NOTICE) for the software it includes.
Nextcloud and Nextcloud Talk are trademarks of Nextcloud GmbH; Brevduva is an independent project and is not
affiliated with or endorsed by Nextcloud GmbH.
