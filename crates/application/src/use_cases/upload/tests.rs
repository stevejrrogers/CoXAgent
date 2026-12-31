//! Pure use-case tests for CXA-F492. No server, no real network, no host
//! harness: in-memory fakes of the two ports, real aggregate, `#[tokio::test]`
//! only because the port traits are async (the use case's logic is pure
//! decisions over the fake-provided data).

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use coxagent_domain::upload::{UploadFingerprint, UploadId, UploadKey, UploadSession, UploadState};
use coxagent_domain::DomainError;

use crate::error::{AppError, PortError};
use crate::ports::outbound::{
    StorageAppend, StoragePort, UploadSessionRecord, UploadSessionStorePort,
};

use super::{
    upload_error_code, AbortUploadUseCase, PutUploadCommand, PutUploadOutcome, PutUploadUseCase,
    ResumeUploadUseCase,
};

// ---------------------------------------------------------------------------
// In-memory fakes — the same contract the production adapters will implement.
// ---------------------------------------------------------------------------

#[derive(Default)]
struct FakeStorage {
    blobs: Mutex<HashMap<String, Vec<u8>>>,
    append_calls: Mutex<u32>,
    put_calls: Mutex<u32>,
    fail_append: Mutex<bool>,
}

impl FakeStorage {
    fn bytes(&self, key: &str) -> Option<Vec<u8>> {
        self.blobs.lock().expect("lock").get(key).cloned()
    }

    fn set_fail_append(&self, fail: bool) {
        *self.fail_append.lock().expect("lock") = fail;
    }
}

#[async_trait]
impl StoragePort for FakeStorage {
    async fn put(&self, key: &str, data: &[u8], _mime: &str) -> Result<(), PortError> {
        *self.put_calls.lock().expect("lock") += 1;
        self.blobs
            .lock()
            .expect("lock")
            .insert(key.to_owned(), data.to_vec());
        Ok(())
    }

    async fn get(&self, key: &str) -> Result<Vec<u8>, PortError> {
        self.blobs
            .lock()
            .expect("lock")
            .get(key)
            .cloned()
            .ok_or_else(|| PortError::NotFound(key.to_owned()))
    }

    async fn append(
        &self,
        key: &str,
        offset: u64,
        bytes: &[u8],
        _mime: &str,
    ) -> Result<StorageAppend, PortError> {
        if *self.fail_append.lock().expect("lock") {
            return Err(PortError::Backend("disk full".to_owned()));
        }
        *self.append_calls.lock().expect("lock") += 1;
        let mut blobs = self.blobs.lock().expect("lock");
        let blob = blobs.entry(key.to_owned()).or_default();
        if blob.len() as u64 != offset {
            return Err(PortError::Conflict(format!(
                "object length {} does not match append offset {offset}",
                blob.len()
            )));
        }
        blob.extend_from_slice(bytes);
        Ok(StorageAppend {
            bytes_written: bytes.len() as u64,
            next_offset: blob.len() as u64,
        })
    }

    async fn size(&self, key: &str) -> Result<Option<u64>, PortError> {
        Ok(self
            .blobs
            .lock()
            .expect("lock")
            .get(key)
            .map(|b| b.len() as u64))
    }
}

#[derive(Default)]
struct FakeSessionStore {
    records: Mutex<HashMap<String, UploadSessionRecord>>,
    save_calls: Mutex<u32>,
}

#[async_trait]
impl UploadSessionStorePort for FakeSessionStore {
    async fn load(&self, id: &UploadId) -> Result<Option<UploadSessionRecord>, PortError> {
        Ok(self.records.lock().expect("lock").get(id.as_str()).cloned())
    }

    async fn save(
        &self,
        session: &UploadSession,
        expected_revision: Option<i64>,
    ) -> Result<i64, PortError> {
        *self.save_calls.lock().expect("lock") += 1;
        let mut records = self.records.lock().expect("lock");
        let current = records.get(session.id().as_str()).map(|r| r.revision);
        let expected = expected_revision.unwrap_or(0);
        if current.unwrap_or(0) != expected {
            return Err(PortError::Conflict(format!(
                "session revision moved: expected {expected}, stored {current:?}"
            )));
        }
        let next = current.unwrap_or(0) + 1;
        records.insert(
            session.id().as_str().to_owned(),
            UploadSessionRecord {
                session: session.clone(),
                revision: next,
            },
        );
        Ok(next)
    }

