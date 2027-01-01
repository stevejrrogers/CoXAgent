//! Observability settings — a pure value object.
//!
//! Lives in the domain so CLI/env/file resolution can be tested without IO.
//! The actual tracing subscriber is an infrastructure adapter; this type only
//! describes what the operator selected.

use serde::{Deserialize, Serialize};

/// Where trace spans should be exported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TelemetryBackend {
    /// No subscriber installed (safe default).
    #[default]
    Disabled,
    /// Human-readable spans on stderr.
    Stderr,
    /// Human-readable spans appended to a file.
    File { path: String },
    /// OTLP exporter (endpoint may be supplied via env).
    Otlp,
}

impl TelemetryBackend {
    /// Parse the stable lowercase config/env token.
    ///
    /// # Errors
    ///
    /// Returns [`TelemetryConfigError::UnknownBackend`] when `value` is not a
    /// known token, and [`TelemetryConfigError::EmptyFilePath`] when a `file:`
    /// backend is given without a path.
    pub fn parse(value: &str) -> Result<Self, TelemetryConfigError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "disabled" | "none" => Ok(Self::Disabled),
            "stderr" => Ok(Self::Stderr),
            "otlp" => Ok(Self::Otlp),
            other if other.starts_with("file:") => {
                let path = other.trim_start_matches("file:").trim();
                if path.is_empty() {
                    Err(TelemetryConfigError::EmptyFilePath)
                } else {
                    Ok(Self::File {
                        path: path.to_owned(),
                    })
                }
            }
            _ => Err(TelemetryConfigError::UnknownBackend(value.to_owned())),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Disabled => "off",
            Self::Stderr => "stderr",
            Self::File { .. } => "file",
            Self::Otlp => "otlp",
        }
    }
}

/// Typed observability config; safe defaults never change runtime behaviour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TelemetryConfig {
    pub enabled: bool,
    pub backend: TelemetryBackend,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    pub service_name: String,
    pub sample_ratio: f64,
    pub max_attr_len: usize,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            backend: TelemetryBackend::Disabled,
            endpoint: None,
            service_name: "coxagent".to_owned(),
            sample_ratio: 1.0,
            max_attr_len: DEFAULT_MAX_ATTR_LEN,
        }
    }
}

pub const DEFAULT_MAX_ATTR_LEN: usize = 256;
pub const MAX_ATTR_LEN_CEILING: usize = 8 * 1024;

impl TelemetryConfig {
    /// Build the effective config after env/CLI resolution.
    ///
    /// # Errors
    ///
    /// Returns the error reported by [`TelemetryConfig::validate`] when any
    /// supplied field is outside its accepted range.
    pub fn resolve(
        enabled: bool,
        backend: TelemetryBackend,
        endpoint: Option<String>,
        service_name: Option<String>,
        sample_ratio: f64,
        max_attr_len: usize,
    ) -> Result<Self, TelemetryConfigError> {
        let config = Self {
            enabled,
            backend,
            endpoint: endpoint
                .map(|e| e.trim().to_owned())
                .filter(|e| !e.is_empty()),
            service_name: service_name
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| Self::default().service_name),
            sample_ratio,
            max_attr_len,
        };
        config.validate()?;
        Ok(config)
    }

    /// Check the resolved config against the bounded ranges it supports.
    ///
    /// # Errors
    ///
    /// Returns the first [`TelemetryConfigError`] found: a sample ratio outside
    /// `[0, 1]`, an attribute length of zero or above [`MAX_ATTR_LEN_CEILING`],
    /// a non-HTTP endpoint, or an empty file-backend path.
    pub fn validate(&self) -> Result<(), TelemetryConfigError> {
        if !(0.0..=1.0).contains(&self.sample_ratio) || !self.sample_ratio.is_finite() {
            return Err(TelemetryConfigError::InvalidSampleRatio(self.sample_ratio));
        }
        if self.max_attr_len == 0 || self.max_attr_len > MAX_ATTR_LEN_CEILING {
            return Err(TelemetryConfigError::InvalidMaxAttrLen(self.max_attr_len));
        }
        if let Some(endpoint) = self.endpoint.as_deref() {
            if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
                return Err(TelemetryConfigError::InvalidEndpoint(endpoint.to_owned()));
            }
        }
        if matches!(self.backend, TelemetryBackend::File { ref path } if path.trim().is_empty()) {
            return Err(TelemetryConfigError::EmptyFilePath);
        }
        Ok(())
    }

    /// Config env override, where the env wins for CI/e2e reproducibility.
    /// `HARXES_TRACE=off|stderr|<file>|otlp`.
    pub fn apply_env_overrides(&mut self, env_value: Option<&str>) {
        let Some(raw) = env_value.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        match TelemetryBackend::parse(raw) {
            Ok(TelemetryBackend::Disabled) => {
                self.enabled = false;
                self.backend = TelemetryBackend::Disabled;
            }
            Ok(backend) => {
                self.enabled = true;
                self.backend = backend;
            }
            Err(_) => {
                // A plain path is a file sink, matching the CLI's `--trace FILE`.
                self.enabled = true;
                self.backend = TelemetryBackend::File {
                    path: raw.to_owned(),
                };
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TelemetryConfigError {
    UnknownBackend(String),
    EmptyFilePath,
    InvalidEndpoint(String),
    InvalidSampleRatio(f64),
    InvalidMaxAttrLen(usize),
}

impl std::fmt::Display for TelemetryConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownBackend(v) => write!(f, "unknown telemetry backend `{v}`"),
            Self::EmptyFilePath => f.write_str("telemetry file backend needs a path"),
            Self::InvalidEndpoint(v) => write!(f, "invalid OTLP endpoint `{v}`"),
            Self::InvalidSampleRatio(v) => {
                write!(f, "sample_ratio {v} is outside [0,1]")
            }
            Self::InvalidMaxAttrLen(v) => write!(f, "max_attr_len {v} is out of range"),
        }
    }
}

