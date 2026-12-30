//! Pure exponential-backoff retry policy for gateway authorization calls
//! (CXA-F469). ZERO IO — no sleeping, no clock, no port calls: [`decide`]
//! consumes an attempt index + a classified [`GatewayError`] and RETURNS the
//! decision; time elapses outside (the use case awaits an injected sleep).
//
//! Invariants locked here:
//! - [`GatewayErrorKind::Permanent`] never retries (decline surfaces at once).
//! - [`GatewayErrorKind::Transient`] retries until `max_transient_retries`
//!   transient failures are consumed, then reports exhaustion.
//! - Backoff doubles per attempt, saturating at `max_backoff_ms` (no overflow).

use std::time::Duration;

use crate::ports::outbound::{GatewayError, GatewayErrorKind};

/// Retry knobs. Defaults match CXA-F469's bounded-failure budget: 1 initial +
/// 3 retries with ~7 s of worst-case backoff ceiling in total.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Number of RETRIES after the initial attempt (= 3 per AC1).
    pub max_transient_retries: usize,
    /// First backoff delay; every subsequent one doubles from here.
    pub base_backoff_ms: u64,
    /// Ceiling any single computed backoff may reach.
    pub max_backoff_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_transient_retries: 3,
            base_backoff_ms: 250,
            max_backoff_ms: 4_000,
        }
    }
}

/// What to do after a failed attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryDecision {
    /// Wait the given delay, then attempt again with the SAME idempotency key.
    RetryAfter(Duration),
    /// Budget spent or failure is permanent — surface the decline/timeout now.
    Exhausted,
}

/// Total retry function: PURE over `(policy, attempts_used_so_far, error)`.
///
/// `transient_failures` counts TRANSIENT failures already seen INCLUDING this
/// one being decided on (0 = this would be the first retry).
#[must_use]
pub fn decide(
    policy: &RetryPolicy,
    transient_failures: usize,
    error: &GatewayError,
) -> RetryDecision {
    if error.kind == GatewayErrorKind::Permanent {
        // AC5: hard declines never burn the retry budget — fail immediately.
        return RetryDecision::Exhausted;
    }
    if transient_failures >= policy.max_transient_retries {
        return RetryDecision::Exhausted;
    }
    RetryDecision::RetryAfter(Duration::from_millis(backoff_after(
        policy,
        transient_failures,
    )))
}

/// Exponential backoff for the Nth transient failure (0-based), capped.
/// Overflow-safe by construction (`saturating_mul`, fold within u64 range).
#[must_use]
pub fn backoff_after(policy: &RetryPolicy, transient_failure_index: usize) -> u64 {
    let mut ms = policy.base_backoff_ms;
    for _ in 0..transient_failure_index {
        ms = ms.saturating_mul(2);
    }
    ms.min(policy.max_backoff_ms)
}
