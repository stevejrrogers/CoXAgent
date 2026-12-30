//! Unit tests for the pure retry policy (CXA-F469) — loaded via
//! `#[cfg(test)] mod payment_retry_tests;` in lib.rs. Deterministic: no clock,
//! no sleep, no port.

use super::payment_retry::{backoff_after, decide, RetryDecision, RetryPolicy};
use crate::ports::outbound::{GatewayError, GatewayErrorKind};

fn transient(code: &str) -> GatewayError {
    GatewayError::new(
        GatewayErrorKind::Transient,
        code,
        Some("sandbox hiccup".into()),
    )
}

fn permanent(code: &str) -> GatewayError {
    GatewayError::new(
        GatewayErrorKind::Permanent,
        code,
        Some("card declined by issuer".into()),
    )
}

/// AC1: a transient failure inside the budget says RETRY.
#[test]
fn transient_failure_within_budget_retries() {
    let p = RetryPolicy::default();
    assert_eq!(
        decide(&p, 0, &transient("timeout")),
        RetryDecision::RetryAfter(std::time::Duration::from_millis(250))
    );
}

/// Backoff doubles per attempt and caps at max_backoff_ms.
#[test]
fn backoff_doubles_then_caps() {
    let p = RetryPolicy::default(); // base 250, cap 4000
    assert_eq!(backoff_after(&p, 0), 250);
    assert_eq!(backoff_after(&p, 1), 500);
    assert_eq!(backoff_after(&p, 2), 1_000);
    assert_eq!(backoff_after(&p, 3), 2_000);
    assert_eq!(backoff_after(&p, 4), 4_000, "cap reached");
    assert_eq!(backoff_after(&p, 5), 4_000, "stays capped");
}

/// Overflow safety: huge index saturates instead of panicking/wrapping.
#[test]
fn backoff_saturates_without_overflow() {
    let p = RetryPolicy::default();
    assert_eq!(backoff_after(&p, 200), 4_000);
}

/// AC5: a permanent decline exhausts IMMEDIATELY with zero retries burned.
#[test]
fn permanent_failure_exhausts_immediately() {
    let p = RetryPolicy::default();
    assert_eq!(
        decide(&p, 0, &permanent("card_declined")),
        RetryDecision::Exhausted
    );
    // Even at attempt 0 a 402-style hard refusal does not schedule a retry.
    let e = GatewayError::new(GatewayErrorKind::Permanent, "insufficient_funds", None);
    assert_eq!(decide(&p, 0, &e), RetryDecision::Exhausted);
}

/// Exhaustion lands EXACTLY after the configured retry count: failures
/// 1..=max still allow one more try, beyond that it is done.
#[test]
fn exhausted_after_exactly_max_transient_retries() {
    let p = RetryPolicy {
        max_transient_retries: 3,
        ..RetryPolicy::default()
    };
    // transient_failures counts the failure just seen: value n means n-th.
    for n in 1..=3_usize {
        assert!(
            matches!(
                decide(&p, n - 1, &transient("5xx")),
                RetryDecision::RetryAfter(_)
            ),
            "retry allowed while fewer than {n} retries spent"
        );
    }
    assert_eq!(
        decide(&p, 3, &transient("timeout")),
        RetryDecision::Exhausted,
        "after 3 spent retries there is no fourth"
    );
}

/// A stricter policy (max 1 retry) escalates after ONE retry — mirrors the
/// escalation shape locked by cycle_tests' rollback-failure regression.
#[test]
fn single_retry_policy_stops_after_one_retry_and_escalates() {
    let p = RetryPolicy {
        max_transient_retries: 1,
        base_backoff_ms: 100,
        max_backoff_ms: 800,
    };
    assert!(matches!(
        decide(&p, 0, &transient("503")),
        RetryDecision::RetryAfter(_)
    ));
    assert_eq!(decide(&p, 1, &transient("503")), RetryDecision::Exhausted);
}
