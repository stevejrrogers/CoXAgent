//! Minimal W3C Trace Context — pure propagation core (CXA-C002/CXA-C034).
//!
//! Parsing, validation, child derivation and root minting only; no IO/framework.
//! HTTP middleware lives in presentation, OTLP/subscriber IO in infra-telemetry.

use serde::{Deserialize, Serialize};

pub const TRACEPARENT_HEADER: &str = "traceparent";
pub const TRACEPARENT_EXPOSE_HEADERS: &str = "Access-Control-Expose-Headers";

const TRACE_ID_LEN: usize = 16;
const SPAN_ID_LEN: usize = 8;
const HEX: usize = 2;
const VERSION: u8 = 0;
const SAMPLED: u8 = 1;

fn hex_char(v: u8) -> char {
    match v {
        0..=9 => (b'0' + v) as char,
        _ => (b'a' + v - 10) as char,
    }
}

/// W3C trace-id/span-id are lowercase hex only; accepting uppercase here would
/// silently normalize malformed externally supplied context.
fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * HEX);
    for &b in bytes {
        out.push(hex_char(b >> 4));
        out.push(hex_char(b & 0x0f));
    }
    out
}

fn decode_hex(src: &str) -> Option<Vec<u8>> {
    if !src.is_ascii() || src.len() % HEX != 0 {
        return None;
    }
    let bytes = src.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / HEX);
    for pair in bytes.chunks_exact(2) {
        out.push((hex_digit(pair[0])? << 4) | hex_digit(pair[1])?);
    }
    Some(out)
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == 0)
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0_u8; N];
    let mut state = uuid::Uuid::new_v4().as_u128();
    for chunk in bytes.chunks_mut(16) {
        state = state
            .wrapping_mul(0xda94_2042_e4dd_58b5_972e_d68f_9d2a_4f63)
            .rotate_left(17);
        let source = state.to_le_bytes();
        let len = chunk.len().min(source.len());
        chunk[..len].copy_from_slice(&source[..len]);
    }
    bytes
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TraceId([u8; TRACE_ID_LEN]);

impl TraceId {
    #[must_use]
    pub fn from_bytes(bytes: [u8; TRACE_ID_LEN]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub fn as_bytes(&self) -> [u8; TRACE_ID_LEN] {
        self.0
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        encode_hex(&self.0)
    }

    #[must_use]
    pub fn is_zero(&self) -> bool {
        all_zero(&self.0)
    }
}

impl std::fmt::Display for TraceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl TryFrom<&str> for TraceId {
    type Error = TraceContextError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        if value.len() != TRACE_ID_LEN * HEX {
            return Err(TraceContextError::InvalidTraceId);
        }
        let decoded = decode_hex(value).ok_or(TraceContextError::InvalidTraceId)?;
        let mut id = [0_u8; TRACE_ID_LEN];
        id.copy_from_slice(&decoded);
        if all_zero(&id) {
            return Err(TraceContextError::InvalidTraceId);
        }
        Ok(Self(id))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpanId([u8; SPAN_ID_LEN]);

impl SpanId {
    #[must_use]
    pub fn from_bytes(bytes: [u8; SPAN_ID_LEN]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub fn as_bytes(&self) -> [u8; SPAN_ID_LEN] {
        self.0
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        encode_hex(&self.0)
    }

    #[must_use]
    pub fn is_zero(&self) -> bool {
        all_zero(&self.0)
    }
}

impl std::fmt::Display for SpanId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl TryFrom<&str> for SpanId {
    type Error = TraceContextError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        if value.len() != SPAN_ID_LEN * HEX {
            return Err(TraceContextError::InvalidSpanId);
        }
        let decoded = decode_hex(value).ok_or(TraceContextError::InvalidSpanId)?;
        let mut id = [0_u8; SPAN_ID_LEN];
        id.copy_from_slice(&decoded);
        if all_zero(&id) {
            return Err(TraceContextError::InvalidSpanId);
        }
        Ok(Self(id))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceFlags(u8);

impl TraceFlags {
    #[must_use]
    pub const fn sampled() -> Self {
        Self(SAMPLED)
    }

    #[must_use]
    pub const fn not_sampled() -> Self {
        Self(0)
    }

    #[must_use]
    pub const fn is_sampled(self) -> bool {
        self.0 & SAMPLED == SAMPLED
    }

    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceParent {
    pub version: u8,
    pub trace_id: TraceId,
    pub parent_span_id: SpanId,
    pub flags: TraceFlags,
}

impl TraceParent {
    /// Parse a W3C `traceparent` header into its trace/span identity.
    ///
    /// # Errors
    ///
    /// Returns [`TraceContextError::Malformed`] when the header does not have
    /// exactly four dash-separated fields or the flags are not hex, and
    /// [`TraceContextError::UnsupportedVersion`] when the version field is not
    /// the W3C version this crate accepts. Invalid trace/span ids report their
    /// own [`TraceContextError`] variants.
    pub fn parse(header: &str) -> Result<Self, TraceContextError> {
        if !header.is_ascii() {
            return Err(TraceContextError::Malformed);
        }
        let mut parts = header.split('-');
        let version = parts.next().ok_or(TraceContextError::Malformed)?;
        let trace_id = parts.next().ok_or(TraceContextError::Malformed)?;
        let parent_span_id = parts.next().ok_or(TraceContextError::Malformed)?;
        let flags = parts.next().ok_or(TraceContextError::Malformed)?;
        if parts.next().is_some() {
            return Err(TraceContextError::Malformed);
        }
        if version.len() != HEX {
            return Err(TraceContextError::UnsupportedVersion);
        }
        let version = u8::from_str_radix(version, 16)
            .map_err(|_| TraceContextError::UnsupportedVersion)?;
        if version != VERSION {
            return Err(TraceContextError::UnsupportedVersion);
        }
        let flags = u8::from_str_radix(flags, 16).map_err(|_| TraceContextError::Malformed)?;
        Ok(Self {
            version,
            trace_id: TraceId::try_from(trace_id)?,
            parent_span_id: SpanId::try_from(parent_span_id)?,
            flags: TraceFlags(flags),
        })
    }

