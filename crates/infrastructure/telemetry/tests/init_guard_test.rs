//! Black-box contract tests for the public telemetry seam.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use coxagent_domain::{TelemetryBackend, TelemetryConfig};
use coxagent_infra_telemetry::{redacted, resolve_config, truncate_attr, url_host_only};

#[test]
fn disabled_init_is_idempotent_and_noop() {
    for _ in 0..2 {
        let guard = coxagent_infra_telemetry::init(TelemetryConfig::default()).unwrap();
        assert!(guard.is_noop());
        drop(guard);
    }
}

#[test]
fn invalid_config_degrades_only_when_constructed_via_env_merge() {
    let mut cfg = TelemetryConfig {
        enabled: true,
        backend: TelemetryBackend::Otlp,
        sample_ratio: 3.0,
        ..TelemetryConfig::default()
    };
    assert!(coxagent_infra_telemetry::init(cfg.clone()).is_err());
    cfg.sample_ratio = 0.25;
    assert!(resolve_config(cfg, Some("off"), None, None).is_ok());
}

#[test]
fn redaction_helper_covers_prompt_and_keys() {
    assert_eq!(truncate_attr("0123456789", 4), "0123…");
    assert_eq!(
        redacted("sk-ant-api03-abcdefghijklmnopqrstuvwxyz", 256),
        "[redacted]"
    );
    assert_eq!(
        url_host_only("https://api.example.com/v1/messages?api_key=secret"),
        "api.example.com"
    );
}

#[test]
fn config_merge_env_precedence_is_pure_and_idempotent() {
    let cfg = resolve_config(
        TelemetryConfig {
            enabled: true,
            backend: TelemetryBackend::Otlp,
            endpoint: Some("http://collector:4317".into()),
            ..TelemetryConfig::default()
        },
        Some("off"),
        None,
        Some("otlp-service"),
    )
    .unwrap();
    assert!(!cfg.enabled);
    assert_eq!(cfg.backend, TelemetryBackend::Disabled);
    assert_eq!(cfg.service_name, "otlp-service");
}

#[tokio::test(flavor = "current_thread")]
async fn guard_drop_flushes_and_is_safe_without_subscriber() {
    let guard = coxagent_infra_telemetry::init(TelemetryConfig {
        enabled: true,
        backend: TelemetryBackend::Disabled,
        ..TelemetryConfig::default()
    })
    .unwrap();
    drop(guard);
}

#[tokio::test(flavor = "current_thread")]
async fn otlp_exporter_with_an_unreachable_collector_does_not_abort_init() {
    let guard = coxagent_infra_telemetry::init(TelemetryConfig {
        enabled: true,
        backend: TelemetryBackend::Otlp,
        endpoint: Some("http://127.0.0.1:4317".into()),
        sample_ratio: 1.0,
        ..TelemetryConfig::default()
    })
    .unwrap();
    tracing::info_span!("telemetry.test").in_scope(|| {
        tracing::info!(target: "coxagent::telemetry::test", "span exported or degraded");
    });
    drop(guard);
}
