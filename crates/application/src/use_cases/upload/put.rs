//! `PutUploadUseCase` — the single idempotent upload-chunk entry point.
//!
//! It is a **pure function over the aggregate plus port-returned data**: the
//! only collaborators are the injected [`StoragePort`] (bytes) and
//! [`UploadSessionStorePort`] (session) plus the caller's trusted clock. The
//! desired next state comes from [`UploadSession::apply_chunk`] — the domain
//! idempotency rule — so "repeat the same part key" is decided *before* any
//! storage write and leaves exactly one stored part.

use coxagent_domain::upload::{
    ChunkAcceptance, UploadFingerprint, UploadId, UploadKey, UploadReceipt, UploadSession,
};
use coxagent_domain::DomainError;

use crate::error::{AppError, PortError};
use crate::ports::outbound::{StoragePort, UploadSessionStorePort};

use super::errors::not_found;

/// Default session lifetime (24h), matching the stale-upload cleanup window
/// the [3/3] reconciler will use.
pub const UPLOAD_SESSION_TTL_SECS: i64 = 86_400;

/// `uploads/{project}/...` is the ticket-attachment namespace; `chat/...` is
/// shared, matching the live `put_attachment` confinement.
fn assert_target_namespace(project: &str, key: &UploadKey) -> Result<(), DomainError> {
    let k = key.target_key();
    let scoped = format!("uploads/{project}/");
    if k.starts_with(&scoped) || k.starts_with("chat/") {
        Ok(())
    } else {
        Err(DomainError::UploadKeyConflict)
    }
}

/// One write request: either a whole small body (`offset: None`) or one
/// chunk at `offset` (`Some`). `upload_id` is the client's idempotency key:
/// retrying the same request must be safe.
#[derive(Debug, Clone)]
pub struct PutUploadCommand {
    pub upload_id: UploadId,
    pub project: String,
    pub owner: String,
    pub target: UploadKey,
    pub content_type: String,
    pub expected_size: u64,
    pub offset: Option<u64>,
    pub bytes: Vec<u8>,
    /// Whole-object SHA-256 supplied at initiation (lowercase hex). When
    /// present it is recorded on the session and verified at completion;
    /// this is what makes "same key + same bytes" a no-op and "same key +
    /// different bytes" a conflict.
    pub expected_sha256: Option<String>,
}

/// Whether this call created the session, resumed a partial one, replayed a
/// committed one, or was a pure duplicate chunk of an in-progress upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutUploadOutcome {
    Created,
    Resumed,
    AlreadyCommitted,
    ChunkAlreadyApplied,
}

/// Use-case receipt: the domain receipt plus outcome + progress. Handlers map
/// `Created -> 201`, everything else `-> 200` (idempotent replay).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutUploadReceipt {
    pub outcome: PutUploadOutcome,
    pub receipt: UploadReceipt,
    pub next_offset: u64,
    pub received_size: u64,
    pub expected_size: u64,
    /// Stable client-facing error code when the operation failed; `None` on
    /// success. (Errors themselves are returned as `AppError`.)
    pub error_code: Option<&'static str>,
}

/// Resumable progress projection returned by [`ResumeUploadUseCase`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadProgress {
    pub upload_id: UploadId,
    pub target: UploadKey,
    pub state: String,
    pub next_offset: u64,
    pub expected_size: u64,
    pub received_size: u64,
    pub complete: bool,
}

pub struct PutUploadUseCase<'a> {
    storage: &'a dyn StoragePort,
    sessions: &'a dyn UploadSessionStorePort,
    ttl_secs: i64,
}

impl<'a> PutUploadUseCase<'a> {
    #[must_use]
    pub fn new(storage: &'a dyn StoragePort, sessions: &'a dyn UploadSessionStorePort) -> Self {
        Self {
            storage,
            sessions,
            ttl_secs: UPLOAD_SESSION_TTL_SECS,
        }
    }

    #[must_use]
    pub fn with_ttl_secs(mut self, ttl_secs: i64) -> Self {
        self.ttl_secs = ttl_secs.max(1);
        self
    }

