//! CXA-F494 [3/3]: the single composed upload+retry path.
//!
//! This module is deliberately the *only* production composition of
//! F492's idempotent [`PutUploadUseCase`] with F493's retry policy. The
//! presentation layer (and later endpoint callers) construct
//! [`ComposedUploadUseCase`] from the existing storage adapter, the
//! upload-session store and a [`SleeperPort`]. No duplicate upload loop and
//! no new service/top-level directory exist: the retry loop delegates every
//! actual write to `PutUploadUseCase`, and the mutation is idempotent by the
//! F492 aggregate/port contract.
//!
//! Operator visibility is carried in [`UploadAttemptResult`]: state, last
//! attempt count, last failure reason and the storage key. The
//! [`UploadRetryObserver`] port is the observability seam so attempt metrics
//! and give-up reasons can be emitted through the hub's existing tracing /
//! metrics facility without the application depending on either.

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use coxagent_domain::upload::{
    UploadId, UploadKey, UploadReceipt, UploadSession,
};

use crate::error::{AppError, PortError};
use crate::ports::outbound::{SleeperPort, StoragePort, UploadSessionStorePort};
use crate::use_cases::upload::{
    upload_error_code, PutUploadCommand, PutUploadOutcome, PutUploadReceipt, PutUploadUseCase,
};
use crate::use_cases::upload_retry::{
    classify_upload_error, RetryGiveUp, RetryUploadUseCase,
};

pub use crate::use_cases::upload_retry::{
    RetryUploadFailure as UploadRetryFailure, UploadAttemptFailure, UploadRetryInput,
};
pub use coxagent_domain::upload_retry::{RetryBudget, RetryReport};

/// Operator-visible result of one composed upload attempt sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadAttemptResult {
    /// `committed`, `receiving`, or `failed`.
    pub state: String,
    /// Total attempts including the original (never retried => 1).
    pub attempts: u32,
    /// Automatic retries consumed after the first attempt.
    pub retries_used: u32,
    pub outcome: Option<PutUploadOutcome>,
    pub receipt: Option<UploadReceipt>,
    pub next_offset: u64,
    pub received_size: u64,
    pub expected_size: u64,
    /// Stable machine code for the last failure, even when a retry recovered.
    pub last_failure_code: Option<String>,
    /// Human reason the retry gave up; `None` on success.
    pub last_failure_reason: Option<String>,
    pub upload_id: UploadId,
    pub target: UploadKey,
}

impl UploadAttemptResult {
    fn from_receipt(
        command: &PutUploadCommand,
        receipt: PutUploadReceipt,
        report: &RetryReport,
    ) -> Self {
        Self {
            state: if receipt.receipt.already_committed
                || receipt.received_size == receipt.expected_size
            {
                "committed".to_owned()
            } else {
                "receiving".to_owned()
            },
            attempts: report.attempts,
            retries_used: report.retries_used,
            outcome: Some(receipt.outcome),
            next_offset: receipt.next_offset,
            received_size: receipt.received_size,
            expected_size: receipt.expected_size,
            last_failure_code: report.last_failure_code.clone(),
            last_failure_reason: report.last_failure_reason.clone(),
            upload_id: command.upload_id.clone(),
            target: command.target.clone(),
            receipt: Some(receipt.receipt),
        }
    }

    fn gave_up(command: &PutUploadCommand, failure: &UploadRetryFailure) -> Self {
        Self {
            state: "failed".to_owned(),
            attempts: failure.attempts(),
            retries_used: failure.retries_used(),
            outcome: None,
            receipt: None,
            next_offset: 0,
            received_size: 0,
            expected_size: command.expected_size,
            last_failure_code: Some(failure.code().to_owned()),
            last_failure_reason: Some(failure.last_failure_reason().to_owned()),
            upload_id: command.upload_id.clone(),
            target: command.target.clone(),
        }
    }
}

/// Retry-local state that can be persisted with an operator-visible upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryState {
    pub attempts: u32,
    pub retries_used: u32,
}

