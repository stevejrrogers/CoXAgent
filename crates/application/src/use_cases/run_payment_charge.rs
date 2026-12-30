//! `run_payment_charge` — orchestrates ONE purchase attempt against the
//! [`PaymentGatewayPort`] with bounded exponential-backoff retries (CXA-F469).
//!
//! Guarantees:
//! - the idempotency key is generated ONCE before the first attempt and reused
//!   on every retry (double-charge guard);
//! - every failure logs one structured `warn` (retryable) or `error`
//!   (terminal), never swallowing provider detail;
//! - terminal exhaustion records an [`AuditRecord`] so support sees WHO/WHY;
//! - sleeping happens ONLY via the injected `sleep` future factory — this
//!   module stays IO-free apart from the port calls themselves.
//!
//! Worst-case bound: 1 initial + 3 retries with a ~7 s backoff ceiling; it can
//! never hang silently.

use std::sync::Arc;
use std::time::Duration;

use crate::payment_retry::{decide, RetryDecision, RetryPolicy};
use crate::ports::outbound::{AuditPort, AuditRecord, AuthorizationRequest, PaymentGatewayPort};

/// Terminal outcome of the orchestrated charge (downstream contract).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChargeOutcome {
    /// Authorized on some attempt.
    Authorized {
        provider_txn_id: String,
        /// Total attempts consumed (1 = first try succeeded).
        attempts: usize,
        /// Cumulative backoff waited across retries.
        total_backoff: Duration,
    },
    /// All hope gone: permanent decline or retry budget exhausted.
    Failed {
        /// Last machine-comparable error code seen.
        code: String,
        attempts: usize,
        last_error_kind: crate::ports::outbound::GatewayErrorKind,
    },
}

/// Injected time is an `impl FnMut(Duration) -> Pin<Box<dyn Future<Output=()>>>`
/// parameter — see [`run_payment_charge`].
/// Run one purchase attempt to a terminal outcome.
///
/// `idempotency_key` is supplied by the caller (checkout flow) so retried and
/// non-retried charges of the same purchase are indistinguishable upstream.
#[allow(clippy::too_many_arguments)]
pub async fn run_payment_charge(
    gateway: Arc<dyn PaymentGatewayPort>,
    audit: Option<Arc<dyn AuditPort>>,
    policy: &RetryPolicy,
    mut sleep: impl FnMut(Duration) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
    consumer_ref: &str,
    amount_minor: i64,
    currency: &str,
    idempotency_key: &str,
) -> ChargeOutcome {
    let req_base = || AuthorizationRequest {
        idempotency_key: idempotency_key.to_owned(),
        amount_minor,
        currency: currency.to_owned(),
        consumer_ref: consumer_ref.to_owned(),
    };

    let mut attempts: usize = 0;
    let mut transient_failures: usize = 0;
    let mut total_backoff = Duration::ZERO;

    loop {
        attempts += 1;
        let started = std::time::Instant::now();
        match gateway.authorize(req_base()).await {
            Ok(approved) => {
                tracing::info!(
                    attempt = attempts,
                    idempotency_key,
                    elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    "payment authorization succeeded"
                );
                return ChargeOutcome::Authorized {
                    provider_txn_id: approved.provider_txn_id,
                    attempts,
                    total_backoff,
                };
            }
            Err(err) => {
                let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                match decide(policy, transient_failures, &err) {
                    RetryDecision::RetryAfter(delay) => {
                        tracing::warn!(
                            attempt = attempts,
                            code = %err.code,
                            kind = ?err.kind,
                            idempotency_key,
                            elapsed_ms,
                            backoff_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                            "payment authorization retryable failure"
                        );
                        transient_failures += 1;
                        total_backoff += delay;
                        sleep(delay).await;
                    }
                    RetryDecision::Exhausted => {
                        tracing::error!(
                            attempt = attempts,
                            code = %err.code,
                            kind = ?err.kind,
                            idempotency_key,
                            elapsed_ms,
                            "payment authorization failed permanently"
                        );
                        // Attribution per depth bar: ops learn WHY and how many
                        // attempts were burned.
                        if let Some(audit) = &audit {
                            audit
                                .record(AuditRecord {
                                    at: now_rfc3339(),
                                    user: consumer_ref.to_owned(),
                                    action: format!(
                                        "payment charge failed after {attempts} attempt(s): {} ({:?})",
                                        err.code, err.kind
                                    ),
                                    status: 502,
                                })
                                .await;
                        }
                        return ChargeOutcome::Failed {
                            code: err.code,
                            attempts,
                            last_error_kind: err.kind,
                        };
                    }
                }
            }
        }
    }
}

/// RFC3339 timestamp for the audit entry (application already depends on `time`).
fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned())
}
