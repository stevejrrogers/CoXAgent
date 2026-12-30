//! `PaymentGatewayPort` — the authorization boundary over a card-payment
//! gateway (CXA-F469). Distinct from [`super::payments::PaymentsPort`] (the
//! F451 charge/refund surface for completed sales): this port models ONE
//! purchase attempt (`authorize`) whose retries are orchestrated in the
//! application layer by [`crate::payment_retry`], so transient sandbox faults
//! never leak into domain logic.
//!
//! Contract: adapters CLASSIFY raw provider responses into
//! [`GatewayErrorKind::{Transient, Permanent}`] here, at the boundary — the
//! retry decision upstream never string-matches provider dialects.
//!
//! Idempotency: callers set [`AuthorizationRequest::idempotency_key`] once per
//! purchase attempt and the application reuse-cases replay the SAME value on
//! every retry, so the gateway applies at most one charge per attempt.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Whether a gateway failure is worth another attempt.
///
/// Classification lives in the ADAPTER (it knows the provider dialect);
/// consumers branch on this enum only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewayErrorKind {
    /// Timeout / connect failure / 5xx — safe (and sensible) to retry with
    /// the same idempotency key.
    Transient,
    /// Hard refusal (e.g. 402 card declined) — retrying cannot succeed; the
    /// decline reason must reach the user unchanged.
    Permanent,
}

/// One failed gateway call, already classified by the adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayError {
    pub kind: GatewayErrorKind,
    /// Machine-comparable provider error/status code (never a secret).
    pub code: String,
    /// Verbatim provider message, surfaced to support views — never logged at
    /// levels below `warn`, never echoed into receipts.
    pub provider_message: Option<String>,
}

impl GatewayError {
    /// Convenience constructor used by adapters and tests.
    #[must_use]
    pub fn new(
        kind: GatewayErrorKind,
        code: impl Into<String>,
        provider_message: Option<String>,
    ) -> Self {
        Self {
            kind,
            code: code.into(),
            provider_message,
        }
    }
}

/// One purchase-authorization request. `idempotency_key` MUST stay identical
/// across retries of the same purchase attempt (double-charge guard).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizationRequest {
    pub idempotency_key: String,
    /// Smallest currency unit (cents), positive.
    pub amount_minor: i64,
    /// ISO-4217 alpha-3, uppercase.
    pub currency: String,
    /// Stable consumer reference attributed in every attempt log entry.
    pub consumer_ref: String,
}

/// A successful authorization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizationApproved {
    /// Provider transaction id, opaque beyond this boundary.
    pub provider_txn_id: String,
}

/// Outbound authorization port. `Send + Sync` so the composition root can hold
/// it in an `Arc` behind the running services.
#[async_trait]
pub trait PaymentGatewayPort: Send + Sync {
    /// Authorize one purchase attempt. Implementations classify transport and
    /// HTTP failures into [`GatewayError`] — never panic on bad payloads.
    async fn authorize(
        &self,
        req: AuthorizationRequest,
    ) -> Result<AuthorizationApproved, GatewayError>;
}