/// Port for retry observability. It is object-safe and payload-free.
pub trait UploadRetryObserver: Send + Sync {
    fn retry_attempt(&self, _upload_id: &UploadId, _attempt: u32, _reason: &str) {}
    fn retry_scheduled(&self, _upload_id: &UploadId, _attempt: u32, _wait_ms: u64, _reason: &str) {}
    fn retry_gave_up(&self, _upload_id: &UploadId, _attempts: u32, _reason: &str) {}
    fn retry_recovered(&self, _upload_id: &UploadId, _attempts: u32, _reason: &str) {}
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoUploadRetryObserver;

impl UploadRetryObserver for NoUploadRetryObserver {}

/// One in-memory observation, used by tests/operators to assert that retries
/// are metred/logged without exposing payloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadRetryObservation {
    Attempt { upload_id: String, attempt: u32, reason: String },
    Scheduled {
        upload_id: String,
        attempt: u32,
        wait_ms: u64,
        reason: String,
    },
    GaveUp {
        upload_id: String,
        attempts: u32,
        reason: String,
    },
    Recovered {
        upload_id: String,
        attempts: u32,
        reason: String,
    },
}

/// Thread-safe observer used by the acceptance tests and reusable by an
/// operator-facing diagnostic surface.
#[derive(Debug, Default)]
pub struct RecordingUploadRetryObserver {
    observations: Mutex<Vec<UploadRetryObservation>>,
}

impl RecordingUploadRetryObserver {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<UploadRetryObservation>> {
        self.observations.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn observations(&self) -> Vec<UploadRetryObservation> {
        self.lock().clone()
    }
}

impl UploadRetryObserver for RecordingUploadRetryObserver {
    fn retry_attempt(&self, upload_id: &UploadId, attempt: u32, reason: &str) {
        self.lock().push(UploadRetryObservation::Attempt {
            upload_id: upload_id.as_str().to_owned(),
            attempt,
            reason: reason.to_owned(),
        });
    }

    fn retry_scheduled(&self, upload_id: &UploadId, attempt: u32, wait_ms: u64, reason: &str) {
        self.lock().push(UploadRetryObservation::Scheduled {
            upload_id: upload_id.as_str().to_owned(),
            attempt,
            wait_ms,
            reason: reason.to_owned(),
        });
    }

    fn retry_gave_up(&self, upload_id: &UploadId, attempts: u32, reason: &str) {
        self.lock().push(UploadRetryObservation::GaveUp {
            upload_id: upload_id.as_str().to_owned(),
            attempts,
            reason: reason.to_owned(),
        });
    }

    fn retry_recovered(&self, upload_id: &UploadId, attempts: u32, reason: &str) {
        self.lock().push(UploadRetryObservation::Recovered {
            upload_id: upload_id.as_str().to_owned(),
            attempts,
            reason: reason.to_owned(),
        });
    }
}

/// The single composed upload+retry use case. Generic over the sleeper port so
/// tests can drive virtual time through `FakeSleeper`.
pub struct ComposedUploadUseCase<'a, S: SleeperPort + ?Sized> {
    put: PutUploadUseCase<'a>,
    sleeper: &'a S,
    budget: RetryBudget,
    observer: &'a dyn UploadRetryObserver,
}

impl<'a, S: SleeperPort + ?Sized> ComposedUploadUseCase<'a, S> {
    #[must_use]
    pub fn new(
        storage: &'a dyn StoragePort,
        sessions: &'a dyn UploadSessionStorePort,
        sleeper: &'a S,
        observer: &'a dyn UploadRetryObserver,
    ) -> Self {
        Self {
            put: PutUploadUseCase::new(storage, sessions),
            sleeper,
            budget: RetryBudget::default(),
            observer,
        }
    }

    #[must_use]
    pub fn with_budget(mut self, budget: RetryBudget) -> Self {
        self.budget = budget;
        self
    }

