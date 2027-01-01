# Changelog

All notable changes to Brevduva are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.10.0] - 2027-01-01

### Added

- On a phone, Settings has a page called App and updates, with what a computer has in Brevduva's menus: checking for
  updates, making Brevduva the default mail app, the icon in the system tray, reloading the window, the logs and data
  folders, Brevduva on GitHub, the open-source licences, and Quit.

### Changed

- The phone layout has no row of menus (File, Edit, View…) above it on Linux and Windows, which leaves more room for your
  mail. In a wider window the menus are there as before.

## [1.9.0] - 2027-01-01

### Added

- A layout for phones, such as one with Plasma Mobile: in a window as narrow as a phone's screen, Mail, Calendar, Contacts
  and Tasks are tabs at the bottom and the folders slide in from the side. An open message has Reply, Archive and Delete
  within reach of your thumb, the calendar shows three days at a time, and Settings is a list you go into. You can try it
  on a computer too: make the window narrow.
- Linux: a package for 64-bit ARM computers and phones with Debian 13 (`arm64.deb`), for example a phone with Plasma
  Mobile. It updates itself like the other packages.

### Changed

- Brevduva's window can be made smaller than before, down to the width of a phone.

### Security

- Linux: two more ways for another program on the same computer to cut Brevduva's connection to the desktop, and so stop
  its notifications, are closed (the package zbus is updated to 5.19.3).

## [1.8.3] - 2027-01-01

### Fixed

- Deleting a message without a connection said it was deleted forever, although it was moved to Trash. The same could
  happen with a connection on some mail servers.
- Mac: opening Brevduva when it already ran, by a mail link for example, could now and then take three seconds and start a
  second copy, as macOS didn't tell the running copy that all had been sent.
- Linux: Brevduva's windows have its icon when you switch windows with Alt+Tab under Wayland, in KDE for example, instead
  of the desktop's standard one.

## [1.8.2] - 2026-12-29

### Security

- Linux: another program on the same computer can no longer cut Brevduva's connection to the desktop, which stopped its
  notifications until it was restarted (the package zbus is updated to 5.19.1).

### Changed

- The macOS theme follows the calmer look: the main button and the selected message or contact are a soft wash of the Mac's
  accent colour instead of solid blue or plain white, Send and its arrow are one button, and links and red buttons are
  easier to read.
- The KDE theme follows too: a soft main button instead of a bright one, one look for the selected row in mail, contacts
  and tasks, tick boxes in their full size, and links, today's date and red buttons that are easier to read.
- The GNOME theme too: a soft main button, one look for the selected row, lighter text on the other buttons, lower folder
  rows so that more folders fit, tick boxes in their full size, and links and red buttons that are easier to read. The bar
  over ticked messages says how many they are again, the calendar's views stay on one line, and in dark mode the cards in
  Settings stand out from what is behind them.
- The Denim theme is clearer on its dark blue: the open folder and the New message button stand out more, the colours of
  labels, calendars and task lists are lighter there, red text can be read, and the text on the pages is a little darker.
- The Sapphire theme has a slightly deeper, calmer blue, and the same clearer button, open folder, colours and text as
  Denim.
- The Quartz theme has a lighter sidebar, a clearer open folder and darker text.
- In dark mode, menus, dialogs and the window you write in are lighter than the page behind them, in every theme, and the
  page behind a dialog is darker. An empty tick box no longer looks darker than what it lies on.
- In the Indigo and Onyx themes, the open folder and the label colours are clearer. Onyx is also blacker, so it no longer
  looks like the Dark theme.
- The folder list is calmer and easier to read. All icons stand in one column, the highlight covers the whole row, and
  more folders fit. A folder with unread mail has its name and its number in bold, without the blue icon and the grey
  shape. A closed folder with unread mail in its subfolders shows a quiet number: point at it to see which they are, or
  click it to open them.
- With several mail accounts, the account's name above the folders is also where you change account, instead of a box
  above it with the same name. It stays in place while the folders scroll.
- Buttons, switches and chosen tabs share one softer look: a light wash of the accent colour. The main button in a view
  (New message, Send, Save) is a little stronger and has a thin edge in the accent colour.
- The message list is quieter: labels are a soft tint of their colour, the number of messages in a conversation is a plain
  number after the names, and the checkbox takes the place of the sender's picture instead of lying on it.
- With messages selected, the bar above the list stays on one line; the actions used less are under "…".
- The first words of each message, in the list with previews and in closed messages of a conversation, no longer need the
  text index: they come from the messages kept on this computer. Signed and encrypted mail shows none.
- In a conversation, closed messages are one quiet line each, so the open one stands out.
- An invitation shows its title, time, place, people and answer under each other, with the buttons last.
- The window for writing is calmer: From, To, Subject and the text are lines under each other instead of boxes, and the
  line you write in turns blue. A plain-text message says so on one line.
- Save, Send, Add and Save draft are grey until there is something to save, send or add, and then stand out.
- The calendar shows weekends in a soft tint, an event over several days as one bar, and only the start of an event where
  the end doesn't fit. A place that is a link is short, with a Join button.
- Tasks stand under Overdue, Today, This week, Later and No date. Completed ones are shown and hidden below the list.
- Contacts: a tighter list, a shorter row of buttons (Export is under "…"), and a new contact starts without empty headings.
- A few texts in the calendar that were always in English now follow your language.
- Settings: what a setting does stands to the left and its control to the right, with fewer lines and shorter texts. Where
  an account's invitations go is one choice, saved at once. Smart features show one switch until you turn them on.
- Menus have no empty column when nothing in them is ticked, and the list's View menu shows whole without scrolling.
- In dark mode the chosen tab (Mail, Calendar…) is lighter than the others instead of darker.
- Shift+Delete or Shift+Backspace deletes messages forever, without putting them in Trash. It asks first, as this cannot be
  undone. The keys can be changed in Settings › Keyboard.
- A standard folder whose name is in capitals on the server, such as SPAM, is shown as Spam. Its name on the server stays.

### Fixed

- The headings Labels and Saved searches disappeared from the folder list when it was longer than the window.
- Changing account kept the first account's opened folders open in the second one's folder list.
- The question mark in the search field is always at the right edge. The ✕ that clears the search stands to its left.
- After a question was answered or cancelled, the keyboard could end up in the search field, so the next shortcut was typed
  there instead.

## [1.8.1] - 2026-12-24

### Fixed

- The number of unread messages in the folder list is easier to read: dark on light grey (light on grey in dark mode)
  instead of on the strong accent colour. The number for unread mail in subfolders has a thin grey outline.

## [1.8.0] - 2026-12-23

### Changed

- The folder list shows clearly where unread mail is: the folder's name is bold and its number filled. A closed folder
  with unread mail in its subfolders has an outlined number: point at it to see which they are, or click it to open them.

### Security

- Adding an account: when you change the email address, the mail servers found for the address before are dropped and
  the new address is looked up. Servers you entered yourself stay.
- The check of links in a mail reads every web address the way it is opened, however it is written.
- Address fields: a complete address you type is added as you typed it when you press Enter or Tab. Use the arrow keys
  or click to choose a suggestion instead.
- Forwarding an encrypted message starts out encrypted, as a reply does. Answers to encrypted mail with a hidden
  subject keep the subject hidden.
- Signed mail shows exactly the part that was signed. With several layers of encryption or signatures, the least good
  result is shown.
- Encryption keys that only came with mail are also looked up in the provider's directory, when looking up keys is on.
- Links that don't go where they say open only from the warning above the message, after a question.
- Names, addresses and file names always show in the right order, whatever characters they contain.
- Files saved from mail are marked as downloaded, so macOS and Windows ask before opening a program.
- Sender checks count only when they surely come from your own mail server. In a new or nearly empty account, senders
  can show as not checked until enough mail has arrived. Settings says when that is so, and you can enter the server's
  name there.
- Smart features leave out, or warn about, mail whose sender may be forged, and handle messages with very long unbroken
  text.
- Mail whose formatting would take unreasonably much memory is shown as plain text.
- A folder with messages that the server describes wrongly is synced all the same.
- Invitations: your answer is read the same way everywhere, however the invitation is written.
- Calendar and contacts servers on the internet must use https, as Nextcloud already had to. Servers on your own network
  can still use http, Nextcloud too, now also under a short name such as `nas` or a VPN address. A server on the
  internet saved with http stays in Settings with a message: disconnect it and add it again with https. Changes to its
  calendars and contacts that weren't sent yet are lost then.
- Events with extremely demanding repeat rules or time zones no longer slow the app down, and calendars with unusually
  large time zones are refused with a clear message.
- One very large contact card no longer keeps the rest of the address book from being copied.
- Changing the Nextcloud address signs out of the old Nextcloud.
- On macOS, Brevduva always starts, even if another program is in the way of its start signal.

## [1.7.2] - 2026-12-22

### Changed

- **A tidier header above a conversation.** It is two lines instead of three: the subject without "Re:" and without a
  mail server's [External] mark, which is a small label beside it, and under it who takes part, by name, and how many
  messages there are. The order (newest or oldest first), Expand all and Delete conversation are together on the right;
  point at an icon to see its name. In a narrow pane it shows how many people instead of their names.

## [1.7.1] - 2026-12-22

### Removed

- Apple Intelligence is no longer a model to choose for the smart features (added in 1.7.0). The other models work as
  before. If you had chosen it, choose or download another in Settings › Smart features.

## [1.7.0] - 2026-12-21

### Added

- **Catch up.** With smart features on and a few unread messages in the Inbox, a line at the top of the list opens
  Catch up in the reading pane: the newest unread messages (up to 12), a line each, under Needs a reply, Dates and FYI.
  Newsletters, no-reply senders and mail that may be forged go under FYI from their headers, without the model, and can
  be marked read at once. A line opens its message.
- **Add a proposed meeting to the calendar.** When a message proposes a meeting or a time ("Thursday next week at 2",
  "torsdag 7 januari kl 14–15"), a quiet line under the sender shows it with whether you're free, and offers Add to
  calendar, Edit… (the usual event form, filled in) and Not now. The model only points at the message's words; the day
  and time are worked out from them by the app, from the day the message was sent, and an end time nobody named is marked
  as guessed.
