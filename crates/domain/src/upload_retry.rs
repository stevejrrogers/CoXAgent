//! Pure retry policy for the resumable-upload write path (CXA-F493 [2/3]).
//!
//! CXA-F473's acceptance contract says an interrupted upload retries transient
//! mid-transfer failures three times with increasing backoff, resuming from
//! the last stored chunk, while permanent 4xx rejections (413/unsupported
//! type) fail immediately. This module owns that decision and nothing else:
//!
//! * [`classify_upload_failure`] names *why* an upload attempt failed
//!   (transient storage vs permanent client/validation) and whether another
//!   attempt is worth making;
//! * [`RetryPolicy`] turns the current [`RetryState`] plus that class into a
//!   [`RetryDecision`] (`Retry { wait_ms }` / `GiveUp`) using an injected
//!   [`RetryBudget`];
//! * the retry loop — and therefore the clock, the attempt count, and the
//!   actual waiting — lives in the application layer behind a `SleeperPort`.
//!
//! Zero IO: no clock, no sleep, no random, no tokio. Exhaustion
//! ([`RetryGiveUp::Exhausted`]) is deliberately distinct from a terminal
//! rejection ([`RetryGiveUp::Terminal`]) so presentation can say *why* it
//! stopped instead of silently idling. The last attempt count and last failure
//! reason are preserved on [`RetryReport`] for that attribution.

use thiserror::Error;

/// Why an upload attempt failed, in the terms a retry decision needs.
///
/// The split is the one the F473/F447 upload flow can actually observe today:
/// server/storage-side faults are worth retrying; checksum/validation/size
/// rejections are permanent because the same bytes will fail again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadFailureClass {
    /// Transient storage/transport fault (5xx, connection reset, disk
    /// unavailable). A later attempt may succeed with the same bytes.
    TransientStorage,
    /// The request was rejected by the server's policy (413, unsupported
    /// type): retrying unchanged bytes cannot fix it.
    Permanent,
    /// The bytes arrived but failed integrity/validation (checksum mismatch,
    /// corrupt chunk). Terminal: the client must re-read/re-send, not retry
    /// the same payload.
    Validation,
}

impl UploadFailureClass {
    /// Stable, human-facing reason phrase for presentation attribution.
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::TransientStorage => "temporary storage problem",
            Self::Permanent => "upload rejected by the server",
            Self::Validation => "uploaded data failed verification",
        }
    }

    /// Whether a retry of the same operation can possibly succeed.
    #[must_use]
    pub fn is_retryable(self) -> bool {
        matches!(self, Self::TransientStorage)
    }
}

/// The observable failure of one upload attempt, in the vocabulary the
/// existing `upload` bounded context already exposes.
///
/// Keeping this as a small closed enum (rather than a bag of strings) makes
/// `classify` total and testable, and leaves no failure unclassified.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UploadAttemptFailure {
    /// The storage adapter failed before durably accepting the chunk.
    #[error("storage failure: {0}")]
    Storage(String),
    /// The caller/request is invalid in a way a retry cannot repair
    /// (413/unsupported type).
    #[error("upload rejected: {0}")]
    Rejected(String),
    /// Integrity/checksum/validation mismatch at completion.
    #[error("validation failure: {0}")]
    Validation(String),
}

impl UploadAttemptFailure {
    /// Stable client-facing code from CXA-F492's upload error vocabulary.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Storage(_) => "storage_unavailable",
            Self::Rejected(_) => "upload_rejected",
            Self::Validation(_) => "checksum_mismatch",
        }
    }

    /// The preserved reason attribution for the result/presentation.
    #[must_use]
    pub fn reason(&self) -> String {
        let (class, detail) = match self {
            Self::Storage(detail) => (UploadFailureClass::TransientStorage, detail),
            Self::Rejected(detail) => (UploadFailureClass::Permanent, detail),
            Self::Validation(detail) => (UploadFailureClass::Validation, detail),
        };
        format!("{}: {detail}", class.reason())
    }
}

/// Pure failure classification: the same failure always maps to the same
/// class, with no state, clock, or IO.
#[must_use]
pub fn classify_upload_failure(failure: &UploadAttemptFailure) -> UploadFailureClass {
    match failure {
        UploadAttemptFailure::Storage(_) => UploadFailureClass::TransientStorage,
        UploadAttemptFailure::Rejected(_) => UploadFailureClass::Permanent,
        UploadAttemptFailure::Validation(_) => UploadFailureClass::Validation,
    }
}

