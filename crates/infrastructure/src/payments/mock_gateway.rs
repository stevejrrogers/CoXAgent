//! `MockGatewayAdapter` — the offline payment-gateway boundary (CXA-F469.r1).
//!
//! Wraps the existing CXA-F450 [`MockPaymentHarness`] and classifies its
//! scenario outputs into [`GatewayErrorKind`] AT THE ADAPTER, exactly as
//! [`PaymentGatewayPort`] requires. The application use case stays pure: it
//! never sees harness types and never classifies provider dialects itself.
//!
//! Zero network, zero secrets, zero wall-clock dependence: the same scenario
//! and consumer ref always produce the same classifications, so the charge
//! demo is reproducible offline.

use std::sync::Arc;

use async_trait::async_trait;
use coxagent_application::mock_payment_harness::{
    MockPaymentHarness, PaymentStatus, ScenarioConfig, ScenarioKind, RETRYABLE_CODE,
};
use coxagent_application::ports::outbound::{
    AuthorizationApproved, AuthorizationRequest, GatewayError, GatewayErrorKind, PaymentGatewayPort,
};

/// The two demo-visible outcome shapes. `Retryable` exercises the bounded
/// backoff path; `Permanent` exercises the hard-refusal path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeScenario {
    /// Decline the first attempt transiently, then approve inside the window.
    Retryable,
    /// Refuse every attempt with a stable hard-decline code.
    Permanent,
}

impl ChargeScenario {
    /// Parse the CLI `--scenario` value. Unknown values are a user-input error
    /// at the boundary rather than a silently wrong demo.
    ///
    /// # Errors
    /// Returns the accepted vocabulary when `value` is neither scenario.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "retryable" => Ok(Self::Retryable),
            "permanent" => Ok(Self::Permanent),
            other => Err(format!(
                "unknown scenario {other:?} (expected `retryable` or `permanent`)"
            )),
        }
    }

    /// Harness configuration backing this scenario. Retry/window limits line up
    /// with `RetryPolicy::default()` (1 initial + 3 retries): the retryable demo
    /// approves on attempt 2, the permanent one stops on attempt 1.
    #[must_use]
    pub fn harness(self) -> MockPaymentHarness {
        match self {
            Self::Retryable => MockPaymentHarness::new(ScenarioConfig {
                kind: ScenarioKind::RetryableDecline { retry_window: 3 },
                max_retries: 3,
            }),
            Self::Permanent => MockPaymentHarness::new(ScenarioConfig {
                kind: ScenarioKind::PermanentFailure {
                    failure_code: "card_declined",
                },
                max_retries: 3,
            }),
        }
    }
}

/// Offline [`PaymentGatewayPort`] adapter over the in-process mock harness.
///
/// Holds the harness behind an `Arc` so the caller can read the attempt log
/// after the use case finishes (the adapter is handed to the use case as
/// `Arc<dyn PaymentGatewayPort>`). `timestamp` is caller-supplied, preserving
/// the harness's zero-IO contract.
pub struct MockGatewayAdapter {
    harness: Arc<MockPaymentHarness>,
    timestamp: String,
}

impl MockGatewayAdapter {
    /// Build an adapter for `scenario`.
    #[must_use]
    pub fn new(scenario: ChargeScenario, timestamp: impl Into<String>) -> Self {
        Self {
            harness: Arc::new(scenario.harness()),
            timestamp: timestamp.into(),
        }
    }

    /// Build from an existing harness (tests / reuse of a scripted session).
    #[must_use]
    pub fn from_harness(harness: Arc<MockPaymentHarness>, timestamp: impl Into<String>) -> Self {
        Self {
            harness,
            timestamp: timestamp.into(),
        }
    }

    /// The underlying harness, for deterministic attempt-log assertions.
    #[must_use]
    pub fn harness(&self) -> Arc<MockPaymentHarness> {
        Arc::clone(&self.harness)
    }
}

