# Test data folders

Data folders from Brevduva 0.11.3, for testing that an old install updates and keeps its data: the move from
Electron, and from PostgreSQL to SQLite ([rust-tauri-plan.md](rust-tauri-plan.md#moving-data-from-postgresql-to-sqlite)).
They aren't in git: each holds a whole database (about 56 MB) and, in your own copy, your mail.

## Made by script

`scripts/corpus.ts` builds them with this repository's Electron app (0.11.3), against the mail service's
throwaway test servers. It does everything through the app's own API from inside its page, as the UI does, and quits the
app the normal way so PostgreSQL shuts down cleanly. The service's test helpers put the mail on the server and make the keys
and certificates; a stand-in Nextcloud answers the login flow.

```bash
pnpm --dir ncmail test:up                     # Dovecot, Mailpit, Radicale (in Docker, in memory)
pnpm build
node scripts/corpus.ts                        # all scenarios, into ~/Brevduva-corpus/test
node scripts/corpus.ts <out dir> full         # one scenario
```

Each goes into `<out>/<scenario>-<platform>/Brevduva (development)`, with a `manifest.json` saying what was made and
whether PostgreSQL shut down cleanly.

| Scenario | What's in it |
| --- | --- |
| `empty` | The first start: no account yet |
| `basic` | One account, 12 messages |
| `full` | Three accounts. **Work**: 23 messages, a conversation, an attachment, a flagged message, a folder `Clients/Acme`, the label Work on a message, a saved search, a second sender address with a Reply-To, a template, a message snoozed for a week, one scheduled for tomorrow, a draft, a trusted image sender, filters and out-of-office (ManageSieve), an OpenPGP key pair and an S/MIME certificate. **Team** shares a folder with Work. **Offline**: two changes waiting for a server that can't be reached. Plus a CalDAV/CardDAV account (Radicale) with an event and a contact, Nextcloud connected, and a changed setting |

The `full` folder, checked in its database: accounts 3, folders 22, messages 31, identities 4, labels 1,
saved_searches 1, templates 1, snoozes 1, outbox 1, pending_changes 2, crypto_keys 2, sieve_settings 1,
image_senders 1, dav_accounts 1, dav_objects 1, dav_contacts 1, nextcloud_links 1, desktop_settings 1, user_prefs 1.

Notes:

- The key is in `secret-key.enc`, encrypted with the same keychain item as the installed app's ("Brevduva Safe
  Storage" on a Mac): the development build goes by the same name. So they open only on the Mac that made them.
- They point at the test servers' ports; the servers keep nothing (they run in memory), so mail and calendars aren't
  there any more after a restart. The migration only reads the database, so that doesn't matter for it.
- Windows and Linux folders: the same script, run there (the test servers have to be reachable from the machine).

## They update to this Brevduva

`src-tauri/checks/corpus-update.sh` starts this build (a bench build) twice on a copy of each folder given, counts every
table's rows before and after (`checks/corpus-counts.mjs`, with the folder's own PostgreSQL), and says whether any were
lost (more rows is fine: an account whose server answers syncs meanwhile), what stayed and whether Electron's leftovers
went. The folders given are only read.

```bash
cargo build --release --features bench -p brevduva
src-tauri/checks/corpus-update.sh ~/Brevduva-corpus/test/*/"Brevduva (development)" ~/Brevduva-corpus/mac-0.11.3-*
```

On 10 December 2026 (0.12.1): `empty`, `basic`, `full` and a copy of a real folder (7,492 rows) all started twice and lost
nothing.

This check was written for 0.12, which still ran on PostgreSQL: it counts the PostgreSQL tables. From 1.0 the first
start moves the data into SQLite, and the move is checked by `adapters/http/conformance/move.mjs` instead.

## Your own

A copy of a real Brevduva data folder, from the installed app, quit first:

```bash
mkdir -p ~/Brevduva-corpus && ditto ~/Library/Application\ Support/Brevduva ~/Brevduva-corpus/mac-0.11.3-2026-12-09
```

It's readable only on that computer as that user (the key stays in the keychain), and stays outside git.