- **Before this meeting.** An event's details in the calendar offer Prepare: a few lines from your recent mail with
  the meeting's people about it (what is to be discussed, open questions, amounts and dates), with the messages they come
  from, which open on a click. The app chooses the mail by plain rules (the people, the words of the meeting's name, the
  last 90 days); the model only writes the lines, and a line the mail says nothing of is left out. With a Nextcloud
  connected, files there named like the meeting are listed too (found by Nextcloud's own search), and open on a click.
- **Search by meaning.** Settings › Smart features › Search by meaning: a small model (Qwen3 Embedding 0.6B, 0.6 GB,
  downloaded only when you press Download) reads each message once, newest first, in the background, so a search also
  shows the messages closest in meaning under its results ("the heating at the summer house" finds "heat pump for the
  cottage", in Swedish or English). It reads the subject, the sender and the start of the text where "Search inside
  message text" is on. The word search stays as it is. Turning it off deletes what it read. On battery it reads only
  new mail; the older mail waits until the computer is plugged in. The database gets a new
  table for it (migration 34).
- **Filters in plain words.** Settings › Filters › Describe a filter: write what you want ("Put invoices from
  kraft-example.test in Bills and mark them read") and the smart model turns it into a rule of the editor's own kind,
  shown as When and Then. Brevduva checks it with its own Sieve code, keeps only tests and actions your words ask for,
  says what a filter can't do (amounts, deleting, forwarding, replying, attachments) and tries the rule on the last
  year of your mail before you add it. Add puts it in your filter list unsaved; Save there saves it as any rule.
- **Copy to folder in filters.** A filter can now put a copy of a message in a folder and leave it where it is (and go
  on to later rules). Choose Copy to folder in the editor, or write "copy … to" in plain words. Your mail server needs
  the Sieve copy extension, as it already does for Send a copy to.
- **New contact details from signatures.** When someone in your contacts signs a message with a phone number, title
  or company their card doesn't have, a line under the sender says so ("New in Erik's signature: mobile number and
  title"). Review… shows each with a box to tick, and Update contact saves the card the usual way. Phone numbers are
  read by Brevduva's own code, and the model only picks out the title and company, which must be the signature's own
  words. A signature seen before isn't read again. "Never for …" stops it for that person.
- **What's new in a conversation.** A conversation you had read part of, with new messages since, gets a What's new
  button next to Summarize. It sums up only the new messages, with the last one you read as background, so it doesn't
  repeat what you already know.
- **Each smart feature can be turned on or off on its own** in Settings › Smart features: summaries and suggested
  replies, What do I need to do?, writing help, translating messages, search in plain words, Catch up, Before this
  meeting, filters in plain words, new contact details from signatures, and the offer to add meetings to the calendar (the one that runs by itself when you open a message). A feature that is off shows no
  button or line anywhere and never gives your mail to the model.

- **Apple Intelligence as a model for the smart features, on Macs that have it.** On a Mac with Apple silicon and
  macOS 26 or later, Settings › Smart features offers "Apple Intelligence (on this Mac)": Apple's own model, built
  into macOS, so there is nothing to download. Every smart feature works with it: summaries and What's new, suggested
  replies, What do I need to do?, writing help and translating, search in plain words, Catch up, Before this meeting,
  filters in plain words, contact details from signatures and meetings to add to the calendar. Only the model on your
  Mac is used, never Apple's servers (Private Cloud Compute): your mail is not sent to Apple or anyone else. When it
  can't be used, Settings says why and what to do, for example to turn Apple Intelligence on in System Settings, or
  that its model is still being downloaded by macOS. A translation into a language it doesn't write (Finnish, for
  one) says so. Other computers, and older macOS, work as before.
- **Newest message at the top or at the bottom of a conversation.** Settings › Reading has "In an opened
  conversation": oldest first with the newest at the bottom (as before), or newest first at the top. A button above
  every opened conversation switches it too, and the choice is remembered.

### Fixed

- Smart features turned on (or a model downloaded) in the Settings window work in the mail window at once, without
  restarting the app.
- Quitting the app on a Mac with the smart features' model loaded no longer ends in a crash: the model is let go
  first.

## [1.6.4] - 2026-12-21

### Fixed

- In the hour the clocks go back, the menu bar takes a time like 02:30 as the first 02:30 (still summer time), not the second, matching the rest of the app; a time in the hour the clocks skip is read an hour on.

## [1.6.3] - 2026-12-20

### Security

- Libraries for zip files, server lookups, the database and encryption (OpenPGP and S/MIME) are updated to versions
  with known security problems fixed. The app no longer includes the zip library at all: updates never needed it.

## [1.6.2] - 2026-12-20

### Changed

- **Settings are easier to find.** A search field at the top of Settings finds any setting by its name or by the words
  you'd look for it with, in English or Swedish ("vacation", "dark mode", "IMAP", "semester"). Choosing a result opens
  its page and points at it.
- **One topic per page.** Notifications, Privacy, Appearance and Keyboard each have a page of their own, instead of
  two shared pages. Links to the old pages still open the right one.
- **Nextcloud in one card.** With one Nextcloud, its address, how it's connected and one Disconnect button share one
  card. With several, the main one is marked and holds its address. The choice of app for Talk now sits under Talk.
- **Settings few people need are folded away** as Advanced: the mail server name, extra connections for other
  folders, and an account's port and security. They open by themselves when they're set to something other than the
  usual, for example a connection that isn't encrypted.
- Smart features has one button to choose a model file you already have, with typing its path folded away. Short
  lists keep their buttons on the same line as each item. In quiet hours, the days you pick are filled in.

### Fixed

- **The app's own settings no longer disappear when a server doesn't answer.** If the mail service couldn't be
  reached, Settings › Notifications hid quiet hours, reminders and VIPs, and the Settings window stayed blank. Now
  only the setting that needs the server says so, with Try again, and the rest can be changed as usual.
- Cards that load from a server (the mail server name, keys and certificates, calendar servers, reminders, subscribed
  calendars) show that they're loading, and if loading fails they offer Try again, instead of an error that only
  leaving the page could clear. Keys and certificates no longer show a loading placeholder forever after an error.
- An account's name, address and servers are saved together with one Save bar, and leaving with unsaved changes
  asks first, also for the mail server name.
- Sync and search: large numbers show with separators in English ("18,240"), and the extra connections choice is
  hidden for servers that report every folder's changes by themselves, where it changes nothing.
- Buttons such as Remove and Rename in lists say which item they act on, for screen readers.
- Texts say "Brevduva" instead of "Mail", and Swedish says "Allmänt" for Preferences.

## [1.6.1] - 2026-12-20

### Removed

- The option to follow your Nextcloud's theme, which never worked in Brevduva, is gone. The colour themes under
  Settings › Appearance are unchanged.
- The old NCMail environment variables are no longer read: NCMAIL_AUTHSERV_ID (use BREVDUVA_AUTHSERV_ID instead),
  NCMAIL_TRUSTED_CERTS and NCMAIL_TRUSTED_CERTS_SOURCE (the app itself tells Brevduva where the computer's
  certificates are).

### Fixed

- **A message moved while offline is no longer lost when its folder is deleted elsewhere.** If you moved mail into a
  folder while the server couldn't be reached, and that folder was deleted (for example in webmail) before Brevduva
  reconnected, the message disappeared from Brevduva although the server still had it. It now stays where it was.
- **Repeating events follow the calendar standard (RFC 5545)** in a few rare cases. An event repeating yearly from
  29 February comes only in leap years, not on 1 March. An event with extra dates (RDATE) but no repeat rule also
  shows on its own first date. An event with several repeat rules goes on after one of them ends. A time that the
  clocks skip in spring (02:30 on the night summer time starts) moves forward to 03:30 instead of an hour early.
  Calendars on a Nextcloud connection follow Nextcloud's server instead, so they show the same dates its reminders
  use: the same as above, except that only an event's first repeat rule counts.
- **Odd characters in a link or a download's name no longer crash Brevduva.** A brevduva: link or a file name with a
  percent sign followed by a non-English letter made the app quit, and some sequences were read wrongly.
- **Damaged certificates and key files no longer crash Brevduva.** A signed message carrying a certificate with an
  empty extension, or an imported key file with an unusual letter in its header, made the app quit; an RSA key with an
  empty number showed a nonsense size when imported. Such input is now refused or described plainly.
- **The window keeps its size on Windows and Linux.** It grew a little at every start, because the size was saved
  with the title bar and frame but restored without them.
- **The main window comes back after it's closed** while a message you're writing or Settings is still open. The
  tray's Open, a notification, a mailto: link and the New Message shortcut did nothing until Brevduva was restarted.
- **"Brevduva x is available" shows once per version** in copies that can't update themselves (Nix, or an app run
  from Downloads or a disk image), instead of every six hours even after "Later".
- If the computer's certificate store can't be read, the certificates Brevduva trusts stay as they were, instead of
  being emptied until the next good read.

### Security

- An old copy of the Nextcloud app password, left behind in the database when 1.5.0 moved to several Nextclouds, is
  now deleted when Brevduva starts.
- Tighter checks on requests inside the app's windows, and on signed and authenticated mail.

## [1.6.0] - 2026-12-19

### Added

- **Subscribed calendars.** Paste the address of a calendar you want to follow, such as public holidays, school terms,
  a team's fixtures or an on-call rota (https:// or webcal://), with "Subscribe to a calendar…" under the calendar
  list or in Settings › Calendars and contacts. Its events show in the calendar under "Subscribed", read-only, in a
  colour of their own, and are checked for changes every hour (or now, with Refresh now). Subscriptions can be renamed,
  hidden and removed. The database gets a mark for subscribed calendars and what each calendar's server lets you share,
  so going back to 1.5 afterwards is not possible.
- **Writing help on this computer.** With the smart features on, the composer has a Writing help menu: draft a reply
  (optionally saying what you want to answer), make the text shorter, correct and clarify it, make it more formal or
  friendlier, or translate it. It works on the selected text, or on what you wrote above the signature. The model's
  text is shown first; nothing goes into the message until you choose "Use this". Messages get "Translate…" in their
  More menu. Everything runs on this computer, like the summaries. How good the text is depends on the model you
  chose: the small default model writes good English, but its Swedish is rough, so read and correct it before sending.
- **Sharing calendars, where the calendar server offers it.** On a Nextcloud (or another server that says it allows
  it), a calendar's menu has "Share…": share it with people and groups on the same server, each able to view or edit
  it, and publish it as a public read-only link, with its web page, an address to subscribe to and code to embed it.
  Settings › Calendars and contacts lists your booking pages from Nextcloud's Calendar app, to copy and send; they are
  made and changed in Nextcloud. Calendars on servers without sharing look as before.
- **How much mail is kept for reading offline.** Each account's Sync and search settings have a "Reading offline"
  card: keep the last 30 days (as before), 3 months, a year or all synced mail, and whether messages with large attachments
  are kept too.
- **Message in Talk.** People who have an account on your Nextcloud get "Message in Talk" on their contact card and
  "Message … in Talk" when you right-click them in a message. It opens your Talk conversation with them (in Hubbub,
  Nextcloud Talk or the browser, as Join meeting does), and Talk starts one if you have none yet. Brevduva knows who is
  on your Nextcloud by asking it for an exact match on their email address, as Talk does when you start a
  conversation. A Nextcloud that is set to find no one by email address shows nothing.
- **People's status from Nextcloud.** A dot on the picture of people on your Nextcloud shows whether they are online,
  away, on do not disturb or busy: in the contact list, on the contact card and on the sender of a message. Their
  status message (and when it ends) is shown on their contact card. Offline shows no dot. Their own Nextcloud settings
  decide what you see. Turn it off with "Show people's status from Nextcloud" under Settings › Nextcloud.
- **Share to Talk puts the sender first.** When the sender of a message is on your Nextcloud, "Share to Talk…" offers
  your conversation with them at the top of the list, marked "(direct conversation)". If you have none yet, Talk starts
  it when you share.

## [1.5.1] - 2026-12-18

### Fixed

- **Talk meetings and chats open in Hubbub or Nextcloud Talk again.** Since the move to Tauri (0.12.0) Join meeting,
  "Open chat" and Talk links in mail always opened in the browser, and Settings › Nextcloud said neither app was
  installed even when one was. Brevduva again finds Hubbub (which opens at the conversation itself) and the Nextcloud
  Talk desktop app. Nextcloud Talk still can't be opened at a conversation by another app, so Brevduva starts it (or
  brings it forward) and copies the conversation's link to paste into any chat there; where the link can't be copied
  (Linux without wl-copy, xclip or xsel), the message has a Copy link button. With both apps installed Brevduva asks
  which one, with "Always use this app"; the choice can be changed under Settings › Nextcloud. With neither, Talk
  opens in the browser as before.