    async fn remove(&self, id: &UploadId) -> Result<(), PortError> {
        self.records.lock().expect("lock").remove(id.as_str());
        Ok(())
    }
}

fn command(id: &str, offset: Option<u64>, bytes: &[u8]) -> PutUploadCommand {
    PutUploadCommand {
        upload_id: UploadId::new(id).expect("id"),
        project: "proj".to_owned(),
        owner: "alice".to_owned(),
        target: UploadKey::new(format!("uploads/proj/{id}.bin").as_str()).expect("key"),
        content_type: "application/octet-stream".to_owned(),
        expected_size: 11,
        offset,
        bytes: bytes.to_vec(),
        expected_sha256: Some(
            UploadFingerprint::of_bytes(b"hello world")
                .as_str()
                .to_owned(),
        ),
    }
}

fn use_case<'a>(storage: &'a FakeStorage, sessions: &'a FakeSessionStore) -> PutUploadUseCase<'a> {
    PutUploadUseCase::new(storage, sessions)
}

// ---------------------------------------------------------------------------
// Happy path.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn first_chunk_creates_session_writes_bytes_and_returns_created() {
    let storage = FakeStorage::default();
    let sessions = FakeSessionStore::default();
    let receipt = use_case(&storage, &sessions)
        .execute(command("up-1", None, b"hello world"), 1_000)
        .await
        .expect("first write succeeds");

    assert_eq!(receipt.outcome, PutUploadOutcome::Created);
    assert_eq!(receipt.next_offset, 11);
    assert_eq!(receipt.received_size, 11);
    assert!(!receipt.receipt.already_committed);
    assert_eq!(
        storage.bytes("uploads/proj/up-1.bin").as_deref(),
        Some(b"hello world".as_slice()),
        "the canonical object exists exactly once"
    );
    assert_eq!(*storage.put_calls.lock().expect("lock"), 1);
    assert_eq!(storage.blobs.lock().expect("lock").len(), 1);

    let saved = sessions
        .load(&UploadId::new("up-1").expect("id"))
        .await
        .expect("load")
        .expect("session was persisted");
    assert!(matches!(
        saved.session.state(),
        UploadState::Committed { size: 11, .. }
    ));
    assert_eq!(saved.session.next_offset(), 11);
}

#[tokio::test]
async fn repeating_the_same_part_key_is_a_pure_no_op() {
    let storage = FakeStorage::default();
    let sessions = FakeSessionStore::default();
    let uc = use_case(&storage, &sessions);
    let first = uc
        .execute(command("up-1", Some(0), b"hello world"), 1_000)
        .await
        .expect("first");
    assert_eq!(first.outcome, PutUploadOutcome::Created);
    let put_calls = *storage.put_calls.lock().expect("lock");
    let save_calls = *sessions.save_calls.lock().expect("lock");

    let replay = uc
        .execute(command("up-1", Some(0), b"hello world"), 1_001)
        .await
        .expect("replay succeeds, no error");

    assert_eq!(replay.outcome, PutUploadOutcome::AlreadyCommitted);
    assert!(replay.receipt.already_committed);
    assert_eq!(replay.next_offset, first.next_offset);
    assert_eq!(replay.receipt.key, first.receipt.key);
    assert_eq!(replay.receipt.sha256, first.receipt.sha256);
    assert_eq!(
        storage.bytes("uploads/proj/up-1.bin").as_deref(),
        Some(b"hello world".as_slice())
    );
    assert_eq!(storage.blobs.lock().expect("lock").len(), 1);
    assert_eq!(
        *storage.put_calls.lock().expect("lock"),
        put_calls,
        "no second write for a committed replay"
    );
    assert_eq!(
        *sessions.save_calls.lock().expect("lock"),
        save_calls,
        "no session mutation for a committed replay"
    );
}

