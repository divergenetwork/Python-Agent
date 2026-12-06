//! The cache's two tables, in the compartment of the scope `image`.
//!
//! `requirements` has one row for each set cached: its key, which
//! generation of its archive is the current one, and when it was last
//! checked for updates. `requirements_chunks` holds the archives, each
//! cut into pieces, since one value of a row is held whole in memory
//! and an archive may be large.
//!
//! The streaming of an archive in and out is
//! [`archive`](super::archive)'s; what is here is the tables, a set's
//! state, and its timestamp.

use sqlx::PgPool;

use super::Key;

/// The number the making of the tables is serialized under. Many
/// agents of one image start together, and two `CREATE TABLE IF NOT
/// EXISTS` of one table at once can fail one another.
const SCHEMA_LOCK: i64 = 0x7079_7468_6f6e_0001;

/// One row for each set cached.
const CREATE_SETS: &str = "CREATE TABLE IF NOT EXISTS requirements (\
    hash text PRIMARY KEY, \
    generation bigint NOT NULL, \
    updated timestamptz NOT NULL)";

/// The archives, in pieces.
const CREATE_CHUNKS: &str = "CREATE TABLE IF NOT EXISTS requirements_chunks (\
    hash text NOT NULL, \
    generation bigint NOT NULL, \
    position integer NOT NULL, \
    bytes bytea NOT NULL, \
    PRIMARY KEY (hash, generation, position))";

/// A set's row: whether it is past its time, which is 48 hours since
/// it was last checked for updates. The time is the database's own,
/// so no two containers' clocks are compared.
const STATE: &str = "SELECT updated < now() - interval '48 hours' FROM requirements WHERE hash = $1";

/// A set checked, and found to need nothing.
const TOUCH: &str = "UPDATE requirements SET updated = now() WHERE hash = $1";

/// Where a set stands in the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not cached.
    Missing,
    /// Cached, and checked for updates within the last 48 hours.
    Fresh,
    /// Cached, and not checked for 48 hours or more.
    Stale,
}

/// Make the tables, if this is the first container to look.
pub async fn ensure(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut transaction = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SCHEMA_LOCK)
        .execute(&mut *transaction)
        .await?;
    sqlx::query(CREATE_SETS).execute(&mut *transaction).await?;
    sqlx::query(CREATE_CHUNKS).execute(&mut *transaction).await?;
    transaction.commit().await
}

/// Where the set stands.
pub async fn state(pool: &PgPool, key: &Key) -> Result<State, sqlx::Error> {
    let row: Option<(bool,)> = sqlx::query_as(STATE)
        .bind(key.hex())
        .fetch_optional(pool)
        .await?;
    Ok(match row {
        None => State::Missing,
        Some((false,)) => State::Fresh,
        Some((true,)) => State::Stale,
    })
}

/// Mark the set checked now, its archive as it was.
pub async fn touch(pool: &PgPool, key: &Key) -> Result<(), sqlx::Error> {
    sqlx::query(TOUCH).bind(key.hex()).execute(pool).await?;
    Ok(())
}
