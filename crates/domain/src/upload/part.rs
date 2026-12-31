//! Part/chunk value objects and the idempotent acceptance rule's result.

use super::{UploadFingerprint, UploadId, UploadKey};

/// Identity of one chunk/part **within** an upload: `(upload id, target key,
/// offset)`. Repeating a part key is idempotent by construction — applying it
/// twice must leave exactly one stored part.
///
/// `offset` is part of the key because the same bytes at a *different* offset
/// are a different (and normally conflicting) part; the offset makes
/// "same part" decidable without trusting the caller's ordering.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UploadPartKey {
    upload_id: UploadId,
    target: UploadKey,
    offset: u64,
}

impl UploadPartKey {
    #[must_use]
    pub fn new(upload_id: UploadId, target: UploadKey, offset: u64) -> Self {
        Self {
            upload_id,
            target,
            offset,
        }
    }

    #[must_use]
    pub fn upload_id(&self) -> &UploadId {
        &self.upload_id
    }

    #[must_use]
    pub fn target(&self) -> &UploadKey {
        &self.target
    }

    #[must_use]
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// Would `other` identify the same stored part? This is the idempotency
    /// equality: a retry with the same upload id, target, and offset.
    #[must_use]
    pub fn same_part(&self, other: &Self) -> bool {
        self == other
    }
}

/// What a pure `apply_chunk` decided. `Appended` advances the session;
/// `AlreadyApplied` is the idempotent replay: the offset was already accepted
/// with the same fingerprint, so the aggregate state does not change and the
/// caller must not append bytes again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkAcceptance {
    Appended { next_offset: u64 },
    AlreadyApplied { next_offset: u64 },
}

impl ChunkAcceptance {
    #[must_use]
    pub fn next_offset(self) -> u64 {
        match self {
            Self::Appended { next_offset } | Self::AlreadyApplied { next_offset } => next_offset,
        }
    }

    /// True when the chunk was new bytes (the caller must persist); false
    /// when it was a pure replay (state unchanged).
    #[must_use]
    pub fn appended(self) -> bool {
        matches!(self, Self::Appended { .. })
    }
}

/// The value a committed upload returns. `already_committed` distinguishes
/// the first successful commit from an idempotent replay of the same
/// upload, which must yield the *same* receipt (same key/size/sha/etag).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadReceipt {
    pub upload_id: UploadId,
    pub key: UploadKey,
    pub size: u64,
    pub sha256: UploadFingerprint,
    pub etag: String,
    pub already_committed: bool,
}

impl UploadReceipt {
    /// Rebuild the receipt for a replay of an already-committed session.
    #[must_use]
    pub fn replay(&self) -> Self {
        Self {
            already_committed: true,
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DomainError;

    fn key() -> UploadKey {
        UploadKey::new("chat/note.txt").expect("valid key")
    }

    fn id() -> UploadId {
        UploadId::new("upload-1").expect("valid id")
    }

    #[test]
    fn part_key_identity_is_upload_target_and_offset() {
        let a = UploadPartKey::new(id(), key(), 7);
        let same = UploadPartKey::new(id(), key(), 7);
        let other_offset = UploadPartKey::new(id(), key(), 8);
        assert!(a.same_part(&same));
        assert!(!a.same_part(&other_offset));
        assert_eq!(a.offset(), 7);
        assert_eq!(a.target().target_key(), "chat/note.txt");
    }

    #[test]
    fn acceptance_reports_the_state_effect_of_the_part() {
        let appended = ChunkAcceptance::Appended { next_offset: 5 };
        let replayed = ChunkAcceptance::AlreadyApplied { next_offset: 5 };
        assert!(appended.appended());
        assert_eq!(appended.next_offset(), 5);
        assert!(!replayed.appended());
        assert_eq!(replayed.next_offset(), 5);
    }

    #[test]
    fn replaying_a_receipt_marks_it_already_committed_only() {
        let receipt = UploadReceipt {
            upload_id: id(),
            key: key(),
            size: 3,
            sha256: UploadFingerprint::of_bytes(b"abc"),
            etag: "etag-1".to_owned(),
            already_committed: false,
        };
        let replay = receipt.replay();
        assert!(replay.already_committed);
        assert_eq!(replay.key, receipt.key);
        assert_eq!(replay.sha256, receipt.sha256);
        assert_eq!(replay.size, receipt.size);
    }

    #[test]
    fn part_key_rejects_invalid_inputs_via_value_types() {
        assert!(UploadId::new("").is_err());
        assert!(UploadKey::new("../x").is_err());
        let err = UploadKey::new("").unwrap_err();
        assert!(matches!(
            err,
            DomainError::Invalid {
                field: "upload_key",
                ..
            }
        ));
    }
}
