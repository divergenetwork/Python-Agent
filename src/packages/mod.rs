//! The agent's requirements, installed once for every agent that
//! shares them.
//!
//! Installing is the slow part of starting an agent, and the network's:
//! pip downloads every package, and builds what has no wheel. One
//! template may have a hundred agents, each a container of its own
//! with the same requirements. So what pip installed is kept, whole,
//! in the compartment of the scope `image`, which every container of
//! the image reaches, under a hash of the requirements; and an agent
//! that finds its requirements there unpacks them and asks the
//! network for nothing.
//!
//! [`prepare`] is the whole of it. [`key`] is the hash, [`store`] the
//! tables, [`lock`] the lock, [`archive`] the packing and unpacking,
//! and [`pip`] the installing.

mod archive;
mod error;
mod key;
mod lock;
mod pip;
mod store;

pub use error::Error;
pub use key::Key;

use diverge_sdk::container_proxy::inside::{Client, Scope};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

use crate::agent::Agent;
use lock::Lock;
use store::State;

/// Where the agent's packages are: pip's user base, and Python's. See
/// [`pip`]. Everything pip writes for the agent is beneath it, and it
/// is what the cache keeps.
pub const BASE: &str = "/var/lib/diverge-python/packages";

/// What is left to do once the lock is let go.
enum Next {
    /// The packages are in [`BASE`].
    Ready,
    /// Another container cached them meanwhile: unpack what it left.
    Restore,
}

/// Put the agent's requirements in [`BASE`], from the cache where it
/// has them and from pip where it has not.
///
/// The rules:
///
/// 1. **No requirements, nothing done.** No database is reached and
///    no directory is made.
/// 2. **Cached and fresh: unpack.** A set checked for updates within
///    the last 48 hours is unpacked as it is. No lock is taken, so
///    every agent that starts does this at once, beside the others.
/// 3. **Otherwise, the set's lock, and a second look.** A set that is
///    missing, or 48 hours past its last check, is one container's to
///    deal with, under the lock of its key: see [`Lock`]. Many agents
///    reach this together, and all but one wait. So the first thing
///    done under the lock is to look again.
/// 4. **Fresh at the second look: another container did the work.**
///    It installed the set, or checked it and wrote the time. The lock
///    is let go at once, before anything is unpacked, so the agents
///    waiting behind do not wait on this one's unpacking; then rule 2.
/// 5. **Still missing: install, then cache.** pip installs into an
///    empty [`BASE`], and the directory is packed into the database
///    with the time: see [`archive::save`].
/// 6. **Still stale: check for updates.** The cached set is unpacked,
///    and pip is asked to bring it up to date: see [`pip::install`].
///    What is installed is listed before and after.
///    - The same list: nothing changed. The time is written, and the
///      archive is left as it is.
///    - Another list: the directory is packed again, whole, with the
///      time.
///    - pip refused, as it does with no network: the cached set is
///      unpacked again, in case pip left it half changed, and is used
///      as it was. The time is not written, so the next agent to
///      start checks again.
/// 7. **The lock is let go however rule 5 or 6 ended**, and a
///    container that dies holding it lets go by dying.
/// 8. **The cache failing is the preparation failing.** A database
///    that will not answer is an error, and pip is not run in its
///    place: an agent that quietly installed from the network every
///    time would hide exactly what this is for.
pub async fn prepare(agent: &Agent, client: &Client) -> Result<(), Error> {
    // Rule 1.
    if agent.requirements.is_empty() {
        return Ok(());
    }
    let key = Key::of(&agent.requirements);
    let url = client.postgres_url(Scope::Image);
    // One connection for the tables and the states, and one for an
    // archive's transaction; the lock has its own.
    let pool = PgPoolOptions::new().max_connections(2).connect(&url).await?;
    let outcome = cached(agent, &key, &url, &pool).await;
    pool.close().await;
    outcome
}

/// Rules 2 to 7 of [`prepare`].
async fn cached(agent: &Agent, key: &Key, url: &str, pool: &PgPool) -> Result<(), Error> {
    store::ensure(pool).await?;
    // Rule 2.
    if store::state(pool, key).await? == State::Fresh && archive::restore(pool, key).await? {
        return Ok(());
    }
    // Rule 3.
    let lock = Lock::acquire(url, key.lock()).await?;
    let outcome = held(agent, key, pool).await;
    // Rule 7: let go first, whatever happened.
    let released = lock.release().await;
    match outcome? {
        Next::Ready => {}
        // Rule 4.
        Next::Restore => {
            if !archive::restore(pool, key).await? {
                return Err(Error::Gone);
            }
        }
    }
    released?;
    Ok(())
}

/// What is done under the lock: the second look, and rules 4 to 6 of
/// [`prepare`].
async fn held(agent: &Agent, key: &Key, pool: &PgPool) -> Result<Next, Error> {
    match store::state(pool, key).await? {
        // Rule 4.
        State::Fresh => Ok(Next::Restore),
        // Rule 5.
        State::Missing => {
            fresh(agent, key, pool).await?;
            Ok(Next::Ready)
        }
        // Rule 6.
        State::Stale => {
            if !archive::restore(pool, key).await? {
                fresh(agent, key, pool).await?;
                return Ok(Next::Ready);
            }
            let before = pip::installed().await?;
            match pip::install(agent, true).await {
                Ok(()) => {
                    if pip::installed().await? == before {
                        store::touch(pool, key).await?;
                    } else {
                        archive::save(pool, key).await?;
                    }
                }
                Err(Error::Requirements { .. }) => {
                    if !archive::restore(pool, key).await? {
                        return Err(Error::Gone);
                    }
                }
                Err(error) => return Err(error),
            }
            Ok(Next::Ready)
        }
    }
}

/// Rule 5 of [`prepare`]: install from nothing, and cache it.
async fn fresh(agent: &Agent, key: &Key, pool: &PgPool) -> Result<(), Error> {
    archive::empty().await?;
    pip::install(agent, false).await?;
    archive::save(pool, key).await
}
