//! Retry-upload use case (CXA-F493 [2/3]).
//!
//! Orchestrates the pure domain retry policy around a caller-supplied upload
//! operation. It owns the loop and the only IO (waiting, through
//! [`SleeperPort`]); all retry/backoff/terminal decisions come from
//! [`RetryPolicy::decide`]. The result always carries the last attempt count
//! and last failure reason so presentation can say *why* a retry gave up,
//! plus the resumed offset when retries continued an upload.
//!
//! Scope note: the F473 transport/UI slice (actual chunked HTTP upload,
//! localStorage checkpoint, "Retry now") consumes this core. This use case
//! deliberately accepts the attempt operation as a closure so it can wrap the
//! F492 `PutUploadUseCase` chunk path without inventing transport semantics
//! (chunk-resume-before-retry remains F492's idempotent-part rule: the caller
//! re-submits the same part key, and the aggregate acknowledges it without a
//! duplicate write).

use std::future::Future;

use coxagent_domain::upload_retry::{
    classify_upload_failure, grant_retry, record_failure, RetryBudget, RetryDecision, RetryGiveUp,
    RetryPolicy, RetryReport, RetryState, UploadAttemptFailure, UploadFailureClass,
};

pub use coxagent_domain::upload_retry::RetryReport as RetryAttribution;

use crate::ports::outbound::SleeperPort;

/// Input for one retry-protected upload operation.
#[derive(Debug, Clone)]
pub struct UploadRetryInput {
    /// Stable user-facing name used in the exhausted/terminal message.
    pub file_name: String,
    /// Retry budget; `RetryBudget::F473_DEFAULT` is three automatic retries.
    pub budget: RetryBudget,
    /// Offset already durably stored by the session ("resume from last
    /// uploaded chunk"); 0 when nothing has been accepted.
    pub resume_from_offset: u64,
}

/// What the retry loop returns to the caller/presentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadRetryOutcome<T> {
    /// The successful value produced by the wrapped operation.
    pub value: T,
    pub attempts: u32,
    pub retries_used: u32,
    pub resumed_from_offset: u64,
    /// `Some` when an earlier attempt failed but a retry succeeded.
    pub recovered_after: Option<String>,
}

/// Why the retry loop stopped without success. Exhaustion and terminal failure
/// are deliberately distinct (and both carry attribution).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadRetryFailure {
    /// Retries were available but all were used (F473: non-blocking error
    /// naming the file with an explicit "Retry now").
    Exhausted {
        file_name: String,
        attempts: u32,
        retries_used: u32,
        resume_from_offset: u64,
        last_failure_reason: String,
        last_class: UploadFailureClass,
    },
    /// The failure class is permanent (e.g. 4xx/unsupported type): no retry,
    /// fail fast with the specific reason.
    Terminal {
        file_name: String,
        attempts: u32,
        resume_from_offset: u64,
        last_failure_reason: String,
        last_class: UploadFailureClass,
    },
}

impl UploadRetryFailure {
    #[must_use]
    pub fn attempts(&self) -> u32 {
        match self {
            Self::Exhausted { attempts, .. } | Self::Terminal { attempts, .. } => *attempts,
        }
    }

    #[must_use]
    pub fn last_failure_reason(&self) -> &str {
        match self {
            Self::Exhausted {
                last_failure_reason, ..
            }
            | Self::Terminal {
                last_failure_reason, ..
            } => last_failure_reason,
        }
    }

    #[must_use]
    pub fn is_exhausted(&self) -> bool {
        matches!(self, Self::Exhausted { .. })
    }

    #[must_use]
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Terminal { .. })
    }

    /// Stable client-facing code, reusing F492's upload error vocabulary.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Exhausted { .. } => "retry_exhausted",
            Self::Terminal { last_class, .. } => match last_class {
                UploadFailureClass::Permanent | UploadFailureClass::Validation => {
                    "upload_rejected"
                }
                UploadFailureClass::TransientStorage => "storage_unavailable",
            },
        }
    }
}

/// Retry-upload use case. `S` is the injected sleeper; the operation is a
/// closure so the same orchestration works for a full chunk write, a resume,
/// or an inline test fake.
pub struct RetryUploadUseCase<'a, S: SleeperPort + ?Sized> {
    sleeper: &'a S,
}

impl<'a, S: SleeperPort + ?Sized> RetryUploadUseCase<'a, S> {
    #[must_use]
    pub fn new(sleeper: &'a S) -> Self {
        Self { sleeper }
    }

