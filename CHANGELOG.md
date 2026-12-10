# Changelog

All notable changes to Brevduva are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/). Changes to the mail and calendar app itself are in
[NCMail's changelog](https://github.com/martindahlswe/ncmail/blob/main/CHANGELOG.md).

## [Unreleased]

## [0.12.0] - 2026-12-10

Brevduva now runs on [Tauri](https://tauri.app): a small Rust app around the system's own web view (Safari's engine on
a Mac, Edge's on Windows, WebKitGTK on Linux) instead of a bundled copy of Chromium. The mail, calendar and contacts app
inside is the same as in 0.11.3, and is now part of Brevduva itself rather than taken from NCMail.

### Changed
- **0.11 updates itself to 0.12 as usual, and keeps everything:** accounts, passwords, mail, settings, layout, theme
  and the folder you had open. On Windows the new installer replaces the old app in place. After the second start,
  the files only the old app used (its browser caches and the like) are removed from the data folder.
- **The key that protects your stored passwords moves to Brevduva's own keychain entry** (the login keychain on a Mac,
  the Credential Manager on Windows, the Secret Service on Linux). On a Mac, the first start may ask once whether
  Brevduva may use "Brevduva Safe Storage", and may ask again after an update while the app isn't notarized.
- **Settings and the composer open in windows of their own**, from the toolbar and from the menu.
- **The right-click menu** offers spelling suggestions, Copy Link, and Cut, Copy and Paste, without a browser's items
  such as Back, Reload or Inspect. Spelling is checked as you type on Linux too.
- **Updates from 0.12 on** are checked against the release's signature before they are installed.

### Fixed
- **File > New Message and Ctrl+N (Cmd+N)** did nothing; they open a new message.
- **Windows:** a click on a new-mail notification opens the message, also from the notification centre; and **Make
  Brevduva the Default Mail App** lists Brevduva in Settings' choice for email links.

### Known issues
- The app isn't notarized by Apple or signed for Windows. A copy downloaded by hand needs, on a Mac, right-click >
  Open the first time, and on Windows "More info" > "Run anyway". Updates from inside the app aren't affected.

## [0.11.3] - 2026-12-09

Built on [NCMail 0.11.3](https://github.com/martindahlswe/ncmail/releases/tag/v0.11.3).

### Added
- **A menu bar icon on a Mac, a tray icon on Windows and Linux,** with your unread mail and your next meeting: "4 ·
  Weekly standup in 12 min" next to the icon on a Mac, a count on the icon (and on the taskbar button on Windows)
  elsewhere, with the countdown in its tooltip. Its menu has the next meeting with **Join Meeting**, the rest of today,
  each account's unread mail, New Message and New Event. Turn it off with **Show in Menu Bar** (Brevduva menu) or
  **Show in System Tray** (View menu).

### Changed
- **The header is the window's title bar on a Mac in every theme**, with Brevduva's icon and name after the window
  buttons. The macOS theme keeps its translucent sidebar, and switching to or from it no longer opens the window again.
- **The update notice is a button in the header**, "Update to 0.12.0" (or "Restart to update", or "What's new" after
  an update), which drops the notice down under it. Escape or a click elsewhere folds it away; Later or Close puts it
  away as before.

## [0.11.0] - 2026-12-08

Built on [NCMail 0.11.0](https://github.com/martindahlswe/ncmail/releases/tag/v0.11.0).

### Added
- **Compose in a window of its own:** "Open in a new window" in the composer's header carries on with the message in a
  separate window of the app, which you can move anywhere on the screen and resize. Closing it keeps what was written
  as a draft; "Sending…" with Undo shows in the main window.

### Changed
- **The composer, the event and contact editors and the attachment viewer can be moved and resized** inside the
  window: drag the header to move one, an edge or the corner grip to resize it. Each opens where you left it. The
  composer opens at the bottom right and the rest of Mail stays usable while you write.
- Windows the app opens for its own pages, such as a message written in a window of its own, are full windows of the
  app: a sensible minimum size, the Mac look's window buttons over the page when that look is on, and links to other
  sites still open in the browser. They never show the update notice.

### Fixed
- **Mark all as read** in a folder with more than 20,000 messages failed with "Too many messages at once"; it now
  works however large the folder is.

## [0.10.2] - 2026-12-08

Built on [NCMail 0.10.2](https://github.com/martindahlswe/ncmail/releases/tag/v0.10.2).

### Added
- **Teams and Google Meet meetings in Calendar** look and work like Talk meetings: the event shows a camera, and its
  right-click menu and panel have **Join meeting**, which opens the link in the browser (and from there the Teams app,
  when it is installed). The panel shows where the link goes, the Teams meeting ID and passcode with copy buttons, and
  the first dial-in number. The invitation's standard text is left out of the notes, so only the organizer's own text
  shows. Mail's invitation banner has **Join meeting** for them too.

### Changed
- A cancelled event no longer offers Join meeting in its right-click menu.

## [0.10.1] - 2026-12-08

Built on [NCMail 0.10.1](https://github.com/martindahlswe/ncmail/releases/tag/v0.10.1).

### Changed
- **Your own groups with anyone in them:** a new group is saved on the server at once, in an address book you can
  write to, and it can hold anyone from that server's address books, read-only ones included, such as Nextcloud's
  "Accounts" book of everyone on the server. **Add to group** and **New group…** work on read-only contacts too.
  Nextcloud Contacts in the browser does not show these groups; Apple's Contacts does.
- A group that names someone who can no longer be found says how many.
- Contacts search ignores accents ("emile" finds Émile) and also filters a team's members.

### Fixed
- A new group disappeared when the app was reloaded before anyone was added to it.
- After a search, the contacts list sometimes kept rows that no longer matched, or showed a contact twice.

## [0.10.0] - 2026-12-08

Built on [NCMail 0.10.0](https://github.com/martindahlswe/ncmail/releases/tag/v0.10.0).

### Added
- **Contact groups:** Nextcloud Contacts' groups are listed under their address book with how many are in each. A
  group narrows the list, and search works inside it. A contact shows its groups, and the editor adds and removes
  them. **Add to group** is in a contact's right-click menu, and **New group…**, **Rename group…** and
  **Delete group…** change each member's card on the server, with progress and Undo. Deleting a group never deletes
  its contacts.
- **Write to group** writes to everyone in a group, and typing a group's name in a recipient field offers the whole
  group.
- Groups made in Apple's Contacts on a Mac, iPhone or iPad are listed as groups, not as contacts, and their members
  can be changed.
- Your Nextcloud **Teams** are listed with their members, with **Write to team**, when that Nextcloud has Teams.

## [0.9.3] - 2026-12-07

Built on [NCMail 0.9.3](https://github.com/martindahlswe/ncmail/releases/tag/v0.9.3).

### Changed
- **Contacts in the macOS look** matches Mail there: Mac font sizes, rounded rows with a solid accent-coloured
  selection, hairline dividers, a quiet "Choose a contact" hint, a Mac-style contact card, and smaller address book
  checkboxes that line up with "All contacts".

### Fixed
- In the native Mac window, the contact list and card showed the translucent window behind them, with white or black
  bands across the list. Now only the sidebar is translucent, as in Mail and Calendar.
- Contacts in a narrow window: with no contact chosen, the list has the whole height instead of sharing it with
  "Choose a contact".

## [0.9.2] - 2026-12-07

Built on [NCMail 0.9.2](https://github.com/martindahlswe/ncmail/releases/tag/v0.9.2).

### Added
- **Search in Calendar:** "Search events" in the header finds events by title, place or notes.
- **Dates and times** setting: as the system shows them, a 24-hour clock with the day first, or a 12-hour clock with the
  month first.
- Leaving Settings with unsaved changes asks whether to discard them.

### Changed
- **Readable text on the accent colour:** with the system accent, the macOS, KDE and GNOME looks pick white or dark text
  from how light the accent is. Menus and right-click menus follow the macOS and KDE looks.
- Talk meetings show as a card in the event's Location, with Copy link and Remove meeting, and the event panel has a
  Talk meeting section with Join meeting, the password and the lobby.
- Settings save the same way everywhere, ask before removing or switching off something, and are worded alike.
- Deleting forever is asked the same way everywhere; "Delete all junk" is now "Move all junk to Trash", with Undo.

### Fixed
- Closing the event or contact editor with the close button no longer saves it.
- The composer's trash button deleted a saved draft without asking.
- In Automatic, dropdown lists and date pickers stayed light when the system was dark.
- Menus can be used with the arrow keys, and screen readers announce questions and errors at once.

## [0.9.1] - 2026-12-07

Built on [NCMail 0.9.1](https://github.com/martindahlswe/ncmail/releases/tag/v0.9.1).

### Added
- **Update notices in the window:** a new version that is ready shows "Restart now" in the window itself, and one that
  this copy cannot install (a .deb, or an app outside the Applications folder) shows Download and Release notes. Later
  puts the notice away until there is news. The first start after an update says what changed.
- **Talk meeting options:** choose who can join a new meeting, ask for a generated password, and keep guests in the lobby
  until it starts. The conversation is made when you save the event, and removing a meeting asks whether to delete it.

### Changed
- System notifications about updates are shown only while the Brevduva window is not in front.
- Check for Updates brings the window forward with its notice instead of opening a dialog when it finds a new version.

## [0.9.0] - 2026-12-07

Built on [NCMail 0.9.0](https://github.com/martindahlswe/ncmail/releases/tag/v0.9.0).

### Added
- **Right-click menus in Calendar and Contacts:** open, join, edit, email the attendees or delete an event, make a new
  event at the time you click, and write to, find messages from, copy, edit or delete a contact.
- **Talk meetings for events:** "Add Talk meeting" in the event editor makes a Nextcloud Talk conversation and puts its
  link in the event.
- **More shortcuts:** `Shift+I` marks as read, `v` opens Move to, `b` Snooze and `⌘S` / `Ctrl+S` saves the draft;
  Calendar and Contacts have their own keys. **Shift+F10** opens the right-click menu of whatever has the focus.
- More right-click menus on people and messages: "Find messages from…", "Find messages to…" and "Copy name and address".

### Changed
- The keyboard shortcuts list is grouped by where the keys work and shows ⌘ or Ctrl for your system.

### Fixed
- ⌘C (and ⌘A, ⌘F, ⌘R) in a message opened a new message, a reply or a forward instead of copying or selecting.
- Message keys now act on the checked messages, and work right after clicking a checkbox.
- The Mac's delete key did nothing in the message list.

## [0.8.5] - 2026-12-06

Built on [NCMail 0.8.5](https://github.com/martindahlswe/ncmail/releases/tag/v0.8.5).

### Changed
- **Simpler account setup:** adding an account asks only for the address, password and your name; the servers are looked
  up and tested for you, and "Set up servers manually" opens only when needed.
- **Compose** has icon buttons in its toolbar and send bar, with Send and "Send later" kept together.
- **Settings** show a save bar with Reset only when there are unsaved changes, and the theme picker is grouped into
  Basic, Match your desktop and Colour.
- Clearer empty lists and loading in settings, calendars and contacts; New event and New contact are hidden until a
  calendar or address book is connected.
- Updated dependencies of the mail service.

### Fixed
- The IMAP security choice was cut off in the server settings.

## [0.8.4] - 2026-12-05

Built on [NCMail 0.8.4](https://github.com/martindahlswe/ncmail/releases/tag/v0.8.4).

### Changed
- **Messages follow the look.** A message is shown in the look's colours instead of always on white; in a dark look, a
  message's own colours are turned around (pictures and strong colours stay as they are). **Show original** shows it as
  written, on a white sheet.
- **Settings follow the look**: the settings menu takes the look's sidebar (the macOS, KDE and GNOME sidebars among them),
  on/off settings are switches in the accent colour, and the menu is clearer, with section headings and icons.

## [0.8.3] - 2026-12-05

Built on [NCMail 0.8.3](https://github.com/martindahlswe/ncmail/releases/tag/v0.8.3).

### Fixed
- Large address books, such as Nextcloud's "Accounts" book of every user with photos, could not be read and showed 0
  contacts with "Could not read the server's answer (The connection closed)". Contacts are now fetched a batch at a time,
  and later only new or changed ones are fetched. A server that is too slow is now reported as such.
- One address book that cannot be read no longer stops the others; Settings shows the error next to that book.
- Switching an address book on or off while contacts were being copied now takes effect at once.

## [0.8.2] - 2026-12-05

Built on [NCMail 0.8.2](https://github.com/martindahlswe/ncmail/releases/tag/v0.8.2).

### Changed
- NCMail now shows Calendar and Contacts only in the desktop app (in a browser and inside Nextcloud it is mail, with
  calendars and address books used for invitations and address suggestions). Brevduva keeps the Mail, Calendar and
  Contacts switch and the View menu for them.

### Fixed
- The Mail, Calendar and Contacts switch no longer overlaps the sidebar's edge with the macOS and GNOME looks, and in
  narrow windows those headers no longer keep a sidebar-coloured part.

## [0.8.0] - 2026-12-04

Built on [NCMail 0.8.0](https://github.com/martindahlswe/ncmail/releases/tag/v0.8.0), which includes NCMail 0.7.0.

### Added
- **Contacts.** A Contacts view next to Mail and Calendar: the people in your Nextcloud's address books or any CardDAV
  server's, searched as you type, with Write email; add, edit and delete contacts on the server. (View > Contacts, or
  Cmd/Ctrl+3.)
- **S/MIME certificates you keep on your computer are trusted.** A message signed with a certificate in your keychain
  (macOS), the Windows certificate store (Other People, Personal, Trusted People) or the shared NSS database on Linux
  (`~/.pki/nssdb`, with `certutil` installed) counts as trusted for the addresses that certificate names, and says it
  was found there. The certificates are read again every ten minutes and when you come back to the window.
- **Settings where your system has them**: Brevduva > Settings… (Cmd+,) on a Mac, File > Settings on Windows and
  Edit > Preferences on Linux (Ctrl+,). View > Mail, Calendar and Contacts switch between them (Cmd/Ctrl+1, 2, 3).

### Changed
- **NCMail 0.7.0**: settings regrouped, invitations answered from the message, recipients dragged between To, Cc and
  Bcc, your Nextcloud calendars and address books connected by themselves, and a fix for mail that arrived during a sync
  being skipped. See [NCMail's changelog](https://github.com/martindahlswe/ncmail/blob/main/CHANGELOG.md#070---2026-12-04).

## [0.6.3] - 2026-12-04

Built on [NCMail 0.6.3](https://github.com/martindahlswe/ncmail/releases/tag/v0.6.3).

### Changed
- **Calendar invitations are added without setting anything up.** An invitation that arrives by mail goes into your
  calendar as a tentative entry, with your answer left open: into the calendar chosen for the mail account, or, with
  none chosen, your first calendar that can be written to. Invitations are found in every folder except Sent, Drafts,
  Junk and Trash, and one that could not be added (the calendar or mail server out of reach, as on a laptop that is
  offline) is tried again later.
- **More kinds of invitations**: older vCalendar files (.vcs, from Outlook, Lotus Notes and phones) and meeting requests
  in Outlook's winmail.dat, as well as .ics files.

## [0.6.2] - 2026-12-03

Built on [NCMail 0.6.2](https://github.com/martindahlswe/ncmail/releases/tag/v0.6.2), the NCMail release with the
calendar, offline and desktop work Brevduva 0.6.1 was built from. It also stops reconnecting at once, again and again,
to a mail server whose process crashes on a request for a shared folder's access rights.

### Changed
- **Brevduva names itself as Brevduva, not NCMail**: in the IMAP ID command (what mail server logs show as the
  client), calendar and contacts requests, one-click unsubscribe requests, read receipts and the events it writes.
  Nextcloud now lists the app password made when you connect it as "Brevduva" (it said "Mail").
- The release workflow can sign the macOS app with a Developer ID and have Apple notarize it (see CONTRIBUTING.md); it
  does so once the repository has the secrets for it. This release is still signed ad hoc.

## [0.6.1] - 2026-12-03

The first release as Brevduva, the desktop app that was NCMail Desktop (`apps/desktop` in the NCMail repository),
now a project of its own that builds NCMail from a git submodule.

### Added
- **NCMail as a desktop app** that runs on its own, with no Nextcloud, server or Docker. It bundles NCMail's service,
  its web app and a private PostgreSQL (reachable only through a socket in the app's data folder), keeps the
  encryption key in the system keychain, and adds a dock badge, notifications for new mail, `mailto:` links and native
  save dialogs. A Nextcloud is optional: connect it with Nextcloud's login flow in the browser to attach files from
  it, save attachments to it, and use its contacts and calendars.
- **Calendar and contacts** from your Nextcloud or any CalDAV / CardDAV server, kept as a local copy that works offline.
- **Works offline**: the last 30 days of mail in every folder can be read without a connection, and changes made
  offline (to mail and to the calendar) are sent once the servers can be reached again.
- **Nextcloud Talk meetings and chats** open in Hubbub (at the conversation, with its `hubbub://` links) or the
  Nextcloud Talk desktop app, whichever is installed; with both it asks, with an option to always use the one chosen
  (Settings > General > Nextcloud Talk). With neither, Talk opens in the browser.
- **Native looks**: with the macOS theme the window uses the inset title bar with the traffic lights over a translucent
  sidebar; with the GNOME theme on Linux the header becomes the window's title bar. The macOS, KDE and GNOME themes
  follow the system's accent colour (on Linux read from Plasma's kdeglobals or GNOME's settings) as it changes.
- **Moving over from NCMail Desktop**: the first start moves its data folder to Brevduva's (when NCMail is not
  running) and, on macOS, its key from the "NCMail Safe Storage" keychain item to Brevduva's, after asking once.
- **Automatic updates** from the latest release on GitHub: Brevduva checks a minute after it starts and every six
  hours (Brevduva > Check for Updates…, or Help on Windows and Linux; switch it off with Check for Updates
  Automatically). The package for your system is downloaded, checked against the SHA-256 GitHub reports for it, and
  installed when you quit or choose Restart Now. This works for the macOS app in a folder you can write to (such as
  Applications), the Windows installer and the AppImage; with the .deb, or a copy run from the disk image, it tells
  you about the new version and opens its release page.
- A new icon: a carrier pigeon with a letter.

[Unreleased]: https://github.com/martindahlswe/brevduva/compare/v0.12.0...HEAD
[0.12.0]: https://github.com/martindahlswe/brevduva/compare/v0.11.3...v0.12.0
[0.11.3]: https://github.com/martindahlswe/brevduva/releases/tag/v0.11.3
[0.11.0]: https://github.com/martindahlswe/brevduva/releases/tag/v0.11.0
[0.10.2]: https://github.com/martindahlswe/brevduva/releases/tag/v0.10.2
[0.10.1]: https://github.com/martindahlswe/brevduva/releases/tag/v0.10.1
[0.10.0]: https://github.com/martindahlswe/brevduva/releases/tag/v0.10.0
[0.9.3]: https://github.com/martindahlswe/brevduva/releases/tag/v0.9.3
[0.9.2]: https://github.com/martindahlswe/brevduva/releases/tag/v0.9.2
[0.9.1]: https://github.com/martindahlswe/brevduva/releases/tag/v0.9.1
[0.9.0]: https://github.com/martindahlswe/brevduva/releases/tag/v0.9.0
[0.8.5]: https://github.com/martindahlswe/brevduva/releases/tag/v0.8.5
[0.8.4]: https://github.com/martindahlswe/brevduva/releases/tag/v0.8.4
[0.8.3]: https://github.com/martindahlswe/brevduva/releases/tag/v0.8.3
[0.8.2]: https://github.com/martindahlswe/brevduva/releases/tag/v0.8.2
[0.8.0]: https://github.com/martindahlswe/brevduva/releases/tag/v0.8.0
[0.6.3]: https://github.com/martindahlswe/brevduva/releases/tag/v0.6.3
[0.6.2]: https://github.com/martindahlswe/brevduva/releases/tag/v0.6.2
[0.6.1]: https://github.com/martindahlswe/brevduva/releases/tag/v0.6.1
