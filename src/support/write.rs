//! Transactions that read and then write.
//!
//! Laravel opens SQLite transactions with a plain `BEGIN`, which takes the write lock only at the
//! first write. In WAL mode a transaction that has already read, and finds another writer
//! committed since, fails at that write with `SQLITE_BUSY_SNAPSHOT`, and no busy timeout helps.
//! Writing first (a no-op that touches nothing) takes the lock up front, as `BEGIN IMMEDIATE`
//! would: concurrent checks, undos and list edits wait their turn instead of failing.

use laravel::db::{self, Transaction};

/// # Errors
/// When the database can't be reached, or stays locked past the busy timeout.
pub async fn begin_write() -> laravel::Result<Transaction<'static>> {
    let mut tx = db::begin().await?;
    db::query!(tx, "UPDATE settings SET value = value WHERE 0").update().await?;
    Ok(tx)
}
