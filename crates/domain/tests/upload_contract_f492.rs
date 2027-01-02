//! Module documentation for `crates/domain/tests/upload_contract_f492.rs`.
//!
//! This file is part of the CXA-C049 documentation ratchet: every
//! source file carries an inner-doc header so the debt sweep can
//! distinguish documented modules from orphaned ones.

#![allow(clippy::expect_used)] // tests: panic on impossible fixture errors
//! CXA-F492 [1/3] — contract test for the pure upload write-path core.
//! Mirror of the terminal_state contract style (CXA-B252): std-only, pure,
//! zero IO, no serde/tokio. Locks the invariant the upload fix is about:
//! repeating the same part key is a no-op that leaves one stored part.

use coxagent_domain::upload::{
    sha256_hex, ChunkAcceptance, UploadFingerprint, UploadId, UploadKey, UploadPartKey,
    UploadSession, UploadState,
};
use coxagent_domain::DomainError;

fn new_session(id: &str, size: u64) -> UploadSession {
    UploadSession::start(
        UploadId::new(id).expect("valid id"),
        "project",
        "owner",
        UploadKey::new(format!("uploads/CXA-F492/{id}.bin").as_str()).expect("valid key"),
        size,
        "application/octet-stream",
        1_000,
        3_600,
    )
    .expect("session starts")
}

#[test]
fn same_part_key_replayed_leaves_exactly_one_stored_part_and_succeeds() {
    let mut s = new_session("retry-key", 11);
    let part = UploadPartKey::new(
        UploadId::new("retry-key").expect("id"),
        UploadKey::new("uploads/CXA-F492/retry-key.bin").expect("key"),
        0,
    );
    assert_eq!(part.offset(), 0);
    assert_eq!(part.upload_id().as_str(), "retry-key");
    assert_eq!(
        s.apply_chunk(0, b"hello world", 1_001),
        Ok(ChunkAcceptance::Appended { next_offset: 11 })
    );
    assert_eq!(
        s.apply_chunk(0, b"hello world", 1_002),
        Ok(ChunkAcceptance::AlreadyApplied { next_offset: 11 }),
        "the repeated key must be a no-op, not an error"
    );
    assert_eq!(s.received_size(), 11, "one stored part, not two");
    assert_eq!(
        s.state(),
        &UploadState::Receiving {
            next_offset: 11,
            chunks: 1
        }
    );
}

#[test]
fn full_upload_is_one_receipt_across_retries() {
    let mut s = new_session("commit-key", 11);
    s.apply_chunk(0, b"hello world", 1_001).expect("append");
    let fp = UploadFingerprint::of_bytes(b"hello world");
    let first = s
        .complete(
            UploadKey::new("uploads/CXA-F492/commit-key.bin").expect("key"),
            11,
            fp.clone(),
            "etag-1",
            1_002,
        )
        .expect("commit");
    let replay = s
        .complete(
            UploadKey::new("uploads/CXA-F492/commit-key.bin").expect("key"),
            11,
            fp,
            "etag-1",
            1_003,
        )
        .expect("replay");
    assert!(!first.already_committed);
    assert!(replay.already_committed);
    assert_eq!(replay.sha256, first.sha256);
    assert_eq!(replay.key, first.key);
    assert_eq!(replay.size, first.size);
    assert_eq!(replay.etag, first.etag);
    assert_eq!(first.sha256.as_str(), sha256_hex(b"hello world"));
}

#[test]
fn conflicting_bytes_at_a_committed_offset_are_typed_not_overwritten() {
    let mut s = new_session("conflict-key", 5);
    s.apply_chunk(0, b"hello", 1_001).expect("append");
    assert_eq!(
        s.apply_chunk(0, b"jello", 1_002),
        Err(DomainError::UploadKeyConflict),
        "same key + different bytes must conflict, not silently replace"
    );
}

#[test]
fn resume_projection_points_at_the_next_contiguous_offset() {
    let mut s = new_session("resume-key", 10);
    s.apply_chunk(0, b"hello", 1_001).expect("append");
    let view = s.resumable();
    assert_eq!(view.next_offset, 5);
    assert_eq!(view.received_size, 5);
    assert_eq!(view.expected_size, 10);
    assert_eq!(
        s.apply_chunk(5, b"world", 1_002),
        Ok(ChunkAcceptance::Appended { next_offset: 10 })
    );
}