    /// Execute one idempotent write.
    ///
    /// # Errors
    /// - `upload_not_found` when resuming an id the store does not have;
    /// - `offset_mismatch` when `Some(n)` is not the session's next offset;
    /// - `key_conflict` when the same key/offset carries different bytes, or
    ///   the target/expected fingerprint disagrees with the session;
    /// - `storage_unavailable` / `storage_append_unsupported` from the bytes
    ///   adapter;
    /// - `session_conflict` when a concurrent writer advanced the session.
    pub async fn execute(
        &self,
        command: PutUploadCommand,
        now_unix: i64,
    ) -> Result<PutUploadReceipt, AppError> {
        assert_target_namespace(&command.project, &command.target)?;
        if command.bytes.len() as u64 > command.expected_size {
            return Err(DomainError::UploadOffsetMismatch {
                expected: command.expected_size,
                got: command.bytes.len() as u64,
            }
            .into());
        }

        let loaded = self.sessions.load(&command.upload_id).await?;
        let (mut session, revision) = if let Some(record) = loaded {
            if record.session.target() != &command.target
                || record.session.project() != command.project
                || record.session.owner() != command.owner
                || record.session.expected_size() != command.expected_size
            {
                return Err(DomainError::UploadKeyConflict.into());
            }
            (record.session, record.revision)
        } else {
            let mut session = UploadSession::start(
                command.upload_id.clone(),
                command.project.clone(),
                command.owner.clone(),
                command.target.clone(),
                command.expected_size,
                command.content_type.clone(),
                now_unix,
                self.ttl_secs,
            )?;
            if let Some(hex) = &command.expected_sha256 {
                session.expect_fingerprint(UploadFingerprint::from_hex(hex.clone())?)?;
            }
            // Write-ahead: persist Initiated before touching bytes so a crash
            // after the storage write is resumable/reconcilable.
            let revision = self.sessions.save(&session, Some(0)).await?;
            (session, revision)
        };

        if session.is_complete() {
            let receipt = session
                .receipt()
                .cloned()
                .ok_or(AppError::Domain(DomainError::UploadAlreadyCommitted))?
                .replay();
            return Ok(PutUploadReceipt {
                outcome: PutUploadOutcome::AlreadyCommitted,
                receipt,
                next_offset: session.next_offset(),
                received_size: session.received_size(),
                expected_size: session.expected_size(),
                error_code: None,
            });
        }

        // Pure domain decision first: validates expiry/state/offset/bytes and
        // tells us whether the part was new or an idempotent replay.
        let acceptance =
            session.apply_chunk(command.offset.unwrap_or(0), &command.bytes, now_unix)?;

        match acceptance {
            ChunkAcceptance::AlreadyApplied { next_offset } => {
                // Crash-recovery path: the bytes reached storage but the
                // process died before the session was committed. The replay
                // is still idempotent, but it finishes the commit.
                if session.received_size() == session.expected_size() {
                    let receipt = self.finalize_if_complete(&mut session, now_unix).await?;
                    self.sessions.save(&session, Some(revision)).await?;
                    return Ok(PutUploadReceipt {
                        outcome: PutUploadOutcome::AlreadyCommitted,
                        receipt,
                        next_offset: session.next_offset(),
                        received_size: session.received_size(),
                        expected_size: session.expected_size(),
                        error_code: None,
                    });
                }
                Ok(PutUploadReceipt {
                    outcome: PutUploadOutcome::ChunkAlreadyApplied,
                    receipt: replay_receipt(&session, next_offset),
                    next_offset,
                    received_size: session.received_size(),
                    expected_size: session.expected_size(),
                    error_code: None,
                })
            }
            ChunkAcceptance::Appended { .. } => {
                self.write_bytes(&mut session, &command, acceptance).await?;
                let outcome = if command.offset.unwrap_or(0) == 0 {
                    PutUploadOutcome::Created
                } else {
                    PutUploadOutcome::Resumed
                };
                let receipt = self.finalize_if_complete(&mut session, now_unix).await?;
                self.sessions.save(&session, Some(revision)).await?;
                Ok(PutUploadReceipt {
                    outcome,
                    receipt,
                    next_offset: session.next_offset(),
                    received_size: session.received_size(),
                    expected_size: session.expected_size(),
                    error_code: None,
                })
            }
        }
    }

    async fn write_bytes(
        &self,
        session: &mut UploadSession,
        command: &PutUploadCommand,
        acceptance: ChunkAcceptance,
    ) -> Result<(), AppError> {
        let key = session.target().target_key();
        let mime = if command.content_type.is_empty() {
            "application/octet-stream"
        } else {
            &command.content_type
        };
        match command.offset.unwrap_or(0) {
            0 => self.storage.put(key, &command.bytes, mime).await?,
            offset => {
                let appended = self
                    .storage
                    .append(key, offset, &command.bytes, mime)
                    .await?;
                if appended.next_offset != acceptance.next_offset()
                    || appended.bytes_written != command.bytes.len() as u64
                {
                    return Err(DomainError::UploadOffsetMismatch {
                        expected: acceptance.next_offset(),
                        got: appended.next_offset,
                    }
                    .into());
                }
            }
        }
        Ok(())
    }