#[async_trait]
impl PaymentGatewayPort for MockGatewayAdapter {
    async fn authorize(
        &self,
        req: AuthorizationRequest,
    ) -> Result<AuthorizationApproved, GatewayError> {
        let resp = self.harness.authorize(&req.consumer_ref, &self.timestamp);
        match resp.status {
            PaymentStatus::Approved => Ok(AuthorizationApproved {
                provider_txn_id: format!("mock-txn-{}", resp.attempt_index),
            }),
            // Harness-level exhaustion is a transient boundary signal; the USE
            // CASE owns the stop/retry budget decision, not the adapter.
            PaymentStatus::RetriesExhausted => Err(GatewayError::new(
                GatewayErrorKind::Transient,
                "retries_exhausted",
                Some("mock gateway retry window exhausted".to_owned()),
            )),
            PaymentStatus::Declined => {
                let code = resp.failure_code.clone().unwrap_or_default();
                let (kind, message) = classify_decline(&code);
                Err(GatewayError::new(kind, code, Some(message)))
            }
        }
    }
}

/// Adapter-side classification of the mock's decline dialects. This is the
/// single place provider semantics become [`GatewayErrorKind`]; the application
/// policy only ever sees the classified kind.
fn classify_decline(code: &str) -> (GatewayErrorKind, String) {
    match code {
        // Deliberate first decline of the retryable scenario: a retry may fix
        // it inside the window. Service/timeout-shaped codes are transient.
        RETRYABLE_CODE | "upstream_timeout" | "retries_exhausted" | "temporary_error" => (
            GatewayErrorKind::Transient,
            "issuer temporarily unavailable — retry permitted".to_owned(),
        ),
        // Stable, non-retryable refusals. Unknown codes are treated as
        // permanent: an unclassified decline must not silently burn the retry
        // budget (anti-hang / no double-charge posture).
        "window_closed" | "card_declined" => (
            GatewayErrorKind::Permanent,
            "card declined by issuer — hard refusal, no retry".to_owned(),
        ),
        other => (
            GatewayErrorKind::Permanent,
            format!("payment refused ({other}) — hard refusal, no retry"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(key: &str) -> AuthorizationRequest {
        AuthorizationRequest {
            idempotency_key: key.to_owned(),
            amount_minor: 1_999,
            currency: "USD".to_owned(),
            consumer_ref: "cus_demo_42".to_owned(),
        }
    }

    #[test]
    fn scenario_parse_rejects_unknown_values_instead_of_guessing() {
        assert_eq!(
            ChargeScenario::parse("retryable"),
            Ok(ChargeScenario::Retryable)
        );
        assert_eq!(
            ChargeScenario::parse("permanent"),
            Ok(ChargeScenario::Permanent)
        );
        assert!(ChargeScenario::parse("flaky").is_err());
    }

    #[tokio::test]
    async fn retryable_declines_transiently_then_approves_with_stable_txn_id() {
        let adapter = MockGatewayAdapter::new(ChargeScenario::Retryable, "2026-01-01T00:00:00Z");
        let harness = adapter.harness();

        let first = adapter
            .authorize(req("idem-1"))
            .await
            .expect_err("first declines");
        assert_eq!(first.kind, GatewayErrorKind::Transient);
        assert_eq!(first.code, RETRYABLE_CODE);

        let second = adapter
            .authorize(req("idem-1"))
            .await
            .expect("retry approves");
        assert_eq!(second.provider_txn_id, "mock-txn-1");
        assert_eq!(harness.attempts().expect("log").len(), 2);
    }

    #[tokio::test]
    async fn permanent_decline_is_classified_permanent_with_provider_message() {
        let adapter = MockGatewayAdapter::new(ChargeScenario::Permanent, "2026-01-01T00:00:00Z");
        let err = adapter
            .authorize(req("idem-2"))
            .await
            .expect_err("declines");
        assert_eq!(err.kind, GatewayErrorKind::Permanent);
        assert_eq!(err.code, "card_declined");
        assert!(
            err.provider_message
                .as_deref()
                .is_some_and(|m| m.contains("hard refusal")),
            "provider message must explain WHY, got {:?}",
            err.provider_message
        );
    }

    #[test]
    fn unknown_decline_codes_default_to_permanent_never_silent_retry() {
        let (kind, _) = classify_decline("some_new_dialect");
        assert_eq!(kind, GatewayErrorKind::Permanent);
    }
}
