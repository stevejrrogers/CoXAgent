//! CXA-F497 evidence-contract gate — pure over the release-verification
//! manifest types. No server, binary, fixture or network: this test proves the
//! evidence contract itself is fail-closed, so a green report cannot be
//! accidentally or dishonestly produced from red/unrun/partial gates.

// Test fixtures intentionally serialize/parse trusted manifests with
// `.expect(...)`: a failure here is a genuine contract violation, not a
// recoverable runtime error.
#![allow(clippy::expect_used)]

use coxagent_application::rc_verification::{
    evaluate, Candidate, EvidenceManifest, Gate, GateStatus, Runner, Verdict,
};

fn candidate() -> Candidate {
    Candidate {
        git_sha: "9847ae570e0e93f2d8d4179dfa537efb31504805".into(),
        cargo_version: "2.38.0".into(),
        binary_sha256: "a04afb93f73cd5696fdd659eb992c338e020ade0471d22c4b5970f4344ae2cef"
            .into(),
        fixture_sha256: "fixture-inputs-hash".into(),
        dirty_worktree: false,
    }
}

fn gate(id: &str, status: GateStatus) -> Gate {
    Gate {
        id: id.into(),
        name: format!("gate {id}"),
        status,
        reason: match status {
            GateStatus::Pass => "all assertions passed".into(),
            GateStatus::Fail => "named regression".into(),
            GateStatus::Unrun => "not executed".into(),
        },
        command: "cargo test".into(),
        exit_code: Some(0),
        passed: 1,
        failed: 0,
        skipped: 0,
        artifact_paths: vec![],
    }
}

fn manifest(gates: Vec<Gate>, verdict: Verdict) -> EvidenceManifest {
    EvidenceManifest {
        ticket: "CXA-F497".into(),
        candidate: candidate(),
        runner: Runner {
            command: "verify-release-candidate.sh".into(),
            started_at: "2026-01-01T00:00:00Z".into(),
            finished_at: "2026-01-01T00:01:00Z".into(),
            exit_code: 0,
            passed: 1,
            failed: 0,
            skipped: 0,
            artifact_paths: vec![],
        },
        gates,
        verdict,
    }
}

#[test]
fn all_pass_is_go_and_round_trips_as_json() {
    let m = manifest(vec![gate("store-auth", GateStatus::Pass)], Verdict::Go);
    assert_eq!(m.computed_verdict(), Verdict::Go);
    assert!(m.verdict_is_consistent());
    assert!(m.blocking_gates().is_empty());

    let json = serde_json::to_string(&m).expect("serialize manifest");
    let back: EvidenceManifest = serde_json::from_str(&json).expect("parse manifest");
    assert_eq!(back, m);
    assert!(json.contains("\"status\":\"pass\""));
    assert!(json.contains("\"verdict\":\"go\""));
}

#[test]
fn a_failed_gate_is_no_go_and_names_the_failure() {
    let m = manifest(
        vec![
            gate("store-auth", GateStatus::Pass),
            gate("local-v1", GateStatus::Fail),
        ],
        Verdict::NoGo,
    );
    assert_eq!(m.computed_verdict(), Verdict::NoGo);
    let blocked = m.blocking_gates();
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].id, "local-v1");
    assert_eq!(blocked[0].status, GateStatus::Fail);
    assert!(m.verdict_is_consistent());
}

#[test]
fn an_unrun_gate_is_not_a_pass_and_blocks_the_candidate() {
    let m = manifest(
        vec![
            gate("store-auth", GateStatus::Pass),
            gate("local-v1", GateStatus::Unrun),
        ],
        Verdict::NoGo,
    );
    assert_eq!(m.computed_verdict(), Verdict::NoGo);
    assert_eq!(m.blocking_gates()[0].status, GateStatus::Unrun);
}

#[test]
fn empty_or_unidentified_evidence_is_never_go() {
    let empty = manifest(vec![], Verdict::NoGo);
    assert_eq!(empty.computed_verdict(), Verdict::NoGo);

    let mut unidentified = manifest(vec![gate("store-auth", GateStatus::Pass)], Verdict::Go);
    unidentified.candidate.git_sha.clear();
    assert!(!unidentified.candidate_is_identified());
    assert_eq!(unidentified.computed_verdict(), Verdict::NoGo);
    assert!(!unidentified.verdict_is_consistent());
}

#[test]
fn a_declared_go_cannot_hide_a_red_gate() {
    let m = manifest(
        vec![
            gate("store-auth", GateStatus::Pass),
            gate("local-v1", GateStatus::Fail),
        ],
        Verdict::Go,
    );
    assert_eq!(m.computed_verdict(), Verdict::NoGo);
    assert!(!m.verdict_is_consistent());
}

#[test]
fn the_pure_evaluator_is_fail_closed_for_every_non_pass() {
    let c = candidate();
    for status in [GateStatus::Fail, GateStatus::Unrun] {
        assert_eq!(evaluate(&c, &[gate("g", status)]), Verdict::NoGo);
    }
    assert_eq!(evaluate(&c, &[gate("g", GateStatus::Pass)]), Verdict::Go);
    assert_eq!(evaluate(&c, &[]), Verdict::NoGo);
}

#[test]
fn deserializing_an_unrun_gate_keeps_it_distinct_from_a_pass() {
    let parsed: Gate = serde_json::from_str(
        r#"{
            "id":"local-v1",
            "name":"local v1 workflow",
            "status":"unrun",
            "reason":"not started",
            "command":"cd e2e && npx playwright test",
            "exit_code":null,
            "passed":0,
            "failed":0,
            "skipped":0,
            "artifact_paths":[]
        }"#,
    )
    .expect("parse unrun gate");
    assert_eq!(parsed.status, GateStatus::Unrun);
    assert_ne!(parsed.status, GateStatus::Pass);
}
