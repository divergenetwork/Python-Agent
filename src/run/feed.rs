//! What the script is given.

use diverge_sdk::shared::containers::structured_decisions::Decision;
use rmcp::model::{Resource, Tool};
use serde::Serialize;

use crate::continuation::ContinuationItem;

/// The harness's stdin: one JSON object, the four globals the script
/// reads.
///
/// `input` is the history in its stored form — chunk objects and
/// prompt arrays of MCP content blocks, the turn's message the last
/// item — so the script sees the conversation exactly as the database
/// keeps it, and a script that inspects the last item finds the
/// latest message or the latest tool response. `tools` and `resources` are the MCP listings
/// taken just before this run, as rmcp serializes them.
#[derive(Debug, Clone, Serialize)]
pub struct Feed<'a> {
    /// The whole conversation.
    pub input: &'a [ContinuationItem],
    /// The tools the caller's servers offer, this turn.
    pub tools: &'a [Tool],
    /// The resources the caller's servers offer, this turn.
    pub resources: &'a [Resource],
    /// The structured decision the run is for: its `key`, its
    /// `content` and its `questions`. `null` on a chat run, which is
    /// how a script knows which of the two it is in. On a decision's
    /// run `input` is that run's own turns alone, and not the
    /// conversation.
    pub decision: Option<&'a Decision>,
}
