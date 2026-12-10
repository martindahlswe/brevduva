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
