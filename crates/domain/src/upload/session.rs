//! `UploadSession` — the upload write-path aggregate.
//!
//! State machine: `Initiated -> Receiving { next_offset, chunks } ->
//! Committed { … }` (plus `Aborted`). The aggregate is pure: the caller hands
//! it the clock (`now_unix`) and, for offset validation against already-stored
//! adapter state, the part listing; it returns a decision.
//!
//! Idempotency invariant: applying the same [`UploadPartKey`] twice is a
//! no-op. A retry of an accepted chunk with the same fingerprint yields
//! [`ChunkAcceptance::AlreadyApplied`] and leaves the state untouched; the
//! *same key with different bytes* is a typed [`DomainError::UploadKeyConflict`],
//! never a silent overwrite.

use crate::DomainError;

use super::{
    ChunkAcceptance, UploadFingerprint, UploadId, UploadKey, UploadPartKey, UploadReceipt,
};

/// Where an upload is in its life cycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadState {
    /// Session persisted before any bytes were written (write-ahead).
    Initiated,
    /// At least one chunk accepted; `next_offset` is the only contiguous
    /// offset the session will accept, `chunks` counts accepted parts.
    Receiving { next_offset: u64, chunks: u32 },
    /// Finished. A committed session replays its receipt forever.
    Committed {
        key: UploadKey,
        size: u64,
        sha256: UploadFingerprint,
        etag: String,
    },
    /// Aborted by the owner; cannot resume.
    Aborted,
}

/// The resumable projection of a session (`ResumeUploadUseCase` output).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumableState {
    pub upload_id: UploadId,
    pub state: UploadState,
    pub target: UploadKey,
    pub next_offset: u64,
    pub expected_size: u64,
    pub received_size: u64,
}

/// One accepted chunk: the fingerprint of the bytes at `offset`, so a replay
/// can be compared without holding the bytes in the domain aggregate.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AcceptedChunk {
    offset: u64,
    len: u64,
    fingerprint: UploadFingerprint,
}

/// Idempotent upload aggregate. The canonical target key is immutable after
/// `start`; offsets are monotonic; no bytes can arrive after commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadSession {
    id: UploadId,
    project: String,
    owner: String,
    target: UploadKey,
    expected_size: u64,
    content_type: String,
    state: UploadState,
    accepted: Vec<AcceptedChunk>,
    expected_fingerprint: Option<UploadFingerprint>,
    created_at_unix: i64,
    updated_at_unix: i64,
    expires_at_unix: i64,
    receipt: Option<UploadReceipt>,
}

impl UploadSession {
    /// Start a new session (state `Initiated`). The use case persists this
    /// *before* writing bytes so a crash after `storage.put` can be resumed.
    ///
    /// # Errors
    /// [`DomainError::UploadNotResumable`] when the expected size is zero.
    #[allow(clippy::too_many_arguments)] // aggregate identity + lifecycle clock
    pub fn start(
        id: UploadId,
        project: impl Into<String>,
        owner: impl Into<String>,
        target: UploadKey,
        expected_size: u64,
        content_type: impl Into<String>,
        now_unix: i64,
        ttl_secs: i64,
    ) -> Result<Self, DomainError> {
        if expected_size == 0 {
            return Err(DomainError::UploadNotResumable);
        }
        Ok(Self {
            id,
            project: project.into(),
            owner: owner.into(),
            target,
            expected_size,
            content_type: content_type.into(),
            state: UploadState::Initiated,
            accepted: Vec::new(),
            expected_fingerprint: None,
            created_at_unix: now_unix,
            updated_at_unix: now_unix,
            expires_at_unix: now_unix.saturating_add(ttl_secs.max(1)),
            receipt: None,
        })
    }

    #[must_use]
    pub fn id(&self) -> &UploadId {
        &self.id
    }

    #[must_use]
    pub fn project(&self) -> &str {
        &self.project
    }

    #[must_use]
    pub fn owner(&self) -> &str {
        &self.owner
    }

    #[must_use]
    pub fn target(&self) -> &UploadKey {
        &self.target
    }

    #[must_use]
    pub fn expected_size(&self) -> u64 {
        self.expected_size
    }

    #[must_use]
    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    #[must_use]
    pub fn state(&self) -> &UploadState {
        &self.state
    }

    #[must_use]
    pub fn created_at_unix(&self) -> i64 {
        self.created_at_unix
    }

