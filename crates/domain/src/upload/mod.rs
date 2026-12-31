//! `upload` bounded context — idempotent, resumable upload write path
//! (CXA-F492 [1/3], domain + use-case slice of CXA-F473).
//!
//! The invariant this module exists for: **a repeated upload of the same
//! chunk/part key is a no-op, never a duplicate and never an error.** It is
//! expressed by [`UploadPartKey`] and guarded by
//! [`UploadSession::apply_chunk`] as a pure rule.
//!
//! Nothing here does IO: no serde, no tokio, no storage. The application layer
//! supplies the clock and the adapter-provided part listing; the aggregate
//! decides what should happen. The `terminal_state` contract test proves the
//! pure, zero-dependency surface.

mod id;
mod part;
mod session;
mod sha256;

pub use id::{UploadFingerprint, UploadId, UploadKey};
pub use part::{ChunkAcceptance, UploadPartKey, UploadReceipt};
pub use session::{
    AcceptedPart, ResumableState, UploadSession, UploadSessionSnapshot, UploadState,
};
pub use sha256::sha256_hex;