/// Per-upload retry budget. Attempts are *retries after the initial attempt*:
/// `max_retries: 3` means up to four total tries, matching F473's "three
/// automatic retries with increasing backoff". The value lives here, not in
/// a handler or the use-case loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryBudget {
    /// Automatic retries allowed after the first attempt (F473: 3).
    pub max_retries: u32,
    /// First retry delay; subsequent delays double (increasing backoff).
    pub base_backoff_ms: u64,
    /// Ceiling for any single wait, so a large attempt count cannot overflow
    /// or produce an unbounded delay.
    pub max_backoff_ms: u64,
}

impl RetryBudget {
    /// The F473/F447 contract: three automatic retries, increasing backoff.
    ///
    /// Concrete millisecond timings are deliberately not invented here — the
    /// WIP acceptance test specifies only "increasing backoff". The default
    /// base/ceiling is chosen to be short enough for tests (no real waits;
    /// `FakeSleeper` records them) and bounded for production, and the
    /// transport/UI slice may tune `base_backoff_ms` without changing the
    /// policy shape.
    pub const F473_DEFAULT: Self = Self {
        max_retries: 3,
        base_backoff_ms: 250,
        max_backoff_ms: 4_000,
    };

    /// Backoff before retry number `retry` (1-based: `retry == 1` is the first
    /// automatic retry). Pure, saturating, and capped.
    #[must_use]
    pub fn backoff_ms(self, retry: u32) -> u64 {
        if retry == 0 {
            return 0;
        }
        let shift = retry.saturating_sub(1).min(31);
        self.base_backoff_ms
            .saturating_mul(1u64 << shift)
            .min(self.max_backoff_ms)
    }
}

/// Pure retry state. The application loop owns mutation; the policy only
/// reads it. `attempts` counts completed upload attempts (the initial attempt
/// is 1 after it fails) and `retries_used` counts waits already granted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetryState {
    pub attempts: u32,
    pub retries_used: u32,
}

/// The policy's verdict. `GiveUp` is explicitly split so exhaustion and
/// terminal failure can never collapse into one silent `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryDecision {
    Retry { wait_ms: u64 },
    GiveUp(RetryGiveUp),
}

/// Why the policy stopped retrying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryGiveUp {
    /// Retries were available but the budget is spent.
    Exhausted,
    /// The failure class is not retryable; no retry was attempted.
    Terminal,
}

/// Attribution preserved for the presentation layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryReport {
    /// Total attempts made, including the first one.
    pub attempts: u32,
    /// Automatic retries actually used (`attempts - 1` on failure).
    pub retries_used: u32,
    /// The last failure class, if any attempt failed.
    pub last_class: Option<UploadFailureClass>,
    /// The last failure reason, if any attempt failed.
    pub last_failure_reason: Option<String>,
    /// Present only when the loop stopped without success.
    pub gave_up: Option<RetryGiveUp>,
}

impl RetryReport {
    /// A report for a successful operation (possibly after retries).
    #[must_use]
    pub fn success(
        state: RetryState,
        last_class: Option<UploadFailureClass>,
        last_failure_reason: Option<String>,
    ) -> Self {
        Self {
            attempts: state.attempts,
            retries_used: state.retries_used,
            last_class,
            last_failure_reason,
            gave_up: None,
        }
    }
}

/// Pure retry policy — all decisions are a function of its arguments.
#[derive(Debug, Clone, Copy, Default)]
pub struct RetryPolicy;

impl RetryPolicy {
    /// Decide whether to retry after a failed attempt.
    ///
    /// `state.attempts` is the number of attempts already made (1 after the
    /// first failure). Retryable classes retry while
    /// `state.retries_used < budget.max_retries`; terminal classes give up
    /// immediately. Attempt-count and clock inputs come from the caller.
    #[must_use]
    pub fn decide(
        class: UploadFailureClass,
        state: RetryState,
        budget: RetryBudget,
    ) -> RetryDecision {
        if !class.is_retryable() {
            return RetryDecision::GiveUp(RetryGiveUp::Terminal);
        }
        if state.retries_used >= budget.max_retries {
            return RetryDecision::GiveUp(RetryGiveUp::Exhausted);
        }
        let next_retry = state.retries_used.saturating_add(1);
        RetryDecision::Retry {
            wait_ms: budget.backoff_ms(next_retry),
        }
    }
}

/// Apply one policy decision to mutable loop state. Kept pure and separate so
/// the use-case loop can only advance state the same way the tests do.
pub fn record_failure(state: &mut RetryState, class: UploadFailureClass) {
    state.attempts = state.attempts.saturating_add(1);
    debug_assert!(
        !class.is_retryable() || state.retries_used < state.attempts,
        "retries cannot exceed attempts"
    );
}

