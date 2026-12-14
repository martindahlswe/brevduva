-- The tables and columns of NCMail 0.11.3 (apps/api/src/db.ts and secure/schema.ts at commit 064ef03, Apache-2.0), the
-- last version a Brevduva 0.x data folder can come from. migrate/src/lib.rs runs this on the old database inside a
-- transaction it rolls back, so a folder from an older 0.x is read as 0.11.3 would see it (its missing tables and
-- columns there, empty) and nothing is written to it. Left out, as nothing the move reads needs them and they only take
-- time: indexes, the pg_trgm extension (only the search indexes used it), table storage settings, and the clean-up of
-- cached message bodies.
    create table if not exists accounts (
      id uuid primary key default gen_random_uuid(),
      name text not null,
      email text not null,
      imap_host text not null, imap_port int not null, imap_security text not null,
      imap_username text not null, imap_password_enc text not null,
      smtp_host text not null, smtp_port int not null, smtp_security text not null,
      smtp_username text not null, smtp_password_enc text not null,
      created_at timestamptz not null default now()
    );

    create table if not exists identities (
      id uuid primary key default gen_random_uuid(),
      account_id uuid not null references accounts(id) on delete cascade,
      name text not null,
      email text not null,
      is_default boolean not null default false,
      created_at timestamptz not null default now()
    );
    alter table identities add column if not exists signature_html text not null default '';
    alter table identities add column if not exists signature_is_html boolean not null default false;
    alter table identities add column if not exists signature_text text not null default '';
    alter table identities add column if not exists reply_to text not null default '';
    -- every account has at least its login address as an identity
    insert into identities (account_id, name, email, is_default)
      select a.id, a.name, a.email, true from accounts a
      where not exists (select 1 from identities i where i.account_id = a.id);

    create table if not exists folders (
      id bigserial primary key,
      account_id uuid not null references accounts(id) on delete cascade,
      path text not null,
      name text not null,
      delimiter text,
      special_use text,
      selectable boolean not null default true,
      uidvalidity bigint,
      uidnext bigint,
      highestmodseq bigint,
      total int not null default 0,
      unseen int not null default 0,
      last_synced_at timestamptz,
      status_checked_at timestamptz,
      sync_error text,
      unique (account_id, path)
    );

    create table if not exists messages (
      id bigserial primary key,
      folder_id bigint not null references folders(id) on delete cascade,
      uid bigint not null,
      message_id text,
      in_reply_to text,
      refs text[] not null default '{}',
      subject text not null default '',
      from_name text not null default '',
      from_addr text not null default '',
      to_addrs jsonb not null default '[]',
      cc_addrs jsonb not null default '[]',
      date timestamptz not null,
      flags text[] not null default '{}',
      size int not null default 0,
      has_attachments boolean not null default false,
      unique (folder_id, uid)
    );
    -- keyset pagination: folder + newest first

    -- conversations: messages sharing a thread_id belong together (account-wide, so Sent replies join Inbox threads)
    create sequence if not exists thread_seq;
    alter table messages add column if not exists thread_id bigint;
    -- the subject without reply prefixes, kept only for mail without reply headers: conversations by subject (threads.ts)
    alter table messages add column if not exists base_subject text;
    -- every Message-ID / In-Reply-To / References value seen, pointing at its thread (lets siblings of a missing parent join)
    create table if not exists thread_keys (
      account_id uuid not null references accounts(id) on delete cascade,
      msgid text not null,
      thread_id bigint not null,
      primary key (account_id, msgid)
    );

    alter table folders add column if not exists status_checked_at timestamptz;

    -- search: lower-cased subject + sender + recipients, matched by substring via a trigram index
    alter table messages add column if not exists search_text text;
    -- the few rows whose search_text was cut off (hundreds of recipients): to:/cc: check those on the full lists (search.ts)

    -- optional full-text index of message bodies (per account switch: accounts.index_bodies)
    alter table accounts add column if not exists index_bodies boolean not null default false;
    create table if not exists message_text (
      message_id bigint primary key references messages(id) on delete cascade,
      tsv tsvector not null
    );

    -- the Unread and Starred list filters and the unread counts (47 ms at 66k messages without): only those messages, newest first. The
    -- predicates are written exactly as the list filters (routes.ts filterSql) write them, or the planner cannot use them.

    -- keep planner statistics fresh on tables that grow in big bursts (a stale plan once cost 100x on the first minute after a big sync)

    -- recipient suggestions (people who wrote to you, and people you wrote to)
    create table if not exists contacts (
      account_id uuid not null references accounts(id) on delete cascade,
      email text not null,
      name text not null default '',
      from_count int not null default 0,
      to_count int not null default 0,
      last_date timestamptz,
      primary key (account_id, email)
    );

    -- list sorting (keyset pagination needs an index per order)

    -- messages waiting to be sent (the "undo send" window), and failed ones
    create table if not exists outbox (
      id bigserial primary key,
      account_id uuid not null references accounts(id) on delete cascade,
      from_addr text not null,
      to_addrs text[] not null,
      subject text not null default '',
      raw bytea,
      send_at timestamptz not null,
      status text not null default 'pending',
      error text,
      draft_uid int,
      created_at timestamptz not null default now()
    );
    -- separately encrypted Bcc copies: [{ to, raw (base64) }]
    alter table outbox add column if not exists copies jsonb;
    alter table outbox add column if not exists claimed_at timestamptz; -- when delivery started (status 'sending')

    create table if not exists message_bodies (
      message_id bigint primary key references messages(id) on delete cascade,
      html text,
      text text,
      attachments jsonb not null default '[]',
      headers jsonb not null default '{}',
      fetched_at timestamptz not null default now()
    );
    -- whose account this is (a Nextcloud user id; '' when the app runs single-user)
    alter table accounts add column if not exists owner text not null default '';
    -- the user's connection to their Nextcloud (contacts, files); owner is '' when single-user
    create table if not exists nextcloud_links (
      owner text primary key, base_url text not null, username text not null, password_enc text not null,
      created_at timestamptz not null default now()
    );
    create table if not exists nc_contacts (
      owner text not null, href text not null, name text not null default '', emails text[] not null default '{}', org text not null default '',
      primary key (owner, href)
    );
    -- calendar and contacts servers (CalDAV, CardDAV) a user connected, their calendars and address books, and the
    -- contacts copied from those address books for recipient suggestions. Events are not copied: they are read from the server.
    create table if not exists dav_accounts (
      id uuid primary key default gen_random_uuid(),
      owner text not null,
      name text not null,
      base_url text not null,
      username text not null default '',
      password_enc text,
      use_nextcloud boolean not null default false,
      calendar_home text not null default '',
      addressbook_home text not null default '',
      created_at timestamptz not null default now()
    );
    create table if not exists dav_collections (
      id uuid primary key default gen_random_uuid(),
      dav_account_id uuid not null references dav_accounts(id) on delete cascade,
      kind text not null check (kind in ('calendar', 'addressbook')),
      url text not null,
      name text not null,
      color text not null default '',
      enabled boolean not null default true,
      read_only boolean not null default false,
      synced_at timestamptz,
      unique (dav_account_id, url)
    );
    -- a copy of each calendar (every object, its ETag, encrypted), so the calendar opens instantly and stays there offline;
    -- starts_at / ends_at bound its events (ends_at null: repeats without end) so a range reads only what it needs
    create table if not exists dav_objects (
      collection_id uuid not null references dav_collections(id) on delete cascade,
      url text not null,
      etag text not null default '',
      sealed bytea not null,
      starts_at timestamptz,
      ends_at timestamptz,
      primary key (collection_id, url)
    );
    alter table dav_collections add column if not exists last_error text;
    alter table dav_collections add column if not exists calendar_synced_at timestamptz;
    -- mail changes made while the server could not be reached (offline.ts), sent in order before the next sync
    create table if not exists pending_changes (
      id bigserial primary key,
      account_id uuid not null references accounts(id) on delete cascade,
      message_id bigint,
      folder_id bigint not null,
      uid bigint not null,
      action text not null check (action in ('flags', 'move', 'expunge')),
      add_flags text[] not null default '{}',
      remove_flags text[] not null default '{}',
      dest_folder_id bigint,
      attempts int not null default 0,
      last_error text,
      created_at timestamptz not null default now()
    );
    create table if not exists pending_failures (
      account_id uuid not null references accounts(id) on delete cascade,
      action text not null, error text not null, at timestamptz not null default now()
    );
    -- calendar changes made while the calendar server could not be reached, sent in order before the next sync of that calendar
    create table if not exists pending_dav_changes (
      id bigserial primary key,
      collection_id uuid not null references dav_collections(id) on delete cascade,
      url text not null,
      kind text not null check (kind in ('create', 'update', 'delete')),
      sealed bytea,
      base_etag text not null default '',
      created_at timestamptz not null default now()
    );
    create table if not exists pending_dav_failures (
      collection_id uuid not null references dav_collections(id) on delete cascade,
      error text not null, at timestamptz not null default now()
    );
    create table if not exists dav_contacts (
      collection_id uuid not null references dav_collections(id) on delete cascade,
      href text not null, name text not null default '', emails text[] not null default '{}', org text not null default '',
      primary key (collection_id, href)
    );
    -- the whole card too (encrypted), for the Contacts view: it opens at once and works offline; cards without an email
    -- address are kept as well (suggestions only use the ones with one)
    alter table dav_contacts add column if not exists etag text not null default '';
    alter table dav_contacts add column if not exists sealed bytea;
    alter table dav_contacts add column if not exists phones text[] not null default '{}';
    -- contact groups: the card's UID, its CATEGORIES, and for a group card as Apple makes them, KIND and its members' UIDs
    alter table dav_contacts add column if not exists uid text not null default '';
    alter table dav_contacts add column if not exists categories text[] not null default '{}';
    alter table dav_contacts add column if not exists kind text not null default '';
    alter table dav_contacts add column if not exists members text[] not null default '{}';
    -- labels (names and colours; the label itself is an IMAP keyword on each message), saved searches, snoozed messages
    create table if not exists labels (
      account_id uuid not null references accounts(id) on delete cascade,
      slug text not null, name text not null, color text not null default '#2563eb',
      primary key (account_id, slug)
    );
    create table if not exists saved_searches (
      id bigserial primary key, account_id uuid not null references accounts(id) on delete cascade,
      name text not null, query text not null, created_at timestamptz not null default now()
    );
    create table if not exists snoozes (
      id bigserial primary key, account_id uuid not null references accounts(id) on delete cascade,
      dest_folder_id bigint not null, dest_path text not null, dest_uid bigint not null, return_path text not null, until timestamptz not null
    );
    -- where an account's ManageSieve server is, when it is not the IMAP host on the standard port
    create table if not exists sieve_settings (
      account_id uuid primary key references accounts(id) on delete cascade, host text not null default '', port int not null default 4190, security text not null default 'starttls'
    );
    alter table sieve_settings add column if not exists username text not null default '';
    alter table sieve_settings add column if not exists password_enc text;
    -- first sync keeps only recent mail (accounts.sync_months; null = the server default, 0 = everything); the rest can be loaded on demand
    alter table accounts add column if not exists sync_months int;
    alter table folders add column if not exists floor_uid bigint; -- (unused; kept so older databases keep working)
    alter table folders add column if not exists window_start timestamptz; -- mail older than this is not mirrored yet
    alter table folders add column if not exists unsynced_older int not null default 0;
    -- sign-in sessions (the cookie holds a random id; ending a session deletes the row)
    create table if not exists sessions (
      id text primary key, owner text not null, created_at timestamptz not null default now(), expires_at timestamptz not null
    );
    alter table sessions add column if not exists name text not null default '';
    alter table sessions add column if not exists email text not null default '';
    alter table sessions add column if not exists lang text not null default '';
    -- one-time sign-in tokens and signed requests already seen from Nextcloud
    create table if not exists handoff_used (jti text primary key, exp timestamptz not null);
    -- a user removed from Nextcloud: when it happened. Sign-in tokens minted before it are refused, and work that was
    -- already under way for that user (a request, a contacts sync) does not recreate their data afterwards. A sign-in
    -- with a token minted later (a new user given the same id) clears it.
    create table if not exists deleted_owners (owner text primary key, at timestamptz not null);
    -- data changes that only ever need to run once per database (see runOnce()); a new one gets a new name
    create table if not exists data_migrations (name text primary key, done_at timestamptz not null default now());
    alter table message_bodies add column if not exists sealed bytea;
    -- bodies cached by an older parser are fetched again (v3: protected mail, v4: List-Unsubscribe, v5: DKIM coverage of it,
    -- v6: List-Post and read-receipt requests); bodies are stored encrypted (bodies.ts), so readable copies from before are
    -- dropped too (they are fetched again when opened). Both read the whole table, so only once: storeBody writes neither.
    -- A new parser version (content.ts HEADERS_VERSION) needs a new name here.
    -- the body index kept a readable excerpt of each message that nothing showed
    alter table message_text drop column if exists preview;
    
  create table if not exists crypto_keys (
    id uuid primary key default gen_random_uuid(),
    account_id uuid not null references accounts(id) on delete cascade,
    kind text not null,
    has_private boolean not null default false,
    emails text[] not null default '{}',
    name text not null default '',
    fingerprint text not null,
    key_ids text[] not null default '{}',
    not_before timestamptz, not_after timestamptz,
    can_sign boolean not null default true, can_encrypt boolean not null default true,
    public_data text not null,
    private_enc text,
    info jsonb not null default '{}',
    created_at timestamptz not null default now()
  );
  -- kept from a signed message (trust on first use), rather than imported on purpose
  alter table crypto_keys add column if not exists from_message boolean not null default false;


    -- reusable messages ("templates"), per person
    create table if not exists templates (
      id uuid primary key default gen_random_uuid(),
      owner text not null,
      name text not null,
      subject text not null default '',
      html text not null default '',
      created_at timestamptz not null default now()
    );
    -- shared folders (IMAP namespaces and ACLs): whose folder it is, and what you may do there (null: everything)
    alter table folders add column if not exists namespace text not null default 'personal';
    alter table folders add column if not exists shared_owner text;
    alter table folders add column if not exists rights text;
    -- someone else's folder the server lists but will not open (a leftover share): hidden while it holds no mirrored mail
    alter table folders add column if not exists unavailable_at timestamptz;
    -- someone else's folder that answers STATUS but will not open (SELECT/EXAMINE refused): STATUS answers do not clear it,
    -- only an open that works does; open_checked_at is when opening it was last tried without being asked to
    alter table folders add column if not exists open_refused_at timestamptz;
    alter table folders add column if not exists open_checked_at timestamptz;
    -- the connection dropped while asking the server about someone else's folder (MYRIGHTS, GETACL, STATUS, a test open): after
    -- the second drop within a day those commands are not sent for that folder for a week (servers have crashed on them)
    alter table folders add column if not exists dropped_at timestamptz;
    alter table folders add column if not exists drops int not null default 0;
    alter table accounts add column if not exists supports_acl boolean not null default false;
    -- only your own folders act as Inbox, Sent, Trash...: moves and saves pick their target by special_use
    do $$ begin
      update folders set special_use = null where namespace <> 'personal' and special_use is not null;
      alter table folders add constraint folders_special_use_personal check (special_use is null or namespace = 'personal');
    exception when duplicate_object then null; end $$;
    -- per-user choices that are not tied to one account
    create table if not exists user_prefs (
      owner text primary key,
      notify_new_mail boolean not null default true
    );
    alter table user_prefs add column if not exists read_receipts text not null default 'ask';
    -- senders (an address, or "@domain" for everyone there) whose remote images load without asking, per person
    create table if not exists image_senders (
      owner text not null,
      sender text not null,
      created_at timestamptz not null default now(),
      primary key (owner, sender)
    );
    -- running service instances (a heartbeat each): one instance per database is the supported setup, so a second one is reported
    create table if not exists service_instances (
      id text primary key,
      host text not null default '',
      version text not null default '',
      started_at timestamptz not null default now(),
      seen_at timestamptz not null default now()
    );
    -- mail servers set up by a Nextcloud administrator in Nextcloud's admin settings (one row; NCMAIL_MAIL_CONFIG is merged with it)
    create table if not exists mail_server_config (
      id int primary key default 1 check (id = 1),
      config jsonb not null,
      updated_at timestamptz not null default now(),
      updated_by text not null default ''
    );
    -- the last connection check of each mail server set up for everybody (by its id), for the admin page
    create table if not exists mail_server_status (
      server_id text primary key,
      result jsonb not null,
      checked_at timestamptz not null default now()
    );
    -- new mail Nextcloud has yet to announce (or has announced and may take back once it is read).
    -- No foreign key: a message deleted after it was announced must still be reported, so its notification goes away.
    create table if not exists new_mail (
      message_id bigint primary key,
      owner text not null,
      created_at timestamptz not null default now(),
      delivered_at timestamptz
    );

    -- Nextcloud calendar to put invitations into, and what has been put there
    create table if not exists calendar_links (
      account_id uuid primary key references accounts(id) on delete cascade,
      base_url text not null, username text not null, password_enc text not null,
      calendar_href text not null, calendar_name text not null default '',
      auto_import boolean not null default true,
      created_at timestamptz not null default now()
    );
    -- "use my Nextcloud connection": the credentials are looked up in nextcloud_links when needed (always for NEXTCLOUD_URL),
    -- not copied here, so the app password can never be sent anywhere else from this table
    alter table calendar_links add column if not exists use_connection boolean not null default false;
    alter table calendar_links alter column password_enc drop not null;
    -- the invitations of a mail account go into one of the calendars connected under Calendars and contacts (its credentials
    -- come from that connection); links made before that keep their own server, user and password until another is chosen
    alter table calendar_links add column if not exists collection_id uuid references dav_collections(id) on delete cascade;
    create table if not exists calendar_imports (
      account_id uuid not null references accounts(id) on delete cascade,
      uid text not null, recurrence_id text not null default '',
      sequence int not null default 0, href text not null, status text not null default '', message_id bigint,
      imported_at timestamptz not null default now(),
      primary key (account_id, uid, recurrence_id)
    );
    alter table calendar_imports add column if not exists answer text not null default '';
    -- new mail that may hold an invitation, until it is added to the calendar (calendar/auto.ts); what could not be added yet
    -- (the calendar or mail server out of reach) waits for next_at
    create table if not exists invite_queue (
      message_id bigint primary key references messages(id) on delete cascade,
      account_id uuid not null references accounts(id) on delete cascade,
      attempts int not null default 0,
      next_at timestamptz not null default now(),
      last_error text not null default '',
      created_at timestamptz not null default now()
    );