    /// When the accepted chunk completes the object, verify the stored size
    /// (adapter-provided part listing/length) and fingerprint, then commit.
    async fn finalize_if_complete(
        &self,
        session: &mut UploadSession,
        now_unix: i64,
    ) -> Result<UploadReceipt, AppError> {
        if session.next_offset() != session.expected_size() {
            return Ok(replay_receipt(session, session.next_offset()));
        }
        let key = session.target().clone();
        let stored_size = self
            .storage
            .size(key.target_key())
            .await?
            .ok_or_else(|| AppError::Port(PortError::NotFound(key.target_key().to_owned())))?;
        if stored_size != session.expected_size() {
            return Err(DomainError::UploadOffsetMismatch {
                expected: session.expected_size(),
                got: stored_size,
            }
            .into());
        }
        let bytes = self.storage.get(key.target_key()).await?;
        let actual = UploadFingerprint::of_bytes(&bytes);
        if let Some(expected) = session.expected_fingerprint() {
            if expected != &actual {
                return Err(DomainError::UploadKeyConflict.into());
            }
        }
        match session.complete(key, stored_size, actual, stored_size.to_string(), now_unix) {
            Ok(receipt) => Ok(receipt),
            Err(DomainError::UploadAlreadyCommitted) => Ok(session
                .receipt()
                .cloned()
                .ok_or(AppError::Domain(DomainError::UploadAlreadyCommitted))?
                .replay()),
            Err(err) => Err(err.into()),
        }
    }
}

/// A stable in-progress receipt. The final [`UploadReceipt`] only exists at
/// commit; until then `key/size/sha/etag` describe the canonical target and
/// the accepted bytes so far. `already_committed` is false: repeating the
/// same part key is idempotent, but the upload itself is not committed yet.
fn replay_receipt(session: &UploadSession, next_offset: u64) -> UploadReceipt {
    UploadReceipt {
        upload_id: session.id().clone(),
        key: session.target().clone(),
        size: next_offset,
        sha256: UploadFingerprint::of_bytes(&next_offset.to_be_bytes()),
        etag: String::new(),
        already_committed: false,
    }
}

/// Resume: the client discovers the authoritative next offset/state after an
/// interruption. Read-only; the server session is the source of truth, never
/// the client's remembered offset.
pub struct ResumeUploadUseCase<'a> {
    sessions: &'a dyn UploadSessionStorePort,
}

impl<'a> ResumeUploadUseCase<'a> {
    #[must_use]
    pub fn new(sessions: &'a dyn UploadSessionStorePort) -> Self {
        Self { sessions }
    }

    /// # Errors
    /// `upload_not_found` when the id is unknown.
    pub async fn execute(&self, id: &UploadId) -> Result<UploadProgress, AppError> {
        let record = self.sessions.load(id).await?.ok_or_else(not_found)?;
        let view = record.session.resumable();
        Ok(UploadProgress {
            upload_id: view.upload_id,
            target: view.target,
            state: state_name(&view.state),
            next_offset: view.next_offset,
            expected_size: view.expected_size,
            received_size: view.received_size,
            complete: matches!(
                view.state,
                coxagent_domain::upload::UploadState::Committed { .. }
            ),
        })
    }
}

/// Abort/cleanup — the inverse of an upload. Idempotent: aborting twice is
/// fine; aborting a committed session is `already_committed`.
pub struct AbortUploadUseCase<'a> {
    sessions: &'a dyn UploadSessionStorePort,
}

impl<'a> AbortUploadUseCase<'a> {
    #[must_use]
    pub fn new(sessions: &'a dyn UploadSessionStorePort) -> Self {
        Self { sessions }
    }

    /// # Errors
    /// `upload_not_found` for an unknown id, `already_committed` for a
    /// committed session (its receipt stands).
    pub async fn execute(&self, id: &UploadId, now_unix: i64) -> Result<(), AppError> {
        let record = self.sessions.load(id).await?.ok_or_else(not_found)?;
        let mut session = record.session;
        session.abort(now_unix)?;
        self.sessions.save(&session, Some(record.revision)).await?;
        Ok(())
    }
}

fn state_name(state: &coxagent_domain::upload::UploadState) -> String {
    use coxagent_domain::upload::UploadState;
    match state {
        UploadState::Initiated => "initiated".to_owned(),
        UploadState::Receiving { .. } => "receiving".to_owned(),
        UploadState::Committed { .. } => "committed".to_owned(),
        UploadState::Aborted => "aborted".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use coxagent_domain::upload::UploadPartKey;

    #[test]
    fn part_key_helper_matches_the_domain_value_type() {
        let id = UploadId::new("u").expect("id");
        let key = UploadKey::new("chat/a.bin").expect("key");
        let part = UploadPartKey::new(id.clone(), key.clone(), 0);
        assert!(part.same_part(&UploadPartKey::new(id, key, 0)));
    }

    #[test]
    fn namespace_is_confined_to_chat_and_project_uploads() {
        assert!(assert_target_namespace("p", &UploadKey::new("chat/x").unwrap()).is_ok());
        assert!(assert_target_namespace("p", &UploadKey::new("uploads/p/x").unwrap()).is_ok());
        assert!(assert_target_namespace("p", &UploadKey::new("uploads/other/x").unwrap()).is_err());
        assert!(assert_target_namespace("p", &UploadKey::new("etc/passwd").unwrap()).is_err());
    }
}