## [1.5.0] - 2026-12-18

### Added

- **More than one Nextcloud.** Under Settings > Nextcloud, "Add another Nextcloud…" connects a second one (or more)
  with the same sign-in in your browser. Each one gets a card with its name, address and the mail accounts that use
  it, and can be renamed, made the main one or disconnected. Each mail account uses one Nextcloud for attaching and
  saving files, Talk, "Add to contacts" and turning mail into tasks or events: the main one, unless you choose another
  under the account's Account and servers (a Nextcloud on the account's own domain is suggested there). The Files
  picker opens on the account's Nextcloud and can switch to another. Calendars and contacts can come from every
  Nextcloud, and Talk meeting links on any of them are recognised. With one Nextcloud everything looks as before.
  The database gets a list of Nextcloud connections and a choice per mail account; your existing connection moves into
  the list as the main one, so going back to 1.4 afterwards is not possible.
- **Filters through Nextcloud when the mail server's filter service is blocked.** Some networks don't let Brevduva
  reach the mail server's Sieve service (port 4190), while your Nextcloud can. If the Nextcloud the mail account
  uses (the main one, or the one chosen under the account's Account and servers) has the account in Nextcloud Mail
  with filters (Sieve) switched on, Brevduva now reads and saves your filters and out-of-office reply through
  it, and Settings › Filters says so with "Filters go through your Nextcloud". The filters still run on your mail
  server. Brevduva tries the direct way first and uses Nextcloud only when the mail server can't be reached; under
  Connection to the Sieve service you can choose "Only directly" or "Only through Nextcloud" instead. Filters and
  out-of-office replies you made in Nextcloud Mail itself are kept. If the filters were changed in Nextcloud Mail
  after you opened them here, nothing is overwritten: you choose to see their version or save yours. When Sieve is
  switched off for the account in Nextcloud Mail, Settings offers to switch it on, with the login Nextcloud Mail
  already has. Your mail password is never sent to Nextcloud. A mail account set to use no Nextcloud gets no
  fallback. Needs the Mail app in your Nextcloud.

## [1.4.0] - 2026-12-18

### Added

- **More columns can be resized.** Drag the divider beside the calendar list, the event panel, the task lists, a
  task's details, the address books, the contact list and the list in Settings to make them wider or narrower, as you
  already could for the folders and the message list. Each width is remembered; double-click a divider to put it back.
- **The reader says when mail was forwarded to you from another address.** When another mailbox of yours passes its
  mail on to the address you read in Brevduva (an Office 365 forwarding rule, say), a quiet line under the sender now
  reads "Forwarded to you from name@other.example · replies go from you@example.com", so you can tell why the sender
  wrote to a different address and which of your addresses a reply goes out from. It is told from what the
  forwarding server writes in the message (Resent-From, Exchange's rule header, X-Forwarded-For), so mailing lists,
  copies sent to you as Bcc and your own aliases don't get the line. Messages you have opened before get it the next
  time you open them.

### Changed

- **Deleting a message opens the next one.** Deleting, moving, archiving, snoozing or reporting the open message now
  opens the message below it in the list (or the one above, if it was the last), instead of leaving the reading pane
  empty.
- **Less data to and from the mail server when it supports compression.** Many mail servers (Dovecot, Gmail and
  others) can compress what goes over the connection. Brevduva now asks for that whenever the server offers it, so
  folder lists, message lists, mail you open and mail you save take less of your network. In our tests the first
  download of a mailbox was about half the size, and plain text mail far smaller. It also works on encrypted
  connections and for large attachments. Nothing needs to be set: with a server that doesn't offer it, everything
  works as before.

### Fixed

- **Mail forwarded by an Office 365 rule is filed as mail from people.** Exchange marks every message a forwarding
  rule passes on as automatically generated, so with the split inbox on, a colleague's mail forwarded from your other
  mailbox was put with the notifications. Such mail is now sorted by its other headers, as if it had come straight
  to you. Mail Brevduva fetched before keeps the tab it was given.
- **Quiet hours show times the way you chose in Settings.** The From and to times under Notifications > Quiet hours
  used the system's clock, so they showed AM and PM even with a 24-hour time format. They are now picked as hour and
  minute (and AM or PM on a 12-hour clock) in the app's own time format, like every other time in Brevduva. The
  hours you had set stay as they were. The section also has more room: "Evenings of" and "All day on" sit above
  their days instead of squeezed beside them.
- **Event and task times also follow your time format.** The start and end times when you create or edit an event,
  when you make an event from a message, and a task's due time had the same problem: they used the system's clock
  instead of the time format chosen in Settings. They now use the same hour and minute choices as quiet hours. A
  task's time can still be left empty with "–".
- **Swedish: texts that were still in English are now translated.** With Brevduva in Swedish, some messages still
  came in English. For example, the outbox said "The outgoing mail server … refused the connection on port 587. Check
  the port." after a message could not be sent. Now these are in Swedish too: connection and security errors, and
  messages about folders, address books, calendars and certificates. Also translated: the dial-in label of Teams
  meetings, file dialogs, the tray's events without a title, and the day and month names in reminders. A test now
  fails if a text the app shows has no Swedish version.
- **The checkbox for selecting messages is no longer cut off.** With the macOS, GNOME or KDE look, the message
  list's rows sit a little in from the edge, but the selection checkbox did not move with them, so its white circle
  hung over the rounded edge of the open message. The checkbox now moves in with the row. Without sender pictures,
  and in the Compact and Table layouts, it is now a plain checkbox without the white circle behind it, which also
  stops it covering the dot that marks unread mail.
- **Folders on servers that keep them all under "INBOX." are at the top level.** Some mail servers (Courier, Cyrus and
  many web hosts) keep every folder inside Inbox, as "INBOX.Projects". The sidebar showed all your folders tucked
  under Inbox, a folder made at the top level or dragged onto the account's name appeared inside Inbox, and paths read
  "INBOX/Projects". Your folders now sit at the top level beside Inbox, as other mail apps show them, and paths read
  "Projects" in the sidebar, the Move to and Copy to menus, the toasts and the filter folder choices. Creating,
  renaming, nesting, moving back to the top level, deleting and Undo all work there. Since a folder put in Inbox
  would land at the top level on these servers, Inbox is not offered as a place to move or create folders.
- **New mail shows up at once again after you make, rename or delete a folder.** With Dovecot, used by many mail
  hosts, new mail in a folder could take up to 30 seconds to appear after a folder had been made, renamed or
  deleted (by Brevduva or another mail app), and also after ten quiet minutes. Brevduva asked the server again on the
  same connection to report changes, and Dovecot then only reported them every 30 seconds. It now asks on a fresh
  connection, and new mail appears within about a second.
- **New mail in a folder with å, ä or ö in its name no longer makes Brevduva check every folder.** Dovecot names such
  a folder differently in its "new mail" notices, so Brevduva didn't recognise it and went through the whole folder
  list instead of only that folder (which also set off the 30-second delay above).

## [1.3.9] - 2026-12-17

### Added

- **Drag a folder onto another to put it inside.** In the sidebar you can now drag one of your folders onto another
  folder to make it a subfolder there, and drag it onto the account's name to bring it back to the top level. Its
  subfolders and mail come along, filters that file into it follow it, and the message that says it moved has Undo.
  A closed folder opens when you hold a drag over it. Inbox, Sent, Drafts, Trash and the other special folders stay
  where they are, a folder cannot go into itself or one of its own subfolders, and folders go into Inbox, Archive or
  your own folders but not into Drafts, Sent, Junk or Trash (use Delete folder for that). Without a mouse, the
  folder's menu (right-click, the menu key or Shift+F10) has **Move folder to**, with the same places.

### Fixed

- **Mail with an attachment no longer fails with "The connection to the mail server was lost (failed to write whole
  buffer)".** On an encrypted connection to the mail server (TLS or STARTTLS), saving any message larger than about
  64 KB failed: a draft with an attachment, or the copy in Sent after sending. The mail itself had gone out, but the
  composer showed the error and stayed open, so it looked as if nothing was sent. Messages of any size are saved now
  (tested up to 25 MB).
- **A message that went is shown as sent, even when its copy in Sent can't be saved.** The composer closes as for any
  sent message, and a note says that it went, why the copy wasn't saved, and that the draft stays in Drafts as the
  copy. When sending fails, the error now says whether the message went to no one or to only some recipients, and
  the draft is saved right away, so the line beside the buttons says whether it is in Drafts.
- **Saving a draft or a sent copy survives a connection the server just closed.** A kept connection is checked
  before a message is saved on it, and a save cut off before the message was sent is tried once more on a new
  connection. A save cut off later is not repeated, so no copy is saved twice.
- **Mail dragged from All inboxes is only dropped on folders of its own account.** A message from one account could
  be dropped on another account's folder, which the mail server then refused with an unclear error. Such a folder no
  longer takes the drop.

## [1.3.8] - 2026-12-17

### Added

- **Your mail server's warnings about your filters are shown.** When the mail server saves your filters but warns
  that something may not work as written (for example an automatic-reply interval it changes), Brevduva now shows
  that warning under the filters instead of only saying they were saved.
- **A new model choice for the smart features: Qwen3 1.7B.** In Settings › Smart features you can now download
  Qwen3 1.7B (1.8 GB). Its summaries, replies and task lists are more accurate than the recommended model's,
  especially in Swedish, but it takes about twice as long and needs more memory. The recommended model stays the same.

### Changed

- **Lighter on your mail and calendar servers.** Brevduva now keeps a signed-in connection to your mail server for
  the next job instead of signing in again for every sync, move or flag change: an account left open signs in a few
  times an hour instead of about fifty. The regular check that backs up instant new-mail delivery runs every 15
  minutes while the live connection is up (every minute when it is not). Calendars and address books are asked first
  whether anything changed, and are only listed in full when something did, at least once an hour; connections to
  the calendar server are reused. Answers to invitations are checked the same way instead of once a minute for each
  invitation. New mail still shows within a second, and moving or flagging mail no longer waits for a sign-in.
- **Large mails are fetched when you open them.** Mails up to 512 KB from the last 30 days are still fetched ahead,
  so they open at once, also offline. Mails with large attachments are fetched when opened, so a first sync no
  longer downloads every recent attachment.
- **Kinder to a busy server.** When the mail server says it is busy or has too many connections, Brevduva waits 5
  minutes (up to 15) before trying again, and after the computer wakes, accounts catch up a few seconds apart.
- **Calendars and contacts kept on another server: you decide.** When the server you enter sends calendar and
  contacts requests on to a different server, Brevduva now shows that address and asks whether to use it, with one
  button to go ahead. Your user name and password go there only if you say yes.
- **Account setup tries Microsoft's settings lookup in the right order.** For domains that publish their mail
  settings the Microsoft way, Brevduva now asks the domain itself first, then autodiscover.<domain>, then follows
  the domain's redirect (to encrypted addresses only) and its DNS record for it. Settings that came from a server
  outside your domain this way are shown for you to check before the account is added.
- **Domains with several equal mail servers are spread across them.** When a domain's DNS lists more than one
  server at the same priority, Brevduva picks among them by the share each is given, as the standard says, instead
  of always the first.

### Fixed

- **Filters sign in the way the server offers.** Brevduva now reads what the filter (Sieve) server offers again
  after the connection is encrypted and after signing in, and uses a sign-in method from its list. Servers that
  only offer the LOGIN method now work, and a server with no password method gets a clear message instead of a
  failed sign-in.
- **Folders on servers that don't number their messages reliably keep syncing.** A folder whose server gives no
  UIDVALIDITY (or 0) no longer trips up syncing. Brevduva checks that the messages it knows are still the same ones
  before it changes anything there, and if they are not, it brings the folder up to date from scratch rather than
  acting on the wrong messages.
- **"What do I need to do?" finds your tasks again.** With the local smart features, the list of things to do often
  came back empty even when a mail clearly asked you for something. It now lists them, with the due date when the
  mail gives one. A task is no longer given today's date, or a date already past, unless the mail says so.
- **Better summaries and suggested replies.** Summaries say more clearly who wrote to you and what they want. In a
  conversation, your own messages are marked as yours, so the summary mixes up who said what less often. Lists of
  deadlines no longer show the day a message was sent. Mail in Swedish gets its suggested replies in Swedish.
- **No suggested replies to mail nobody answers.** Newsletters, list mail and messages from "no-reply" addresses get
  a summary without suggested replies. When Brevduva's sender checks say a message may be forged, the summary starts
  with a warning and suggests no replies. Summaries saved by an earlier version are made anew when you ask again.
- **Starting without an account.** If you close account setup before adding an account, the mail view now says there
  is no account yet and offers Add account, instead of a list that seems to load forever.
- **"Inbox" is called Inbox.** In English the sidebar and search results showed the server's own "INBOX"; they now
  say Inbox, as the list header already did.
- **Invitations when no calendar is set up.** The invitation banner pointed to a settings section that only appears
  once a calendar is connected. It now says to set up a calendar under Calendars and contacts, with a button that
  opens it. An invitation's calendar part is listed as invite.ics instead of "attachment-1".
- **The keyboard shortcuts list is easier to read.** It opens at the top, puts "or" between a command's other
  shortcuts, gives descriptions room so they no longer wrap word by word, and no longer runs under its footer.
- **Split inbox tabs fit.** At the usual window size the last tab (Screener, or Important) was cut off.
- **Filters say what "Switch on" does.** Before your filters are in use, the page says your mail server isn't using
  them yet, and the button reads "Switch on filters". The Security list in the filter server settings is no longer
  cut off.
- **Smaller fixes.** Right-clicking a message no longer selects a word of its subject. The search box's tips no longer
  take a stop each when you press Tab. With one account, VIPs, Starred and Unread no longer show the account on every
  row. An account named by its address shows the address once in Settings. The calendar settings say "Servers"
  instead of "Other servers" when there is no Nextcloud above. The add-a-task field shows one focus ring, not two.
  Icon-only menu buttons (Filter, View, Sort and others) have names for screen readers.

## [1.3.7] - 2026-12-16

### Added

- **Calendars and contacts found from your email address.** When you connect a CalDAV or CardDAV server, you can now
  enter your email address (or just your domain) instead of the server's address. Brevduva looks for the calendar
  and contacts servers your domain publishes in its DNS, over encrypted connections only, and falls back to the
  usual addresses as before. If the DNS points to a server outside your domain, Brevduva shows that address and lets
  you enter it yourself rather than sending your password there.

### Changed

- **Signing in to the mail server uses the modern method.** When a mail server offers it, Brevduva now signs in with
  AUTHENTICATE PLAIN, the method servers prefer, instead of the older LOGIN command. Passwords with letters such as
  å, ö or é work reliably. Servers that only know LOGIN keep working as before, and a password is still never sent
  over an unencrypted connection when the server says not to.
- **Brevduva tells the mail server its name.** Servers that ask which program is connecting are told "Brevduva" and
  its version, and nothing about your computer or you. Some providers keep folders closed until a program says this.

### Fixed

- **Account setup reads more provider settings files correctly.** Settings files that use single quotes, or that
  name the login in an unusual way, are now read as intended, so the right user name is filled in.
- **Account setup respects "no mail service here".** When a domain's DNS says it offers no mail service, Brevduva
  no longer tries to connect to it or guesses other server names for it.
- **Filters with unusual names.** Filter scripts whose names contain quotes, backslashes or letters such as å, ä
  and ö now work with every mail server.
- **Clearer message when your mail server can't run a filter.** Before saving filters or an automatic reply,
  Brevduva checks what your mail server supports. If something is missing (for example automatic replies, moving
  messages to folders or marking them), you get a plain message saying what, instead of a raw server error.
- **One strange line from the mail server no longer stops syncing.** An answer Brevduva can't read is now skipped,
  and the folder syncs on, instead of failing again on every try.
- **New mail is caught after the server falls behind.** When the mail server reports that it had too many changes to
  announce at once (for example after moving many messages), Brevduva now brings every folder up to date and starts
  listening again at once, instead of possibly missing changes for up to ten minutes.
- **Folders with unusual names open.** A folder whose name another mail program wrote in an unusual way, or one
  named from the root of the server (such as "/Archive"), is shown and now also opens, counts and syncs.
- **Shared folders with non-English names are recognised as shared.** When the shared or other users' folders on
  your server start with a name that has letters such as ä, those folders are now treated as shared and new mail in
  them is announced.
- **New mail arrives on older servers.** Servers that don't say what number the next message will get no longer
  stop Brevduva from fetching new mail.
- **Older servers' sharing rights are understood.** On servers that use the older way of writing folder permissions,
  shared folders you may create in or delete are shown as such, and sharing a folder from Brevduva works there too.
- **Folder roles come only from servers that really name them.** A server that offers Gmail's old folder-list
  command no longer has its folder list read as if it named Sent, Trash and the rest; the names decide, as for
  other servers.

## [1.3.6] - 2026-12-16

### Added

- **Send from a shared mailbox you can read.** When your account can read a shared mailbox (such as
  support@example.com) and its address is clear from the mail in its Inbox, Account & settings → Sender addresses
  asks once: "You can read support@example.com. Send from it too?" Add it (you can change the address first) or say
  No thanks, and you won't be asked again. Once added it is in the From menu like any other address, and replies to
  mail in that mailbox are sent from it. Your mail server still decides whether you may send as it.
- **Sent copies where they belong.** Each sender address has a "Save sent copies in" setting. An address added from a
  shared mailbox saves its sent mail in that mailbox's Sent folder, so everyone who reads it sees what was answered;
  other addresses keep using your own Sent. This also applies to mail sent later and from the Outbox.
- **Drag an event to move it.** In the day and week views, drag an event to another time or day; in the month view,
  drag it to another day (it keeps its time). It snaps to the quarter hour and shows where it will land; Esc stops.
  You can drag events you organize and your own events with nobody invited, not invitations from others or events in
  read-only calendars. For a repeating event you choose this one or the whole series, and with people invited you
  choose whether to send them the new time. Undo moves it back.

### Changed

- **A sent message always keeps its copy.** If the chosen folder is gone, or you may not add mail to it, or the server
  refuses the copy, it is saved in your own Sent and a short note says so.

### Fixed

- **Links rewritten by mail security services no longer look like phishing.** When your organisation's mail
  security (Microsoft Defender Safe Links, Proofpoint, Barracuda, Cisco, Trellix) or Google rewrites the links in a
  message, Brevduva now reads where they really go from the link itself, shows that address when you point at the
  link, and warns only if it is not where the link says. Brevduva never opens or asks about a link to find this out.
  Links through Mimecast or Sophos, whose real addresses cannot be read this way, get a short note instead of a
  warning.

## [1.3.5] - 2026-12-16

Nothing changes in the database, so 1.3.4 can still open your data folder if you go back.

### Removed

- **No more AppImage.** Linux releases come as a .deb and an .rpm (and the Nix package). If you still run an AppImage,
  download the .deb or .rpm from the release page and install it: your accounts, mail and settings carry over.

## [1.3.4] - 2026-12-16

Nothing changes in the database, so 1.3.3 can still open your data folder if you go back.

### Changed

- **This is the last AppImage.** From the next release, Brevduva for Linux comes as a .deb (Debian, Ubuntu) and an .rpm
  (Fedora), and for NixOS as the Nix package. If you run the AppImage, Brevduva says so once and links to the
  downloads; install the .deb or .rpm to keep getting updates. Your accounts, mail and settings stay where they are.
  Until you switch, the AppImage still tells you when there is a new version, but no longer installs it itself.

## [1.3.3] - 2026-12-16

Nothing changes in the database, so 1.3.2 can still open your data folder if you go back.

### Changed

- **Sent and Drafts show who the mail went to.** Their message list shows "To: Anna Berg, Bo Ek" (names when known,
  otherwise addresses, "+2" when there are more) in place of your own name, with the first recipient's picture, and the
  Table layout's From column is headed To there. Sent mail in search results and smart folders shows its recipients too.

### Fixed

- **A saved draft can be sent again.** A draft whose recipients came from Outlook (which often writes the address as the
  name, as in "anna@example.org" <anna@example.org>) said "at least one valid address is required" and could not be sent.
  Names reopened from a draft also no longer end in a stray quote mark, and a name with a comma ("Berg, Anna") stays one
  recipient.
- **Long plain-English attachment names** are split over short lines like other names, and a forwarded message's file
  name no longer has a space before ".eml".
- **Send later dates the message when it goes.** A message sent later (or retried after a failure) now carries the
  date and time it actually went, so it no longer shows up days back in the recipient's inbox.
- **Long file names with letters outside English** (Swedish, Japanese…) are written so every mail server and app reads
  them: split over several short lines, with a second copy of the name for older Outlook versions. Very long names are
  shortened to 255 characters, keeping the extension.
- **Forwarding a message as an attachment keeps it exactly as it was**, also when it is in an older character set:
  letters are no longer replaced by � marks, and its signature stays valid.
- **Tidier message headers:** long subjects are wrapped onto several lines as mail standards ask, names with letters
  outside English never make an over-long line, pictures in the text are labelled the standard way, and very long
  threads keep only the first and latest message references.
- **Quotes in your name are kept in invitations** you send (a name like Anna "AJ" Berg was sent as Anna AJ Berg).
- **Unsubscribing by mail uses the subject the list asks for**, so lists that need it now act on it.
- **Stricter checks on what goes into a message's headers:** an attachment's type must be a real file type, an
  identity's name must be one line, and a subject can be at most 998 characters.
- **A server's odd answer after a message is no longer taken as "sent":** you're told it may have been delivered.
- **Sending works on iPhone and iPad with TLS and STARTTLS.** The outgoing server's certificate is now checked the same
  way as the incoming server's, by the system itself. On the Mac, Windows and Linux the system's certificates are
  trusted as before.
- **Encrypted mail shows its real subject.** Thunderbird, Delta Chat and other programs can encrypt the subject and
  send "..." in its place. Brevduva now shows the subject (and To, Cc and date) from inside the encrypted or signed
  message, and the message list shows the real subject once the message has been opened.
- **Sign-in problems say why.** When the mail server refuses a sign-in and gives a reason (an app password is needed,
  the mailbox is unavailable right now, the password has expired), you see that reason instead of "check the password".
- **Notices from the mail server are shown.** A message the mail server asks to be shown to you, such as planned
  maintenance or a nearly full mailbox, now appears as a notice in the window, once per account.

## [1.3.2] - 2026-12-15

### Added

- **Keyboard shortcuts people already know.** Apple Mail and Outlook keys work beside the single-letter ones: ⇧⌘F
  forward, ⌘⌫ delete, ⇧⌘U read/unread, ⇧⌘L flag, ⇧⌘J junk, ⌘O open in its own window, and on the Mac ⌃⌘A archive
  and ⇧⌘D send (Ctrl on Windows and Linux).
- **The same keys in every view.** F5 refreshes everywhere (⇧⌘N too on the Mac), ⌘N makes a new message, event,
  contact or task for the view you're in (the File menu says which), ⌘F searches the current view, and ⌘Z undoes the
  last mail action that has an Undo.
- **Calendar:** ⌘T goes to today, `g` goes to a date, Enter opens the selected event. **Contacts:** j/k move, `#` or
  Delete deletes (after asking). **Tasks:** j/k or the arrows move, Enter or `e` opens, Space or `x` ticks it done, `#`
  or Delete deletes (after asking).
- **⌘/ and Help → Keyboard Shortcuts** open the shortcuts window.
- **Your answer to an invitation reaches the organizer** on calendar servers that don't send answers themselves
  (Radicale, Baïkal, DAViCal): it is mailed to them as a standard reply. Servers that send answers themselves (Nextcloud,
  Fastmail) still do, so nothing is sent twice. Answers people send to invitations you mailed are put on your event.
- **See who is invited.** The invitation banner over a message lists the organizer and everyone invited, with their
  answers, when you click "N people".
- **Apply update.** When an invitation changes an event already in your calendar and wasn't applied by itself (your mail
  server didn't confirm it comes from the organizer), the banner says so and offers to apply it, instead of quietly
  showing the new date as if it were in your calendar.

### Changed

- **Mail single keys:** `l` is now Label, reply to list moved to ⇧L, and ⇧U marks unread (`u` still works).
- In Calendar, `g` now goes to a date, so the two-key `g i`, `g s`… jumps work only in Mail, Contacts and Tasks.
- **Only real invitations are added to the calendar by themselves.** A plain attached .ics (a ticket, a booking) waits
  for the Add to calendar button, and a new event from a sender your mail server couldn't confirm isn't added by itself.

### Fixed

- **Invitation times in the message banner were an hour off** (two in summer): a time like 10:00 Europe/Stockholm
  showed as 9:00. The banner now shows the moment in your own time, worked out with the invitation's own time zones.
  The event in your calendar was always right.
- **Events with a time zone name but no zone details** showed at the wrong time. The name is now looked up, including
  Windows names written by Exchange and Outlook ("W. Europe Standard Time").
- **Contacts saved from Brevduva** no longer show as "No name" or sort under "#" in Apple Contacts and on phones when
  the name was typed in one field. Editing a card keeps the middle names, prefix, suffix, the address's PO box and the
  preferred address and number; "cell" and the other standard phone types are written as types, not custom labels.
- Long Swedish or other non-English lines in invitations are folded correctly, a quoted name with a semicolon is read
  whole, imported events without a timestamp get one (Nextcloud refused them), and deleting a contact no longer removes
  a version changed elsewhere meanwhile.

## [1.3.1] - 2026-12-15

### Security

- **Mail your server couldn't confirm** is no longer treated as coming from someone you know. When the account's mail
  server checked a message and didn't confirm its From address, the message gets a "Not verified" tag in the list and a
  warning in the reader, isn't announced as Important, and doesn't count as from a person. Accounts whose server never
  confirms senders, mail stored before this update, and your own Sent and Drafts behave as before.
- **Conversations and mute.** Only mail from you, or with a confirmed sender, can join two existing conversations into
  one. Other mail joins at most the conversation it replies to, and a mute can no longer spread through it.
- **S/MIME signatures say when revocation wasn't checked.** Brevduva never asks a certificate authority online whether
  a certificate was withdrawn (that would tell them who writes to you). On Windows and Linux, and for certificates kept
  in your contacts, a good signature now says so in one calm line; the banner stays green. Chains macOS checked keep
  plain "Valid".
- **Limits on what a server can make the app hold.** One IMAP answer may be at most 256 MB and one command at most 1 GB
  in all, far above any real mailbox; over that, the command stops with a clear error. Old vCalendar 1.0 invitations
  with many folded lines no longer slow the app down.

### Changed

- **⌘R / Ctrl+R no longer reloads the app** (which threw away anything not yet saved). In Mail it replies, as in Apple
  Mail, Outlook and Thunderbird, and ⇧⌘R / Ctrl+Shift+R replies to all; in Calendar, Contacts and Tasks it refreshes.
  Ctrl+Shift+R and F5 no longer reload the window on Windows either. Reloading a window that has gone wrong is now Help →
  Reload Window.
- **Linux license papers.** The AppImage carries the full license texts of every library it bundles (bzip2, PCRE and
  libcap2 were named but not included) and its own notices file; the .deb and .rpm no longer list Ubuntu libraries they
  don't carry. Each release has one more file, `Brevduva-<version>-appimage-packages.txt`, with the exact Ubuntu
  package versions in the AppImage, and CI fails if the bundled libraries and the notices drift apart.
- **Release signing can wait for an approval.** The release job that signs the packages runs in a GitHub environment
  named `release`, which can require the maintainer's approval (docs/releasing-tauri.md).

### Note

- 1.3.1 adds to the database, so after it has opened your data folder, 1.3.0 refuses to open it ("made by a newer
  Brevduva"). Update instead of going back.

## [1.3.0] - 2026-12-14

### Changed

- **No more PostgreSQL in the app.** Brevduva has kept its data in SQLite since 1.0; the packages carried PostgreSQL only
  to move a 0.x data folder over once. It's gone, and so is the Node runtime that came with it: the macOS app is 44 MB
  instead of 181 MB, and the download is a quarter of the size. Every package is checked in CI to carry neither.
- **A data folder from Brevduva 0.x that was never moved** now opens a screen instead: a button downloads Brevduva
  1.2.9 for this system (macOS, Windows or Linux; on NixOS the AppImage), which moves the accounts on its first start.
  Quit it and open 1.3 again. Or choose "Start fresh instead": Brevduva starts empty and the old data stays on disk,
  untouched. On NixOS, 1.2.9 also runs with
  `nix run github:martindahlswe/brevduva/44b2a2fe7cb6faa73990ed5bf9fa519b1b5571bd`.
- A folder moved by 1.0 to 1.2.x is unaffected; its old database (`postgres-before-1.0/`) is still removed 90 days after
  the move.

### Removed

- The Electron app's leftovers (`src/`, its build and packaging) and the `BREVDUVA_BACKEND=node` comparison mode.
- The `ncmail/` submodule. The comparison tests hold the Rust service to the answers NCMail 0.11.3 gave, recorded once
  and kept in the repository, and the throwaway test servers live in `testing/` (`pnpm test:up`).
## [1.2.9] - 2026-12-14

### Fixed

- **Moving a data folder from an older 0.x.** The first start of 1.x stopped with "relation … does not exist" (or a
  missing column) when the folder came from a 0.x older than its last version: the move read tables and columns that
  version never made, such as `invite_queue`. The move now reads the old database as the last 0.x would see it: in a
  transaction that is rolled back, the old database gets that version's tables and columns, so whatever it lacks reads as
  empty. Nothing is written to the old folder. Tested on a database with NCMail 0.6.0's tables.

## [1.2.8] - 2026-12-14

### Added

- **Columns in the Table layout.** Drag a column's right edge to make it wider or narrower (double-click puts it
  back; with the keyboard, focus the edge and use the arrow keys). Right-click the column headings, or choose
  View › Columns…, to pick which columns show (Attachment, From, Subject, Labels, Account, Folder, Date, Size) and
  their order: drag them, or use Move up / Move down (Alt+Up / Alt+Down). Reset columns brings back the defaults.
  There is no To column: the message list doesn't carry the recipients.
- **Show in list.** The Comfortable, Compact and With preview layouts each have their own choice of what a row
  shows besides sender, subject and date: labels, the attachment icon, the size and the account. It's in the View
  menu and in Settings › Appearance › Message list, where With preview also picks one or two lines of preview text.

## [1.2.7] - 2026-12-14

### Added

- **Mail server name (Settings > account).** Each account can now be given the name its own mail server writes when it
  checks a sender (SPF, DKIM, DMARC). Only results under that name are believed. With Gmail and other providers whose
  checking server has another name than the incoming mail server, this brings back verified senders, pictures that load
  by themselves for them, invitation updates and one-click unsubscribe. When it is empty, Brevduva may suggest the name
  most of your recent Inbox mail was checked under; it is used only once you confirm it. The BREVDUVA_AUTHSERV_ID
  environment variable still decides over the setting when it is set.

### Security

- **Passwords go only where they were saved for.**
  - With security "None", the mail password (IMAP, SMTP and filters) is now sent only to this computer or the local
    network, checked against the address actually connected to. A mail server that says it takes no password without
    encryption (LOGINDISABLED) is no longer sent one.
  - Adding an account: servers that a domain's settings file or Thunderbird's list offer without encryption are no
    longer suggested. Servers found without encryption, or named in DNS records that point outside your domain, are
    shown for you to check, with a warning, instead of being filled in quietly.
  - Filters: with "my mail login", the mail password goes only to the account's current mail server, never to one saved
    before the account moved.
  - Nextcloud: the sign-in stops if a Nextcloud reached over https answers with plain http sign-in addresses. A sign-in
    still waiting when you change the address or disconnect is dropped, and its app password is taken back. The
    connection's password goes only to that Nextcloud: not to calendars still being connected when you disconnect, not
    to a calendar account left from another Nextcloud, and not to an invitation calendar on another server.
  - Calendar and contacts servers: a server that redirects to another address or port no longer receives your password
    there; you are asked to enter that address instead.
- **Calendar invitations.**
  - Importing an .ics file never makes your calendar server send invitations: the organizer and the people the file
    invites are left out, so the events are only your own copies.
  - Brevduva mails invitations, changes and cancellations only to people you invited from Brevduva on this device (at
    most as many as one event may have, each with a valid address). If someone else wrote people into an event (a shared
    calendar, another app, a file), deleting or fixing it no longer mails them from your account, and you are told some
    people weren't emailed.
  - Invitations added to your calendar can no longer bring in the sender's alarms, attachments or status, or an answer
    in your name, through unusual line endings or property names. An invitation that names you as its organizer, under
    any of your addresses (also those your calendar server knows you by), is not added by itself, and your own answer
    always starts open.
  - One message adds at most three invitations by itself; use Add to calendar for more. Turning off adding invitations
    by themselves now stays off when the calendar's connection is removed or Nextcloud is connected again.
  - Answering an invitation from a message no longer changes an event that has another organizer, or one the message
    isn't proven to come from.
  - Deleting or editing an event offers to delete or change its Talk conversation only when Talk made it for an event,
    and names the conversation.
- **Your files on this computer.**
  - On Linux and macOS the data folder is now open only to you, and the database and its working files are readable only
    by you. An existing install is tightened the next time Brevduva starts.
  - The key to your stored passwords: on a new install it is kept in the computer's keychain (Keychain on a Mac,
    Credential Manager on Windows, the keyring on Linux) instead of a file in the data folder, and a key kept in such a
    file is moved there. The file is removed only after the keychain gave the key back. A copy of the data folder alone,
    such as a backup, no longer unlocks your stored passwords. When the keychain can't be used (no keyring, locked,
    access refused) or the move fails, Brevduva goes on with the file as before, says so once, and tries again at the
    next start. It stops, with an explanation of what to do, only when the key is in the keychain, can't be read from
    it, and there is no key file: starting with a new key would make what is stored unreadable.
  - Attachments waiting to be sent are kept in a folder of your own, used only if it really is yours and closed to
    others; the hourly clean-up never removes anything from a folder that isn't. The one-time move from 0.12 and the
    reading of what the page remembered under Electron use new folders only you can open.
