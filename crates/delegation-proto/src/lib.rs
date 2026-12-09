//! Wire protocol shared between the in-app delegation broker (the `delegation`
//! crate, listener side) and the out-of-process `dimo-mcp` companion (client
//! side).
//!
//! Deliberately dependency-light (serde + tokio io only) so the companion
//! binary stays small and never pulls in the broker or the agent runtime. Both
//! peers frame messages the same way: a `u32` little-endian byte length
//! followed by that many bytes of JSON. Length prefixing (rather than
//! newline-delimiting) keeps embedded newlines in a delegated `task` intact.

mod bot_v2_tools;
mod browser_tools;
mod question;
mod report;
mod secret;
mod transport;

pub use bot_v2_tools::{
    BOT_V2_READ_ONLY_TOOLS, BOT_V2_TOOL_NAMES, BOT_V2_WORKER_TOOL_NAMES, bot_v2_tool_schemas,
    is_bot_v2_tool, is_bot_v2_worker_tool,
};
pub use browser_tools::{
    BROWSER_READ_ONLY_TOOLS, BROWSER_TOOL_NAMES, browser_tool_schemas, is_browser_tool,
};
pub use question::{
    MAX_HEADER_CHARS, MAX_OPTIONS, MAX_QUESTION_TEXT_CHARS, MAX_QUESTIONS, MIN_OPTIONS,
    parse_questions,
};
pub use report::{DelegationTaskReport, TaskStatus};
pub use secret::{
    MAX_SECRET_FIELD_ID_CHARS, MAX_SECRET_FIELDS, MAX_SECRET_LABEL_CHARS, MAX_SECRET_TEXT_CHARS,
    MAX_SECRET_TITLE_CHARS, SecretDeliveryMode, SecretFieldSpec, SecretRequestSpec,
    validate_secret_request,
};
pub use transport::{
    BrokerAskRequest, BrokerCancelRequest, BrokerCancelTaskRequest, BrokerCollaborateRequest,
    BrokerCommitFeedbackRequest, BrokerFeedbackRequest, BrokerMessage, BrokerRequest,
    BrokerResponse, BrokerSecretRequest, BrokerSessionCancelRequest, BrokerSessionRequest,
    BrokerSessionSendRequest, BrokerSessionWaitRequest, BrokerStatusRequest, MAX_FRAME_BYTES,
    SessionHistoryRequest, read_frame, write_frame,
};
