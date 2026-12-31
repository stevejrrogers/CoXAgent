//! `StoragePort` — the boundary over blob storage for uploaded files (chat
//! attachments, discussion/ticket media). The default adapter writes to local
//! disk; an S3/MinIO adapter stores them in an object store instead. Keys are
//! slash-delimited paths like `chat/<file>` or `proj/<pid>/<file>`.

use crate::error::PortError;
use async_trait::async_trait;

/// Result of an [`StoragePort::append`]: how many bytes the adapter durably
/// accepted and the object's new length (which the caller compares to the
/// domain's expected `next_offset`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageAppend {
    pub bytes_written: u64,
    pub next_offset: u64,
}

/// Stores and retrieves uploaded file blobs by key.
#[async_trait]
pub trait StoragePort: Send + Sync {
    /// Store `data` under `key` with the given `mime` type.
    ///
    /// # Errors
    /// [`PortError`] when the write fails.
    async fn put(&self, key: &str, data: &[u8], mime: &str) -> Result<(), PortError>;

    /// Fetch the bytes stored under `key`.
    ///
    /// # Errors
    /// [`PortError`] when the object is missing or the read fails.
    async fn get(&self, key: &str) -> Result<Vec<u8>, PortError>;

    /// Whether the blob exists under `key` — the evidence forensics view's
    /// missing-artifact check (CXA-F241). Default probes via [`Self::get`]
    /// and discards the bytes; adapters with a cheap existence check
    /// override it.
    async fn exists(&self, key: &str) -> bool {
        self.get(key).await.is_ok()
    }

    /// Append `bytes` at `offset`, durably, only when the object's current
    /// length equals `offset` (the adapter enforces the contiguous-offset
    /// invariant atomically, so a retried append cannot interleave).
    ///
    /// Default returns [`PortError::Backend`] `"append unsupported"` — S3 has
    /// no append today and gets a real multipart implementation in CXA-F492
    /// [3/3]. Surfacing `unsupported` is deliberate: the use case must not
    /// pretend a chunk was stored when the adapter cannot store it.
    ///
    /// # Errors
    /// [`PortError`] on an unsupported adapter, an offset mismatch, or a
    /// failed write.
    async fn append(
        &self,
        _key: &str,
        _offset: u64,
        _bytes: &[u8],
        _mime: &str,
    ) -> Result<StorageAppend, PortError> {
        Err(PortError::Backend("append unsupported".to_owned()))
    }

    /// Current byte length of `key`, or `None` when it does not exist.
    ///
    /// Default derives a coarse answer from [`Self::exists`]: `None` when
    /// absent, `Some(0)` when present (unknown length). This keeps adapters
    /// that predate resumable uploads compiling while giving the upload use
    /// case an explicit "length unknown" signal instead of a lie. Real
    /// `LocalStorage`/S3 overrides land in [3/3].
    ///
    /// # Errors
    /// [`PortError`] when the backend cannot answer.
    async fn size(&self, key: &str) -> Result<Option<u64>, PortError> {
        Ok(if self.exists(key).await {
            Some(0)
        } else {
            None
        })
    }
}