- **brevduva: links.** Archive, Mark as read and Snooze from a notification work only from notifications Brevduva itself
  showed. A brevduva: link from a web page or another program just opens the message.
- **Line breaks.** A line break hidden in a received message's ID, a name, an address or a file name can no longer add a
  line to the headers of mail you send (replies, drafts, read receipts, invitations, key publishing requests); a reply
  to a message with a broken ID goes without it. Nor can one add lines to a task made from a message, or to the contact
  you keep when merging duplicates. On Linux, a subject in a notification is shown as plain text.
- **Who counts as known.** A card in an address book someone else owns (shared with you, or the server's list of
  everyone), or a starred or answered message in a folder someone shares with you, no longer makes its sender known to
  the Screener. A contact group member is no longer replaced by a card with the same ID in a shared book; if it can't be
  told which card is meant, the member shows as missing. Follow-up reminders bring back only your own sent message.
- **Mail and the window.**
  - Pictures in mail are shown only from web addresses or from the message itself; one with a relative address, which
    would have been fetched from the app itself, is dropped.
  - Forwarding or replying: a block in the original can no longer pass for your own HTML signature, which loaded its
    pictures even when you had blocked them for that sender.
  - Writing to a contact or group: a comma, semicolon or angle bracket in a contact's name or address can no longer add a
    recipient; an address that isn't one is left out.
  - Dragging onto a folder moves only mail you dragged in Brevduva; a drag from a web page or another app does nothing.
