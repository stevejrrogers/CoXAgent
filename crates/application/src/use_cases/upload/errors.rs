//! Stable error surface for the upload use cases. The domain owns the rule
//! violations; this module only gives them their stable client-facing codes
//! and keeps `internal_error("write failed")`-style lossy mapping out of the
//! handlers.

use crate::error::{AppError, PortError};
use coxagent_domain::DomainError;

/// Stable, machine-readable code for an upload failure (CXA-F492).
#[must_use]
pub fn upload_error_code(err: &AppError) -> &'static str {
    match err {
        AppError::Domain(DomainError::UploadNotFound) | AppError::Port(PortError::NotFound(_)) => {
            "upload_not_found"
        }
        AppError::Domain(DomainError::UploadAlreadyCommitted) => "already_committed",
        AppError::Domain(DomainError::UploadOffsetMismatch { .. }) => "offset_mismatch",
        AppError::Domain(DomainError::UploadKeyConflict) => "key_conflict",
        AppError::Domain(DomainError::UploadNotResumable) => "not_resumable",
        AppError::Domain(DomainError::UploadExpired) => "upload_expired",
        AppError::Domain(DomainError::Invalid { .. }) => "invalid_upload",
        AppError::Domain(_) => "upload_rejected",
        AppError::Port(PortError::Conflict(_)) => "session_conflict",
        AppError::Port(PortError::Corrupt(_)) => "session_corrupt",
        AppError::Port(PortError::Backend(msg)) if msg.contains("append unsupported") => {
            "storage_append_unsupported"
        }
        AppError::Port(PortError::Backend(_)) => "storage_unavailable",
    }
}

pub(super) fn not_found() -> AppError {
    DomainError::UploadNotFound.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use coxagent_domain::upload::UploadId;

    #[test]
    fn codes_are_stable_for_each_upload_failure_mode() {
        assert_eq!(
            upload_error_code(&DomainError::UploadNotFound.into()),
            "upload_not_found"
        );
        assert_eq!(
            upload_error_code(
                &DomainError::UploadOffsetMismatch {
                    expected: 5,
                    got: 7
                }
                .into()
            ),
            "offset_mismatch"
        );
        assert_eq!(
            upload_error_code(&DomainError::UploadKeyConflict.into()),
            "key_conflict"
        );
        assert_eq!(
            upload_error_code(&PortError::Backend("append unsupported".into()).into()),
            "storage_append_unsupported"
        );
        assert_eq!(
            upload_error_code(&PortError::Backend("disk full".into()).into()),
            "storage_unavailable"
        );
        assert_eq!(
            upload_error_code(&PortError::Conflict("revision advanced".into()).into()),
            "session_conflict"
        );
        let _ = UploadId::new("x").expect("sanity: domain errors are the source");
    }
}
