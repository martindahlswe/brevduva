//! The schema, as numbered migrations: `user_version` says how many have run. A migration is never changed once released;
//! a change is a new one at the end. Each runs in a transaction with its `user_version` bump, so a failed one leaves the
//! database as it was.

use crate::StoreError;

/// Each step of the schema, oldest first.
const MIGRATIONS: &[&str] = &[
    // 1: the desktop app's own settings (NCMail's desktop_settings: the Nextcloud address)
    "create table settings (key text primary key, value text not null) strict;",
    // 2: mail accounts (passwords sealed with the folder's key), their sender identities, and the person's preferences.
    // Times are milliseconds since 1970 (UTC); ids are UUIDs as text, as NCMail's.
    "create table accounts (
       id text primary key,
       name text not null,
       email text not null,
       imap_host text not null, imap_port integer not null, imap_security text not null,
       imap_username text not null, imap_password_enc text not null,
       smtp_host text not null, smtp_port integer not null, smtp_security text not null,
       smtp_username text not null, smtp_password_enc text not null,
       sync_months integer,
       index_bodies integer not null default 0,
       supports_acl integer not null default 0,
       created_at integer not null
     ) strict;
     create table identities (
       id text primary key,
       account_id text not null references accounts(id) on delete cascade,
       name text not null,
       email text not null,
       is_default integer not null default 0,
       signature_html text not null default '',
       signature_is_html integer not null default 0,
       signature_text text not null default '',
       reply_to text not null default '',
       created_at integer not null
     ) strict;
     create unique index identities_one_default on identities (account_id) where is_default;
     create unique index identities_account_email on identities (account_id, lower(email));
     create table prefs (
       id integer primary key check (id = 1),
       notify_new_mail integer not null default 1,
       read_receipts text not null default 'ask'
     ) strict;",
    // 3: the mirror of each account's folders and message headers (phase 2 step 3). Flags are a JSON array (with \\Seen and \\Flagged
    // also as columns, for the lists' filters and counts); times are
    // milliseconds. A folder's sync position: uidvalidity, uidnext, highestmodseq; mail older than window_start isn't
    // mirrored yet (unsynced_older says how much). thread_id and base_subject are filled by threading (step 5).
    "create table folders (
       id integer primary key,
       account_id text not null references accounts(id) on delete cascade,
       path text not null,
       name text not null,
       delimiter text,
       special_use text,
       selectable integer not null default 1,
       uidvalidity integer,
       uidnext integer,
       highestmodseq integer,
       total integer not null default 0,
       unseen integer not null default 0,
       last_synced_at integer,
       status_checked_at integer,
       sync_error text,
       window_start integer,
       unsynced_older integer not null default 0,
       namespace text not null default 'personal',
       shared_owner text,
       rights text,
       unique (account_id, path)
     ) strict;
     create table messages (
       id integer primary key,
       folder_id integer not null references folders(id) on delete cascade,
       uid integer not null,
       message_id text,
       in_reply_to text,
       refs text not null default '[]',
       subject text not null default '',
       from_name text not null default '',
       from_addr text not null default '',
       to_addrs text not null default '[]',
       cc_addrs text not null default '[]',
       date integer not null,
       flags text not null default '[]',
       seen integer not null default 0,
       flagged integer not null default 0,
       size integer not null default 0,
       has_attachments integer not null default 0,
       thread_id integer,
       base_subject text,
       search_text text not null default '',
       unique (folder_id, uid)
     ) strict;
     create index messages_folder_date on messages (folder_id, date desc, id desc);
     create index messages_unseen_date on messages (folder_id, date desc, id desc) where not seen;",
    // 4: someone else's folders the server lists but refuses (STATUS refused: unavailable; opening refused: open refused),
    // when opening was last tried, and dropped connections (phase 2 step 3)
    "alter table folders add column unavailable_at integer;
     alter table folders add column open_refused_at integer;
     alter table folders add column open_checked_at integer;
     alter table folders add column drops integer not null default 0;
     alter table folders add column dropped_at integer;",
    // 5: reading mail (phase 2 step 4). Folders and messages are made again with ids that are never handed out twice
    // (AUTOINCREMENT, as NCMail's sequences): work still holding the id of something removed (a retry, a window's cache)
    // must find nothing, not another account's folder. They're only a mirror of the server, so they sync again. Then
    // parsed bodies, sealed and bound to their message; senders whose remote images load without asking; and the people
    // you write with (suggestions, and the look-alike check), filled by sync.
    "drop table messages;
     drop table folders;
     create table folders (
       id integer primary key autoincrement,
       account_id text not null references accounts(id) on delete cascade,
       path text not null,
       name text not null,
       delimiter text,
       special_use text,
       selectable integer not null default 1,
       uidvalidity integer,
       uidnext integer,
       highestmodseq integer,
       total integer not null default 0,
       unseen integer not null default 0,
       last_synced_at integer,
       status_checked_at integer,
       sync_error text,
       window_start integer,
       unsynced_older integer not null default 0,
       namespace text not null default 'personal',
       shared_owner text,
       rights text,
       unavailable_at integer,
       open_refused_at integer,
       open_checked_at integer,
       drops integer not null default 0,
       dropped_at integer,
       unique (account_id, path)
     ) strict;
     create table messages (
       id integer primary key autoincrement,
       folder_id integer not null references folders(id) on delete cascade,
       uid integer not null,
       message_id text,
       in_reply_to text,
       refs text not null default '[]',
       subject text not null default '',
       from_name text not null default '',
       from_addr text not null default '',
       to_addrs text not null default '[]',
       cc_addrs text not null default '[]',
       date integer not null,
       flags text not null default '[]',
       seen integer not null default 0,
       flagged integer not null default 0,
       size integer not null default 0,
       has_attachments integer not null default 0,
       thread_id integer,
       base_subject text,
       search_text text not null default '',
       unique (folder_id, uid)
     ) strict;
     create index messages_folder_date on messages (folder_id, date desc, id desc);
     create index messages_unseen_date on messages (folder_id, date desc, id desc) where not seen;
     create table message_bodies (
       message_id integer primary key references messages(id) on delete cascade,
       v integer not null,
       sealed text not null
     ) strict;
     create table image_senders (sender text primary key) strict;
     create table contacts (
       account_id text not null references accounts(id) on delete cascade,
       email text not null,
       name text not null default '',
       from_count integer not null default 0,
       to_count integer not null default 0,
       last_date integer not null default 0,
       primary key (account_id, email)
     ) strict;",
    // 6: search and conversations (phase 2 step 5). Every Message-ID, In-Reply-To and References value is a thread key:
    // messages sharing one are a conversation, and the keys are remembered so a reply whose parent isn't here yet still
    // joins it later. Thread ids come from a counter that never hands one out twice. message_text is the optional local
    // index of message text (an account's index_bodies), one row per message, its rowid the message's id.
    "create table thread_keys (
       account_id text not null references accounts(id) on delete cascade,
       msgid text not null,
       thread_id integer not null,
       primary key (account_id, msgid)
     ) strict, without rowid;
     create index thread_keys_thread on thread_keys (account_id, thread_id);
     create table thread_ids (id integer primary key autoincrement) strict;
     create index messages_thread on messages (thread_id, date, id) where thread_id is not null;
     create index messages_base_subject on messages (base_subject) where base_subject is not null;
     create virtual table message_text using fts5 (text, tokenize = 'unicode61 remove_diacritics 0');
     create trigger messages_text_gone after delete on messages begin
       delete from message_text where rowid = old.id;
     end;",
    // 7: sending (phase 2 step 6). The outbox holds finished messages until they go: a few seconds (undo send) or until a
    // set time (send later). raw is sealed for the account (`Secrets::seal_for("outbox", …)`), as NCMail stores it;
    // copies are separately encrypted Bcc copies, [{to, raw (base64)}]. Times are milliseconds. Templates are reusable
    // messages (a name, a subject, a rich-text body).
    "create table outbox (
       id integer primary key autoincrement,
       account_id text not null references accounts(id) on delete cascade,
       from_addr text not null,
       to_addrs text not null,
       subject text not null default '',
       raw blob,
       copies text,
       send_at integer not null,
       status text not null default 'pending' check (status in ('pending', 'sending', 'sent', 'failed', 'cancelled')),
       error text,
       draft_uid integer,
       claimed_at integer,
       created_at integer not null
     ) strict;
     create index outbox_due on outbox (status, send_at);
     create table templates (
       id text primary key,
       name text not null,
       subject text not null default '',
       html text not null default '',
       created_at integer not null
     ) strict;",
    // 8: working offline, labels, saved searches, snoozes (phase 2 step 7). pending_changes are changes made while the mail
    // server couldn't be reached: made here at once, on the server before the next sync, oldest first (flags are JSON
    // arrays). pending_failures are the ones given up on, shown once. Labels are IMAP keywords ($ncl_<slug>) on the
    // messages; the table holds their names and colours. A snooze remembers where a message waits (the Snoozed folder,
    // its UID there) and where it goes back to, and when. Times are milliseconds.
    "create table pending_changes (
       id integer primary key autoincrement,
       account_id text not null references accounts(id) on delete cascade,
       message_id integer,
       folder_id integer not null,
       uid integer not null,
       action text not null check (action in ('flags', 'move', 'expunge')),
       add_flags text not null default '[]',
       remove_flags text not null default '[]',
       dest_folder_id integer,
       attempts integer not null default 0,
       last_error text,
       created_at integer not null
     ) strict;
     create index pending_changes_account on pending_changes (account_id, id);
     create table pending_failures (
       account_id text not null references accounts(id) on delete cascade,
       action text not null,
       error text not null,
       at integer not null
     ) strict;
     create table labels (
       account_id text not null references accounts(id) on delete cascade,
       slug text not null,
       name text not null,
       color text not null default '#2563eb',
       primary key (account_id, slug)
     ) strict;
     create table saved_searches (
       id integer primary key autoincrement,
       account_id text not null references accounts(id) on delete cascade,
       name text not null,
       query text not null,
       created_at integer not null
     ) strict;
     create table snoozes (
       id integer primary key autoincrement,
       account_id text not null references accounts(id) on delete cascade,
       dest_folder_id integer not null,
       dest_path text not null,
       dest_uid integer not null,
       return_path text not null,
       until integer not null
     ) strict;
     create index snoozes_due on snoozes (until);",
    // 9: calendars and contacts (phase 2 step 8). The CalDAV and CardDAV servers connected, their calendars and address
    // books, a copy of each calendar's objects (sealed for "dav", their URL as context; starts_at / ends_at bound their
    // events, ends_at null for a series without end) and of each address book's cards (sealed for "card"; emails,
    // phones, categories and members as JSON arrays). Calendar changes made offline wait in pending_dav_changes (sealed
    // for "davq"). calendar_links names the calendar a mail account puts its invitations into (a calendar here, or for
    // links from NCMail a Nextcloud server, user and sealed password of their own); calendar_imports what has been put
    // there and how you answered; invite_queue new mail that may hold an invitation, until it's added (or given up on). Times are milliseconds.
    "create table dav_accounts (
       id text primary key,
       name text not null,
       base_url text not null,
       username text not null default '',
       password_enc text,
       use_nextcloud integer not null default 0,
       calendar_home text not null default '',
       addressbook_home text not null default '',
       created_at integer not null
     ) strict;
     create table dav_collections (
       id text primary key,
       dav_account_id text not null references dav_accounts(id) on delete cascade,
       kind text not null check (kind in ('calendar', 'addressbook')),
       url text not null,
       name text not null,
       color text not null default '',
       enabled integer not null default 1,
       read_only integer not null default 0,
       synced_at integer,
       calendar_synced_at integer,
       last_error text,
       unique (dav_account_id, url)
     ) strict;
     create table dav_objects (
       collection_id text not null references dav_collections(id) on delete cascade,
       url text not null,
       etag text not null default '',
       sealed blob not null,
       starts_at integer,
       ends_at integer,
       primary key (collection_id, url)
     ) strict;
     create index dav_objects_range on dav_objects (collection_id, starts_at);
     create table pending_dav_changes (
       id integer primary key autoincrement,
       collection_id text not null references dav_collections(id) on delete cascade,
       url text not null,
       kind text not null check (kind in ('create', 'update', 'delete')),
       sealed blob,
       base_etag text not null default '',
       created_at integer not null
     ) strict;
     create table pending_dav_failures (
       collection_id text not null references dav_collections(id) on delete cascade,
       error text not null,
       at integer not null
     ) strict;
     create table dav_contacts (
       collection_id text not null references dav_collections(id) on delete cascade,
       href text not null,
       name text not null default '',
       emails text not null default '[]',
       org text not null default '',
       phones text not null default '[]',
       etag text not null default '',
       sealed blob,
       uid text not null default '',
       categories text not null default '[]',
       kind text not null default '',
       members text not null default '[]',
       primary key (collection_id, href)
     ) strict;
     create table calendar_links (
       account_id text primary key references accounts(id) on delete cascade,
       collection_id text references dav_collections(id) on delete cascade,
       auto_import integer not null default 1,
       base_url text not null default '',
       username text not null default '',
       password_enc text,
       calendar_href text not null default '',
       calendar_name text not null default '',
       use_connection integer not null default 0,
       created_at integer not null
     ) strict;
     create table calendar_imports (
       account_id text not null references accounts(id) on delete cascade,
       uid text not null,
       recurrence_id text not null default '',
       sequence integer not null default 0,
       href text not null,
       status text not null default '',
       message_id integer,
       imported_at integer not null,
       answer text not null default '',
       primary key (account_id, uid, recurrence_id)
     ) strict;
     create table invite_queue (
       message_id integer primary key references messages(id) on delete cascade,
       account_id text not null references accounts(id) on delete cascade,
       attempts integer not null default 0,
       next_at integer not null,
       last_error text not null default '',
       created_at integer not null
     ) strict;
     create index invite_queue_due on invite_queue (next_at);",
    // 10 (Phase 2 step 9): where an account's filters live, when not on its mail server with its mail login
    "create table sieve_settings (
       account_id text primary key references accounts(id) on delete cascade,
       host text not null default '',
       port integer not null default 4190,
       security text not null default 'starttls',
       username text not null default '',
       password_enc text
     ) strict;",
    // 11 (Phase 2 step 10): PGP keys and S/MIME certificates (NCMail's crypto_keys). emails and key_ids are JSON
    // arrays; private_enc is sealed like account passwords; from_message marks a certificate kept from a signed message
    "create table crypto_keys (
       id text primary key,
       account_id text not null references accounts(id) on delete cascade,
       kind text not null,
       has_private integer not null default 0,
       emails text not null default '[]',
       name text not null default '',
       fingerprint text not null,
       key_ids text not null default '[]',
       not_before integer,
       not_after integer,
       can_sign integer not null default 1,
       can_encrypt integer not null default 1,
       public_data text not null,
       private_enc text,
       info text not null default '{}',
       from_message integer not null default 0,
       created_at integer not null
     ) strict;
     create unique index crypto_keys_unique on crypto_keys (account_id, kind, fingerprint);",
    // 12 (Phase 2 step 11): the connection to the user's Nextcloud (NCMail's nextcloud_links, for its one desktop user):
    // the address it was made with, the user, and the app password, sealed like account passwords
    "create table nextcloud_link (
       id integer primary key check (id = 1),
       base_url text not null,
       username text not null,
       password_enc text not null
     ) strict;",
    // 13 (the data move from NCMail's PostgreSQL): where the mail of an invitation imported before the move was, so the
    // import finds that message again once the first sync has mirrored it (message ids start afresh)
    "create table moved_imports (
       account_id text not null references accounts(id) on delete cascade,
       uid text not null,
       recurrence_id text not null default '',
       folder_path text not null,
       uidvalidity integer,
       msg_uid integer not null,
       header text,
       primary key (account_id, uid, recurrence_id)
     ) strict;",
    // 14 (the 500,000-header speed check): what NCMail indexes for the list's other sorts, starred mail,
    // conversations and header search. The
    // expressions and the collation are the list query's own (messages.rs SORTS, `collate text`), or SQLite can't use them
    "create index messages_sort_from on messages (folder_id, lower(coalesce(nullif(from_name, ''), from_addr)) collate text, id);
     create index messages_sort_subject on messages (folder_id, lower(subject) collate text, id);
     create index messages_sort_size on messages (folder_id, size desc, id desc);
     create index messages_flagged_date on messages (folder_id, date desc, id desc) where flagged;
     create index messages_folder_thread on messages (folder_id, thread_id, date desc, id desc);
     -- a conversation's counts and senders for the list (messages.rs add_thread_stats) from the index alone
     drop index messages_thread;
     create index messages_thread on messages (thread_id, date, id, folder_id, seen, flagged, has_attachments, from_name, from_addr)
       where thread_id is not null;
     -- NCMail's trigram index for header search (search.rs header_like): a substring of three characters or more is
     -- found without reading every row. Kept in step with messages by triggers; detail none keeps it small
     create virtual table messages_trigram using fts5 (search_text, content = 'messages', content_rowid = 'id',
       tokenize = 'trigram', detail = 'none');
     insert into messages_trigram (messages_trigram) values ('rebuild');
     create trigger messages_trigram_add after insert on messages begin
       insert into messages_trigram (rowid, search_text) values (new.id, new.search_text);
     end;
     create trigger messages_trigram_remove after delete on messages begin
       insert into messages_trigram (messages_trigram, rowid, search_text) values ('delete', old.id, old.search_text);
     end;
     create trigger messages_trigram_change after update of search_text on messages begin
       insert into messages_trigram (messages_trigram, rowid, search_text) values ('delete', old.id, old.search_text);
       insert into messages_trigram (rowid, search_text) values (new.id, new.search_text);
     end;",
    // 15 (1.1.2): follow-up reminders and muted conversations. A follow-up remembers a message you sent by its
    // Message-ID (as thread_keys keeps it: lower case, with <>), whom it went to, and when to bring it back if nobody
    // has answered. A muted conversation is remembered by its thread keys, and since when (mail dated later skips the
    // Inbox). The outbox keeps the Message-ID and the follow-up time of a message that waits to be sent. Times are
    // milliseconds.
    "create table follow_ups (
       id integer primary key autoincrement,
       account_id text not null references accounts(id) on delete cascade,
       msgid text not null,
       subject text not null default '',
       to_addrs text not null default '[]',
       sent_at integer not null,
       due integer not null,
       attempts integer not null default 0,
       created_at integer not null,
       unique (account_id, msgid)
     ) strict;
     create index follow_ups_due on follow_ups (due);
     create table muted_keys (
       account_id text not null references accounts(id) on delete cascade,
       msgid text not null,
       muted_at integer not null,
       primary key (account_id, msgid)
     ) strict;
     alter table outbox add column message_id text;
     alter table outbox add column follow_up_at integer;",
    // 16 (1.1.2): each Inbox's newest message for the new-mail notices (notices.rs, every check), found at once rather
    // than by going through every message of the folder: no other index has the id right after the folder
    "create index messages_folder_id on messages (folder_id, id);",
    // 17 (split inbox and the Screener): each message's kind ('people', 'newsletter', 'notification'; null until known,
    // as for mail mirrored before this), and what you decided about a sender who wrote to you for the first time
    // ('yes', 'no', 'newsletter'), by lower-case address for every account, since when, and the accounts whose filters
    // got a rule for a 'no'. The senders of mail you starred or answered are known senders: found in a small index of
    // only those messages
    "alter table messages add column category text;
     create table screener (
       address text primary key,
       decision text not null check (decision in ('yes', 'no', 'newsletter')),
       decided_at integer not null,
       sieve_accounts text not null default '[]'
     ) strict;
     create index messages_kept_from on messages (lower(from_addr)) where flagged or instr(flags, 'Answered') > 0;",
    // 18 (contacts): each copied card's photo fingerprint ('' when it has none), so the list and the mail list show
    // contact photos without opening every card. The copies are read again from the servers once (their ETags are
    // forgotten) to fill it in.
    "alter table dav_contacts add column photo text not null default '';
     update dav_contacts set etag = '';",
    // 19 (1.2): sending that recovers by itself. A message whose sending failed for a while (the connection, a busy
    // server) waits again ('pending', error = why) until `send_at`: `retry` says how ('later', or 'offline': waiting
    // for the connection, which isn't counted), `attempts` how many tries failed, `failing_since` (milliseconds) when
    // the first one did, so it stops after a day.
    "alter table outbox add column retry text;
     alter table outbox add column attempts integer not null default 0;
     alter table outbox add column failing_since integer;",
    // 20 (1.2): a message sent in parts (encrypted mail with Bcc: the main transaction, then one per Bcc copy) keeps
    // what went: `main_sent` once the main transaction went, and each copy that went leaves `copies`. A try after a
    // failure sends only the rest, never a part twice.
    // A Screener decision keeps the newest message id mirrored when it was made (`decided_id`): mail that arrived after
    // it is told by its id, not by its Date header, which the sender writes (and can backdate). Decisions made before
    // count from now.
    "alter table outbox add column main_sent integer not null default 0;
     alter table screener add column decided_id integer not null default 0;
     update screener set decided_id = (select coalesce(max(id), 0) from messages);",
    // 21 (VIPs): mail by its sender, for the VIP smart folder and its count (vips.rs), found without going through
    // every message
    "create index messages_from on messages (lower(from_addr), date desc, id desc);",
    // 22 (mail extras): which kinds of things each calendar holds (its supported-calendar-component-set, e.g.
    // "VEVENT,VTODO"; '' when the server doesn't say), so task lists (VTODO) are found for the Tasks view and lists that
    // hold only tasks stay out of the calendar. Filled in when the collections are next listed.
    "alter table dav_collections add column components text not null default '';",
    // 23 (1.2 review): the message is encrypted (its body structure says multipart/encrypted or S/MIME), so a reply
    // from a notification can refuse it when the body can't be read (offline). Mail mirrored before counts as not.
    "alter table messages add column encrypted integer not null default 0;",
    // 24 (Spotlight): the messages handed to the system's search (core/src/spotlight.rs), by id. No reference to
    // messages: a row whose message is gone is one to take back from Spotlight.
    "create table spotlight (message_id integer primary key) strict;",
    // 25 (smart features): the answers of the language model on this computer (a conversation's summary, what to do),
    // kept by kind, model and conversation (its first and newest message and how many), sealed with the data folder's
    // key as they may come from encrypted mail (smart.rs). Turning the features off empties it.
    "create table smart_cache (
       key text primary key,
       sealed blob not null,
       made_at integer not null
     ) strict;",
    // 26 (smart features, review): each kept answer says whose mail it came from (`account_id`), so removing an
    // account removes its answers too. What was kept before is let go (it's only a cache).
    "drop table smart_cache;
     create table smart_cache (
       key text primary key,
       account_id text not null references accounts(id) on delete cascade,
       sealed blob not null,
       made_at integer not null
     ) strict;
     create index smart_cache_account on smart_cache (account_id);",
    // 27 (standards audit, UIDVALIDITY): the UIDVALIDITY a queued change and a snooze's UID were learnt under (RFC
    // 3501 / 9051 §2.3.1.1), so a folder renumbered on the server before the change is sent, or the message woken, is
    // never acted on with a UID that may now name another message. Rows from before have none (null): they count as
    // made under the folder's UIDVALIDITY as the mirror has it.
    "alter table pending_changes add column uidvalidity integer;
     alter table snoozes add column uidvalidity integer;",
    // 28: the name the account's own receiving server writes in its Authentication-Results (its authserv-id, RFC 8601),
    // as the person set it: only results under one of these names are believed. Several are separated by commas; null
    // when not set (the mail server's host name is believed then, as before).
    "alter table accounts add column authserv_ids text;",
    // 29 (1.2.7): an address book or calendar someone else owns (shared with you, or made up by the server), as its
    // DAV owner says: others can write into it, so its cards don't make a sender known to the Screener nor stand in
    // for a group's members. Rows from before count as yours until the next sync of the account's collections.
    "alter table dav_collections add column shared integer not null default 0;",
    // 30 (1.2.7, invitations): who you invited to an event from this app (by calendar and UID), as they are the only
    // people the app mails an invitation, change or cancellation to; and the mail accounts whose invitations you
    // stopped adding by themselves, kept apart from the calendar they went to, so the choice outlives that calendar
    // (its connection removed, Nextcloud connected again). An account that had stopped them keeps that choice.
    "create table invited_here (
       collection_id text not null references dav_collections(id) on delete cascade,
       uid text not null,
       email text not null,
       primary key (collection_id, uid, email)
     ) strict;
     create table invite_import_off (
       account_id text primary key references accounts(id) on delete cascade
     ) strict;
     insert into invite_import_off (account_id) select account_id from calendar_links where not auto_import;",
    // 31 (1.3.1, sender trust): the message's sender could not be confirmed (its From domain did not pass the account's
    // own receiving server's checks, worked out when it was mirrored: core/src/senders.rs), so it never counts as from
    // someone you know and can't join conversations together; and the accounts whose server has confirmed a sender at
    // least once (until then nothing counts as unconfirmed: a server that writes no results is no reason to doubt
    // anyone). Mail mirrored before counts as confirmed, as it did.
    "alter table messages add column unverified integer not null default 0;
     alter table accounts add column senders_checked integer not null default 0;",
    // 32 (1.5.0, more than one Nextcloud): the connections to Nextcloud, each with the address it was made with, the
    // user, the app password (sealed like account passwords) and a name of the user's choosing ('' until named). The
    // main one is the one at the Nextcloud address under Settings; the one there was is copied over (nextcloud_link is
    // left as it was, unused). And the Nextcloud a mail account uses for Files, Talk and the like: null for the main
    // one, 'none' for none, or a connection's id.
    "create table nextcloud_links (
       id text primary key,
       base_url text not null unique,
       username text not null,
       password_enc text not null,
       label text not null default '',
       created_at integer not null default 0
     ) strict;
     insert into nextcloud_links (id, base_url, username, password_enc)
       select lower(hex(randomblob(8))), base_url, username, password_enc from nextcloud_link;
     alter table accounts add column nextcloud_id text;",
    // 33 (1.6.0, calendar subscriptions): a calendar read from a web address (an .ics or webcal:// feed) is a
    // connection of its own, marked here, with the feed's address as base_url and one read-only calendar at the same
    // address; its events are kept like any calendar's, so the views, colours and reminders work on them too. And what
    // a calendar's server lets you do with it: share it with people (1), publish it as a public link (2).
    "alter table dav_accounts add column subscription integer not null default 0;
     alter table dav_collections add column sharing integer not null default 0;",
    // 34 (search by meaning): each message's meaning as numbers, made on this computer by an embedding model
    // (core smart/meaning.rs): the model's id, and its vector cut to a few hundred numbers, stored as a scale (f32) and
    // one signed byte for each number. Gone with its message; all of it gone when search by meaning is turned off.
    "create table meaning (
       message_id integer primary key references messages(id) on delete cascade,
       model text not null,
       vec blob not null
     ) strict;",
];

