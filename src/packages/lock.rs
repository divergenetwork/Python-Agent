//! The lock one set of requirements is installed and updated under.

use sqlx::{Connection as _, PgConnection};

/// A lock on one set of requirements, across every container of the
/// image: a session advisory lock in the compartment of the scope
/// `image`, on a connection of its own.
///
/// The rules:
///
/// 1. **It is the connection's.** The database holds the lock for the
///    session that took it, and a session is one connection. So the
///    lock has a connection to itself, which nothing else uses.
/// 2. **Taking it waits**, in the database, for as long as another
///    container holds it. Nothing here times out.
/// 3. **A container that dies lets go.** Its connection ends, and the
///    database releases what the session held. No lock outlives its
///    holder, and none is ever cleared by hand.
/// 4. **Dropped is released.** A `Lock` dropped without
///    [`release`](Self::release) closes its connection, which is
///    rule 3 again.
pub struct Lock {
    connection: PgConnection,
    number: i64,
}

impl Lock {
    /// Take the lock numbered `number`, waiting for it.
    pub async fn acquire(url: &str, number: i64) -> Result<Lock, sqlx::Error> {
        let mut connection = PgConnection::connect(url).await?;
        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(number)
            .execute(&mut connection)
            .await?;
        Ok(Lock { connection, number })
    }

    /// Let go, and close the connection.
    pub async fn release(mut self) -> Result<(), sqlx::Error> {
        sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(self.number)
            .execute(&mut self.connection)
            .await?;
        self.connection.close().await
    }
}
