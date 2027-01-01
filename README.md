<p align="center"><img src="assets/icon.png" width="112" height="112" alt=""></p>

<h1 align="center">Brevduva</h1>

<p align="center"><b>Mail, calendar, contacts and tasks for your desktop.</b><br>
For any IMAP server and Nextcloud. Fast, private, and it runs entirely on your computer.</p>

<p align="center">
  <a href="https://github.com/martindahlswe/brevduva/releases/latest">Download</a> ·
  <a href="CHANGELOG.md">What's new</a> ·
  <a href="#build-from-source">Build from source</a>
</p>

<p align="center"><img src="docs/screenshots/mail.png" alt="Brevduva's mail view: folders, the message list and an open message"></p>

*Brevduva* is Swedish for carrier pigeon.

## Features

- **Mail** from any IMAP/SMTP server: instant local search, conversations, a Screener for new senders, labels, VIPs,
  filters and vacation replies (Sieve), OpenPGP and S/MIME
- **Calendar, contacts and tasks** from Nextcloud or any CalDAV/CardDAV server, with invitations answered from the mail
- **Works offline**: recent mail and your calendars stay readable, and changes are sent when you're back online
- **Private**: one local database, no network port, passwords encrypted with a key in the system keychain; optional
  summaries come from a language model on your own computer
- **At home on macOS, Windows, KDE and GNOME**: light and dark, the system accent colour, English and Swedish

<table>
  <tr>
    <td><img src="docs/screenshots/calendar.png" alt="Calendar, week view"></td>
    <td><img src="docs/screenshots/dark.png" alt="The mail view in dark mode"></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/compose.png" alt="Writing a message"></td>
    <td><img src="docs/screenshots/settings.png" alt="Settings: themes for macOS, KDE, GNOME and more"></td>
  </tr>
</table>

## Install

Get the package for your system from the [latest release](https://github.com/martindahlswe/brevduva/releases/latest):

| System | Package |
| --- | --- |
| macOS (Apple silicon) | `.dmg`. Not notarized: open it with right-click > Open the first time |
| Windows (x64) | `-setup.exe`. Not signed, so SmartScreen may warn |
| Debian, Ubuntu | `sudo apt install ./Brevduva-<version>-amd64.deb` |
| Debian on 64-bit ARM | From the next release: `sudo apt install ./Brevduva-<version>-arm64.deb` |
| Fedora | `sudo dnf install ./Brevduva-<version>-x86_64.rpm` |
| NixOS, Nix | `nix run github:martindahlswe/brevduva` |

Brevduva updates itself and checks each update's signature (turn it off under **Check for Updates Automatically**).
Nix installs are updated by Nix.

Coming from Brevduva 0.x? Open 1.2.9 once to move your accounts; 1.3 and later show a link to it.

## Your data

Settings, accounts and the searchable copy of your mail live in one folder (**Help > Show Data Folder**):
`~/Library/Application Support/Brevduva` on macOS, `%APPDATA%\Brevduva` on Windows, `~/.config/Brevduva` on Linux.
The mail itself stays on your servers, so a lost folder just means adding your accounts again.

**Nextcloud (optional):** under **Settings > Nextcloud**, connect and approve in the browser. Brevduva gets an app
password (never your own) and adds your calendars, contacts and tasks, file attachments from Nextcloud, and Talk links.

## Build from source

You need Node.js 22+, pnpm, Rust and [Tauri's prerequisites](https://tauri.app/start/prerequisites/) for your system.

```bash
git clone https://github.com/martindahlswe/brevduva.git
cd brevduva
pnpm install
pnpm build                          # the interface
node src-tauri/stage.mjs            # the app's resources
cargo run                           # a development build, with its own data folder
node src-tauri/stage.mjs --bundle   # or a packaged test app, "Brevduva Test"
```

Both builds keep their data apart from an installed Brevduva. [CONTRIBUTING.md](CONTRIBUTING.md) covers the checks,
the code layout and pull requests; [docs/releasing.md](docs/releasing.md) covers releases.

## License

[Apache License 2.0](LICENSE); see [NOTICE](NOTICE) for what's included. Security problems: [SECURITY.md](SECURITY.md).
Nextcloud and Nextcloud Talk are trademarks of Nextcloud GmbH; Brevduva is independent and not affiliated with it.
