//! Part of the composition root split by concern — see lib.rs.
//! `charge-demo` composition (CXA-F469.r1): wire the REAL offline adapter and
//! retry use case, with injected zero sleep, then render the terminal outcome.

use std::sync::Arc;

use coxagent_application::mock_payment_harness::AttemptRecord;
use coxagent_application::payment_retry::RetryPolicy;
use coxagent_application::ports::outbound::{
    AuditPort, AuditRecord, GatewayErrorKind, PaymentGatewayPort,
};
use coxagent_application::use_cases::{run_payment_charge, ChargeOutcome};
use coxagent_infrastructure::{ChargeScenario, MemoryAuditSink, MockGatewayAdapter};

/// Stable idempotency key: every retry presents the same key (double-charge guard).
const DEMO_IDEMPOTENCY_KEY: &str = "idem_charge_demo";
/// Worst-case policy backoff, for human-facing attribution.
const BACKOFF_MS: [u128; 3] = [250, 500, 1000];

pub(crate) struct ChargeDemo {
    gateway: Arc<MockGatewayAdapter>,
    audit: Arc<MemoryAuditSink>,
}

impl ChargeDemo {
    /// Compose the offline demo boundary. No config, env, network or ports.
    pub(crate) fn compose(scenario: &str) -> Result<Self, String> {
        let scenario = ChargeScenario::parse(scenario)?;
        Ok(Self {
            gateway: Arc::new(MockGatewayAdapter::new(
                scenario,
                coxagent_application::state::now_rfc3339(),
            )),
            audit: Arc::new(MemoryAuditSink::default()),
        })
    }

    /// Run the production retry use case with an injected no-op sleeper.
    pub(crate) async fn run(
        &self,
        consumer: &str,
        amount_minor: i64,
        currency: &str,
    ) -> ChargeOutcome {
        let gateway: Arc<dyn PaymentGatewayPort> = self.gateway.clone();
        let audit: Arc<dyn AuditPort> = self.audit.clone();
        run_payment_charge(
            gateway,
            Some(audit),
            &RetryPolicy::default(),
            |_delay| Box::pin(async {}),
            consumer,
            amount_minor,
            currency,
            DEMO_IDEMPOTENCY_KEY,
        )
        .await
    }

    pub(crate) async fn audit_records(&self) -> Result<Vec<AuditRecord>, String> {
        self.audit.recent(50).await.map_err(|e| e.to_string())
    }

    pub(crate) fn attempt_log(&self) -> Result<Vec<AttemptRecord>, String> {
        self.gateway.harness().attempts()
    }
}

/// Terminal-outcome renderer. Failures always explain WHY, never a bare code.
#[must_use]
pub(crate) fn render_outcome(
    outcome: &ChargeOutcome,
    log: &[AttemptRecord],
    amount_minor: i64,
    currency: &str,
) -> String {
    match outcome {
        ChargeOutcome::Authorized {
            provider_txn_id,
            attempts,
            total_backoff,
        } => format!(
            "Authorized: provider_txn_id={provider_txn_id} attempts={attempts} \
             total_backoff_ms={} idempotency_key={DEMO_IDEMPOTENCY_KEY} \
             amount_minor={amount_minor} currency={currency}",
            total_backoff.as_millis()
        ),
        ChargeOutcome::Failed {
            code,
            attempts,
            last_error_kind,
        } => format!(
            "Failed: code={code} attempts={attempts} last_error_kind={last_error_kind:?} \
             total_backoff_ms={} idempotency_key={DEMO_IDEMPOTENCY_KEY} \
             amount_minor={amount_minor} currency={currency}\n{}",
            backoff_budget_ms(*last_error_kind, log),
            human_why(*last_error_kind, code, log, *attempts)
        ),
    }
}

/// Compose the human WHY line for a terminal failure.
fn human_why(kind: GatewayErrorKind, code: &str, log: &[AttemptRecord], attempts: usize) -> String {
    match kind {
        GatewayErrorKind::Permanent => format!(
            "WHY: card declined by issuer — hard refusal, no retry \
             (code={code}, attempts={attempts})"
        ),
        GatewayErrorKind::Transient => {
            let transient = log.iter().filter(|a| a.failure_code.is_some()).count();
            format!(
                "WHY: retry budget exhausted after {transient} transient failures \
                 (last code={code}, attempts={attempts}, backoff_ms={BACKOFF_MS:?})"
            )
        }
    }
}