    #[must_use]
    pub fn child(&self) -> Self {
        Self {
            version: VERSION,
            trace_id: self.trace_id,
            parent_span_id: SpanId(random_bytes()),
            flags: self.flags,
        }
    }

    #[must_use]
    pub fn to_header(&self) -> String {
        format!(
            "{:02x}-{}-{}-{:02x}",
            self.version,
            self.trace_id.to_hex(),
            self.parent_span_id.to_hex(),
            self.flags.as_u8()
        )
    }
}

impl std::fmt::Display for TraceParent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_header())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceContextError {
    Malformed,
    UnsupportedVersion,
    InvalidTraceId,
    InvalidSpanId,
}

impl std::fmt::Display for TraceContextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed => f.write_str("malformed traceparent header"),
            Self::UnsupportedVersion => f.write_str("unsupported traceparent version"),
            Self::InvalidTraceId => f.write_str("invalid trace id"),
            Self::InvalidSpanId => f.write_str("invalid span id"),
        }
    }
}

impl std::error::Error for TraceContextError {}

/// Continue a valid inbound trace, or mint a new root when absent/unusable.
#[must_use]
pub fn child_of(header: Option<&str>) -> TraceParent {
    header
        .and_then(|value| TraceParent::parse(value).ok())
        .map_or_else(mint_root, |parent| parent.child())
}

#[must_use]
pub fn mint_root() -> TraceParent {
    TraceParent {
        version: VERSION,
        trace_id: TraceId(random_bytes()),
        parent_span_id: SpanId(random_bytes()),
        flags: TraceFlags::sampled(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

    #[test]
    fn parses_a_valid_w3c_header() {
        let parent = TraceParent::parse(VALID).expect("valid header");
        assert_eq!(parent.version, 0);
        assert_eq!(parent.trace_id.to_hex(), "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(parent.parent_span_id.to_hex(), "00f067aa0ba902b7");
        assert!(parent.flags.is_sampled());
    }

    #[test]
    fn child_keeps_trace_id_and_mints_a_fresh_span() {
        let parent = TraceParent::parse(VALID).unwrap();
        let child = parent.child();
        assert_eq!(child.trace_id, parent.trace_id);
        assert_ne!(child.parent_span_id, parent.parent_span_id);
        assert!(child.to_header().starts_with("00-"));
    }

    #[test]
    fn missing_or_malformed_headers_mint_a_root_not_an_error() {
        let generated = child_of(None);
        assert!(!generated.trace_id.is_zero());
        assert!(!generated.parent_span_id.is_zero());
        assert!(generated.flags.is_sampled());
        assert!(!child_of(Some("00-00000000000000000000000000000000-0000000000000000-01"))
            .trace_id
            .is_zero());
        assert_eq!(child_of(Some("not-a-traceparent")).version, 0);
    }

    #[test]
    fn round_trips_the_wire_format() {
        let parent = TraceParent::parse(VALID).unwrap();
        assert_eq!(parent.to_header(), VALID);
        assert_eq!(TraceParent::parse(&parent.to_header()).unwrap(), parent);
    }

    #[test]
    fn rejects_upper_case_hex_and_zero_ids() {
        assert!(TraceParent::parse("00-4BF92F3577B34DA6A3CE929D0E0E4736-00F067AA0BA902B7-01").is_err());
        assert!(TraceParent::parse("00-00000000000000000000000000000000-00f067aa0ba902b7-01").is_err());
        assert!(TraceParent::parse("00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01").is_err());
    }

    #[test]
    fn rejects_unknown_version_and_extra_fields() {
        assert_eq!(
            TraceParent::parse("01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"),
            Err(TraceContextError::UnsupportedVersion)
        );
        assert!(TraceParent::parse(&format!("{VALID}-extra")).is_err());
        assert!(TraceParent::parse("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-0g").is_err());
    }

    #[test]
    fn trace_id_parse_accepts_lower_case_and_display_round_trips() {
        let id = TraceId::try_from("4bf92f3577b34da6a3ce929d0e0e4736").unwrap();
        assert_eq!(id.to_string(), "4bf92f3577b34da6a3ce929d0e0e4736");
        assert!(TraceId::try_from("not-hex").is_err());
    }

    #[test]
    fn minting_roots_are_effectively_unique() {
        assert_ne!(mint_root().trace_id, mint_root().trace_id);
    }
}