#[tokio::test]
async fn resuming_from_the_stored_offset_appends_once_and_duplicate_chunk_is_a_no_op() {
    let storage = FakeStorage::default();
    let sessions = FakeSessionStore::default();
    let uc = use_case(&storage, &sessions);

    let first = uc
        .execute(command("up-1", Some(0), b"hello"), 1_000)
        .await
        .expect("first chunk");
    assert_eq!(first.outcome, PutUploadOutcome::Created);
    assert_eq!(first.next_offset, 5);
    assert!(!first.receipt.already_committed);

    let second = uc
        .execute(command("up-1", Some(5), b" world"), 1_001)
        .await
        .expect("second chunk");
    assert_eq!(second.outcome, PutUploadOutcome::Resumed);
    assert_eq!(second.next_offset, 11);
    assert!(!second.receipt.already_committed);
    assert_eq!(
        storage.bytes("uploads/proj/up-1.bin").as_deref(),
        Some(b"hello world".as_slice())
    );
    assert_eq!(*storage.append_calls.lock().expect("lock"), 1);
    assert_eq!(storage.blobs.lock().expect("lock").len(), 1);

    // Exactly-once: retrying the *second* chunk must not append it twice.
    let replay = uc
        .execute(command("up-1", Some(5), b" world"), 1_002)
        .await
        .expect("replay succeeds");
    assert_eq!(replay.next_offset, 11);
    assert_eq!(
        storage.bytes("uploads/proj/up-1.bin").as_deref(),
        Some(b"hello world".as_slice()),
        "duplicate chunk must not corrupt the object"
    );
    assert_eq!(*storage.append_calls.lock().expect("lock"), 1);
    assert_eq!(
        sessions
            .load(&UploadId::new("up-1").expect("id"))
            .await
            .expect("load")
            .expect("exists")
            .session
            .received_size(),
        11
    );
}

#[tokio::test]
async fn resume_use_case_reports_next_offset_and_completion() {
    let storage = FakeStorage::default();
    let sessions = FakeSessionStore::default();
    let uc = use_case(&storage, &sessions);
    uc.execute(command("up-1", Some(0), b"hello"), 1_000)
        .await
        .expect("partial");

    let progress = ResumeUploadUseCase::new(&sessions)
        .execute(&UploadId::new("up-1").expect("id"))
        .await
        .expect("resume");
    assert_eq!(progress.state, "receiving");
    assert_eq!(progress.next_offset, 5);
    assert_eq!(progress.received_size, 5);
    assert!(!progress.complete);

    uc.execute(command("up-1", Some(5), b" world"), 1_001)
        .await
        .expect("finish");
    let done = ResumeUploadUseCase::new(&sessions)
        .execute(&UploadId::new("up-1").expect("id"))
        .await
        .expect("resume committed");
    assert_eq!(done.state, "committed");
    assert!(done.complete);
    assert_eq!(done.next_offset, 11);
}

#[tokio::test]
async fn abort_is_the_inverse_and_a_replayed_abort_is_safe() {
    let storage = FakeStorage::default();
    let sessions = FakeSessionStore::default();
    let uc = use_case(&storage, &sessions);
    uc.execute(command("up-1", Some(0), b"hello"), 1_000)
        .await
        .expect("partial");

    let abort = AbortUploadUseCase::new(&sessions);
    abort
        .execute(&UploadId::new("up-1").expect("id"), 1_001)
        .await
        .expect("abort");
    abort
        .execute(&UploadId::new("up-1").expect("id"), 1_002)
        .await
        .expect("abort is idempotent");

    let progress = ResumeUploadUseCase::new(&sessions)
        .execute(&UploadId::new("up-1").expect("id"))
        .await
        .expect("resume");
    assert_eq!(progress.state, "aborted");
    assert!(uc
        .execute(command("up-1", Some(5), b" world"), 1_003)
        .await
        .expect_err("aborted session cannot resume")
        .to_string()
        .contains("not resumable"));
}

// ---------------------------------------------------------------------------
// Error paths.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn offset_gap_is_rejected_without_writing_bytes() {
    let storage = FakeStorage::default();
    let sessions = FakeSessionStore::default();
    let err = use_case(&storage, &sessions)
        .execute(command("up-1", Some(7), b"hello"), 1_000)
        .await
        .expect_err("gap rejected");
    assert_eq!(upload_error_code(&err), "offset_mismatch");
    assert!(matches!(
        err,
        AppError::Domain(DomainError::UploadOffsetMismatch {
            expected: 0,
            got: 7
        })
    ));
    assert_eq!(*storage.put_calls.lock().expect("lock"), 0);
    assert!(storage.blobs.lock().expect("lock").is_empty());
    // The write-ahead session exists and is resumable at 0.
    let saved = sessions
        .load(&UploadId::new("up-1").expect("id"))
        .await
        .expect("load")
        .expect("write-ahead session");
    assert_eq!(saved.session.next_offset(), 0);
}

