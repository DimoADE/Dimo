//! Unified error taxonomy for `crates/bots`.

use db::models::bot_v2::BotV2DbError;

pub type BotResult<T> = Result<T, BotError>;

#[derive(Debug, thiserror::Error)]
pub enum BotError {
    #[error("not found: {0}")]
    NotFound(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("path traversal blocked: {0}")]
    PathTraversal(String),

    #[error(
        "optimistic lock conflict on bot_item `{item_id}` (expected version {expected_version})"
    )]
    OptimisticLockConflict {
        item_id: String,
        expected_version: i64,
    },

    #[error("memory guard `{guard}` rejected commit: {reason}")]
    GuardRejected { guard: String, reason: String },

    #[error("connector tool `{tool_name}` is not authorized for bot `{bot_id}`")]
    UnauthorizedConnector { bot_id: String, tool_name: String },

    #[error("secret detected in `{path}`: {finding}")]
    SecretDetected { path: String, finding: String },

    #[error("database error: {0}")]
    Database(BotV2DbError),

    #[error("filesystem io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("json serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("{0}")]
    Internal(#[from] anyhow::Error),
}

impl From<BotV2DbError> for BotError {
    fn from(error: BotV2DbError) -> Self {
        match error {
            BotV2DbError::NotFound(msg) => Self::NotFound(msg),
            BotV2DbError::OptimisticLockConflict {
                item_id,
                expected_version,
            } => Self::OptimisticLockConflict {
                item_id,
                expected_version,
            },
            other => Self::Database(other),
        }
    }
}

impl From<sqlx::Error> for BotError {
    fn from(error: sqlx::Error) -> Self {
        Self::from(BotV2DbError::from(error))
    }
}
