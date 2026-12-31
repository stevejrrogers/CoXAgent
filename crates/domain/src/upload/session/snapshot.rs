//! A persistence memento for [`UploadSession`] (CXA-F492).
//!
//! The aggregate is opaque so its invariants stay enforceable. A production
//! `UploadSessionStorePort` must still be able to write it to SQL and
//! rehydrate the *same* state — including accepted part fingerprints, because
//! idempotent replay after a restart depends on them. This memento is that
//! stable shape: plain values, no logic, rehydrated through
//! [`UploadSession::restore`], which re-checks the invariants.

use super::{AcceptedChunk, UploadSession};
use crate::upload::{UploadFingerprint, UploadId, UploadKey, UploadReceipt, UploadState};
use crate::DomainError;

/// One accepted chunk, exactly as the aggregate remembers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedPart {
    pub offset: u64,
    pub len: u64,
    pub sha256: UploadFingerprint,
}

/// Serializable-by-adapter snapshot of an [`UploadSession`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadSessionSnapshot {
    pub upload_id: UploadId,
    pub project: String,
    pub owner: String,
    pub target: UploadKey,
    pub expected_size: u64,
    pub content_type: String,
    pub state: UploadState,
    pub accepted: Vec<AcceptedPart>,
    pub expected_fingerprint: Option<UploadFingerprint>,
    pub created_at_unix: i64,
    pub updated_at_unix: i64,
    pub expires_at_unix: i64,
    pub receipt: Option<UploadReceipt>,
}

impl UploadSession {
    /// Capture the full persistable state.
    #[must_use]
    pub fn snapshot(&self) -> UploadSessionSnapshot {
        UploadSessionSnapshot {
            upload_id: self.id.clone(),
            project: self.project.clone(),
            owner: self.owner.clone(),
            target: self.target.clone(),
            expected_size: self.expected_size,
            content_type: self.content_type.clone(),
            state: self.state.clone(),
            accepted: self
                .accepted
                .iter()
                .map(|c| AcceptedPart {
                    offset: c.offset,
                    len: c.len,
                    sha256: c.fingerprint.clone(),
                })
                .collect(),
            expected_fingerprint: self.expected_fingerprint.clone(),
            created_at_unix: self.created_at_unix,
            updated_at_unix: self.updated_at_unix,
            expires_at_unix: self.expires_at_unix,
            receipt: self.receipt.clone(),
        }
    }