- **Limits.**
  - A signed or encrypted mail with a very long boundary no longer keeps the reader busy.
  - An event with hundreds of reminders no longer floods your notifications: at most 10 are read per event and 20 shown
    one by one per check; the rest come in one notice.
  - Indexing message text downloads large messages a few at a time (about 25 MB at once).
  - Crafted meeting text in an invitation or event can no longer freeze the calendar.
  - Preparing a new mail in the background now does all its heavy work off the threads the rest of the app runs on.

### Fixed

- **What the mail server supports.** The app asks the server again what it supports after signing in, so a server that
  lists fewer features before sign-in no longer leaves moving, quick resync and the rest unused.

## [1.2.6] - 2026-12-14

### Security

- **Revoked OpenPGP keys.** When you import a key its owner has revoked, the copy you keep is now marked as revoked:
  it is no longer used to encrypt or sign, the key list says "revoked", and an older copy without the revocation
  doesn't undo it. A revocation that comes with mail (in an Autocrypt header) or from the owner's mail provider
  (WKD) does the same. Signatures made with a revoked key or subkey no longer show as valid.
- **OpenPGP subkeys.** A signature by a subkey now counts only when the owner's key bound that subkey for signing and
  the subkey confirmed it. A subkey added to a copy of someone's key, or meant only for encryption, no longer makes
  a signature look like theirs.