#[tokio::test]
async fn same_key_with_different_bytes_is_a_key_conflict() {
    let storage = FakeStorage::default();
    let sessions = FakeSessionStore::default();
    let uc = use_case(&storage, &sessions);
    uc.execute(command("up-1", Some(0), b"hello"), 1_000)
        .await
        .expect("first");
    let err = uc
        .execute(command("up-1", Some(0), b"HELLO"), 1_001)
        .await
        .expect_err("same offset + different bytes conflicts");
    assert_eq!(upload_error_code(&err), "key_conflict");
    assert_eq!(
        storage.bytes("uploads/proj/up-1.bin").as_deref(),
        Some(b"hello".as_slice()),
        "never overwrite with conflicting bytes"
    );
}

#[tokio::test]
async fn unsafe_target_is_rejected_before_any_write() {
    let storage = FakeStorage::default();
    let sessions = FakeSessionStore::default();
    let mut cmd = command("up-1", None, b"hello");
    cmd.target = UploadKey::new("etc/passwd").expect("valid relative key");
    let err = use_case(&storage, &sessions)
        .execute(cmd, 1_000)
        .await
        .expect_err("namespace conflict");
    assert_eq!(upload_error_code(&err), "key_conflict");
    assert!(storage.blobs.lock().expect("lock").is_empty());
    assert_eq!(*storage.put_calls.lock().expect("lock"), 0);
}

#[tokio::test]
async fn storage_failure_surfaces_typed_error_and_leaves_resumable_session() {
    let storage = FakeStorage::default();
    let sessions = FakeSessionStore::default();
    let uc = use_case(&storage, &sessions);
    uc.execute(command("up-1", Some(0), b"hello"), 1_000)
        .await
        .expect("first chunk committed");
    storage.set_fail_append(true);
    let err = uc
        .execute(command("up-1", Some(5), b" world"), 1_001)
        .await
        .expect_err("adapter failure");
    assert_eq!(upload_error_code(&err), "storage_unavailable");
    // The failed chunk was not persisted: the session still expects offset 5.
    let saved = sessions
        .load(&UploadId::new("up-1").expect("id"))
        .await
        .expect("load")
        .expect("session");
    assert_eq!(saved.session.next_offset(), 5);
    assert_eq!(saved.session.received_size(), 5);
}

#[tokio::test]
async fn fingerprint_mismatch_at_commit_is_a_typed_conflict_not_a_false_success() {
    let storage = FakeStorage::default();
    let sessions = FakeSessionStore::default();
    let uc = use_case(&storage, &sessions);
    let mut cmd = command("up-1", None, b"hello world");
    cmd.expected_sha256 = Some(
        UploadFingerprint::of_bytes(b"different bytes")
            .as_str()
            .to_owned(),
    );
    let err = uc
        .execute(cmd, 1_000)
        .await
        .expect_err("whole-object fingerprint must match the bytes");
    assert_eq!(upload_error_code(&err), "key_conflict");
    let saved = sessions
        .load(&UploadId::new("up-1").expect("id"))
        .await
        .expect("load")
        .expect("session");
    assert!(
        !saved.session.is_complete(),
        "a fingerprint mismatch must not commit"
    );
}

#[tokio::test]
async fn resume_of_unknown_upload_is_not_found_and_abort_of_unknown_is_not_found() {
    let sessions = FakeSessionStore::default();
    let missing = UploadId::new("nope").expect("id");
    let err = ResumeUploadUseCase::new(&sessions)
        .execute(&missing)
        .await
        .expect_err("unknown id");
    assert_eq!(upload_error_code(&err), "upload_not_found");

    let err = AbortUploadUseCase::new(&sessions)
        .execute(&missing, 1)
        .await
        .expect_err("unknown id");
    assert_eq!(upload_error_code(&err), "upload_not_found");
}
