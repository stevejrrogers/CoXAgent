//! Domain-level errors. No IO concerns here — only rule violations.

use crate::kinds::{Role, Status, TicketType};

/// Errors raised by the domain when an invariant or rule would be broken.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DomainError {
    #[error("empty {field}: must not be blank")]
    Empty { field: &'static str },

    #[error("invalid transition for {ticket_type:?}: {from:?} -> {to:?}")]
    InvalidTransition {
        ticket_type: TicketType,
        from: Status,
        to: Status,
    },

    #[error("role {role:?} is not allowed to change field `{field}`")]
    FieldNotPermitted { role: Role, field: &'static str },

    #[error("role {role:?} is not allowed to perform transition {from:?} -> {to:?}")]
    TransitionNotPermitted {
        role: Role,
        from: Status,
        to: Status,
    },

    #[error("ticket not ready: missing {missing}")]
    NotReady { missing: &'static str },

    #[error(
        "cannot verify: {uncovered} acceptance criterion(s) not demonstrated by a passing \
         test (first: `{first}`)"
    )]
    CoverageIncomplete { uncovered: usize, first: String },

    #[error("invalid version string `{0}`")]
    InvalidVersion(String),

    #[error("ticket already claimed by `{by}`")]
    AlreadyClaimed { by: String },

    #[error("invalid {field} `{value}`")]
    Invalid { field: &'static str, value: String },

    #[error("upload not found")]
    UploadNotFound,

    #[error("upload already committed")]
    UploadAlreadyCommitted,

    #[error("upload offset mismatch: expected {expected}, got {got}")]
    UploadOffsetMismatch { expected: u64, got: u64 },

    #[error("upload part key conflict: same key, different bytes")]
    UploadKeyConflict,

    #[error("upload is not resumable in its current state")]
    UploadNotResumable,

    #[error("upload session expired")]
    UploadExpired,
}