- **S/MIME certificate chains.** Outside a Mac, a certificate chain now holds for email only when every authority on
  it allows the signer's address and name (name constraints), is meant for email, and has no critical part the app
  doesn't understand. On a Mac, macOS judges the chain, as before.
- **Revoked and distrusted S/MIME certificates.** The app asks no one over the network whether a certificate was
  revoked, but it now uses what the computer already knows: on a Mac, what macOS knows about revoked certificates;
  on Windows, the "Untrusted Certificates" stores; on Linux, certificates the shared NSS database marks as
  distrusted. Such a certificate never shows as valid, even if it is in your contacts.
- **Certificates kept on the computer.** A certificate that is merely kept on the computer (mail programs keep every
  one they see) no longer counts as trusted for its addresses. On Windows only "Trusted People" counts, and on Linux
  only certificates the NSS database trusts for email. On a Mac, macOS decides, including what you set in Keychain
  Access ("Always Trust", "Never Trust").
- **Sender checks (SPF, DKIM, DMARC).** The results are now believed only from your own mail server: the
  Authentication-Results header whose server name is your account's mail server (or one set in
  BREVDUVA_AUTHSERV_ID). A sender can write that header into a message too, so one from any other name counts for
  nothing. This decides whether pictures load for known senders, whether an invitation can update your calendar,
  and whether one-click unsubscribe is offered. The header is also read more strictly. Nothing written in its
  comments or quoted text counts. A DMARC pass counts only for the sender's own domain. A message that names several
  senders never counts as checked. The result is worked out again each time a message is opened, so a change of
  server applies to mail read before.

### Changed

- **OpenPGP v6 and GnuPG.** Mail encrypted to a v6 key (RFC 9580) can now be decrypted, and so can mail from GnuPG
  2.3 and later that uses its own encryption mode (OCB). New-style encryption (SEIPDv2) is used only when every
  recipient supports it, so GnuPG users can still read what you send them.
- **S/MIME.** The signature's digest label (micalg) now names the digest really used (SHA-384 or SHA-512 for the
  larger EC keys). Decryption skips recipient entries it can't read instead of failing. On a Mac, whether a signer's
  certificate is trusted for email is decided by macOS, with its email roots and yours in Keychain Access.

### Fixed

- **Linux start menu.** Brevduva now appears under Internet and Office (Network, Email) instead of "Lost & Found" in
  KDE Plasma and other menus. The menu entry describes it as "Mail, calendar and contacts for Nextcloud", and its
  icons come in the standard sizes (32, 128, 256 and 512 pixels).

## [1.2.5] - 2026-12-13

### Fixed

- **Invitations for one occurrence of a series.** An update or cancellation for a single occurrence now changes just
  that occurrence instead of replacing the whole series, and is compared by its own sequence number. An invitation for
  an event the calendar already holds under another file name updates that event instead of adding a copy. Editing an
  event you were only invited to no longer makes the organizer's next update look old, so it is no longer skipped.
- **Mail actions after the server renumbers a folder (IMAP).** Reading, moving, deleting, snoozing and the other
  actions now check that the folder's numbering (UIDVALIDITY) is still the one they were made under. If the server has
  renumbered the folder, the action is refused and the folder is read again, instead of acting on another message.
  Waiting changes and snoozes keep the numbering they were made under. On a server without UIDPLUS, deleting or moving
  no longer removes messages another program had marked for deletion. Flag changes the server sends unasked no longer
  show up as new messages.

### Security

Mail, calendars and contacts from other people, and replies from servers, now have limits, so a crafted one can no
longer freeze or crash the app. The limits are far beyond what real mail and calendars need. An object past a limit is
skipped or cut short on its own, and the rest of the sync goes on.

- **Calendars.** A crafted invitation or shared calendar could freeze the app, again after every restart, through:
  - a repeat rule with a huge interval or value, or one that never finds its first day (such as the fifth Monday of
    every fourth February);
  - an event that lasts billions of years;
  - a time zone that changes every second;
  - events nested tens of thousands of levels deep, which crashed the app.

  The whole repeat-rule engine now has one shared work limit, and these values are checked when they are read.
- **Other calendar data.** These also froze the app or stopped a view or sync:
  - a name or address with an accented letter in a certain place, in an attendee, a calendar colour or a contact
    group, stopped the calendar view or contact sync;
  - an object with thousands of series and changes slowed every calendar view;
  - an .ics file with tens of thousands of events kept the app busy before it was refused;
  - an old-style (vCalendar 1.0) invitation with millions of short lines could hang automatic invitation import.
- **Mail.**
  - A mail with a huge or crafted style block could freeze the reader and use up all memory, even before you opened
    it, because new mail is prepared in the background. Such a mail is now shown without its style rules applied,
    and preparing mail no longer holds up the rest of the app.
  - Mail with very long chains of reply headers (References) could crash the app on every sync.
- **Mail servers.** A broken or hostile mail server could:
  - fill the app's memory with a command that never finished answering;
  - crash the app with a huge answer size while it checked folder rights;
  - make the app use tens of gigabytes of memory with one line after a copy or move.

  Such answers are now refused, and the next sync tries again.
- **Signed and encrypted mail.**
  - An encrypted mail that unpacks to gigabytes could use up all memory and crash the app each time it was opened.
    Such mail is now refused once it passes 256 MB, and so is mail compressed more than twice.
  - An S/MIME mail nested thousands of levels deep could crash the app when it was opened; it now shows as damaged.
  - A signed mail stuffed with thousands of certificates kept the computer busy each time it was opened. Only the
    first 32 are now looked at, and the signer's own certificate is tried first.
- **Filters (Sieve).**
  - A filter server that sent endless reply lines could make the app's memory grow by gigabytes; such a reply is now
    cut off.
  - A server that sent back a script nested thousands of levels deep could crash the app when the filter settings
    loaded. Such a script is now ignored, like any script the app didn't write.

## [1.2.4] - 2026-12-13

### Added

- **Open-source licences.** Every package now carries THIRD-PARTY-NOTICES.txt: the third-party code in it (Rust
  crates, the interface's JavaScript packages, llama.cpp, the icons, and in 1.x the bundled PostgreSQL and its
  libraries) with every license text. Help (Keyboard shortcuts) > Open-source licences shows it. The packages also
  state Brevduva's license: the Windows installer shows it, the .rpm has its License tag and the .deb a copyright file.

### Changed

- The calendar's repeat-rule code, ported from ical.js, is marked as the Mozilla Public License 2.0 it comes under, and
  NOTICE describes the Tauri app instead of the Electron one.

### Security

- **A signature only vouches for what it signed (S/MIME).** Someone could take a message a correspondent signed and
  sent with the content inside the signature, put it under text of their own as a separate signature, and the reader
  showed their text as signed by that correspondent. A separate signature that carries content of its own is now shown
  as not valid.
- **A key that came with someone's mail no longer makes a signature "trusted" (OpenPGP).** Anyone can send mail in
  another person's name with a key of their own in its Autocrypt header, and a signature by that key showed as "Signed
  by" that person. Such a signature now shows as correct but not trusted, and as signed by someone other than the
  sender when you have imported a key for that address. Keys from mail still work for encrypting to that person by
  hand, as before.
- Releases: an update is only built and signed from a tag on main, and the signing key is given only to the step that
  builds and signs, not to installing packages or the other steps.

## [1.2.3] - 2026-12-13

### Fixed

- In a wide window, Refresh at the top stood alone far from the search field; it now sits right beside it, in Mail,
  Calendar, Contacts and Tasks.

## [1.2.2] - 2026-12-13

### Changed

