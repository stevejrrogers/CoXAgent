//! Unit tests for the pure `UploadSession` aggregate.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use super::*;

fn session() -> UploadSession {
    UploadSession::start(
        UploadId::new("upload-1").expect("id"),
        "proj",
        "owner",
        UploadKey::new("uploads/CXA-F492/a.bin").expect("key"),
        10,
        "application/octet-stream",
        1_000,
        60,
    )
    .expect("starts")
}

#[test]
fn starts_initiated_at_offset_zero() {
    let s = session();
    assert_eq!(s.state(), &UploadState::Initiated);
    assert_eq!(s.next_offset(), 0);
    assert!(!s.is_complete());
    assert_eq!(s.received_size(), 0);
    assert_eq!(s.resumable().expected_size, 10);
}

#[test]
fn repeated_part_is_a_no_op_and_exactly_one_part_is_kept() {
    let mut s = session();
    let first = s.apply_chunk(0, b"hello", 1_001).expect("append");
    let replay = s.apply_chunk(0, b"hello", 1_002).expect("replay");
    assert_eq!(first, ChunkAcceptance::Appended { next_offset: 5 });
    assert_eq!(replay, ChunkAcceptance::AlreadyApplied { next_offset: 5 });
    assert_eq!(s.received_size(), 5);
    assert_eq!(
        s.state(),
        &UploadState::Receiving {
            next_offset: 5,
            chunks: 1
        },
        "one stored part despite the repeated key"
    );
    assert_eq!(s.accepted.len(), 1);
}

#[test]
fn same_offset_with_different_bytes_is_a_key_conflict_not_an_overwrite() {
    let mut s = session();
    s.apply_chunk(0, b"hello", 1_001).expect("append");
    assert_eq!(
        s.apply_chunk(0, b"HELLO", 1_002),
        Err(DomainError::UploadKeyConflict)
    );
    assert_eq!(s.received_size(), 5, "state untouched by conflict");
}

#[test]
fn offsets_are_contiguous_and_monotonic() {
    let mut s = session();
    assert_eq!(
        s.apply_chunk(3, b"x", 1_001),
        Err(DomainError::UploadOffsetMismatch {
            expected: 0,
            got: 3
        })
    );
    assert_eq!(
        s.apply_chunk(0, b"hello", 1_001),
        Ok(ChunkAcceptance::Appended { next_offset: 5 })
    );
    assert_eq!(
        s.apply_chunk(6, b"x", 1_002),
        Err(DomainError::UploadOffsetMismatch {
            expected: 5,
            got: 6
        })
    );
    assert_eq!(
        s.apply_chunk(5, b"world", 1_003),
        Ok(ChunkAcceptance::Appended { next_offset: 10 })
    );
    assert_eq!(
        s.apply_chunk(10, b"!", 1_004),
        Err(DomainError::UploadOffsetMismatch {
            expected: 10,
            got: 10
        }),
        "no bytes past the expected size"
    );
}

#[test]
fn apply_part_guards_the_session_and_is_idempotent_by_part_key() {
    let mut s = session();
    let part = UploadPartKey::new(
        UploadId::new("upload-1").expect("id"),
        UploadKey::new("uploads/CXA-F492/a.bin").expect("key"),
        0,
    );
    assert_eq!(
        s.apply_part(&part, b"helloworld", 1_001),
        Ok(ChunkAcceptance::Appended { next_offset: 10 })
    );
    assert_eq!(
        s.apply_part(&part, b"helloworld", 1_002),
        Ok(ChunkAcceptance::AlreadyApplied { next_offset: 10 })
    );
    let wrong_upload = UploadPartKey::new(
        UploadId::new("upload-2").expect("id"),
        UploadKey::new("uploads/CXA-F492/a.bin").expect("key"),
        0,
    );
    assert_eq!(
        s.apply_part(&wrong_upload, b"helloworld", 1_003),
        Err(DomainError::UploadKeyConflict)
    );
}

#[test]
fn complete_is_idempotent_and_replays_the_same_receipt() {
    let mut s = session();
    s.apply_chunk(0, b"helloworld", 1_001).expect("append");
    let fp = UploadFingerprint::of_bytes(b"helloworld");
    let first = s
        .complete(
            UploadKey::new("uploads/CXA-F492/a.bin").expect("key"),
            10,
            fp.clone(),
            "etag-1",
            1_002,
        )
        .expect("commit");
    assert!(!first.already_committed);
    let replay = s
        .complete(
            UploadKey::new("uploads/CXA-F492/a.bin").expect("key"),
            10,
            fp,
            "etag-ignored",
            1_003,
        )
        .expect("replay");
    assert!(replay.already_committed);
    assert_eq!(replay.key, first.key);
    assert_eq!(replay.etag, "etag-1", "stored etag, not the replay's");
    assert_eq!(s.next_offset(), 10);
}

#[test]
fn complete_requires_all_bytes_and_the_canonical_target() {
    let mut s = session();
    s.apply_chunk(0, b"short", 1_001).expect("append");
    let fp = UploadFingerprint::of_bytes(b"short");
    assert_eq!(
        s.complete(
            UploadKey::new("uploads/CXA-F492/a.bin").expect("key"),
            5,
            fp.clone(),
            "etag",
            1_002
        ),
        Err(DomainError::UploadOffsetMismatch {
            expected: 10,
            got: 5
        })
    );
    // Complete the bytes, then prove the target key is immutable.
    s.apply_chunk(5, b"world", 1_002).expect("rest");
    assert_eq!(
        s.complete(
            UploadKey::new("uploads/CXA-F492/other.bin").expect("key"),
            10,
            fp,
            "etag",
            1_003
        ),
        Err(DomainError::UploadKeyConflict)
    );
}

#[test]
fn no_bytes_after_commit_abort_or_expiry() {
    let mut s = session();
    s.apply_chunk(0, b"helloworld", 1_001).expect("all");
    s.complete(
        UploadKey::new("uploads/CXA-F492/a.bin").expect("key"),
        10,
        UploadFingerprint::of_bytes(b"helloworld"),
        "etag",
        1_002,
    )
    .expect("commit");
    assert_eq!(
        s.apply_chunk(10, b"!", 1_003),
        Err(DomainError::UploadAlreadyCommitted)
    );
    assert_eq!(
        s.abort(1_003),
        Err(DomainError::UploadAlreadyCommitted),
        "a committed session cannot be aborted"
    );

    let mut aborted = session();
    aborted.abort(1_001).expect("abort");
    assert_eq!(
        aborted.apply_chunk(0, b"helloworld", 1_002),
        Err(DomainError::UploadNotResumable)
    );

    let mut expiring = session();
    assert_eq!(
        expiring.apply_chunk(0, b"x", 1_061),
        Err(DomainError::UploadExpired)
    );
}

#[test]
fn abort_is_idempotent_and_resume_projection_tracks_state() {
    let mut s = session();
    s.abort(1_001).expect("abort");
    s.abort(1_002).expect("abort again");
    let view = s.resumable();
    assert_eq!(view.state, UploadState::Aborted);
    assert_eq!(view.next_offset, 0);
    assert_eq!(view.target.target_key(), "uploads/CXA-F492/a.bin");
}