/// Record that a retry wait was granted; returns the wait in ms.
pub fn grant_retry(state: &mut RetryState, wait_ms: u64) -> u64 {
    state.retries_used = state.retries_used.saturating_add(1);
    wait_ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_is_total_and_named() {
        assert_eq!(
            classify_upload_failure(&UploadAttemptFailure::Storage("503".into())),
            UploadFailureClass::TransientStorage
        );
        assert_eq!(
            classify_upload_failure(&UploadAttemptFailure::Rejected("413".into())),
            UploadFailureClass::Permanent
        );
        assert_eq!(
            classify_upload_failure(&UploadAttemptFailure::Validation("sha256".into())),
            UploadFailureClass::Validation
        );
        assert!(UploadFailureClass::TransientStorage.is_retryable());
        assert!(!UploadFailureClass::Permanent.is_retryable());
        assert!(!UploadFailureClass::Validation.is_retryable());
    }

    #[test]
    fn backoff_increases_and_is_capped() {
        let budget = RetryBudget {
            max_retries: 5,
            base_backoff_ms: 100,
            max_backoff_ms: 350,
        };
        assert_eq!(budget.backoff_ms(0), 0);
        assert_eq!(budget.backoff_ms(1), 100);
        assert_eq!(budget.backoff_ms(2), 200);
        assert_eq!(budget.backoff_ms(3), 350, "capped");
        assert_eq!(
            budget.backoff_ms(99),
            350,
            "no overflow at high retry counts"
        );
    }

    #[test]
    fn transient_retry_decision_uses_the_policy_budget_and_state() {
        let budget = RetryBudget::F473_DEFAULT;
        let state = RetryState {
            attempts: 1,
            retries_used: 0,
        };
        assert_eq!(
            RetryPolicy::decide(UploadFailureClass::TransientStorage, state, budget),
            RetryDecision::Retry { wait_ms: 250 }
        );
        let state = RetryState {
            attempts: 2,
            retries_used: 1,
        };
        assert_eq!(
            RetryPolicy::decide(UploadFailureClass::TransientStorage, state, budget),
            RetryDecision::Retry { wait_ms: 500 }
        );
    }

    #[test]
    fn terminal_failures_never_retry() {
        for class in [
            UploadFailureClass::Permanent,
            UploadFailureClass::Validation,
        ] {
            assert_eq!(
                RetryPolicy::decide(class, RetryState::default(), RetryBudget::F473_DEFAULT),
                RetryDecision::GiveUp(RetryGiveUp::Terminal)
            );
        }
    }

    #[test]
    fn exhaustion_is_distinct_from_terminal() {
        let budget = RetryBudget::F473_DEFAULT;
        let state = RetryState {
            attempts: 4,
            retries_used: 3,
        };
        assert_eq!(
            RetryPolicy::decide(UploadFailureClass::TransientStorage, state, budget),
            RetryDecision::GiveUp(RetryGiveUp::Exhausted)
        );
        assert_ne!(
            RetryPolicy::decide(UploadFailureClass::TransientStorage, state, budget),
            RetryPolicy::decide(UploadFailureClass::Permanent, RetryState::default(), budget)
        );
    }

    #[test]
    fn state_helpers_count_attempts_and_retries_monotonically() {
        let mut state = RetryState::default();
        record_failure(&mut state, UploadFailureClass::TransientStorage);
        assert_eq!(
            state,
            RetryState {
                attempts: 1,
                retries_used: 0
            }
        );
        assert_eq!(grant_retry(&mut state, 250), 250);
        assert_eq!(state.retries_used, 1);
        record_failure(&mut state, UploadFailureClass::TransientStorage);
        assert_eq!(state.attempts, 2);
    }

    #[test]
    fn reason_attribution_carries_the_last_failure() {
        let failure = UploadAttemptFailure::Storage("disk full".into());
        assert_eq!(failure.code(), "storage_unavailable");
        assert!(failure.reason().contains("disk full"));
        assert!(failure.reason().contains("temporary storage problem"));
        let report = RetryReport {
            attempts: 4,
            retries_used: 3,
            last_class: Some(UploadFailureClass::TransientStorage),
            last_failure_reason: Some(failure.reason()),
            gave_up: Some(RetryGiveUp::Exhausted),
        };
        assert_eq!(report.attempts, 4);
        assert!(report.last_failure_reason.unwrap().contains("disk full"));
        assert_eq!(report.gave_up, Some(RetryGiveUp::Exhausted));
    }
}