- **A tidier top of the message list.** The filter (All, Unread, Starred, With attachments) is one small menu next to
  View and Sort instead of a row of its own: just its icon while the list shows everything, and its name, highlighted,
  while it filters. The Inbox's tabs sit on one line below the heading.
- **VIPs is with the smart folders,** between Starred and Unread, instead of at the top of the account's folders.

### Fixed

- The right-click menu's More > Copy to (and any other submenu of a submenu) was cut off; it now opens in full
  beside the menu.
- View > Tasks has a shortcut, ⌘4 (Ctrl+4), as Mail, Calendar and Contacts have 1 to 3.
- In Swedish, the sidebar's New message button is translated.

## [1.2.1] - 2026-12-13

### Changed

- **A shorter right-click menu in the message list.** Reply, Reply all, Forward, Archive, Delete, Read or Unread and
  Star are a row of icons at the top (the arrow keys move along it). Snooze, Move to, Labels, Mute and Spam follow, then
  a submenu named after the sender (find their messages, VIP, make a filter), and More for the rest.

### Fixed

- In the macOS, KDE and GNOME looks: the task quick-add field, the command palette's search and the composer's
  recipients no longer draw a box inside their box, the reader's toolbar no longer wraps, and a contact's Delete no
  longer drops to a line of its own.
- Tasks: the due date and time line up, and so do Not done and Show completed with their checkboxes.
- Calendar week view: the day headers and the all-day row line up with the days below when a scroll bar takes room.

## [1.2.0] - 2026-12-12

### Added

- **Split inbox and the Screener.** Turn on the split inbox and your Inbox gets tabs: Important (people you know),
  Newsletters, Notifications and the Screener. The Screener holds mail from people writing to you for the first
  time: Yes lets them into Important, Newsletter sends them to that tab, and No sends their mail to Junk from now on,
  with Undo. Newsletters get a one-click Unsubscribe.
- **Smart features on this computer (off by default).** A language model running on your own computer summarizes a
  conversation (decisions, open questions, deadlines and suggested replies), lists what you need to do, and turns a
  question in plain words into a search. Your mail never leaves the computer. Turn them on in Settings > Smart
  features and download a model there (Qwen2.5 1.5B is recommended), or choose a GGUF file of your own. Summaries
  are kept, encrypted, so a conversation opens with its summary at once. On Intel and AMD computers they need a
  processor with AVX2 (from about 2013 or later); on older ones Settings says so and they stay off.
- **Swedish.** The whole app can be in Swedish: Settings > Appearance and keyboard > Language (Automatic follows the
  system).
- **A command palette** (⌘K or Ctrl+K) for every command, and **keyboard shortcuts you can change** in Settings >
  Appearance and keyboard. Tooltips and menus show the keys as they are now, and `[` and `]` work on Nordic and
  German keyboards.
- **A system-wide shortcut for a new message**, Ctrl+Alt+N (⌃⌥N on a Mac), even when Brevduva is in the background.
- **A richer composer:** fonts, sizes, colours, alignment, and plain text.
- **Open a message in a window of its own.**
- **Tasks:** a Tasks view next to Mail, Calendar and Contacts, for Nextcloud Tasks and other CalDAV task lists. You
  can make a task from a message, and it links back to it.
- **Calendar:** a year view, repeat rules of your own, "this and following events", free/busy when you invite
  people, .ics import and export, and your own calendar colours, saved on the server.
- **Contacts:** edit photos, find and merge duplicates, import and export .vcf.
- **Encryption made easier:** create your own OpenPGP key, find other people's keys by themselves (WKD and
  Autocrypt), send yours, publish it to your provider's key directory (WKS), and get a suggestion to encrypt when
  everyone can receive encrypted mail. Recipient chips show a lock. S/MIME can sign with ECDSA keys.
- **VIPs:** add people to VIPs from a message or a contact; a VIP smart folder lists their mail, and you can choose
  to be notified only for them.
- **Notifications:** choose per folder, set quiet hours, and reply straight from the notification (macOS and
  Windows).
- **Filters on any header or the text**, a filter made from a message, and Starred, Unread and VIP smart folders.
- **Account setup from your address alone:** Brevduva finds the servers (autodiscover, autoconfig and DNS).
  Unencrypted servers found that way are never offered.
- **Crash reports, on your terms.** When something goes wrong, a report is kept on this computer, with addresses,
  names and secrets taken out, and offered at the next start for you to read and send if you like.
- **Spotlight on macOS (off by default):** find your mail from the system's search; a result opens its message.

### Changed

- **New mail arrives faster on servers with NOTIFY:** every folder is watched over one connection. Other servers get
  extra IDLE connections for the folders you follow, and QRESYNC makes catching up on big folders quicker.
- **Sending recovers by itself.** A message that couldn't go because of a passing problem is tried again; if the
  server refuses it, Brevduva says why. A retry sends only the parts that didn't go (for example the copy to
  Sent), and a message that did go is never sent twice.
- **Keys that only came with someone's mail (Autocrypt) are marked unverified** in the composer and in Settings.
  Brevduva never suggests or turns on encryption because of one; you can still encrypt to it yourself.
- **Looking up people's keys at their mail providers is off until you turn it on**, because it tells each
  recipient's provider whom you're writing to. Keys that come with mail are still kept.

### Fixed

- Message previews no longer show the quoted text of Swedish replies and forwards.
- Two calendars' colours changed close together are both saved.
- Gmail's All Mail and Starred copies are no longer counted twice in smart folders.

### Tested

- All checks and the comparison with NCMail (743 answers, all the same, with the fields new in 1.2 left out).
- The split inbox, the Screener, summaries and the Swedish interface in the app, against a test mail server, with a
  small model.

## [1.1.2] - 2026-12-12

### Added

- **Remind me if no reply.** When you send a message, choose a time under the composer's bell (Tomorrow, In 3 days,
  Next week or a date). If nobody has answered by then, the message comes back to the top of your Inbox, unread.
  Sent mail you're waiting on is listed under Waiting for reply in the sidebar, and you can add or cancel a reminder
  there, in the message list and in the reader.
- **Mute a conversation** from the right-click menu, the reader's More menu, the selection toolbar or with `m`. It is
  archived, and new replies to it skip the Inbox and don't notify you. Muted conversations show a crossed-out bell.
- **Event reminders.** Choose a reminder for each event in the editor, and a default for new events in Settings >
  Calendars and contacts (15 minutes unless you change it). Brevduva shows the reminder as a notification, with Join
  for an online meeting and Snooze 5 min; a click opens the event. Reminders missed while the app was closed are
  shown when it starts, if the event isn't over.
- **Buttons on new-mail notifications:** Reply, Archive and Mark as read, which work offline too.
- **Notification settings** in Settings > Notifications and privacy: new mail per account, and event reminders on
  or off.
- **A time zone for each event.** New events are saved in your time zone, and you can pick another one in the
  editor.

### Fixed

- **Invitations are sent again.** Since 1.0, people you added to an event were dropped when you saved it. They are
  now kept and invited: by the calendar server when it sends invitations itself (as Nextcloud does), otherwise by
  mail from your account. Changes and cancellations reach them the same way. If people can't be told, for example
  while you are offline, the event is still saved and Brevduva says so.
- **Repeating events keep their time across daylight saving time.** Since 1.0, new events were saved in UTC, so a
  weekly 09:00 meeting moved by an hour when the clocks changed.
- The README and a few settings texts described the old Node.js and PostgreSQL service; they now describe the app as
  it is.

### Tested

- Invitations, changes and cancellations against Radicale (sent by mail) and Nextcloud (sent by the server, once):
  the guest's mail, the event's time zone and a repeating event across the change to summer time.

## [1.1.0] - 2026-12-12

### Added

- **Fedora:** a package of its own (`Brevduva-1.1.0-x86_64.rpm`), which updates itself as the .deb does.
- **NixOS and Nix:** `nix run github:martindahlswe/brevduva`, or the flake's package in your configuration. Nix
  keeps it up to date, not the app.

### Changed

- Secure connections to Nextcloud, calendars and contacts, and the update server now use the same TLS as the mail
  connections (rustls, checked against your system's certificates). On Linux the app no longer needs the system's
  OpenSSL, so it starts on systems with a newer OpenSSL, such as the latest Fedora.

### Fixed

- **The unread count is back** on the dock icon, the taskbar and the tray icon. It stayed empty in 1.0.
- **New-mail notifications are back.** Since 1.0, Brevduva hasn't shown any notifications for new mail. They now appear
  again, and go away once you read, move or delete the message.
- A question such as "Delete this message?" no longer fills the whole window when the window is narrow, such as the
  composer in a window of its own.
- Nextcloud's sign-in asks to grant access to "Brevduva", and lists the connection under that name in Devices &
  sessions, instead of "Mail".

### Tested

- Sign-in to Nextcloud approved in a browser, as you do it; the mail, the data move from 0.12 and the side-by-side
  checks against 0.12 on x86_64 Linux; the .deb on Debian 12 and Ubuntu 24.04, the .rpm on Fedora and the Nix package
  installed and started.

## [1.0.0] - 2026-12-11

Brevduva 1.0 runs on a new engine under the same app. The mail, calendar and contacts service that ran beside the
window is now part of the app itself, written in Rust, and your data lives in one file instead of a database server.
It looks and works as before.

### Added
- **Message list layouts:** comfortable, compact (one line per message), with a preview of each message's first
  lines, or a table with columns you can sort by; messages grouped by date; and the reading pane on the right, below
  the list, or off. Choose them in Settings or the list's View menu.

### Changed
- **No more background database or Node.js service.** Brevduva no longer starts PostgreSQL and a Node.js service next
  to the window. Your settings, accounts and everything waiting to be sent are kept in one SQLite file in Brevduva's
  data folder.
- **Your data moves over by itself.** On the first start after updating, Brevduva moves your accounts, identities and
  signatures, settings, labels, saved searches, templates, snoozes, keys and certificates, Nextcloud connection, and
  everything waiting to be sent (the outbox, offline changes, calendar changes) to the new storage. The window says
  "Moving your settings to the new storage…" while it does; it takes a few seconds. Your mail itself is downloaded
  again from your mail server afterwards, so the first sync takes longer than usual.
- **Updating from 0.11 works directly.** An Electron-era 0.11 install updates straight to 1.0: the key that protects
  your saved passwords is read from the old app and kept in Brevduva's own keychain entry.
- **Big mailboxes are faster.** Lists, sorting, search and conversations are as fast as before or faster; with half a
  million messages, searching for a common word takes half the time, and searching by sender a sixth.
- **Answered invitations leave the inbox.** Once you've answered a meeting invitation (Going, Maybe or Not going, in
  Brevduva or in your calendar), its mail is marked read and moved to the trash, as Outlook does, so the inbox only
  holds invitations you haven't answered yet. Before, only a declined invitation left the inbox.

### Fixed
- **Calendar changes made while offline** are sent when you're back online. Since 0.12.0 they stayed queued and were
  never sent, without saying so.
- **Renaming a calendar event with a Talk meeting** no longer fails with "Nextcloud answered 400". Talk keeps such a
  meeting named after its event, so the meeting keeps its name; its other settings still change.