    /// Run `operation` until it succeeds, the pure policy gives up, or the
    /// failure is terminal. `operation` receives the 1-based attempt number
    /// and must perform exactly one upload attempt; the resume offset is
    /// stable across retries (idempotency makes a repeated chunk safe).
    ///
    /// # Errors
    /// Returns [`UploadRetryFailure::Exhausted`] when the retry budget is
    /// spent, or [`UploadRetryFailure::Terminal`] for a non-retryable class.
    pub async fn execute<T, F, Fut>(
        &self,
        input: UploadRetryInput,
        mut operation: F,
    ) -> Result<UploadRetryOutcome<T>, UploadRetryFailure>
    where
        F: FnMut(u32) -> Fut,
        Fut: Future<Output = Result<T, UploadAttemptFailure>>,
    {
        let UploadRetryInput {
            file_name,
            budget,
            resume_from_offset,
        } = input;
        let mut state = RetryState::default();
        let mut last_failure: Option<(UploadFailureClass, String)> = None;

        loop {
            let attempt_no = state.attempts.saturating_add(1);
            match operation(attempt_no).await {
                Ok(value) => {
                    return Ok(UploadRetryOutcome {
                        value,
                        attempts: state.attempts,
                        retries_used: state.retries_used,
                        resumed_from_offset: resume_from_offset,
                        recovered_after: last_failure
                            .as_ref()
                            .map(|(_, reason)| reason.clone()),
                    });
                }
                Err(failure) => {
                    let class = classify_upload_failure(&failure);
                    let reason = failure.reason();
                    record_failure(&mut state, class);
                    last_failure = Some((class, reason.clone()));

                    match RetryPolicy::decide(class, state, budget) {
                        RetryDecision::Retry { wait_ms } => {
                            let wait_ms = grant_retry(&mut state, wait_ms);
                            if wait_ms > 0 {
                                self.sleeper.sleep_ms(wait_ms).await;
                            }
                        }
                        RetryDecision::GiveUp(give_up) => {
                            return Err(match give_up {
                                RetryGiveUp::Exhausted => UploadRetryFailure::Exhausted {
                                    file_name: file_name.clone(),
                                    attempts: state.attempts,
                                    retries_used: state.retries_used,
                                    resume_from_offset,
                                    last_failure_reason: reason,
                                    last_class: class,
                                },
                                RetryGiveUp::Terminal => UploadRetryFailure::Terminal {
                                    file_name: file_name.clone(),
                                    attempts: state.attempts,
                                    resume_from_offset,
                                    last_failure_reason: reason,
                                    last_class: class,
                                },
                            });
                        }
                    }
                }
            }
        }
    }

