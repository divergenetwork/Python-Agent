//! What can go wrong across a whole loop.

use crate::run;

/// A loop that failed — in its own machinery, or in the script under
/// it.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The script's run failed; every run failure is a loop failure.
    #[error(transparent)]
    Run(#[from] run::Error),

    /// The proxy's MCP session could not be made.
    #[error("connecting to the proxy's MCP server failed: {0}")]
    Connect(diverge_sdk::container_proxy::inside::Error),

    /// The proxy could not list the tools.
    #[error("listing tools failed: {0}")]
    ListTools(rmcp::ServiceError),

    /// The proxy could not list the resources.
    #[error("listing resources failed: {0}")]
    ListResources(rmcp::ServiceError),

    /// The script called a tool the list it was fed does not carry.
    /// Not a tool refusing — the proxy would answer that as a tool
    /// response — but a name that names nothing, which is the
    /// script's mistake and ends the run.
    #[error("the script called a tool that does not exist: `{name}` (call `{id}`)")]
    UnknownTool {
        /// The call's id, as the script gave it.
        id: String,
        /// The name nothing answers to.
        name: String,
    },

    /// A tool call could not be carried at all — the MCP link itself
    /// failed. The proxy converts every tool-level failure into a
    /// tool response, so this is never a tool merely refusing.
    #[error("a tool call failed: {0}")]
    CallTool(rmcp::ServiceError),

    /// The task carrying a tool call died before answering.
    #[error("a tool call's task died: {0}")]
    Join(tokio::task::JoinError),

    /// On a structured decision's run, a turn that neither answered
    /// a decision nor called a tool, with no new decision waiting: the
    /// script has nothing more to read, so no later turn would answer.
    #[error("the script neither answered a decision nor called a tool")]
    Unanswered,

    /// On a structured decision's run, an answer with no `key`: an
    /// answer names the decision it answers.
    #[error("the script's answer carries no `key`: an answer names the decision it answers by its key")]
    Unkeyed,

    /// On a structured decision's run, an answer whose `key` is no
    /// decision the run has taken and not yet answered.
    #[error("the script answered `{key}`, which is no decision waiting for an answer")]
    UnknownKey {
        /// The key the answer gave.
        key: String,
    },

    /// On a structured decision's run, a turn with more than one
    /// answer to one decision. A decision is answered once.
    #[error("the script answered the decision `{key}` more than once")]
    Answers {
        /// The decision's key.
        key: String,
    },

    /// On a structured decision's run, a turn that answered every
    /// decision left and called a tool: nothing is left to answer, and
    /// the call's answer would be read by nothing.
    #[error("the script answered every decision and called a tool in one turn")]
    AnsweredAndCalled,

    /// On a structured decision's run, an answer that does not fit
    /// its decision's questions.
    #[error("the script's answer to `{key}` does not fit question `{question}`: {reason}")]
    Unfit {
        /// The decision's key.
        key: String,
        /// The question, by id; or the id answered, where the
        /// decision has no such question.
        question: String,
        /// Why it does not fit.
        reason: &'static str,
    },
}

impl Error {
    /// The failure as JSON, in the same shape the run reports — a
    /// notification's message, or the error frame's, depending on
    /// whether the loop had already spoken.
    pub fn message(&self) -> serde_json::Value {
        let error = match self {
            Error::Run(error) => return error.message(),
            Error::Connect(error) => serde_json::json!({
                "kind": "connect",
                "error": error.to_string(),
            }),
            Error::ListTools(error) => serde_json::json!({
                "kind": "list_tools",
                "error": error.to_string(),
            }),
            Error::ListResources(error) => serde_json::json!({
                "kind": "list_resources",
                "error": error.to_string(),
            }),
            Error::UnknownTool { id, name } => serde_json::json!({
                "kind": "unknown_tool",
                "id": id,
                "name": name,
            }),
            Error::CallTool(error) => serde_json::json!({
                "kind": "call_tool",
                "error": error.to_string(),
            }),
            Error::Join(error) => serde_json::json!({
                "kind": "join",
                "error": error.to_string(),
            }),
            Error::Unanswered => serde_json::json!({
                "kind": "unanswered",
                "error": self.to_string(),
            }),
            Error::Unkeyed => serde_json::json!({
                "kind": "unkeyed",
                "error": self.to_string(),
            }),
            Error::UnknownKey { key } => serde_json::json!({
                "kind": "unknown_key",
                "key": key,
                "error": self.to_string(),
            }),
            Error::Answers { key } => serde_json::json!({
                "kind": "answers",
                "key": key,
                "error": self.to_string(),
            }),
            Error::AnsweredAndCalled => serde_json::json!({
                "kind": "answered_and_called",
                "error": self.to_string(),
            }),
            Error::Unfit { key, question, reason } => serde_json::json!({
                "kind": "unfit",
                "key": key,
                "question": question,
                "error": reason,
            }),
        };
        serde_json::json!({
            "kind": "loop",
            "error": error,
        })
    }
}