### Notes
- **The old database is kept** in the data folder as `postgres-before-1.0` for 90 days after the move, so you can go
  back to 0.12 if something goes wrong; Brevduva removes it after that. To go back, install 0.12.4 and rename
  `postgres-before-1.0` to `postgres`; anything you changed in 1.0 is not carried back.

## [0.12.4] - 2026-12-11

### Fixed
- **Moving mail by dragging it onto a folder** works again. Since 0.12.0 the window took every drag for itself, so the
  folder never saw the drop.
- **Signatures and other mail from Outlook** no longer have a blank line between every line. Brevduva now uses the
  message's own simple formatting rules (such as Outlook's paragraph spacing), as macOS Mail does; mail read before is
  shown the new way when you open it again.

## [0.12.3] - 2026-12-10

### Changed
- **Lighter type:** fewer bold weights across the app (headings, buttons, the sidebar, Settings), so it reads calmer.
  An unread message shows by its bold sender and the dot; its subject keeps the normal weight.

### Fixed
- **macOS:** the unread dot no longer touches the sender's picture in the message list.
- **Printing a message on a Mac**: Print showed nothing. The message now opens in a window of its own with the print
  sheet over it.

## [0.12.2] - 2026-12-10

### Fixed
- **People's certificates from your system** (Keychain, the Windows certificate store, NSS on Linux) are read again at
  the start and every ten minutes, not only when the window comes to the front, so a signed message from someone whose
  certificate you have counts as trusted right away. On Linux they're also read when `certutil` isn't installed.
- **Linux: Make Brevduva the Default Mail App** works on a fresh system too, and says so only once it has.
- **A message wider than the reading pane** (a newsletter made for a fixed width) is shrunk to fit instead of being cut
  off at the right edge.
- **The message toolbar** keeps to one row when the reading pane is narrow: Reply and Move to show their icons only.
- **The folder's header** keeps to one line; its name and status give way before its buttons.
- **Settings** says the theme and recent lists are kept on this computer, not "in this browser".

## [0.12.1] - 2026-12-10

### Added
- **Invite people to a meeting:** New event and Edit event have a People field, which suggests people as you type,
  as the To field does. When you save, your calendar server emails each of them the invitation (Nextcloud does; so
  does any server with CalDAV scheduling), and later any changes to the event or its cancellation. Their answers show
  in the event. People you take off an event may not be told.

### Fixed
- **macOS:** the window buttons (close, minimise, zoom) sit level with the header's text again, as they did in 0.11.
- **macOS:** pasting a very long text into a message no longer holds the window up for about a second.

## [0.12.0] - 2026-12-10

Brevduva now runs on [Tauri](https://tauri.app): a small Rust app around the system's own web view (Safari's engine on
a Mac, Edge's on Windows, WebKitGTK on Linux) instead of a bundled copy of Chromium. Mail, calendar and contacts work as in
0.11.3.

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

### Added
- **Teams and Google Meet meetings in Calendar** look and work like Talk meetings: the event shows a camera, and its
  right-click menu and panel have **Join meeting**, which opens the link in the browser (and from there the Teams app,
  when it is installed). The panel shows where the link goes, the Teams meeting ID and passcode with copy buttons, and
  the first dial-in number. The invitation's standard text is left out of the notes, so only the organizer's own text
  shows. Mail's invitation banner has **Join meeting** for them too.

### Changed
- A cancelled event no longer offers Join meeting in its right-click menu.

## [0.10.1] - 2026-12-08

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

### Changed
- **Messages follow the look.** A message is shown in the look's colours instead of always on white; in a dark look, a
  message's own colours are turned around (pictures and strong colours stay as they are). **Show original** shows it as
  written, on a white sheet.
- **Settings follow the look**: the settings menu takes the look's sidebar (the macOS, KDE and GNOME sidebars among them),
  on/off settings are switches in the accent colour, and the menu is clearer, with section headings and icons.

## [0.8.3] - 2026-12-05

### Fixed
- Large address books, such as Nextcloud's "Accounts" book of every user with photos, could not be read and showed 0
  contacts with "Could not read the server's answer (The connection closed)". Contacts are now fetched a batch at a time,
  and later only new or changed ones are fetched. A server that is too slow is now reported as such.
- One address book that cannot be read no longer stops the others; Settings shows the error next to that book.
- Switching an address book on or off while contacts were being copied now takes effect at once.

## [0.8.2] - 2026-12-05

### Changed
- Brevduva keeps the Mail, Calendar and Contacts switch and the View menu for them.

### Fixed
- The Mail, Calendar and Contacts switch no longer overlaps the sidebar's edge with the macOS and GNOME looks, and in
  narrow windows those headers no longer keep a sidebar-coloured part.

## [0.8.0] - 2026-12-04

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
- Settings regrouped, invitations answered from the message, recipients dragged between To, Cc and Bcc, your Nextcloud
  calendars and address books connected by themselves, and a fix for mail that arrived during a sync being skipped.

## [0.6.3] - 2026-12-04

### Changed
- **Calendar invitations are added without setting anything up.** An invitation that arrives by mail goes into your
  calendar as a tentative entry, with your answer left open: into the calendar chosen for the mail account, or, with
  none chosen, your first calendar that can be written to. Invitations are found in every folder except Sent, Drafts,
  Junk and Trash, and one that could not be added (the calendar or mail server out of reach, as on a laptop that is
  offline) is tried again later.
- **More kinds of invitations**: older vCalendar files (.vcs, from Outlook, Lotus Notes and phones) and meeting requests
  in Outlook's winmail.dat, as well as .ics files.

## [0.6.2] - 2026-12-03

Brevduva no longer reconnects at once, again and again, to a mail server whose process crashes on a request for a
shared folder's access rights.

### Changed
- **Brevduva names itself as Brevduva**: in the IMAP ID command (what mail server logs show as the
  client), calendar and contacts requests, one-click unsubscribe requests, read receipts and the events it writes.
  Nextcloud now lists the app password made when you connect it as "Brevduva" (it said "Mail").
- The release workflow can sign the macOS app with a Developer ID and have Apple notarize it (see CONTRIBUTING.md); it
  does so once the repository has the secrets for it. This release is still signed ad hoc.

## [0.6.1] - 2026-12-03

The first release as Brevduva, a project of its own.

### Added
- **A desktop mail app** that runs on its own, with no Nextcloud, server or Docker. It bundles its mail service, its
  web app and a private PostgreSQL (reachable only through a socket in the app's data folder), keeps the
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
- **Automatic updates** from the latest release on GitHub: Brevduva checks a minute after it starts and every six
  hours (Brevduva > Check for Updates…, or Help on Windows and Linux; switch it off with Check for Updates
  Automatically). The package for your system is downloaded, checked against the SHA-256 GitHub reports for it, and
  installed when you quit or choose Restart Now. This works for the macOS app in a folder you can write to (such as
  Applications), the Windows installer and the AppImage; with the .deb, or a copy run from the disk image, it tells
  you about the new version and opens its release page.
- A new icon: a carrier pigeon with a letter.

[Unreleased]: https://github.com/martindahlswe/brevduva/compare/v1.10.0...HEAD
[1.10.0]: https://github.com/martindahlswe/brevduva/releases/tag/v1.10.0
[1.9.0]: https://github.com/martindahlswe/brevduva/releases/tag/v1.9.0
[1.8.3]: https://github.com/martindahlswe/brevduva/releases/tag/v1.8.3
[1.8.2]: https://github.com/martindahlswe/brevduva/releases/tag/v1.8.2
[1.8.1]: https://github.com/martindahlswe/brevduva/releases/tag/v1.8.1
[1.8.0]: https://github.com/martindahlswe/brevduva/releases/tag/v1.8.0
[1.7.2]: https://github.com/martindahlswe/brevduva/releases/tag/v1.7.2
[1.7.1]: https://github.com/martindahlswe/brevduva/releases/tag/v1.7.1
[1.7.0]: https://github.com/martindahlswe/brevduva/releases/tag/v1.7.0
[1.6.4]: https://github.com/martindahlswe/brevduva/releases/tag/v1.6.4
[1.6.3]: https://github.com/martindahlswe/brevduva/releases/tag/v1.6.3
[1.6.2]: https://github.com/martindahlswe/brevduva/releases/tag/v1.6.2
[1.6.1]: https://github.com/martindahlswe/brevduva/releases/tag/v1.6.1
[1.6.0]: https://github.com/martindahlswe/brevduva/releases/tag/v1.6.0
[1.5.1]: https://github.com/martindahlswe/brevduva/releases/tag/v1.5.1
[1.5.0]: https://github.com/martindahlswe/brevduva/releases/tag/v1.5.0
[1.4.0]: https://github.com/martindahlswe/brevduva/releases/tag/v1.4.0
[1.3.9]: https://github.com/martindahlswe/brevduva/releases/tag/v1.3.9
[1.3.8]: https://github.com/martindahlswe/brevduva/releases/tag/v1.3.8
[1.3.7]: https://github.com/martindahlswe/brevduva/releases/tag/v1.3.7
[1.3.6]: https://github.com/martindahlswe/brevduva/releases/tag/v1.3.6
[1.3.5]: https://github.com/martindahlswe/brevduva/releases/tag/v1.3.5
[1.3.4]: https://github.com/martindahlswe/brevduva/releases/tag/v1.3.4
[1.3.3]: https://github.com/martindahlswe/brevduva/releases/tag/v1.3.3
[1.3.2]: https://github.com/martindahlswe/brevduva/releases/tag/v1.3.2
[1.3.1]: https://github.com/martindahlswe/brevduva/releases/tag/v1.3.1
[1.3.0]: https://github.com/martindahlswe/brevduva/releases/tag/v1.3.0
[1.2.9]: https://github.com/martindahlswe/brevduva/releases/tag/v1.2.9
[1.2.8]: https://github.com/martindahlswe/brevduva/releases/tag/v1.2.8
[1.2.7]: https://github.com/martindahlswe/brevduva/releases/tag/v1.2.7
[1.2.6]: https://github.com/martindahlswe/brevduva/releases/tag/v1.2.6
[1.2.5]: https://github.com/martindahlswe/brevduva/releases/tag/v1.2.5
[1.2.4]: https://github.com/martindahlswe/brevduva/releases/tag/v1.2.4
[1.2.3]: https://github.com/martindahlswe/brevduva/releases/tag/v1.2.3
[1.2.2]: https://github.com/martindahlswe/brevduva/releases/tag/v1.2.2
[1.2.1]: https://github.com/martindahlswe/brevduva/releases/tag/v1.2.1
[1.2.0]: https://github.com/martindahlswe/brevduva/releases/tag/v1.2.0
[1.1.2]: https://github.com/martindahlswe/brevduva/releases/tag/v1.1.2
[1.1.0]: https://github.com/martindahlswe/brevduva/releases/tag/v1.1.0
[1.0.0]: https://github.com/martindahlswe/brevduva/releases/tag/v1.0.0
[0.12.4]: https://github.com/martindahlswe/brevduva/releases/tag/v0.12.4
[0.12.3]: https://github.com/martindahlswe/brevduva/releases/tag/v0.12.3
[0.12.2]: https://github.com/martindahlswe/brevduva/releases/tag/v0.12.2
[0.12.1]: https://github.com/martindahlswe/brevduva/releases/tag/v0.12.1
[0.12.0]: https://github.com/martindahlswe/brevduva/releases/tag/v0.12.0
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
