//! The schema, as numbered migrations: `user_version` says how many have run. A migration is never changed once released;
//! a change is a new one at the end. Each runs in a transaction with its `user_version` bump, so a failed one leaves the
//! database as it was.

use crate::StoreError;

/// Each step of the schema, oldest first.
const MIGRATIONS: &[&str] = &[
    // 1: the desktop app's own settings (NCMail's desktop_settings: the Nextcloud address)
    "create table settings (key text primary key, value text not null) strict;",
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
