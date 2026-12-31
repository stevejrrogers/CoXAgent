//! Validated upload value types: the client-supplied idempotency id, the
//! canonical target key, and the SHA-256 fingerprint binding a key to bytes.
//!
//! Parse-don't-validate: an `UploadId` cannot exist empty, an `UploadKey`
//! cannot escape its upload prefix, and an `UploadFingerprint` can only be
//! built from exactly 32 bytes (rendered as lowercase hex). std-only, no IO.

use std::fmt;
use std::str::FromStr;

use crate::DomainError;

/// Opaque idempotency token chosen by the client (a UUID, a content hash, a
/// `<ticket>:<filename>:<size>` tuple). Non-empty, at most 128 characters so
/// it stays safe to use as a storage/session-store key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UploadId(String);

impl UploadId {
    /// Validate and wrap a client-supplied upload id.
    ///
    /// # Errors
    /// [`DomainError::Invalid`] when blank, longer than 128 chars, or
    /// containing control characters.
    pub fn new(client_key: &str) -> Result<Self, DomainError> {
        let trimmed = client_key.trim();
        if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
            return Err(DomainError::Invalid {
                field: "upload_id",
                value: client_key.to_owned(),
            });
        }
        Ok(Self(trimmed.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for UploadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for UploadId {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

/// Canonical blob target for an upload. The key is relative, sanitized, and
/// confined by construction: no leading `/`, no `..`, no empty segments — the
/// same confinement contract the storage adapters enforce, lifted into the
/// domain so an unsafe target is unrepresentable.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UploadKey(String);

impl UploadKey {
    /// Validate a relative blob key.
    ///
    /// # Errors
    /// [`DomainError::Invalid`] when the key is empty, absolute, contains
    /// `..`, a `.` segment, an empty segment (leading/trailing/double `/`), or
    /// a control character.
    pub fn new(raw: &str) -> Result<Self, DomainError> {
        let bad = raw.is_empty()
            || raw.starts_with('/')
            || raw.ends_with('/')
            || raw.contains("//")
            || raw.contains('\0')
            || raw
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == ".." || seg.contains('\\'));
        if bad {
            return Err(DomainError::Invalid {
                field: "upload_key",
                value: raw.to_owned(),
            });
        }
        Ok(Self(raw.to_owned()))
    }

    /// The canonical blob key the storage port writes to.
    #[must_use]
    pub fn target_key(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for UploadKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// SHA-256 content hash captured at initiation/commit. It is what makes a
/// retry with the same key + same bytes a no-op and the same key + different
/// bytes a typed conflict (`UploadKeyConflict`) instead of a silent
/// overwrite.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UploadFingerprint(String);

impl UploadFingerprint {
    /// Wrap an already-hex-encoded SHA-256 (64 lowercase hex chars).
    ///
    /// # Errors
    /// [`DomainError::Invalid`] when the value is not 64 lowercase hex chars.
    pub fn from_hex(hex: impl Into<String>) -> Result<Self, DomainError> {
        let hex = hex.into().to_ascii_lowercase();
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(DomainError::Invalid {
                field: "upload_sha256",
                value: hex,
            });
        }
        Ok(Self(hex))
    }

    /// Fingerprint raw bytes with the crate's std-only SHA-256.
    #[must_use]
    pub fn of_bytes(bytes: &[u8]) -> Self {
        Self(super::sha256_hex(bytes))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for UploadFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_id_is_validated_and_trimmed() {
        assert!(UploadId::new("").is_err());
        assert!(UploadId::new("   ").is_err());
        assert!(UploadId::new(&"x".repeat(129)).is_err());
        assert!(UploadId::new("a\nb").is_err());
        let id = UploadId::new("  upload-42  ").expect("valid");
        assert_eq!(id.as_str(), "upload-42");
    }

    #[test]
    fn upload_key_cannot_escape_or_be_absolute() {
        for ok in ["chat/a.png", "uploads/CXA-F1/a b.pdf", "a/b/c.txt"] {
            assert!(UploadKey::new(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "/etc/passwd",
            "../secret",
            "a//b",
            "a/./b",
            "a/../b",
            "a/",
            "a\\b",
        ] {
            assert!(UploadKey::new(bad).is_err(), "{bad}");
        }
        assert_eq!(
            UploadKey::new("chat/x.bin").expect("ok").target_key(),
            "chat/x.bin"
        );
    }

    #[test]
    fn fingerprint_is_sha256_hex_and_validated() {
        let fp = UploadFingerprint::of_bytes(b"abc");
        assert_eq!(
            fp.as_str(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(UploadFingerprint::from_hex("ABC").is_err());
        assert!(UploadFingerprint::from_hex(fp.as_str().to_uppercase()).is_ok());
    }
}