pub(crate) const fn latest() -> i64 {
    MIGRATIONS.len() as i64
}

pub(crate) fn run(conn: &mut rusqlite::Connection) -> Result<(), StoreError> {
    let found: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if found > latest() {
        return Err(StoreError::Newer { found, known: latest() });
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(found as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i as i64 + 1)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use rusqlite::types::Value;

    /// A database as a release with `version` migrations left it: opened as `Store::open` opens one (foreign keys on,
    /// the "text" collation that migration 14's indexes use).
    fn at_version(version: usize) -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("pragma foreign_keys = on;").unwrap();
        c.create_collation("text", crate::text_order).unwrap();
        for sql in &MIGRATIONS[..version] {
            c.execute_batch(sql).unwrap();
        }
        c.pragma_update(None, "user_version", version as i64).unwrap();
        c
    }

    /// A database at `version` holding `rows`, upgraded to the latest schema: the way to check that a migration keeps
    /// (or reshapes) what was there. Foreign keys are off while the rows go in, so a row needs only the columns the
    /// test is about; the upgrade runs with them on, as it does in the app.
    fn upgraded(version: usize, rows: &str) -> Connection {
        let mut c = at_version(version);
        c.execute_batch(&format!("pragma foreign_keys = off; {rows} pragma foreign_keys = on;")).unwrap();
        run(&mut c).unwrap();
        assert_eq!(c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), latest());
        c
    }

    fn one<T: rusqlite::types::FromSql>(c: &Connection, sql: &str) -> T {
        c.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn column_list<T: rusqlite::types::FromSql>(c: &Connection, sql: &str) -> Vec<T> {
        c.prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    }

    /// The tables of the schema (not SQLite's own, nor the full-text indexes and their shadow tables).
    fn tables(c: &Connection) -> Vec<String> {
        column_list(
            c,
            "select name from pragma_table_list where schema = 'main' and type = 'table' and name not like 'sqlite_%' order by name",
        )
    }

    /// Everything the schema is made of: each table, index, trigger and view as SQLite keeps it, and each table's
    /// columns as `pragma table_info` gives them (name, type, not null, default, primary key).
    fn schema(c: &Connection) -> Vec<String> {
        let mut out: Vec<String> = c
            .prepare("select type, name, tbl_name, coalesce(sql, '') from sqlite_master order by type, name")
            .unwrap()
            .query_map([], |r| {
                Ok(format!(
                    "{} {} on {}: {}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        for t in tables(c) {
            let cols = c
                .prepare("select name, type, \"notnull\", coalesce(dflt_value, ''), pk from pragma_table_info(?1) order by cid")
                .unwrap()
                .query_map([&t], |r| Ok(format!("{t}.{} {} notnull={} default={} pk={}", r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect::<Vec<_>>();
            out.extend(cols);
        }
        out
    }

    /// The value a column without a default gets in [`fill_every_table`]: what its check allows, else one of its type.
    fn sample(table: &str, column: &str, ty: &str) -> &'static str {
        match (table, column) {
            ("outbox", "status") => "'pending'",
            ("pending_changes", "action") => "'move'",
            ("dav_collections", "kind") => "'addressbook'",
            ("pending_dav_changes", "kind") => "'update'",
            ("screener", "decision") => "'yes'",
            _ if ty.eq_ignore_ascii_case("integer") => "1",
            _ if ty.eq_ignore_ascii_case("blob") => "x'01'",
            _ => "'x'",
        }
    }

    /// One row in every table the database has: columns with a default get it, the others a value of their type. The
    /// tables filled, with each one's row as it went in.
    fn fill_every_table(c: &Connection) -> Vec<(String, Vec<String>, Vec<Value>)> {
        c.execute_batch("pragma foreign_keys = off;").unwrap();
        let mut filled = Vec::new();
        for t in tables(c) {
            let cols: Vec<(String, String, bool)> = c
                .prepare("select name, type, dflt_value is not null from pragma_table_info(?1) order by cid")
                .unwrap()
                .query_map([&t], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            let given: Vec<&(String, String, bool)> = cols.iter().filter(|(_, _, has_default)| !has_default).collect();
            let sql = if given.is_empty() {
                format!("insert into \"{t}\" default values")
            } else {
                format!(
                    "insert into \"{t}\" ({}) values ({})",
                    given.iter().map(|(n, _, _)| format!("\"{n}\"")).collect::<Vec<_>>().join(", "),
                    given.iter().map(|(n, ty, _)| sample(&t, n, ty)).collect::<Vec<_>>().join(", ")
                )
            };
            c.execute(&sql, []).unwrap_or_else(|e| panic!("{sql}: {e}"));
            let names: Vec<String> = cols.into_iter().map(|(n, _, _)| n).collect();
            let row = row_of(c, &t, &names);
            filled.push((t, names, row));
        }
        c.execute_batch("pragma foreign_keys = on;").unwrap();
        filled
    }

    fn row_of(c: &Connection, table: &str, columns: &[String]) -> Vec<Value> {
        let cols = columns.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", ");
        c.query_row(&format!("select {cols} from \"{table}\""), [], |r| {
            (0..columns.len()).map(|i| r.get::<_, Value>(i)).collect()
        })
        .unwrap()
    }

    /// Tables a migration drops and makes again (their rows are let go: a mirror that syncs again, a cache), by the
    /// migration that does it.
    const REMADE: &[(usize, &str)] = &[(5, "folders"), (5, "messages"), (26, "smart_cache")];

    /// A database last opened by any release, with a row in every table it had, upgrades to the latest schema: the
    /// same schema a new database gets, with every row kept as it was (but those of the tables a migration makes
    /// again). A migration whose SQL depends on what is in the database, or that loses or changes rows by mistake,
    /// fails here.
    #[test]
    fn every_older_database_with_data_upgrades_to_the_same_schema_as_a_new_one() {
        let new = schema(&at_version(MIGRATIONS.len()));
        for version in 0..=MIGRATIONS.len() {
            let mut c = at_version(version);
            let filled = fill_every_table(&c);
            run(&mut c).unwrap_or_else(|e| panic!("upgrading from {version}: {e}"));
            assert_eq!(c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), latest());
            assert_eq!(schema(&c), new, "the schema upgraded from {version}");
            for (t, columns, before) in filled {
                if REMADE.iter().any(|(m, r)| *r == t && version < *m) {
                    assert_eq!(
                        one::<i64>(&c, &format!("select count(*) from \"{t}\"")),
                        0,
                        "{t} upgraded from {version}"
                    );
                    continue;
                }
                assert_eq!(row_of(&c, &t, &columns), before, "the row of {t} upgraded from {version}");
            }
        }
    }

    /// A database from a newer release is left alone: this one doesn't know its schema.
    #[test]
    fn a_database_from_a_newer_release_is_refused() {
        let mut c = at_version(MIGRATIONS.len());
        c.pragma_update(None, "user_version", latest() + 1).unwrap();
        assert!(
            matches!(run(&mut c), Err(StoreError::Newer { found, known }) if found == latest() + 1 && known == latest())
        );
    }

    /// A migration that fails changes nothing: not its first statements, nor the version. The ones before it stay done.
    #[test]
    fn a_migration_that_fails_leaves_the_database_as_it_was() {
        let mut c = at_version(30);
        // in the way of migration 32's first table, so its last statement (a column of accounts) must not stay either
        c.execute_batch("create table nextcloud_links (id text);").unwrap();
        assert!(run(&mut c).is_err());
        assert_eq!(c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), 31);
        assert_eq!(one::<i64>(&c, "select count(*) from pragma_table_info('messages') where name = 'unverified'"), 1);
        assert_eq!(one::<i64>(&c, "select count(*) from pragma_table_info('accounts') where name = 'nextcloud_id'"), 0);
    }

    /// Migration 5 makes the mirror again with ids that are never handed out twice: the accounts and their sender
    /// addresses stay, the folders and messages of before go (the next sync mirrors them again).
    #[test]
    fn the_mirror_made_again_keeps_accounts_and_their_sender_addresses() {
        let c = upgraded(
            4,
            "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
               smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
             values ('a', 'Work', 'me@example.test', 'imap.example.test', 993, 'tls', 'me', 'sealed', 'smtp.example.test', 465, 'tls', 'me', 'sealed', 1);
             insert into identities (id, account_id, name, email, is_default, created_at) values ('i', 'a', 'Me', 'me@example.test', 1, 1);
             insert into folders (id, account_id, path, name) values (7, 'a', 'INBOX', 'INBOX');
             insert into messages (folder_id, uid, date) values (7, 1, 0);",
        );
        assert_eq!(one::<String>(&c, "select email from accounts"), "me@example.test");
        assert_eq!(
            one::<String>(&c, "select email from identities where account_id = 'a' and is_default"),
            "me@example.test"
        );
        assert_eq!(one::<i64>(&c, "select count(*) from folders") + one::<i64>(&c, "select count(*) from messages"), 0);
        // a folder mirrored again never takes an id one had before it was removed
        c.execute_batch(
            "insert into folders (account_id, path, name) values ('a', 'INBOX', 'INBOX'); delete from folders;",
        )
        .unwrap();
        c.execute_batch("insert into folders (account_id, path, name) values ('a', 'INBOX', 'INBOX');").unwrap();
        assert_eq!(one::<i64>(&c, "select id from folders"), 2);
    }

    /// Migration 14's header search index is built from the mail already mirrored, and kept in step from then on.
    #[test]
    fn mail_mirrored_before_the_header_search_index_is_found_by_it() {
        let c = upgraded(
            13,
            "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
               smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
             values ('a', 'Work', 'me@example.test', 'h', 993, 'tls', 'me', 's', 'h', 465, 'tls', 'me', 's', 1);
             insert into folders (id, account_id, path, name) values (1, 'a', 'INBOX', 'INBOX');
             insert into messages (id, folder_id, uid, date, search_text) values (10, 1, 1, 0, 'quarterly report from anna'), (11, 1, 2, 0, 'lunch on friday');",
        );
        let found = |q: &str| {
            column_list::<i64>(
                &c,
                &format!("select rowid from messages_trigram where search_text like '%{q}%' order by rowid"),
            )
        };
        assert_eq!(found("report"), [10]);
        assert_eq!(found("friday"), [11]);
        c.execute_batch(
            "update messages set search_text = 'dinner on friday' where id = 11; delete from messages where id = 10;",
        )
        .unwrap();
        assert_eq!(found("dinner"), [11]);
        assert!(found("lunch").is_empty() && found("report").is_empty());
    }

    /// Migration 18 forgets the ETags of the copied cards, so the next sync reads them all again and fills in their
    /// photos; until then they have none.
    #[test]
    fn copied_cards_are_read_again_for_their_photos() {
        let c = upgraded(
            17,
            "insert into dav_accounts (id, name, base_url, created_at) values ('d', 'D', 'https://dav.example.test/', 0);
             insert into dav_collections (id, dav_account_id, kind, url, name) values ('b', 'd', 'addressbook', 'https://dav.example.test/b/', 'B');
             insert into dav_contacts (collection_id, href, name, emails, etag) values ('b', 'https://dav.example.test/b/1.vcf', 'Anna', '[\"anna@example.test\"]', '\"v7\"');",
        );
        let kept: (String, String, String, String) = c
            .query_row("select name, emails, etag, photo from dav_contacts", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap();
        assert_eq!(kept, ("Anna".into(), "[\"anna@example.test\"]".into(), String::new(), String::new()));
    }

    /// Migration 20: a Screener decision made before counts from the newest message mirrored at the upgrade (by id),
    /// and a message waiting in the outbox has had nothing of it sent yet.
    #[test]
    fn screener_decisions_from_before_count_from_the_newest_message() {
        let accounts = "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
               smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
             values ('a', 'Work', 'me@example.test', 'h', 993, 'tls', 'me', 's', 'h', 465, 'tls', 'me', 's', 1);
             insert into screener (address, decision, decided_at) values ('news@example.test', 'newsletter', 5);";
        let c = upgraded(
            19,
            &format!(
                "{accounts}
                 insert into folders (id, account_id, path, name) values (1, 'a', 'INBOX', 'INBOX');
                 insert into messages (id, folder_id, uid, date) values (4, 1, 1, 0), (9, 1, 2, 0);
                 insert into outbox (account_id, from_addr, to_addrs, send_at, created_at) values ('a', 'me@example.test', '[]', 1, 1);"
            ),
        );
        assert_eq!(one::<i64>(&c, "select decided_id from screener where address = 'news@example.test'"), 9);
        assert_eq!(one::<i64>(&c, "select main_sent from outbox"), 0);
        // nothing mirrored yet: every message to come is after the decision
        let c = upgraded(19, accounts);
        assert_eq!(one::<i64>(&c, "select decided_id from screener"), 0);
    }

    /// Migration 26 lets the language model's kept answers go: they said nothing of whose mail they came from.
    #[test]
    fn the_smart_cache_from_before_is_let_go() {
        let c = upgraded(25, "insert into smart_cache (key, sealed, made_at) values ('summary:1', x'00', 1);");
        assert_eq!(one::<i64>(&c, "select count(*) from smart_cache"), 0);
        assert_eq!(
            one::<i64>(&c, "select count(*) from pragma_table_info('smart_cache') where name = 'account_id'"),
            1
        );
    }

    /// Mail mirrored before the columns of migrations 17, 23 and 31 has no kind yet, counts as not encrypted and as
    /// from a confirmed sender; its account has had no sender confirmed and no Authentication-Results names set.
    #[test]
    fn mail_mirrored_before_gets_the_later_columns_defaults() {
        let c = upgraded(
            16,
            "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
               smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
             values ('a', 'Work', 'me@example.test', 'h', 993, 'tls', 'me', 's', 'h', 465, 'tls', 'me', 's', 1);
             insert into folders (id, account_id, path, name) values (1, 'a', 'INBOX', 'INBOX');
             insert into messages (id, folder_id, uid, date, subject) values (3, 1, 1, 0, 'Hello');",
        );
        let m: (String, Option<String>, i64, i64) = c
            .query_row("select subject, category, encrypted, unverified from messages", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap();
        assert_eq!(m, ("Hello".into(), None, 0, 0));
        let a: (Option<String>, i64, Option<String>) = c
            .query_row("select authserv_ids, senders_checked, nextcloud_id from accounts", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(a, (None, 0, None));
    }

    /// An account whose invitations were stopped before the choice was kept on its own still has them stopped.
    #[test]
    fn stopped_invitations_stay_stopped_after_the_upgrade() {
        // every migration before 30, which keeps the choice on its own
        let c = upgraded(
            29,
            "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
               smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
             values ('off', 'A', 'a@example.test', 'h', 993, 'tls', 'a', 's', 'h', 465, 'tls', 'a', 's', 1),
                    ('on', 'B', 'b@example.test', 'h', 993, 'tls', 'b', 's', 'h', 465, 'tls', 'b', 's', 2);
             insert into calendar_links (account_id, auto_import, created_at) values ('off', 0, 0), ('on', 1, 0);",
        );
        assert_eq!(column_list::<String>(&c, "select account_id from invite_import_off"), ["off"]);
    }

    /// A database from before 27 keeps its queued changes and snoozes; they have no UIDVALIDITY (null).
    #[test]
    fn queued_changes_and_snoozes_survive_the_uidvalidity_columns() {
        let c = upgraded(
            26,
            "insert into pending_changes (account_id, message_id, folder_id, uid, action, created_at) values ('a', 1, 2, 30, 'expunge', 0);
             insert into snoozes (account_id, dest_folder_id, dest_path, dest_uid, return_path, until) values ('a', 3, 'Snoozed', 40, 'INBOX', 9);",
        );
        let kept: (i64, Option<i64>) =
            c.query_row("select uid, uidvalidity from pending_changes", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(kept, (30, None));
        let kept: (i64, Option<i64>) =
            c.query_row("select dest_uid, uidvalidity from snoozes", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(kept, (40, None));
    }

    /// The Nextcloud connected before 32 is kept, as the first of the list; mail accounts use the main one until set.
    #[test]
    fn the_nextcloud_connection_moves_to_the_list() {
        let c = upgraded(
            31,
            "insert into nextcloud_link (id, base_url, username, password_enc) values (1, 'https://cloud.example.com', 'me', 'sealed');",
        );
        let kept: (String, String, String, String, i64) = c
            .query_row("select base_url, username, password_enc, label, length(id) from nextcloud_links", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap();
        assert_eq!(kept, ("https://cloud.example.com".into(), "me".into(), "sealed".into(), String::new(), 16));
        let set: i64 = one(&c, "select count(*) from pragma_table_info('accounts') where name = 'nextcloud_id'");
        assert_eq!(set, 1);
    }

    /// Without a Nextcloud connected before 32, the list starts empty.
    #[test]
    fn no_nextcloud_connection_before_means_an_empty_list() {
        let c = upgraded(31, "");
        assert_eq!(one::<i64>(&c, "select count(*) from nextcloud_links"), 0);
    }
}