    /// Rehydrate from a memento, re-enforcing the aggregate invariants:
    /// positive size, contiguous accepted chunks starting at 0, their total
    /// matching the state's `next_offset` (or committed size), and no receipt
    /// on an unfinished session. A corrupt row is a typed error, never a
    /// silently-wrong aggregate.
    ///
    /// # Errors
    /// [`DomainError::UploadNotResumable`] for an invalid snapshot.
    pub fn restore(snapshot: UploadSessionSnapshot) -> Result<Self, DomainError> {
        if snapshot.expected_size == 0 {
            return Err(DomainError::UploadNotResumable);
        }
        let mut accepted = Vec::with_capacity(snapshot.accepted.len());
        let mut expected_offset = 0u64;
        for part in &snapshot.accepted {
            if part.offset != expected_offset || part.len == 0 {
                return Err(DomainError::UploadNotResumable);
            }
            expected_offset = expected_offset
                .checked_add(part.len)
                .ok_or(DomainError::UploadNotResumable)?;
            accepted.push(AcceptedChunk {
                offset: part.offset,
                len: part.len,
                fingerprint: part.sha256.clone(),
            });
        }
        if expected_offset > snapshot.expected_size {
            return Err(DomainError::UploadNotResumable);
        }

        let state_offset = match &snapshot.state {
            UploadState::Initiated => 0,
            UploadState::Receiving {
                next_offset,
                chunks,
            } => {
                if *chunks as usize != accepted.len() {
                    return Err(DomainError::UploadNotResumable);
                }
                *next_offset
            }
            UploadState::Committed { size, .. } => *size,
            UploadState::Aborted => expected_offset,
        };
        if state_offset != expected_offset {
            return Err(DomainError::UploadNotResumable);
        }
        if let UploadState::Committed { size, .. } = &snapshot.state {
            if *size != snapshot.expected_size || snapshot.receipt.is_none() {
                return Err(DomainError::UploadNotResumable);
            }
        } else if snapshot.receipt.is_some() {
            return Err(DomainError::UploadNotResumable);
        }
        if let UploadState::Receiving { .. } = snapshot.state {
            if accepted.is_empty() {
                return Err(DomainError::UploadNotResumable);
            }
        }
        if snapshot.expires_at_unix < snapshot.created_at_unix {
            return Err(DomainError::UploadNotResumable);
        }

        Ok(UploadSession {
            id: snapshot.upload_id,
            project: snapshot.project,
            owner: snapshot.owner,
            target: snapshot.target,
            expected_size: snapshot.expected_size,
            content_type: snapshot.content_type,
            state: snapshot.state,
            accepted,
            expected_fingerprint: snapshot.expected_fingerprint,
            created_at_unix: snapshot.created_at_unix,
            updated_at_unix: snapshot.updated_at_unix,
            expires_at_unix: snapshot.expires_at_unix,
            receipt: snapshot.receipt,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    fn filled() -> UploadSession {
        let mut s = UploadSession::start(
            UploadId::new("upload-1").expect("id"),
            "proj",
            "owner",
            UploadKey::new("uploads/p/a.bin").expect("key"),
            10,
            "application/octet-stream",
            1_000,
            60,
        )
        .expect("start");
        s.apply_chunk(0, b"hello", 1_001).expect("first");
        s.apply_chunk(5, b"world", 1_002).expect("rest");
        s
    }

    #[test]
    fn snapshot_round_trips_and_replay_stays_idempotent_after_rehydrate() {
        let original = filled();
        let restored = UploadSession::restore(original.snapshot()).expect("valid snapshot");
        assert_eq!(restored, original);
        let mut replay = restored;
        assert_eq!(
            replay.apply_chunk(5, b"world", 1_003),
            Ok(crate::upload::ChunkAcceptance::AlreadyApplied { next_offset: 10 })
        );
        assert_eq!(
            replay.apply_chunk(5, b"WORLD", 1_003),
            Err(DomainError::UploadKeyConflict)
        );
    }

    #[test]
    fn snapshot_round_trips_a_committed_receipt() {
        let mut s = filled();
        s.complete(
            UploadKey::new("uploads/p/a.bin").expect("key"),
            10,
            UploadFingerprint::of_bytes(b"helloworld"),
            "etag-1",
            1_003,
        )
        .expect("commit");
        let restored = UploadSession::restore(s.snapshot()).expect("restore");
        assert_eq!(restored, s);
        assert!(restored.receipt().is_some());
    }

    #[test]
    fn corrupt_snapshots_are_rejected_not_silently_accepted() {
        let base = filled().snapshot();
        let mut gap = base.clone();
        gap.accepted[1].offset = 6;
        assert_eq!(
            UploadSession::restore(gap),
            Err(DomainError::UploadNotResumable)
        );

        let mut truncated = base.clone();
        truncated.accepted.pop();
        assert_eq!(
            UploadSession::restore(truncated),
            Err(DomainError::UploadNotResumable)
        );

        let mut committed_without_receipt = base.clone();
        committed_without_receipt.state = UploadState::Committed {
            key: UploadKey::new("uploads/p/a.bin").expect("key"),
            size: 10,
            sha256: UploadFingerprint::of_bytes(b"helloworld"),
            etag: "etag".to_owned(),
        };
        assert_eq!(
            UploadSession::restore(committed_without_receipt),
            Err(DomainError::UploadNotResumable)
        );

        let mut bogus = base;
        bogus.expected_size = 0;
        assert_eq!(
            UploadSession::restore(bogus),
            Err(DomainError::UploadNotResumable)
        );
    }
}