impl std::error::Error for TelemetryConfigError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_disabled_and_safe() {
        let cfg = TelemetryConfig::default();
        assert!(!cfg.enabled);
        assert_eq!(cfg.backend, TelemetryBackend::Disabled);
        assert_eq!(cfg.max_attr_len, DEFAULT_MAX_ATTR_LEN);
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn backend_parse_accepts_tokens_and_rejects_garbage() {
        assert_eq!(
            TelemetryBackend::parse("OFF").unwrap(),
            TelemetryBackend::Disabled
        );
        assert_eq!(
            TelemetryBackend::parse("stderr").unwrap(),
            TelemetryBackend::Stderr
        );
        assert_eq!(
            TelemetryBackend::parse("file:/tmp/spans.log").unwrap(),
            TelemetryBackend::File {
                path: "/tmp/spans.log".into()
            }
        );
        assert!(TelemetryBackend::parse("carrier-pigeon").is_err());
        assert!(TelemetryBackend::parse("file:").is_err());
    }

    #[test]
    fn sample_ratio_must_be_finite_and_in_unit_interval() {
        for bad in [-0.001, 1.001, f64::NAN, f64::INFINITY] {
            assert!(
                TelemetryConfig::resolve(true, TelemetryBackend::Stderr, None, None, bad, 256)
                    .is_err()
            );
        }
        assert!(
            TelemetryConfig::resolve(true, TelemetryBackend::Stderr, None, None, 0.5, 256).is_ok()
        );
    }

    #[test]
    fn env_override_precedes_file_config() {
        let mut cfg = TelemetryConfig {
            enabled: true,
            backend: TelemetryBackend::Otlp,
            ..TelemetryConfig::default()
        };
        cfg.apply_env_overrides(Some("stderr"));
        assert!(cfg.enabled);
        assert_eq!(cfg.backend, TelemetryBackend::Stderr);
        cfg.apply_env_overrides(Some("off"));
        assert!(!cfg.enabled);
        assert_eq!(cfg.backend, TelemetryBackend::Disabled);
        cfg.apply_env_overrides(Some("/tmp/trace.log"));
        assert_eq!(
            cfg.backend,
            TelemetryBackend::File {
                path: "/tmp/trace.log".into()
            }
        );
    }

    #[test]
    fn endpoint_and_attr_bounds_are_validated() {
        assert!(TelemetryConfig::resolve(
            true,
            TelemetryBackend::Otlp,
            Some("ftp://collector".into()),
            None,
            1.0,
            256
        )
        .is_err());
        assert!(TelemetryConfig::resolve(
            true,
            TelemetryBackend::Otlp,
            Some("http://127.0.0.1:4317".into()),
            None,
            1.0,
            0
        )
        .is_err());
        assert!(TelemetryConfig::resolve(
            true,
            TelemetryBackend::Otlp,
            Some("http://127.0.0.1:4317".into()),
            Some("custom".into()),
            1.0,
            4096
        )
        .is_ok());
    }
}
