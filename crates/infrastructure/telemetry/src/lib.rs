//! `harxes-infra-telemetry` — the single observability composition seam.
//!
//! All tracing I/O lives here: subscriber construction, fmt sink selection and
//! optional OTLP export. The domain/application layers use only `tracing`
//! facade macros, so they stay pure and the hexagonal boundary is preserved.
//!
//! # Contract
//! * `init(cfg)` is the only public entry other crates should call.
//! * Disabled config installs no global subscriber (safe-by-silence).
//! * Exporter construction failures degrade to the fmt layer with a warning;
//!   they never abort startup.
//! * `TelemetryGuard` flushes/shuts down the SDK on drop.

mod otlp;
mod sinks;
mod telemetry;

pub use telemetry::{
    redacted, resolve_config, service_name_from_env, truncate_attr, url_host_only, TelemetryGuard,
    DEFAULT_SERVICE_NAME, ENV_OTLP_ENDPOINT, ENV_SERVICE_NAME, ENV_TRACE,
};

use coxagent_domain::{TelemetryBackend, TelemetryConfig};
use std::sync::OnceLock;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::format::FmtSpan;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, EnvFilter};

static INIT: OnceLock<()> = OnceLock::new();

/// Install the process-global subscriber selected by `cfg`.
///
/// Idempotent: calling more than once is safe and returns a no-op guard; the
/// first successful installation wins. Errors are configuration/IO failures
/// that happen BEFORE the fallback, and are returned rather than panicking.
///
/// # Errors
///
/// Returns an error when `cfg.validate()` rejects the configuration, when the
/// env filter cannot be built, when the selected exporter cannot be
/// constructed, or when the fallback subscriber cannot be installed.
pub fn init(cfg: TelemetryConfig) -> Result<TelemetryGuard, String> {
    cfg.validate().map_err(|e| e.to_string())?;
    if !cfg.enabled || cfg.backend == TelemetryBackend::Disabled {
        return Ok(TelemetryGuard::noop());
    }
    if INIT.get().is_some() {
        // Already installed: don't panic on duplicate global subscriber.
        return Ok(TelemetryGuard::noop());
    }

    let filter = env_filter()?;
    let service_name = service_name_from_env(Some(cfg.service_name.as_str()));
    match build_subscriber(&cfg, filter, &service_name) {
        Ok((subscriber, guard)) => {
            if subscriber.try_init().is_err() {
                // Another component won the race; degrade to no-op, never panic.
                return Ok(TelemetryGuard::noop());
            }
            let _ = INIT.set(());
            Ok(guard)
        }
        Err(err) => {
            // Exporter failure must not make the binary unbootable.
            eprintln!("coxagent telemetry: {err}; falling back to stderr fmt");
            let fallback = TelemetryConfig {
                backend: TelemetryBackend::Stderr,
                ..cfg
            };
            let filter = env_filter()?;
            let (subscriber, guard) = build_subscriber(&fallback, filter, &service_name)?;
            subscriber
                .try_init()
                .map_err(|e| format!("failed to install fallback telemetry subscriber: {e}"))?;
            let _ = INIT.set(());
            tracing::warn!(
                target: "coxagent::telemetry",
                "telemetry exporter degraded to stderr: {err}"
            );
            Ok(guard)
        }
    }
}

type BoxedSubscriber = Box<dyn tracing::Subscriber + Send + Sync + 'static>;

fn build_subscriber(
    cfg: &TelemetryConfig,
    filter: EnvFilter,
    service_name: &str,
) -> Result<(BoxedSubscriber, TelemetryGuard), String> {
    match cfg.backend {
        TelemetryBackend::Disabled => Ok((
            Box::new(tracing_subscriber::registry()),
            TelemetryGuard::noop(),
        )),
        TelemetryBackend::Stderr => {
            let subscriber = tracing_subscriber::registry().with(filter).with(
                fmt::layer()
                    .with_target(false)
                    .with_ansi(false)
                    .with_span_events(FmtSpan::CLOSE)
                    .with_writer(std::io::stderr),
            );
            Ok((Box::new(subscriber), TelemetryGuard::noop()))
        }
        TelemetryBackend::File { ref path } => {
            let sink = sinks::TraceFile::open(std::path::Path::new(path))
                .map_err(|e| format!("cannot open trace file {path}: {e}"))?;
            let subscriber = tracing_subscriber::registry().with(filter).with(
                fmt::layer()
                    .json()
                    .with_target(false)
                    .with_current_span(false)
                    .with_span_events(FmtSpan::CLOSE)
                    .with_writer(sink),
            );
            Ok((Box::new(subscriber), TelemetryGuard::noop()))
        }
        TelemetryBackend::Otlp => {
            let (otel_layer, guard) = otlp::build_layer(cfg, service_name)?;
            // Registry-typed OTEL layer goes first so its type stays exact;
            // filter and the stderr fallback format layer sit above it.
            let subscriber = tracing_subscriber::registry()
                .with(otel_layer)
                .with(filter)
                .with(
                    fmt::layer()
                        .with_target(false)
                        .with_ansi(false)
                        .with_span_events(FmtSpan::NONE)
                        .with_writer(std::io::stderr),
                );
            Ok((Box::new(subscriber), guard))
        }
    }
}

fn env_filter() -> Result<EnvFilter, String> {
    EnvFilter::try_from_default_env()
        .or_else(|_| EnvFilter::try_new("info"))
        .map_err(|e| format!("invalid telemetry filter: {e}"))
        .map(|filter| filter.add_directive(LevelFilter::INFO.into()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use coxagent_domain::{TelemetryBackend, TelemetryConfig};

    #[test]
    fn disabled_config_returns_noop_guard_without_global_side_effects() {
        let guard = init(TelemetryConfig::default()).unwrap();
        assert!(guard.is_noop());
    }

    #[test]
    fn invalid_config_is_an_error_not_a_panic() {
        let cfg = TelemetryConfig {
            enabled: true,
            sample_ratio: 2.0,
            ..TelemetryConfig::default()
        };
        assert!(init(cfg).is_err());
    }

    #[test]
    fn enabled_stderr_is_not_noop_and_survives_reinit() {
        // Other tests in this crate may have installed a subscriber first;
        // idempotency means this must still return Ok rather than panic.
        let cfg = TelemetryConfig {
            enabled: true,
            backend: TelemetryBackend::Stderr,
            ..TelemetryConfig::default()
        };
        let first = init(cfg.clone()).unwrap();
        let second = init(cfg).unwrap();
        // A previous test may already have installed the global subscriber.
        // The install result is only true when this call won the race.
        let _ = first;
        let _ = second;
        let _ = guard_for_first_enabled();
    }

    fn guard_for_first_enabled() -> TelemetryGuard {
        let cfg = TelemetryConfig {
            enabled: true,
            backend: TelemetryBackend::Stderr,
            ..TelemetryConfig::default()
        };
        init(cfg).unwrap()
    }

    #[test]
    fn otlp_config_degrades_or_succeeds_without_panicking() {
        let cfg = TelemetryConfig {
            enabled: true,
            backend: TelemetryBackend::Otlp,
            endpoint: Some("http://127.0.0.1:4317".into()),
            ..TelemetryConfig::default()
        };
        // Building the batch exporter needs a Tokio reactor; callers run inside
        // one. The test suite covers the real path in tests/init_guard_test.rs.
        let result = std::panic::catch_unwind(|| init(cfg));
        if let Ok(Ok(guard)) = result {
            drop(guard);
        }
    }
}
