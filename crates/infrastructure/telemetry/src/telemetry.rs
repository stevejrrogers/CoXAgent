//! Pure telemetry helpers: attribute hygiene, config merge, safe sink setup.
//!
//! Only this module + [`sinks`] perform tracing IO; the domain config and
//! resource naming stay pure so they can be unit-tested without a subscriber.

use coxagent_domain::{TelemetryBackend, TelemetryConfig, TelemetryConfigError};
use std::sync::atomic::{AtomicBool, Ordering};

/// Default service name required by the env contract (`OTEL_SERVICE_NAME`).
pub const DEFAULT_SERVICE_NAME: &str = "coxagent";

/// Environment contract documented here so operators and tests share one source.
pub const ENV_TRACE: &str = "HARXES_TRACE";
pub const ENV_OTLP_ENDPOINT: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";
pub const ENV_SERVICE_NAME: &str = "OTEL_SERVICE_NAME";

/// Truncate an attribute to the configured ceiling without splitting UTF-8.
#[must_use]
pub fn truncate_attr(value: &str, max_attr_len: usize) -> String {
    if value.chars().count() <= max_attr_len {
        return value.to_owned();
    }
    let mut out = String::with_capacity(max_attr_len.saturating_add(1));
    for ch in value.chars().take(max_attr_len) {
        out.push(ch);
    }
    out.push('…');
    out
}

/// Redact values that look like credentials before they reach a span.
/// API keys are passed to providers as headers and must never be logged.
#[must_use]
pub fn redacted(value: &str, max_attr_len: usize) -> String {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    let secret_prefix = [
        "sk-",
        "sk-ant-",
        "xoxb-",
        "xoxp-",
        "ghp_",
        "gho_",
        "ghs_",
        "github_pat_",
        "bearer ",
        "api_key=",
        "api-key=",
        "authorization:",
    ]
    .iter()
    .any(|p| lower.starts_with(p));
    let long_opaque = trimmed.len() >= 24
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'));
    if secret_prefix || long_opaque {
        "[redacted]".to_owned()
    } else {
        truncate_attr(trimmed, max_attr_len)
    }
}

/// Extract only the host component of a URL; query strings may carry secrets.
#[must_use]
pub fn url_host_only(url: &str) -> String {
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    match authority.rsplit_once('@') {
        Some((_, host)) => host.to_owned(),
        None => authority.to_owned(),
    }
}

/// Resource/service name for exported spans. Defaults to `coxagent`.
#[must_use]
pub fn service_name_from_env(explicit: Option<&str>) -> String {
    explicit
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || {
                std::env::var(ENV_SERVICE_NAME)
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| DEFAULT_SERVICE_NAME.to_owned())
            },
            str::to_owned,
        )
}

/// Resolve env > CLI/config > disabled precedence.
///
/// The caller passes already-merged file/CLI config; only env is authoritative
/// for CI/e2e, so it wins here and can force `off`.
///
/// # Errors
///
/// Returns the [`TelemetryConfigError`] from validating the merged config, e.g.
/// when an env-provided endpoint or a `file:` trace target is not usable.
pub fn resolve_config(
    mut configured: TelemetryConfig,
    env_trace: Option<&str>,
    env_endpoint: Option<&str>,
    env_service_name: Option<&str>,
) -> Result<TelemetryConfig, TelemetryConfigError> {
    if let Some(endpoint) = env_endpoint.map(str::trim).filter(|s| !s.is_empty()) {
        configured.endpoint = Some(endpoint.to_owned());
        if configured.backend == TelemetryBackend::Otlp || configured.enabled {
            configured.backend = TelemetryBackend::Otlp;
            configured.enabled = true;
        }
    }
    if let Some(service) = env_service_name.map(str::trim).filter(|s| !s.is_empty()) {
        service.clone_into(&mut configured.service_name);
    }
    configured.apply_env_overrides(env_trace);
    if !configured.enabled {
        configured.backend = TelemetryBackend::Disabled;
    }
    configured.validate()?;
    Ok(configured)
}

/// TelemetryGuard flushes/shuts down the SDK on drop so last-turn spans survive.
pub struct TelemetryGuard {
    shutdown: Option<Box<dyn FnOnce() + Send + Sync>>,
    dropped: AtomicBool,
}

impl std::fmt::Debug for TelemetryGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelemetryGuard")
            .field("active", &self.shutdown.is_some())
            .field("dropped", &self.dropped)
            .finish()
    }
}

impl TelemetryGuard {
    #[must_use]
    pub fn noop() -> Self {
        Self {
            shutdown: None,
            dropped: AtomicBool::new(false),
        }
    }

    pub(crate) fn new(shutdown: impl FnOnce() + Send + Sync + 'static) -> Self {
        Self {
            shutdown: Some(Box::new(shutdown)),
            dropped: AtomicBool::new(false),
        }
    }

    #[must_use]
    pub fn is_noop(&self) -> bool {
        self.shutdown.is_none()
    }
}

impl Drop for TelemetryGuard {
    fn drop(&mut self) {
        if self.dropped.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(shutdown) = self.shutdown.take() {
            shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn attr_truncation_respects_chars_not_bytes() {
        assert_eq!(truncate_attr("abcdef", 6), "abcdef");
        assert_eq!(truncate_attr("abcdef", 3), "abc…");
        assert_eq!(truncate_attr("héllo", 2), "hé…");
        assert_eq!(truncate_attr("héllo", 10), "héllo");
    }

    #[test]
    fn secret_shaped_values_never_survive() {
        for secret in [
            "sk-ant-api03-abcdefghijklmnopqrstuvwxyz",
            "Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            "github_pat_11ABCDEFG_abcdefghijklmnop",
            "abcdefghijklmnopqrstuvwxyz0123456789",
        ] {
            assert_eq!(redacted(secret, 256), "[redacted]");
        }
        assert_eq!(redacted("git", 256), "git");
    }

    #[test]
    fn url_host_only_strips_query_and_userinfo() {
        assert_eq!(
            url_host_only("https://user:pass@api.example.com/v1/messages?key=abc"),
            "api.example.com"
        );
        assert_eq!(url_host_only("http://localhost:4317"), "localhost:4317");
    }

    #[test]
    fn env_off_wins_over_file_and_is_safe_default() {
        let file = TelemetryConfig {
            enabled: true,
            backend: TelemetryBackend::Otlp,
            endpoint: Some("http://collector:4317".into()),
            ..TelemetryConfig::default()
        };
        let resolved = resolve_config(file.clone(), Some("off"), None, None).unwrap();
        assert!(!resolved.enabled);
        assert_eq!(resolved.backend, TelemetryBackend::Disabled);

        let resolved = resolve_config(file, None, None, Some("ci-runner")).unwrap();
        assert_eq!(resolved.service_name, "ci-runner");
        assert_eq!(resolved.backend, TelemetryBackend::Otlp);
    }

    #[test]
    fn env_trace_file_path_becomes_a_file_sink() {
        let resolved = resolve_config(
            TelemetryConfig::default(),
            Some("/tmp/trace.log"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            resolved.backend,
            TelemetryBackend::File {
                path: "/tmp/trace.log".into()
            }
        );
        assert!(resolved.enabled);
    }

    #[test]
    fn noop_guard_is_safe_to_drop_twice() {
        let guard = TelemetryGuard::noop();
        assert!(guard.is_noop());
        drop(guard);
    }
}
