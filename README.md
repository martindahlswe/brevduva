<p align="center"><img src="build/icon.png" width="128" height="128" alt=""></p>

# Brevduva

**Mail, calendar and contacts on your desktop, for Nextcloud and any IMAP server.** *Brevduva* is Swedish for carrier
pigeon.

Brevduva is [NCMail](https://github.com/martindahlswe/ncmail) as a desktop app that runs on its own: no Nextcloud,
server or Docker needed. Add your IMAP/SMTP accounts and go. If you use Nextcloud, connect it to attach and save files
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

Packages for macOS, Windows and Linux (AppImage and deb) are attached to each
[release](https://github.com/martindahlswe/brevduva/releases). The macOS app is not notarized yet: open it with
right-click > Open the first time.

Brevduva updates itself from the latest release here: it checks a minute after it starts and every six hours, downloads
the package for your system, checks it against the SHA-256 GitHub reports for it, and installs it when you quit (or
choose **Restart now** in the notice at the bottom of the window). On macOS keep the app in a folder you can write to,
such as Applications. The .deb package (and a copy run straight from the disk image) only tells you about the new
version, with a Download button. After an update the window says once what changed. Switch the checks off with **Check
for Updates Automatically** in the Brevduva menu (Help on Windows and Linux).

## Private by design

Everything runs on your computer and only for you:

- **A private PostgreSQL** (bundled) keeps the searchable copy of your headers. On macOS and Linux it listens on no
  network port, only on a socket in the app's data folder.
- **The NCMail service** runs in single-user mode in a child process, on a loopback port. It answers only requests that
  carry a random token the app hands it at each start, so other programs and web pages on the machine cannot use it.
- **Passwords and cached mail** are encrypted with a key kept in the system keychain.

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

Brevduva is an Electron shell around its own UI (`ui/`, React, which started as NCMail's web app) and NCMail's service
(`apps/api`, from the [`ncmail`](ncmail) git submodule), on the way to a Rust and Tauri app of its own
([docs/rust-tauri-plan.md](docs/rust-tauri-plan.md)). The few places where the desktop differs are marked by the
desktop token (`ncmail/apps/api/src/desktop.ts`) and the bridge in `ui/src/embed.ts`.

| | |
| --- | --- |
| `src/main.ts` | starts PostgreSQL and the service, opens the window, menus, notifications, dock badge, `mailto:` |
| `src/talk.ts` | finds Hubbub and Nextcloud Talk and opens meeting links in them |
| `src/linuxlook.ts` | the KDE and GNOME accent colours |
| `src/migrate.ts` | moves data over from the app's earlier name, NCMail Desktop |
| `src/update.ts`, `src/updater.ts` | updates from the latest GitHub release |
| `src/notice.ts`, `src/noticeview.ts` | the update notice in the window, drawn from `src/preload.ts` |
| `scripts/build.mjs` | bundles the window scripts and the service; `--stage` prepares packaging |
| `electron-builder.config.cjs` | the packages for each system |

## Build

You need Node.js 22 or later, pnpm and git.

```bash
git clone --recurse-submodules https://github.com/martindahlswe/brevduva.git
cd brevduva
pnpm install
pnpm start        # build and run
pnpm dist         # package for this system, into release/
```

`dist` builds for the system you run it on (a DMG and zip on macOS, AppImage and deb on Linux, an installer on Windows)
with that system's PostgreSQL binaries. The macOS build is signed ad hoc; to sign it with a Developer ID and notarize it,
see "Signing and notarizing the macOS app" in [CONTRIBUTING.md](CONTRIBUTING.md).

`pnpm test` runs Brevduva's own tests; `pnpm test:app` starts the built app in a data folder of its own and checks that
it comes up and finds a newer release (from a stand-in for GitHub); `pnpm test:ncmail` starts NCMail's test servers
(Docker) and runs its API tests, which include the desktop mode.

To build against a newer NCMail, update the submodule (`git -C ncmail pull`) and commit the new submodule commit.

## Where things are

| | |
| --- | --- |
| Data, database and key | `~/Library/Application Support/Brevduva` on macOS, `%APPDATA%\Brevduva` on Windows, `~/.config/Brevduva` on Linux (Help > Show Data Folder) |
| Logs | the `logs` folder in there (Help > Open Logs Folder) |
| Development builds | `Brevduva (development)`, kept apart from the installed app |

Back up the data folder to keep your settings. The mail itself stays on your mail servers; if the folder is lost, add
the accounts again and they sync back. The key in the keychain is needed to read the stored passwords, so a copy of the
folder on another computer asks for the passwords again.

**Coming from NCMail Desktop?** The first start of Brevduva moves its data folder over (quit NCMail first). On macOS it
then asks once for access to the keychain item "NCMail Safe Storage": choose **Allow** so your stored passwords and
cached mail stay readable. After that you can delete the NCMail app.

## License

Brevduva is licensed under the [Apache License 2.0](LICENSE); see [NOTICE](NOTICE) for the software it includes.
Nextcloud and Nextcloud Talk are trademarks of Nextcloud GmbH; Brevduva is an independent project and is not
affiliated with or endorsed by Nextcloud GmbH.