    #[must_use]
    pub fn updated_at_unix(&self) -> i64 {
        self.updated_at_unix
    }

    #[must_use]
    pub fn expires_at_unix(&self) -> i64 {
        self.expires_at_unix
    }

    #[must_use]
    pub fn expired_at(&self, now_unix: i64) -> bool {
        now_unix >= self.expires_at_unix && !matches!(self.state, UploadState::Committed { .. })
    }

    /// The only contiguous offset this session accepts. Returns the committed
    /// size for a `Committed` session, 0 for `Initiated`/`Aborted`.
    #[must_use]
    pub fn next_offset(&self) -> u64 {
        match &self.state {
            UploadState::Receiving { next_offset, .. } => *next_offset,
            UploadState::Committed { size, .. } => *size,
            UploadState::Initiated | UploadState::Aborted => 0,
        }
    }

    #[must_use]
    pub fn received_size(&self) -> u64 {
        self.accepted.iter().map(|c| c.len).sum()
    }

    #[must_use]
    pub fn is_complete(&self) -> bool {
        matches!(self.state, UploadState::Committed { .. })
    }

    /// Record the client-provided whole-object fingerprint at initiation.
    /// Only legal before any bytes are accepted, so a later retry can prove
    /// "same key, same bytes" without holding the object in the aggregate.
    ///
    /// # Errors
    /// [`DomainError::UploadNotResumable`] once bytes have been accepted.
    pub fn expect_fingerprint(
        &mut self,
        fingerprint: UploadFingerprint,
    ) -> Result<(), DomainError> {
        if !matches!(self.state, UploadState::Initiated) || !self.accepted.is_empty() {
            return Err(DomainError::UploadNotResumable);
        }
        self.expected_fingerprint = Some(fingerprint);
        Ok(())
    }

    #[must_use]
    pub fn expected_fingerprint(&self) -> Option<&UploadFingerprint> {
        self.expected_fingerprint.as_ref()
    }

    #[must_use]
    pub fn receipt(&self) -> Option<&UploadReceipt> {
        self.receipt.as_ref()
    }

    /// Pure resumable projection for the resume use case.
    #[must_use]
    pub fn resumable(&self) -> ResumableState {
        ResumableState {
            upload_id: self.id.clone(),
            state: self.state.clone(),
            target: self.target.clone(),
            next_offset: self.next_offset(),
            expected_size: self.expected_size,
            received_size: self.received_size(),
        }
    }

    /// Apply one chunk at `offset` with the given bytes.
    ///
    /// This is **the** idempotent apply rule:
    /// - offset already accepted with the same bytes fingerprint ->
    ///   [`ChunkAcceptance::AlreadyApplied`], no state change, no error
    ///   (a retry is a no-op);
    /// - offset == `next_offset` -> append, transition
    ///   `Initiated -> Receiving { next_offset + len, chunks: 1 }`, and return
    ///   [`ChunkAcceptance::Appended`];
    /// - offset past `next_offset` (a gap) ->
    ///   [`DomainError::UploadOffsetMismatch`];
    /// - the same key and offset with *different* bytes ->
    ///   [`DomainError::UploadKeyConflict`] (never overwrite);
    /// - a committed/aborted session accepts no bytes.
    ///
    /// # Errors
    /// Typed [`DomainError`] for expired, offset, key-conflict, or
    /// not-resumable sessions; over-long chunks (past `expected_size`) are
    /// rejected as `UploadOffsetMismatch`.
    pub fn apply_chunk(
        &mut self,
        offset: u64,
        bytes: &[u8],
        now_unix: i64,
    ) -> Result<ChunkAcceptance, DomainError> {
        if self.expired_at(now_unix) {
            return Err(DomainError::UploadExpired);
        }
        match self.state {
            UploadState::Committed { .. } => {
                return Err(DomainError::UploadAlreadyCommitted);
            }
            UploadState::Aborted => {
                return Err(DomainError::UploadNotResumable);
            }
            UploadState::Initiated | UploadState::Receiving { .. } => {}
        }

        // Idempotent replay: the same part key (same offset) and same bytes
        // fingerprint already accepted. No-op, not an error, no state change.
        let fingerprint = UploadFingerprint::of_bytes(bytes);
        if let Some(prior) = self.accepted.iter().find(|c| c.offset == offset) {
            if prior.fingerprint == fingerprint && prior.len == bytes.len() as u64 {
                return Ok(ChunkAcceptance::AlreadyApplied {
                    next_offset: self.next_offset(),
                });
            }
            return Err(DomainError::UploadKeyConflict);
        }

        let expected = self.next_offset();
        if offset != expected {
            return Err(DomainError::UploadOffsetMismatch {
                expected,
                got: offset,
            });
        }
        let end =
            offset
                .checked_add(bytes.len() as u64)
                .ok_or(DomainError::UploadOffsetMismatch {
                    expected,
                    got: offset,
                })?;
        if end > self.expected_size {
            return Err(DomainError::UploadOffsetMismatch {
                expected,
                got: offset,
            });
        }

        self.accepted.push(AcceptedChunk {
            offset,
            len: bytes.len() as u64,
            fingerprint,
        });
        self.state = UploadState::Receiving {
            next_offset: end,
            chunks: u32::try_from(self.accepted.len()).unwrap_or(u32::MAX),
        };
        self.updated_at_unix = now_unix;
        Ok(ChunkAcceptance::Appended { next_offset: end })
    }