/// Attribution for the failure path: the policy budget the run exhausted.
/// A permanent hard refusal never sleeps, so it must not inherit the retry
/// budget; only transient retries accrue the [250,500,1000] schedule.
fn backoff_budget_ms(kind: GatewayErrorKind, log: &[AttemptRecord]) -> u128 {
    if kind == GatewayErrorKind::Permanent {
        return 0;
    }
    let transients = log
        .iter()
        .filter(|a| a.failure_code.is_some())
        .count()
        .min(BACKOFF_MS.len());
    BACKOFF_MS[..transients].iter().sum()
}

/// CLI entry point for `charge-demo`: compose, run, render (with attempt log
/// evidence), and print any audit row written for a terminal failure.
pub(crate) async fn cmd_charge_demo(
    scenario: &str,
    consumer: &str,
    amount_minor: i64,
    currency: &str,
) -> Result<(), String> {
    let demo = ChargeDemo::compose(scenario)?;
    let outcome = demo.run(consumer, amount_minor, currency).await;
    let log = demo.attempt_log()?;
    println!("{}", render_outcome(&outcome, &log, amount_minor, currency));
    for record in demo.audit_records().await? {
        println!(
            "audit: at={} user={} status={} {}",
            record.at, record.user, record.status, record.action
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn retryable_demo_authorizes_on_second_attempt_with_same_key() {
        let demo = ChargeDemo::compose("retryable").expect("scenario");
        match demo.run("cus_demo_42", 1_999, "USD").await {
            ChargeOutcome::Authorized {
                provider_txn_id,
                attempts,
                total_backoff,
            } => {
                assert_eq!(provider_txn_id, "mock-txn-1");
                assert_eq!(attempts, 2);
                assert_eq!(total_backoff, Duration::from_millis(250));
            }
            other @ ChargeOutcome::Failed { .. } => {
                panic!("expected Authorized, got {other:?}")
            }
        }
        let log = demo.attempt_log().expect("log");
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].consumer_id, "cus_demo_42");
        assert_eq!(
            log[0].outcome,
            coxagent_application::mock_payment_harness::PaymentStatus::Declined
        );
        assert_eq!(
            log[1].outcome,
            coxagent_application::mock_payment_harness::PaymentStatus::Approved
        );
    }

    #[tokio::test]
    async fn permanent_demo_fails_once_and_writes_one_audit_row() {
        let demo = ChargeDemo::compose("permanent").expect("scenario");
        let outcome = demo.run("cus_demo_42", 1_999, "USD").await;
        assert!(matches!(
            outcome,
            ChargeOutcome::Failed {
                attempts: 1,
                last_error_kind: GatewayErrorKind::Permanent,
                ..
            }
        ));
        let audit = demo.audit_records().await.expect("audit readable");
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].user, "cus_demo_42");
        assert!(audit[0].action.contains("card_declined"));
        assert_eq!(audit[0].status, 502);
    }

    #[test]
    fn unknown_scenario_is_rejected_with_the_accepted_vocabulary() {
        let err = ChargeDemo::compose("flaky")
            .err()
            .expect("unknown scenario");
        assert!(err.contains("retryable"));
        assert!(err.contains("permanent"));
    }

    #[test]
    fn failure_render_names_the_exhausted_retry_budget() {
        let record = |code: &str| AttemptRecord {
            attempt_index: 0,
            consumer_id: "cus_demo_42".to_owned(),
            timestamp: "2026-01-01T00:00:00Z".to_owned(),
            outcome: coxagent_application::mock_payment_harness::PaymentStatus::Declined,
            rule: "retryable",
            failure_code: Some(code.to_owned()),
        };
        let log = vec![record("retryable_decline"), record("retryable_decline")];
        let out = render_outcome(
            &ChargeOutcome::Failed {
                code: "retryable_decline".to_owned(),
                attempts: 4,
                last_error_kind: GatewayErrorKind::Transient,
            },
            &log,
            1_999,
            "USD",
        );
        assert!(out.contains("retry budget exhausted after 2 transient failures"));
        assert!(out.contains("total_backoff_ms=750"));
        assert!(out.contains("idempotency_key=idem_charge_demo"));

        let hard = render_outcome(
            &ChargeOutcome::Failed {
                code: "card_declined".to_owned(),
                attempts: 1,
                last_error_kind: GatewayErrorKind::Permanent,
            },
            &[record("card_declined")],
            1_999,
            "USD",
        );
        assert!(hard.contains("total_backoff_ms=0"));
        assert!(!hard.contains("retry budget exhausted"));
    }
}
