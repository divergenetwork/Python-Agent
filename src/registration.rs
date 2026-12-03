//! The agent, registered once for the container's life, and its
//! requirements prepared behind the registration's answer.
//!
//! The server tells the container its agent exactly once, at
//! `POST /register`, before the first loop; the agent never changes
//! after. Registering writes the harness and the agent's source
//! under [`DIR`], holds the agent, and answers. The rules of what
//! comes after:
//!
//! 1. **The answer does not wait for the requirements.** The answer
//!    carries the tools the agent depends on, and the caller deploys
//!    them on it. So it is given at once, and the tools are deployed
//!    while the requirements are prepared, and not after.
//! 2. **The preparation starts at the registration**, on a task of
//!    its own: see [`packages::prepare`].
//! 3. **A run waits for it.** [`prepared`] is asked before a loop
//!    starts, and returns once the requirements are in place, so a
//!    run never meets a missing package.
//! 4. **It is done once.** A preparation that ended well is never
//!    made again for the container's life.
//! 5. **One that failed is made again by the next run that asks**,
//!    and that run is answered with why it failed, if it fails again.
//!    The task of rule 2 has no one to tell, so its failure is said
//!    by the run that finds it.
//! 6. **How it went is said once.** The first run to ask is told how
//!    the requirements were prepared, to say it in the agent's log;
//!    no later run is, and an agent with no requirements has nothing
//!    to say.
//!
//! One registration at a time: the whole of [`register`] runs under a
//! lock, so two arriving together cannot interleave, and the second
//! finds the agent set and is refused.

use std::sync::{Arc, OnceLock};

use axum::http::StatusCode;
use diverge_sdk::container_proxy::inside::Client;
use tokio::sync::{Mutex, OnceCell};

use crate::agent::Agent;
use crate::packages;

/// Where the agent lives on disk.
pub const DIR: &str = "/var/lib/diverge-python";

/// The harness, written from [`HARNESS_SOURCE`] at registration.
pub const HARNESS: &str = "/var/lib/diverge-python/harness.py";

/// The agent's source, written verbatim at registration.
pub const SOURCE: &str = "/var/lib/diverge-python/agent.py";

/// The harness, as the binary carries it.
const HARNESS_SOURCE: &str = include_str!("harness.py");

/// The agent, once registered.
static AGENT: OnceLock<Agent> = OnceLock::new();

/// The registration in progress, if one is.
static REGISTERING: Mutex<()> = Mutex::const_new(());

/// The agent's requirements, once in place, with how they were
/// prepared: rules 4 and 5. A cell that is being set makes every
/// other asker wait for it, and one whose setting failed is left
/// unset for the next.
static PREPARED: OnceCell<Option<packages::Outcome>> = OnceCell::const_new();

/// Whether a run has been told how the preparation went: rule 6.
static TOLD: Mutex<bool> = Mutex::const_new(false);

/// Register the agent: write it, hold it, and start preparing its
/// requirements. Returns before they are prepared: rule 1.
pub async fn register(agent: Agent, client: Arc<Client>) -> Result<(), Error> {
    let _registering = REGISTERING.lock().await;
    if AGENT.get().is_some() {
        return Err(Error::Registered);
    }

    tokio::fs::create_dir_all(DIR).await.map_err(Error::Files)?;
    tokio::fs::write(HARNESS, HARNESS_SOURCE)
        .await
        .map_err(Error::Files)?;
    tokio::fs::write(SOURCE, &agent.python)
        .await
        .map_err(Error::Files)?;

    // Checked empty above, under the lock this still holds: the set
    // cannot lose.
    let _ = AGENT.set(agent);
    let Some(agent) = AGENT.get() else {
        return Ok(());
    };
    // Rule 2. What it returns is the next run's to find: rule 5.
    tokio::spawn(async move {
        let _ = ready(agent, &client).await;
    });
    Ok(())
}

/// Whether an agent is registered. The loop needs nothing of the
/// agent itself, since its source is on disk, only that it is there.
pub fn registered() -> bool {
    AGENT.get().is_some()
}

/// The agent's requirements in place: waited for while they are being
/// prepared, and prepared now where the last attempt failed. Rules 3
/// to 5. With no agent registered there is nothing to prepare.
///
/// Returns how they were prepared to the first run that asks, and
/// none to every run after it: rule 6.
pub async fn prepared(client: &Client) -> Result<Option<packages::Outcome>, packages::Error> {
    let Some(agent) = AGENT.get() else {
        return Ok(None);
    };
    let outcome = ready(agent, client).await?;
    let mut told = TOLD.lock().await;
    if *told {
        return Ok(None);
    }
    *told = true;
    Ok(outcome)
}

/// The requirements in place, and how: rules 4 and 5, and nothing of
/// rule 6. The registration's own task asks this, and is no run: it
/// is told nothing that a run should be the one to say.
async fn ready(agent: &Agent, client: &Client) -> Result<Option<packages::Outcome>, packages::Error> {
    PREPARED
        .get_or_try_init(|| packages::prepare(agent, client))
        .await
        .copied()
}

/// A registration that did not happen.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// One is registered already, and the agent never changes.
    #[error("the agent is registered, and it never changes")]
    Registered,
    /// The harness or the source could not be written.
    #[error("the agent's files could not be written: {0}")]
    Files(std::io::Error),
}

impl Error {
    /// The status the refusal carries: a second registration is a
    /// conflict, and the disk failing is the container's.
    pub fn status(&self) -> StatusCode {
        match self {
            Error::Registered => StatusCode::CONFLICT,
            Error::Files(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// The failure as JSON, the shape every refusal has.
    pub fn message(&self) -> serde_json::Value {
        match self {
            Error::Registered => serde_json::json!({
                "kind": "registered",
                "error": self.to_string(),
            }),
            Error::Files(_) => serde_json::json!({
                "kind": "files",
                "error": self.to_string(),
            }),
        }
    }
}