    /// Apply a named part. The key must belong to this session (same upload id
    /// and immutable target); this is the aggregate-level guard that a part
    /// can never be applied to the wrong upload or a mutable key.
    ///
    /// # Errors
    /// [`DomainError::UploadKeyConflict`] when the part key's upload id/target
    /// differs from the session; otherwise the same errors as
    /// [`Self::apply_chunk`].
    pub fn apply_part(
        &mut self,
        part: &UploadPartKey,
        bytes: &[u8],
        now_unix: i64,
    ) -> Result<ChunkAcceptance, DomainError> {
        if part.upload_id() != &self.id || part.target() != &self.target {
            return Err(DomainError::UploadKeyConflict);
        }
        self.apply_chunk(part.offset(), bytes, now_unix)
    }

    /// Mark the upload committed. Idempotent: a second call returns the same
    /// receipt (with `already_committed: true`) and never writes twice.
    ///
    /// # Errors
    /// - [`DomainError::UploadOffsetMismatch`] until all expected bytes are
    ///   present (the use case verifies size/fingerprint before calling);
    /// - [`DomainError::UploadNotResumable`] for an aborted session;
    /// - [`DomainError::UploadExpired`] for a dead session.
    pub fn complete(
        &mut self,
        key: UploadKey,
        size: u64,
        sha256: UploadFingerprint,
        etag: impl Into<String>,
        now_unix: i64,
    ) -> Result<UploadReceipt, DomainError> {
        if let Some(receipt) = &self.receipt {
            return Ok(receipt.replay());
        }
        if self.expired_at(now_unix) {
            return Err(DomainError::UploadExpired);
        }
        if let UploadState::Aborted = self.state {
            return Err(DomainError::UploadNotResumable);
        }
        if size != self.expected_size {
            return Err(DomainError::UploadOffsetMismatch {
                expected: self.expected_size,
                got: size,
            });
        }
        if self.received_size() != size {
            return Err(DomainError::UploadOffsetMismatch {
                expected: size,
                got: self.received_size(),
            });
        }
        if key != self.target {
            return Err(DomainError::UploadKeyConflict);
        }
        if let Some(expected_fp) = &self.expected_fingerprint {
            if expected_fp != &sha256 {
                return Err(DomainError::UploadKeyConflict);
            }
        }

        let receipt = UploadReceipt {
            upload_id: self.id.clone(),
            key: key.clone(),
            size,
            sha256: sha256.clone(),
            etag: etag.into(),
            already_committed: false,
        };
        self.state = UploadState::Committed {
            key,
            size,
            sha256,
            etag: receipt.etag.clone(),
        };
        self.receipt = Some(receipt.clone());
        self.updated_at_unix = now_unix;
        Ok(receipt)
    }

    /// Abort a session. Idempotent; a committed session cannot be aborted
    /// (its receipt is the truth).
    ///
    /// # Errors
    /// [`DomainError::UploadAlreadyCommitted`] for a committed session.
    pub fn abort(&mut self, now_unix: i64) -> Result<(), DomainError> {
        if matches!(self.state, UploadState::Committed { .. }) {
            return Err(DomainError::UploadAlreadyCommitted);
        }
        self.state = UploadState::Aborted;
        self.updated_at_unix = now_unix;
        Ok(())
    }
}

mod snapshot;

pub use snapshot::{AcceptedPart, UploadSessionSnapshot};

#[cfg(test)]
mod tests;