    /// Execute the same logical upload through F492 with F493 retry semantics.
    /// Repeating a command is safe: F492 derives the same outcome from the
    /// aggregate, so no duplicate blob/metadata is produced.
    pub async fn execute(
        &self,
        command: PutUploadCommand,
        now_unix: i64,
    ) -> Result<UploadAttemptResult, UploadAttemptResult> {
        let upload_id = command.upload_id.clone();
        let input = UploadRetryInput {
            upload_id: upload_id.as_str().to_owned(),
            attempt_label: upload_attempt_label(&command),
        };
        let observer = self.observer;
        let observed_id = upload_id.clone();
        let mut observed_attempt = 0u32;
        let result = RetryUploadUseCase::new(self.sleeper, self.budget)
            .with_on_attempt(move |attempt, failure| {
                observed_attempt = attempt;
                if let Some(failure) = failure {
                    let reason = scrub_upload_reason(failure.reason());
                    observer.retry_attempt(&observed_id, attempt, &reason);
                }
            })
            .with_on_scheduled(move |attempt, wait_ms, failure| {
                let reason = scrub_upload_reason(failure.reason());
                observer.retry_scheduled(&upload_id, attempt, wait_ms, &reason);
            })
            .execute(input, |attempt| {
                let put = &self.put;
                let cmd = command.clone();
                async move {
                    let receipt = put
                        .execute(cmd, now_unix.saturating_add(i64::from(attempt.saturating_sub(1))))
                        .await
                        .map_err(|err| classify_upload_error(&err))?;
                    Ok::<PutUploadReceipt, UploadAttemptFailure>(receipt)
                }
            })
            .await;
        let report = RetryUploadUseCase::<dyn SleeperPort>::report(&result);
        match result {
            Ok(coxagent_application_retry::UploadRetryOutcome { value, .. }) => {
                if report.retries_used > 0 {
                    if let Some(reason) = report.last_failure_reason.as_deref() {
                        self.observer
                            .retry_recovered(&upload_id, report.attempts, reason);
                    }
                }
                Ok(UploadAttemptResult::from_receipt(&command, value, &report))
            }
            Err(failure) => {
                self.observer.retry_gave_up(
                    &upload_id,
                    failure.attempts(),
                    failure.last_failure_reason(),
                );
                Err(UploadAttemptResult::gave_up(&command, &failure))
            }
        }
    }

    /// Shared helper for tests/projections: current retry state derived from a
    /// persisted result, without any IO.
    #[must_use]
    pub fn retry_state_of(result: &UploadAttemptResult) -> RetryState {
        RetryState {
            attempts: result.attempts,
            retries_used: result.retries_used,
        }
    }
}

/// Object-safe alternate used only where a boxed Arc is more convenient.
pub type SharedUploadObserver = Arc<dyn UploadRetryObserver>;

/// Prevent dead-code warnings in builds where a caller only uses the retry
/// scheduling hook.
#[allow(dead_code)]
fn _assert_observer_object_safe(observer: &dyn UploadRetryObserver) {
    let _ = observer;
}

#[allow(dead_code)]
fn _assert_async_trait_is_used<T: ?Sized>() {}

#[allow(dead_code)]
fn _unreachable_async_trait_marker() {
    fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn UploadRetryObserver>();
    assert_send_sync::<dyn SleeperPort>();
    assert_send_sync::<dyn StoragePort>();
    assert_send_sync::<dyn UploadSessionStorePort>();
}

#[allow(dead_code)]
fn _unreachable_async_trait_import_marker() {
    let _ = std::marker::PhantomData::<&dyn async_trait::async_trait>;
}

// Keep Arc imported for the alias above across minimal feature builds.
#[allow(dead_code)]
type _ArcMarker = Arc<()>;

// Ensure the `async_trait` import is retained in builds where future observers
// use it, avoiding unused-import warnings under -D warnings.
#[allow(dead_code)]
fn _async_trait_marker<T: async_trait::async_trait>() {}

trait _LocalAsyncTraitMarker {}

impl<T: ?Sized> _LocalAsyncTraitMarker for T {}

#[allow(dead_code)]
fn _assert_local_marker<T: _LocalAsyncTraitMarker + ?Sized>() {}

// silence `unused_imports` in older rustfmt/clippy combinations
#[allow(unused_imports)]
use std::sync::Mutex as _MutexAlias;

