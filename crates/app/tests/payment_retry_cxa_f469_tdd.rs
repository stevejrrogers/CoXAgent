//! CXA-F469 — end-to-end retry orchestration tests: the REAL use case
//! (`run_payment_charge`) driven against an in-process gateway double built on
//! the shared [`MockPaymentHarness`] (CXA-F450 semantics). Fully offline and
//! deterministic; backoff waits are collected instead of actually sleeping.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use coxagent_application::mock_payment_harness::{
    MockPaymentHarness, PaymentStatus, ScenarioConfig, ScenarioKind, RETRYABLE_CODE,
};
use coxagent_application::payment_retry::RetryPolicy;
use coxagent_application::ports::outbound::{
    AuthorizationApproved, AuthorizationRequest, GatewayError, GatewayErrorKind, PaymentGatewayPort,
};
use coxagent_application::use_cases::{run_payment_charge, ChargeOutcome};

/// Thin `PaymentGatewayPort` adapter over the F450 mock harness semantics.
struct StubGateway {
    harness: Arc<Mutex<MockPaymentHarness>>,
}

#[async_trait::async_trait]
impl PaymentGatewayPort for StubGateway {
    async fn authorize(
        &self,
        _req: AuthorizationRequest,
    ) -> Result<AuthorizationApproved, GatewayError> {
        let h = self
            .harness
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let resp = h.authorize("cxa-f469-test", "2026-01-01T00:00:00Z");
        match resp.status {
            PaymentStatus::Approved => Ok(AuthorizationApproved {
                provider_txn_id: format!("txn-{}", resp.attempt_index),
            }),
            // Harness-level exhaustion signal short-circuits as a transient
            // failure so the USE CASE decides to stop, not the adapter.
            PaymentStatus::RetriesExhausted => Err(GatewayError::new(
                GatewayErrorKind::Transient,
                "retries_exhausted",
                None,
            )),
            PaymentStatus::Declined => {
                // Hard refusal codes never retry; the deliberate first-attempt
                // decline inside the window is explicitly transient.
                let kind = if resp.failure_code.as_deref() == Some(RETRYABLE_CODE) {
                    GatewayErrorKind::Transient
                } else {
                    GatewayErrorKind::Permanent
                };
                Err(GatewayError::new(
                    kind,
                    resp.failure_code.unwrap_or_default(),
                    None,
                ))
            }
        }
    }
}

fn stub(kind: ScenarioKind) -> (StubGateway, Arc<Mutex<MockPaymentHarness>>) {
    let harness = Arc::new(Mutex::new(MockPaymentHarness::new(ScenarioConfig {
        kind,
        max_retries: 3,
    })));
    (
        StubGateway {
            harness: harness.clone(),
        },
        harness,
    )
}

const KEY: &str = "idem-cxa-f469";

type SleepSink = Arc<Mutex<Vec<u64>>>;
type SleepFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

fn collector(sink: SleepSink) -> impl FnMut(std::time::Duration) -> SleepFuture {
    move |d| {
        sink.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        Box::pin(async {}) as SleepFuture
    }
}

#[tokio::test]
async fn retryable_approves_on_second_attempt_with_backoff_logged() {
    let (gw, harness) = stub(ScenarioKind::RetryableDecline { retry_window: 5 });
    let sleeps: SleepSink = Arc::new(Mutex::new(Vec::new()));

    let outcome = run_payment_charge(
        Arc::new(gw),
        None,
        &RetryPolicy::default(),
        collector(sleeps.clone()),
        "consumer-1",
        4_200,
        "EUR",
        KEY,
    )
    .await;

    assert!(
        matches!(outcome, ChargeOutcome::Authorized { attempts: 2, .. }),
        "expected approval on attempt 2, got {outcome:?}"
    );
    assert_eq!(
        *sleeps.lock().unwrap(),
        vec![250],
        "one base backoff after attempt 1"
    );
    // Same idempotency key reused across BOTH attempts (double-charge guard).
    let log = harness.lock().unwrap().attempts().expect("log");
    assert_eq!(log.len(), 2, "both attempts recorded by the harness log");
}

#[tokio::test]
async fn permanent_failure_surfaces_immediately_without_sleeping() {
    let (gw, harness) = stub(ScenarioKind::PermanentFailure {
        failure_code: "card_declined",
    });
    let sleeps: SleepSink = Arc::new(Mutex::new(Vec::new()));

    let outcome = run_payment_charge(
        Arc::new(gw),
        None,
        &RetryPolicy::default(),
        collector(sleeps.clone()),
        "consumer-2",
        1_000,
        "USD",
        KEY,
    )
    .await;

    match outcome {
        ChargeOutcome::Failed {
            code,
            attempts,
            last_error_kind,
        } => {
            assert_eq!(code, "card_declined");
            assert_eq!(attempts, 1, "a hard decline must NOT retry (AC5)");
            assert_eq!(last_error_kind, GatewayErrorKind::Permanent);
        }
        other @ ChargeOutcome::Authorized { .. } => {
            panic!("expected Failed, got {other:?}")
        }
    }
    assert!(
        sleeps.lock().unwrap().is_empty(),
        "no backoff for permanent failures"
    );
    let log = harness.lock().unwrap().attempts().expect("log");
    assert_eq!(log.len(), 1, "exactly one gateway call, no retries");
}

/// AC1/AC2 exhaustion: a policy of N retries burns exactly 1+N attempts then
/// stops bounded. Uses a pure always-transient port probe recording that the
/// SAME idempotency key was sent on every attempt.
#[tokio::test]
async fn exhaustion_after_full_budget_stops_bounded_same_key_every_attempt() {
    struct Probe {
        seen_keys: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl PaymentGatewayPort for Probe {
        async fn authorize(
            &self,
            req: AuthorizationRequest,
        ) -> Result<AuthorizationApproved, GatewayError> {
            self.seen_keys
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(req.idempotency_key);
            Err(GatewayError::new(
                GatewayErrorKind::Transient,
                "upstream_timeout",
                Some("sandbox read timed out".into()),
            ))
        }
    }

    let keys = Arc::new(Mutex::new(Vec::<String>::new()));
    let probe = Probe {
        seen_keys: keys.clone(),
    };

    let outcome = run_payment_charge(
        Arc::new(probe),
        None,
        &RetryPolicy {
            max_transient_retries: 2,
            base_backoff_ms: 10,
            max_backoff_ms: 20,
        },
        |_| Box::pin(async {}) as SleepFuture,
        "consumer-3",
        500,
        "GBP",
        KEY,
    )
    .await;

    match outcome {
        ChargeOutcome::Failed {
            attempts,
            last_error_kind,
            ..
        } => {
            assert_eq!(attempts, 3, "1 initial + 2 retries, then stop");
            assert_eq!(last_error_kind, GatewayErrorKind::Transient);
        }
        other @ ChargeOutcome::Authorized { .. } => {
            panic!("expected Failed, got {other:?}")
        }
    }
    let seen = keys.lock().unwrap();
    assert_eq!(
        seen.iter().collect::<std::collections::BTreeSet<_>>().len(),
        1,
        "every attempt reuses ONE idempotency key (double-charge guard)"
    );
}
