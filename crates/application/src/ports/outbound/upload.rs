//! `UploadSessionStorePort` — persistence for [`UploadSession`] aggregates
//! (CXA-F492 [1/3]).
//!
//! Deliberately NOT KV-doc based: `KvDocPort` is JSON-singleton oriented and
//! has no delete, so a per-chunk session update would rewrite an overloaded
//! JSON document. A production adapter is a small per-project SQL table (or
//! shard) with a revision column and CAS writes; the in-memory fake in the
//! use-case tests has the same contract. The port is defined here; the
//! production adapter lands in [2/3]/[3/3] with the endpoint wiring.

use async_trait::async_trait;
use coxagent_domain::upload::{UploadId, UploadSession};

use crate::error::PortError;

/// A session as stored: the aggregate plus its CAS revision. Revision `0`
/// means "absent" (the first save creates revision 1).
#[derive(Debug, Clone)]
pub struct UploadSessionRecord {
    pub session: UploadSession,
    pub revision: i64,
}

/// Persistence boundary for upload sessions. `save` uses optimistic
/// concurrency exactly like [`super::KvDocPort::save_expecting`]:
/// `expected_revision` is the revision this caller loaded; `Some(0)` means
/// "must not exist yet"; `None` is an unconditional write (test/tooling
/// escape hatch). A stale write returns [`PortError::Conflict`] and must not
/// overwrite newer state.
#[async_trait]
pub trait UploadSessionStorePort: Send + Sync {
    /// Load the session for `id`, or `None` when no upload has that key.
    ///
    /// # Errors
    /// [`PortError`] on backend failure.
    async fn load(&self, id: &UploadId) -> Result<Option<UploadSessionRecord>, PortError>;

    /// Persist `session` and return its new revision.
    ///
    /// # Errors
    /// [`PortError::Conflict`] when `expected_revision` no longer matches;
    /// other [`PortError`] on backend failure.
    async fn save(
        &self,
        session: &UploadSession,
        expected_revision: Option<i64>,
    ) -> Result<i64, PortError>;

    /// Remove the session for `id` (abort cleanup / expired reconciliation).
    ///
    /// # Errors
    /// [`PortError`] on backend failure.
    async fn remove(&self, id: &UploadId) -> Result<(), PortError>;
}
