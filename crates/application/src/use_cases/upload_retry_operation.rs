//! Adapter from the F492 upload write path into the F493 retry vocabulary.
//!
//! The retry loop must never inspect error strings to decide retryability:
//! this module is the one place that maps `AppError` (F492's upload write
//! path) onto [`UploadAttemptFailure`], keeping
//! [`classify_upload_failure`] total and the policy pure. The mapping mirrors
//! [`upload_error_code`] so the client-facing code and the retry decision
//! cannot drift:
//!
//! | F492 error | class | retry? |
//! |---|---|---|
//! | storage backend / append unsupported | `TransientStorage` | yes |
//! | session conflict | `TransientStorage` | yes (re-read session, resume) |
//! | corrupt session | `Validation` | no |
//! | checksum/offset/key/not-resumable/expired/invalid | `Validation`/`Permanent` | no |
//!
//! [`attempt_once`] is the composition seam: it runs exactly one
//! [`PutUploadUseCase`] attempt so the retry loop's closure can be
//! `|_attempt| attempt_once(put, command.clone(), now_unix)`.

use coxagent_domain::error::DomainError;
use coxagent_domain::upload_retry::{
    classify_upload_failure, UploadAttemptFailure, UploadFailureClass,
};

use crate::error::{AppError, PortError};
use crate::ports::outbound::SleeperPort;
use crate::use_cases::upload::{PutUploadCommand, PutUploadReceipt, PutUploadUseCase};

use super::upload_retry::{
    RetryUploadUseCase, UploadRetryFailure, UploadRetryInput, UploadRetryOutcome,
};

/// Map one failed F492 upload attempt to the retry failure taxonomy.
#[must_use]
pub fn classify_upload_error(err: &AppError) -> UploadAttemptFailure {
    match err {
        AppError::Port(PortError::Backend(detail)) => UploadAttemptFailure::Storage(detail.clone()),
        // The session moved between load and save: a fresh attempt re-reads
        // the session and resumes from the stored offset, so this is
        // retryable state contention, not a client-permanent reject.
        AppError::Port(PortError::Conflict(detail)) => {
            UploadAttemptFailure::Storage(format!("session conflict: {detail}"))
        }
        AppError::Port(PortError::NotFound(detail)) => {
            UploadAttemptFailure::Rejected(format!("upload not found: {detail}"))
        }
        AppError::Port(PortError::Corrupt(detail)) => {
            UploadAttemptFailure::Validation(format!("corrupt upload session: {detail}"))
        }
        AppError::Domain(DomainError::UploadKeyConflict) => {
            UploadAttemptFailure::Validation("same part key, different bytes".to_owned())
        }
        AppError::Domain(DomainError::UploadOffsetMismatch { expected, got }) => {
            UploadAttemptFailure::Validation(format!(
                "offset mismatch: expected {expected}, got {got}"
            ))
        }
        AppError::Domain(DomainError::UploadAlreadyCommitted) => {
            UploadAttemptFailure::Validation("upload already committed".to_owned())
        }
        AppError::Domain(DomainError::UploadExpired) => {
            UploadAttemptFailure::Rejected("upload session expired".to_owned())
        }
        AppError::Domain(DomainError::UploadNotResumable) => {
            UploadAttemptFailure::Rejected("upload is not resumable".to_owned())
        }
        AppError::Domain(DomainError::UploadNotFound) => {
            UploadAttemptFailure::Rejected("upload not found".to_owned())
        }
        AppError::Domain(DomainError::Invalid { field, value }) => {
            UploadAttemptFailure::Rejected(format!("invalid {field}: {value}"))
        }
        // Any other domain rejection is a permanent request/validation
        // failure; retrying identical bytes cannot change the outcome.
        AppError::Domain(other) => UploadAttemptFailure::Rejected(other.to_string()),
    }
}

/// Convenience: classify an F492 error directly into the pure policy class.
#[must_use]
pub fn classify_upload_error_class(err: &AppError) -> UploadFailureClass {
    classify_upload_failure(&classify_upload_error(err))
}

/// Run exactly one F492 upload attempt, mapping its error into the F493
/// classification vocabulary. F492's idempotent part-apply rule means a retry
/// re-submits the same part key safely; the session acknowledges an already
/// applied chunk rather than duplicating bytes.
///
/// # Errors
/// Returns the mapped [`UploadAttemptFailure`] for the retry policy.
pub async fn attempt_once(
    put: &PutUploadUseCase<'_>,
    command: PutUploadCommand,
    now_unix: i64,
) -> Result<PutUploadReceipt, UploadAttemptFailure> {
    put.execute(command, now_unix)
        .await
        .map_err(|err| classify_upload_error(&err))
}

/// Run one F492 upload attempt protected by the retry policy and an injected
/// sleeper. This is the production entry point the transport slice can call
/// without re-implementing the retry loop.
///
/// # Errors
/// Returns [`UploadRetryFailure`] carrying the last attempt count and reason.
pub async fn execute_with_retry<S: SleeperPort + ?Sized>(
    sleeper: &S,
    put: &PutUploadUseCase<'_>,
    input: UploadRetryInput,
    command: PutUploadCommand,
    now_unix: i64,
) -> Result<UploadRetryOutcome<PutUploadReceipt>, UploadRetryFailure> {
    RetryUploadUseCase::new(sleeper)
        .execute(input, |_attempt| {
            attempt_once(put, command.clone(), now_unix)
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_backend_errors_are_retryable_transient() {
        let err: AppError = PortError::Backend("disk unavailable".into()).into();
        let failure = classify_upload_error(&err);
        assert_eq!(
            classify_upload_failure(&failure),
            UploadFailureClass::TransientStorage
        );
        assert!(failure.reason().contains("disk unavailable"));
    }

    #[test]
    fn session_conflicts_are_retryable_but_corrupt_state_is_terminal() {
        let conflict: AppError = PortError::Conflict("revision moved".into()).into();
        assert_eq!(
            classify_upload_error_class(&conflict),
            UploadFailureClass::TransientStorage
        );
        let corrupt: AppError = PortError::Corrupt("bad json".into()).into();
        assert_eq!(
            classify_upload_error_class(&corrupt),
            UploadFailureClass::Validation
        );
    }

    #[test]
    fn checksum_and_offset_mismatches_are_validation_terminal() {
        let key: AppError = DomainError::UploadKeyConflict.into();
        assert_eq!(
            classify_upload_error_class(&key),
            UploadFailureClass::Validation
        );
        let offset: AppError = DomainError::UploadOffsetMismatch {
            expected: 10,
            got: 12,
        }
        .into();
        let failure = classify_upload_error(&offset);
        assert_eq!(
            classify_upload_failure(&failure),
            UploadFailureClass::Validation
        );
        assert!(failure.reason().contains("expected 10, got 12"));
    }

    #[test]
    fn client_rejections_are_permanent() {
        let expired: AppError = DomainError::UploadExpired.into();
        assert_eq!(
            classify_upload_error_class(&expired),
            UploadFailureClass::Permanent
        );
        let invalid: AppError = DomainError::Invalid {
            field: "content_type",
            value: "application/x-msdownload".into(),
        }
        .into();
        assert_eq!(
            classify_upload_error_class(&invalid),
            UploadFailureClass::Permanent
        );
    }

    #[test]
    fn other_domain_errors_are_permanent_rejections() {
        let err: AppError = DomainError::UploadNotFound.into();
        assert_eq!(
            classify_upload_error_class(&err),
            UploadFailureClass::Permanent
        );
    }
}
