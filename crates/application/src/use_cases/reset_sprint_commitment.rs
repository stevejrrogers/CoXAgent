//! Reset a sprint commitment from measured throughput.
//!
//! Pure decision over values supplied by ports/adapters: recent closed
//! sprints, the current commitment, and audit history. No filesystem or
//! process work happens here.

use coxagent_domain::throughput::{
    attribution, median_completed, suggest_capacity, CommitmentReset, SprintThroughput,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitmentRecord {
    pub value: u32,
    #[serde(default)]
    pub set_by: Option<String>,
    #[serde(default)]
    pub set_at_utc: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitmentHistoryEntry {
    pub decided_at_utc: String,
    pub from: u32,
    pub to: u32,
    pub reason: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitmentState {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub current: Option<CommitmentRecord>,
    #[serde(default)]
    pub history: Vec<CommitmentHistoryEntry>,
}

fn default_version() -> u32 {
    1
}
impl Default for CommitmentState {
    fn default() -> Self {
        Self { version: 1, current: None, history: Vec::new() }
    }
}

/// Outbound persistence port. A missing/corrupt store reads as `None`; the
/// adapter surfaces a warning rather than panicking a command.
pub trait CommitmentStorePort: Send + Sync {
    fn current(&self) -> Option<CommitmentRecord>;
    /// Persist the commitment record.
    ///
    /// # Errors
    /// Returns the adapter's storage failure message when the write cannot be
    /// completed; callers surface it without losing the prior commitment.
    fn save(&self, record: CommitmentRecord) -> Result<(), String>;
}

/// Outbound read port over completed work in a bounded window.
pub trait WorkLogPort: Send + Sync {
    fn observed_completions(&self, window: usize) -> Vec<SprintThroughput>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyPlan {
    pub new_value: u32,
    pub previous_value: u32,
    pub basis: Vec<String>,
    pub why: String,
    #[serde(default)]
    pub sample_counts: Vec<usize>,
    #[serde(default)]
    pub current: Option<CommitmentRecord>,
    #[serde(default)]
    pub previous_history: Vec<CommitmentHistoryEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoEntry {
    pub previous_value: u32,
    pub applied_at_utc: String,
    pub previous_record: Option<CommitmentRecord>,
    pub previous_history: Vec<CommitmentHistoryEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResetError {
    NotEnoughBaseline { observed: usize, hint: String },
    NoChange,
}

impl std::fmt::Display for ResetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotEnoughBaseline { hint, .. } => f.write_str(hint),
            Self::NoChange => f.write_str("measured capacity already equals the commitment"),
        }
    }
}
impl std::error::Error for ResetError {}

/// Plan a commitment reset from observed throughput.
///
/// # Errors
/// Returns [`ResetError::NotEnoughBaseline`] when fewer than two closed
/// sprints were observed or no capacity can be measured, and
/// [`ResetError::NoChange`] when the measured capacity already equals the
/// current commitment.
pub fn plan_reset(
    throughput: &[SprintThroughput],
    current: Option<&CommitmentRecord>,
    history: Vec<CommitmentHistoryEntry>,
    now_utc: &str,
) -> Result<ApplyPlan, ResetError> {
    if throughput.len() < 2 {
        let hint = CommitmentReset::insufficient_baseline(throughput.len()).why;
        return Err(ResetError::NotEnoughBaseline { observed: throughput.len(), hint });
    }
    let counts: Vec<usize> = throughput.iter().map(SprintThroughput::count).collect();
    let previous_value = current.map_or(0, |c| c.value);
    let new_value = suggest_capacity(&counts, previous_value)
        .ok_or_else(|| ResetError::NotEnoughBaseline {
            observed: throughput.len(),
            hint: CommitmentReset::insufficient_baseline(throughput.len()).why,
        })?;
    if new_value == previous_value {
        return Err(ResetError::NoChange);
    }
    let basis: Vec<String> = throughput
        .iter()
        .map(|s| format!("{}..{}={}", s.period_start, s.period_end, s.count()))
        .collect();
    let periods: Vec<String> = throughput
        .iter()
        .map(|s| format!("{}..{}", s.period_start, s.period_end))
        .collect();
    let mut why = format!(
        "{}: measured p50 {} tickets/sprint",
        attribution(&periods),
        median_completed(&counts).unwrap_or(0)
    );
    if new_value < previous_value {
        why.push_str("; decrease applies immediately");
    } else {
        why.push_str("; increase capped at +25% per reset");
    }
    let _ = write!(why, "; decided at {now_utc}");
    Ok(ApplyPlan {
        new_value,
        previous_value,
        basis,
        why,
        sample_counts: counts,
        current: current.cloned(),
        previous_history: history,
    })
}

#[must_use]
pub fn apply_plan(
    plan: &ApplyPlan,
    state: &CommitmentState,
    now_utc: &str,
) -> (CommitmentState, UndoEntry) {
    let previous_record = state.current.clone();
    let undo = UndoEntry {
        previous_value: plan.previous_value,
        applied_at_utc: now_utc.to_owned(),
        previous_record: previous_record.clone(),
        previous_history: state.history.clone(),
    };
    let mut next = state.clone();
    next.current = Some(CommitmentRecord {
        value: plan.new_value,
        set_by: Some("operator".to_owned()),
        set_at_utc: Some(now_utc.to_owned()),
    });
    next.history.push(CommitmentHistoryEntry {
        decided_at_utc: now_utc.to_owned(),
        from: plan.previous_value,
        to: plan.new_value,
        reason: plan.why.clone(),
        source: "measured_reset".to_owned(),
    });
    (next, undo)
}

#[must_use]
pub fn undo_reset(undo: &UndoEntry, state: &CommitmentState, now_utc: &str) -> CommitmentState {
    let mut next = state.clone();
    next.current.clone_from(&undo.previous_record);
    let from = state.current.as_ref().map_or(undo.previous_value, |c| c.value);
    next.history.clone_from(&undo.previous_history);
    next.history.push(CommitmentHistoryEntry {
        decided_at_utc: now_utc.to_owned(),
        from,
        to: undo.previous_value,
        reason: format!(
            "undo measured reset: restored {} (applied at {})",
            undo.previous_value, undo.applied_at_utc
        ),
        source: "manual".to_owned(),
    });
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    fn throughput(counts: &[usize]) -> Vec<SprintThroughput> {
        counts
            .iter()
            .enumerate()
            .map(|(i, n)| SprintThroughput {
                period_start: format!("S{}", i + 1),
                period_end: format!("S{}", i + 1),
                completed: (0..*n).map(|t| format!("CXA-{t}")).collect(),
            })
            .collect()
    }

    #[test]
    fn happy_path_reset_lowers_target_and_explains_why() {
        let current = CommitmentRecord {
            value: 10,
            set_by: Some("operator".into()),
            set_at_utc: Some("2026-01-01T00:00:00Z".into()),
        };
        let plan = plan_reset(
            &throughput(&[4, 4, 2]),
            Some(&current),
            Vec::new(),
            "2026-01-04T00:00:00Z",
        )
        .expect("plan");
        assert_eq!(plan.new_value, 4);
        assert_eq!(plan.previous_value, 10);
        assert!(plan.why.contains("S1..S1"));
        assert!(plan.why.contains("S2..S2"));
        assert!(plan.why.contains("decrease applies immediately"));
        assert_eq!(plan.basis.len(), 3);
    }

    #[test]
    fn raise_is_capped_at_twenty_five_percent() {
        let current = CommitmentRecord { value: 4, set_by: None, set_at_utc: None };
        let plan = plan_reset(&throughput(&[10, 10, 10]), Some(&current), Vec::new(), "now")
            .expect("plan");
        assert_eq!(plan.new_value, 5);
    }

    #[test]
    fn empty_history_is_not_a_silent_zero() {
        let err = plan_reset(&[], None, Vec::new(), "now").expect_err("needs baseline");
        match err {
            ResetError::NotEnoughBaseline { observed, hint } => {
                assert_eq!(observed, 0);
                assert!(hint.contains("run /commitment set N"));
            }
            other @ ResetError::NoChange => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn outage_sprint_does_not_drag_median_to_zero() {
        let plan = plan_reset(&throughput(&[0, 4, 4]), None, Vec::new(), "now").expect("plan");
        assert_eq!(plan.sample_counts, vec![0, 4, 4]);
        assert!(plan.new_value >= 1);
    }

    #[test]
    fn undo_round_trips_exact_prior_value() {
        let current = CommitmentRecord {
            value: 9,
            set_by: Some("operator".into()),
            set_at_utc: Some("then".into()),
        };
        let state = CommitmentState {
            current: Some(current),
            ..CommitmentState::default()
        };
        let plan = plan_reset(&throughput(&[2, 2, 3]), state.current.as_ref(), Vec::new(), "now")
            .expect("plan");
        let (applied, undo) = apply_plan(&plan, &state, "now");
        assert_eq!(applied.current.as_ref().map(|c| c.value), Some(2));
        let reverted = undo_reset(&undo, &applied, "later");
        assert_eq!(reverted.current.as_ref().map(|c| c.value), Some(9));
        assert!(reverted.history.last().is_some_and(|h| h.reason.contains("undo")));
    }
}