    /// Convenience projection of a result into the domain attribution type.
    #[must_use]
    pub fn report<T>(result: &Result<UploadRetryOutcome<T>, UploadRetryFailure>) -> RetryReport {
        match result {
            Ok(outcome) => RetryReport::success(
                RetryState {
                    attempts: outcome.attempts,
                    retries_used: outcome.retries_used,
                },
                None,
                outcome.recovered_after.clone(),
            ),
            Err(UploadRetryFailure::Exhausted {
                attempts,
                retries_used,
                last_failure_reason,
                last_class,
                ..
            }) => RetryReport {
                attempts: *attempts,
                retries_used: *retries_used,
                last_class: Some(*last_class),
                last_failure_reason: Some(last_failure_reason.clone()),
                gave_up: Some(RetryGiveUp::Exhausted),
            },
            Err(UploadRetryFailure::Terminal {
                attempts,
                last_failure_reason,
                last_class,
                ..
            }) => RetryReport {
                attempts: *attempts,
                retries_used: 0,
                last_class: Some(*last_class),
                last_failure_reason: Some(last_failure_reason.clone()),
                gave_up: Some(RetryGiveUp::Terminal),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicU32, Ordering};

    use crate::ports::outbound::FakeSleeper;

    fn input() -> UploadRetryInput {
        UploadRetryInput {
            file_name: "report.pdf".to_owned(),
            budget: RetryBudget::F473_DEFAULT,
            resume_from_offset: 4_096,
        }
    }

    #[tokio::test]
    async fn retryable_then_success_reports_attempts_waits_and_resume() {
        let sleeper = FakeSleeper::new();
        let calls = AtomicU32::new(0);
        let out = RetryUploadUseCase::new(&sleeper)
            .execute(input(), |_attempt| {
                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                async move {
                    if n < 3 {
                        Err(UploadAttemptFailure::Storage("503".into()))
                    } else {
                        Ok::<_, UploadAttemptFailure>("stored-chunk")
                    }
                }
            })
            .await
            .expect("third attempt succeeds");

        assert_eq!(out.value, "stored-chunk");
        assert_eq!(out.attempts, 2);
        assert_eq!(out.retries_used, 2);
        assert_eq!(out.resumed_from_offset, 4_096);
        assert!(out.recovered_after.unwrap().contains("503"));
        assert_eq!(sleeper.waits_ms(), vec![250, 500]);
        assert_eq!(sleeper.total_waited_ms(), 750);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn retryable_exhausted_is_distinct_and_names_the_file() {
        let sleeper = FakeSleeper::new();
        let err = RetryUploadUseCase::new(&sleeper)
            .execute(input(), |_attempt| async {
                Err::<(), _>(UploadAttemptFailure::Storage("disk unavailable".into()))
            })
            .await
            .expect_err("always-transient failure exhausts the budget");

        assert!(err.is_exhausted());
        assert!(!err.is_terminal());
        assert_eq!(err.code(), "retry_exhausted");
        assert_eq!(err.attempts(), 4, "initial attempt + three retries");
        match &err {
            UploadRetryFailure::Exhausted {
                file_name,
                retries_used,
                resume_from_offset,
                last_failure_reason,
                last_class,
                ..
            } => {
                assert_eq!(file_name, "report.pdf");
                assert_eq!(*retries_used, 3);
                assert_eq!(*resume_from_offset, 4_096);
                assert_eq!(*last_class, UploadFailureClass::TransientStorage);
                assert!(last_failure_reason.contains("disk unavailable"));
            }
            other @ UploadRetryFailure::Terminal { .. } => {
                panic!("expected exhaustion, got {other:?}")
            }
        }
        assert_eq!(sleeper.waits_ms(), vec![250, 500, 1_000]);
        assert_eq!(sleeper.total_waited_ms(), 1_750);
    }

    #[tokio::test]
    async fn terminal_first_attempt_fails_fast_without_sleeping() {
        let sleeper = FakeSleeper::new();
        let calls = AtomicU32::new(0);
        let err = RetryUploadUseCase::new(&sleeper)
            .execute(input(), |_attempt| {
                calls.fetch_add(1, Ordering::SeqCst);
                async { Err::<(), _>(UploadAttemptFailure::Rejected("413 too large".into())) }
            })
            .await
            .expect_err("4xx is terminal");

        assert!(err.is_terminal());
        assert_eq!(err.attempts(), 1);
        assert!(err.last_failure_reason().contains("413 too large"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(sleeper.waits_ms().is_empty());
    }

    #[tokio::test]
    async fn validation_mismatch_is_terminal_not_silently_retried() {
        let sleeper = FakeSleeper::new();
        let err = RetryUploadUseCase::new(&sleeper)
            .execute(input(), |_attempt| async {
                Err::<(), _>(UploadAttemptFailure::Validation("checksum mismatch".into()))
            })
            .await
            .expect_err("checksum mismatch is terminal");
        assert!(err.is_terminal());
        assert_eq!(err.attempts(), 1);
        assert!(sleeper.waits_ms().is_empty());
    }

    #[tokio::test]
    async fn report_preserves_last_attempt_and_reason_for_attribution() {
        let sleeper = FakeSleeper::new();
        let result: Result<UploadRetryOutcome<()>, _> = RetryUploadUseCase::new(&sleeper)
            .execute(input(), |_attempt| async {
                Err(UploadAttemptFailure::Storage("timeout".into()))
            })
            .await;
        let report = RetryUploadUseCase::<FakeSleeper>::report(&result);
        assert_eq!(report.attempts, 4);
        assert_eq!(report.retries_used, 3);
        assert_eq!(report.gave_up, Some(RetryGiveUp::Exhausted));
        assert_eq!(
            report.last_class,
            Some(UploadFailureClass::TransientStorage)
        );
        assert!(report.last_failure_reason.unwrap().contains("timeout"));
    }

    #[test]
    fn default_budget_is_three_automatic_retries_with_increasing_backoff() {
        let budget = RetryBudget::F473_DEFAULT;
        assert_eq!(budget.max_retries, 3);
        assert!(budget.backoff_ms(1) < budget.backoff_ms(2));
        assert!(budget.backoff_ms(2) < budget.backoff_ms(3));
        assert!(budget.backoff_ms(3) <= budget.max_backoff_ms);
    }
}
