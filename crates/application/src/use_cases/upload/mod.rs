//! Upload write-path use cases (CXA-F492 [1/3]): the pure application layer
//! over the [`UploadSession`] aggregate and two outbound ports.
//!
//! - [`PutUploadUseCase`] — the single idempotent "put one chunk/body" use
//!   case. It loads the session, asks the aggregate what should happen, calls
//!   [`StoragePort`] for bytes, and persists the session through
//!   [`UploadSessionStorePort`] with CAS semantics. A repeated part key is a
//!   no-op in the domain *before* any storage write, so retries never mint
//!   duplicate objects or metadata.
//! - [`ResumeUploadUseCase`] — the resumable progress read.
//! - [`AbortUploadUseCase`] — the inverse/cleanup.
//!
//! No IO lives here: ports only. The handler supplies the trusted clock
//! (`now_unix`) and the request data; tests supply in-memory fakes.

mod errors;
mod put;

pub use errors::upload_error_code;
pub use put::{
    AbortUploadUseCase, PutUploadCommand, PutUploadOutcome, PutUploadReceipt, PutUploadUseCase,
    ResumeUploadUseCase, UploadProgress, UPLOAD_SESSION_TTL_SECS,
};

#[cfg(test)]
mod tests;