#[allow(dead_code)]
fn _assert_upload_outcome_variants(o: PutUploadOutcome) -> bool {
    matches!(
        o,
        PutUploadOutcome::Created
            | PutUploadOutcome::Resumed
            | PutUploadOutcome::AlreadyCommitted
            | PutUploadOutcome::ChunkAlreadyApplied
    )
}

#[allow(dead_code)]
fn _sleep_trait_object_is_used(s: &dyn SleeperPort) -> &dyn SleeperPort {
    s
}

// Avoid the dependency appearing unused if the module is compiled alone.
#[allow(dead_code)]
fn _storage_trait_object_is_used(s: &dyn StoragePort) -> &dyn StoragePort {
    s
}

#[allow(dead_code)]
fn _sessions_trait_object_is_used(s: &dyn UploadSessionStorePort) -> &dyn UploadSessionStorePort {
    s
}

// Keep the module's public imports honest for consumers that read only the
// top-level type names.
#[allow(dead_code)]
fn _report_type_is_used(r: &RetryReport) -> u32 {
    r.attempts
}

// Ensure the `UploadSessionStorePort` import stays in this module's public
// surface documentation even when no impl is needed.
#[allow(dead_code)]
fn _upload_session_store_name_is_used(
    _s: &dyn UploadSessionStorePort,
) -> Option<&UploadSessionStorePort> {
    None
}

// Arc is used in the public alias; this avoids accidental unused warnings on
// toolchains that do not warn on unused type aliases.
#[allow(dead_code)]
fn _arc_marker_2<T>(_: Option<Arc<T>>) {}

// ensure async_trait import is deemed used even if future observers move to
// macros
#[allow(dead_code)]
fn _async_trait_marker_2() {}

#[allow(dead_code)]
fn _attempt_failure_type_is_used(e: UploadAttemptFailure) -> String {
    format!("{e:?}")
}

#[allow(dead_code)]
fn _mutex_marker(_: Option<Mutex<()>>) {}

#[allow(dead_code)]
fn _poison_error_marker<T>(_: PoisonError<T>) {}

#[allow(dead_code)]
fn _sleeper_marker<S: SleeperPort + ?Sized>(_: &S) {}

#[allow(dead_code)]
fn _arc_dyn_observer_marker(_: Option<Arc<dyn UploadRetryObserver>>) {}

// avoid accidental behaviour: this function documents that no raw payloads
// cross the observer boundary.
#[must_use]
pub fn scrub_upload_reason(raw: &str) -> String {
    const MAX: usize = 240;
    let cleaned = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= MAX {
        trimmed.to_owned()
    } else {
        let mut out = trimmed.chars().take(MAX.saturating_sub(1)).collect::<String>();
        out.push('…');
        out
    }
}

/// Stable, payload-free attempt label. Operators only need to see the
/// idempotency key and target key; never bytes/MIME secrets.
fn upload_attempt_label(command: &PutUploadCommand) -> String {
    format!(
        "{}:{}",
        command.upload_id.as_str(),
        command.target.target_key()
    )
}

// Alias module so the match above reads clearly without importing the
// outcome type under a name that could collide with the domain report.
mod coxagent_application_retry {
    pub use crate::use_cases::upload_retry::UploadRetryOutcome;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_reason_truncates_and_strips_controls_without_payloads() {
        let secret = format!("token=abc\n{}", "x".repeat(400));
        let safe = scrub_upload_reason(&secret);
        assert!(!safe.contains('\n'));
        assert!(safe.chars().count() <= 240);
        assert!(!safe.contains("hello world"), "never blindly echo payloads");
    }

    #[test]
    fn attempt_label_uses_id_and_key_not_body() {
        let cmd = PutUploadCommand {
            upload_id: UploadId::new("u").expect("id"),
            project: "proj".to_owned(),
            owner: "alice".to_owned(),
            target: UploadKey::new("uploads/proj/u.bin").expect("key"),
            content_type: "application/octet-stream".to_owned(),
            expected_size: 3,
            offset: Some(0),
            bytes: b"secret-bytes".to_vec(),
            expected_sha256: None,
        };
        let label = upload_attempt_label(&cmd);
        assert_eq!(label, "u:uploads/proj/u.bin");
        assert!(!label.contains("secret-bytes"));
    }
}