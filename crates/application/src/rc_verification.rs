//! Release-candidate verification evidence (CXA-F497) — the pure contract
//! behind `docs/evidence/CXA-F497.json`.
//!
//! The release gate is only as honest as its evidence: a candidate is a `go`
//! only when every required gate has a recorded pass. An unrun gate is not a
//! pass (`unrun` blocks release), and a failing or unrecorded gate blocks
//! release too — "mostly verified" is not a verdict. These types model the
//! evidence bundle and [`evaluate`] computes the verdict purely, with no IO,
//! so the rule is unit-testable without a server, binary or fixture.

use serde::{Deserialize, Serialize};

/// Outcome of one verification gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GateStatus {
    Pass,
    Fail,
    /// Never treated as pass: an unrun gate blocks the release candidate.
    Unrun,
}

/// Immutable identity of the release candidate under verification.
///
/// Evidence must not drift from what was actually tested: the git commit, the
/// workspace version and the built binary hash are all captured, so a later
/// rerun can prove it exercised the same artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub git_sha: String,
    pub cargo_version: String,
    pub binary_sha256: String,
    /// Hash of the hermetic e2e fixture inputs (scripts, configs, fixtures).
    pub fixture_sha256: String,
    pub dirty_worktree: bool,
}

/// One attributable gate result with its exact command and artifacts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gate {
    pub id: String,
    pub name: String,
    pub status: GateStatus,
    /// Human-readable attribution: what passed, or why it failed/was unrun.
    pub reason: String,
    pub command: String,
    pub exit_code: Option<i32>,
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    #[serde(default)]
    pub artifact_paths: Vec<String>,
}

/// One gate-run record as emitted in the evidence manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Runner {
    pub command: String,
    pub started_at: String,
    pub finished_at: String,
    pub exit_code: i32,
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    #[serde(default)]
    pub artifact_paths: Vec<String>,
}

/// The machine-readable evidence bundle (`docs/evidence/CXA-F497.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceManifest {
    pub ticket: String,
    pub candidate: Candidate,
    pub runner: Runner,
    pub gates: Vec<Gate>,
    #[serde(default)]
    pub verdict: Verdict,
}

/// Go/no-go release verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Go,
    #[default]
    NoGo,
}

/// One gate's computed disposition (pure, fail-closed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateVerdict {
    pub id: String,
    pub status: GateStatus,
    pub reason: String,
}

impl EvidenceManifest {
    /// True when the candidate identity is fully pinned: no field may be
    /// blank, because otherwise evidence cannot be tied to the artifact.
    #[must_use]
    pub fn candidate_is_identified(&self) -> bool {
        let c = &self.candidate;
        !c.git_sha.trim().is_empty()
            && !c.cargo_version.trim().is_empty()
            && !c.binary_sha256.trim().is_empty()
            && !c.fixture_sha256.trim().is_empty()
    }

    /// Every gate that blocks release, in manifest order. Empty means go.
    #[must_use]
    pub fn blocking_gates(&self) -> Vec<GateVerdict> {
        self.gates
            .iter()
            .filter(|g| g.status != GateStatus::Pass)
            .map(|g| GateVerdict {
                id: g.id.clone(),
                status: g.status,
                reason: g.reason.clone(),
            })
            .collect()
    }

    /// Go only when the candidate identity is pinned AND every gate passed.
    /// No required gate (`gates.is_empty()`) is a no-go: empty evidence is not
    /// evidence.
    #[must_use]
    pub fn computed_verdict(&self) -> Verdict {
        if !self.candidate_is_identified() || self.gates.is_empty() {
            return Verdict::NoGo;
        }
        if self.blocking_gates().is_empty() {
            Verdict::Go
        } else {
            Verdict::NoGo
        }
    }

    /// The verdict the manifest declares must be the verdict its gates imply.
    /// A stale or hand-edited `"verdict": "go"` cannot hide a red gate.
    #[must_use]
    pub fn verdict_is_consistent(&self) -> bool {
        self.verdict == self.computed_verdict()
    }
}

/// Compute the go/no-go verdict for a candidate + its gates, fail-closed.
#[must_use]
pub fn evaluate(candidate: &Candidate, gates: &[Gate]) -> Verdict {
    let manifest = EvidenceManifest {
        ticket: String::new(),
        candidate: candidate.clone(),
        runner: Runner {
            command: String::new(),
            started_at: String::new(),
            finished_at: String::new(),
            exit_code: 0,
            passed: 0,
            failed: 0,
            skipped: 0,
            artifact_paths: Vec::new(),
        },
        gates: gates.to_vec(),
        verdict: Verdict::NoGo,
    };
    manifest.computed_verdict()
}
