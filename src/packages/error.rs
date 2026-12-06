//! Requirements that were not prepared.

use axum::http::StatusCode;

/// Why the agent's requirements are not in place.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The compartment of the scope `image`, where the cache is,
    /// failed.
    #[error("the requirements' cache failed: {0}")]
    Database(#[from] sqlx::Error),
    /// The packages' directory could not be made or emptied.
    #[error("the packages' directory could not be written: {0}")]
    Files(std::io::Error),
    /// pip could not be started at all.
    #[error("pip could not be started: {0}")]
    Pip(std::io::Error),
    /// pip ran and refused: the requirements did not install.
    #[error("the requirements did not install")]
    Requirements {
        /// pip's exit code, absent if a signal ended it.
        status: Option<i32>,
        /// Everything pip said, stdout then stderr.
        output: String,
    },
    /// tar could not be started, or its pipe failed.
    #[error("the packages' archive could not be read or written: {0}")]
    Tar(std::io::Error),
    /// tar ran and failed: the archive was not packed or unpacked.
    #[error("the packages' archive failed")]
    Archive {
        /// tar's exit code, absent if a signal ended it.
        status: Option<i32>,
        /// Everything tar said.
        output: String,
    },
    /// The cache said the set was there, and then had no archive of
    /// it. Nothing deletes a set, so this is a cache someone emptied.
    #[error("the requirements' cache lost the set while it was being read")]
    Gone,
}

impl Error {
    /// The status the refusal carries: requirements that will not
    /// install are the caller's mistake, and everything else is the
    /// container's or the database's.
    pub fn status(&self) -> StatusCode {
        match self {
            Error::Requirements { .. } => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// The failure as JSON, the shape every refusal has.
    pub fn message(&self) -> serde_json::Value {
        match self {
            Error::Requirements { status, output } => serde_json::json!({
                "kind": "requirements",
                "error": { "status": status, "output": output },
            }),
            Error::Archive { status, output } => serde_json::json!({
                "kind": "archive",
                "error": { "status": status, "output": output },
            }),
            Error::Database(_) | Error::Gone => serde_json::json!({
                "kind": "cache",
                "error": self.to_string(),
            }),
            Error::Files(_) | Error::Tar(_) => serde_json::json!({
                "kind": "files",
                "error": self.to_string(),
            }),
            Error::Pip(_) => serde_json::json!({
                "kind": "pip",
                "error": self.to_string(),
            }),
        }
    }
}
