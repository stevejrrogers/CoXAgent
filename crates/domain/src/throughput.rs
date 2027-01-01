//! Delivery-throughput value objects — pure, no IO.
//!
//! Sprint capacity is reset from *measured* throughput, never inherited
//! optimism. Reset invariants:
//!
//! * at least two fully-observed closed sprints are required;
//! * increases are capped at +25% of the current commitment;
//! * decreases apply immediately;
//! * a suggestion never silently collapses to zero.

use serde::{Deserialize, Serialize};

/// One observed unit of delivered work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkEvent {
    pub ticket_id: String,
    pub completed_at: String,
    pub source: String,
}

/// A closed observation window and the ticket ids completed inside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SprintThroughput {
    pub period_start: String,
    pub period_end: String,
    pub completed: Vec<String>,
}

impl SprintThroughput {
    #[must_use]
    pub fn count(&self) -> usize {
        self.completed.len()
    }
}

/// Auditable reset proposal. `applied` is false when the baseline is missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitmentReset {
    pub suggested_capacity: u32,
    pub previous_capacity: u32,
    pub applied: bool,
    pub basis: Vec<String>,
    pub why: String,
}

impl CommitmentReset {
    #[must_use]
    pub fn insufficient_baseline(observed: usize) -> Self {
        Self {
            suggested_capacity: 0,
            previous_capacity: 0,
            applied: false,
            basis: Vec::new(),
            why: format!(
                "needs at least 2 fully observed closed sprints (have {observed}); \
                 run /commitment set N after your next closed sprint"
            ),
        }
    }
}

/// Median of completed ticket counts, robust to one broken sprint.
///
/// Even samples average the two middle values and round down, so capacity
/// never rounds up without evidence.
#[must_use]
pub fn median_completed(counts: &[usize]) -> Option<usize> {
    if counts.is_empty() {
        return None;
    }
    let mut sorted = counts.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        Some(sorted[mid])
    } else {
        Some((sorted[mid - 1] + sorted[mid]) / 2)
    }
}

/// Suggested next commitment from observed closed-sprint counts.
#[must_use]
pub fn suggest_capacity(counts: &[usize], current: u32) -> Option<u32> {
    if counts.len() < 2 {
        return None;
    }
    let measured = u32::try_from(median_completed(counts)?).unwrap_or(u32::MAX);
    let measured = measured.max(1);
    if measured <= current {
        return Some(measured);
    }
    Some(measured.min(current.saturating_add(current / 4).max(1)))
}

/// Attribution always names every contributing sprint.
#[must_use]
pub fn attribution(periods: &[String]) -> String {
    format!(
        "measured reset over {} closed sprint(s): {}",
        periods.len(),
        periods.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_is_lower_middle_for_even_samples() {
        assert_eq!(median_completed(&[1, 2]), Some(1));
        assert_eq!(median_completed(&[1, 2, 3, 8]), Some(2));
        assert_eq!(median_completed(&[3]), Some(3));
        assert_eq!(median_completed(&[]), None);
    }

    #[test]
    fn needs_two_closed_sprints() {
        assert_eq!(suggest_capacity(&[7], 10), None);
        assert_eq!(suggest_capacity(&[], 10), None);
    }

    #[test]
    fn cuts_immediately_to_measured_median() {
        assert_eq!(suggest_capacity(&[4, 4, 2], 10), Some(4));
        assert_eq!(suggest_capacity(&[3, 4, 3], 9), Some(3));
    }

    #[test]
    fn raises_by_at_most_twenty_five_percent() {
        assert_eq!(suggest_capacity(&[10, 10, 10], 4), Some(5));
        assert_eq!(suggest_capacity(&[10, 10, 10], 3), Some(3));
        assert_eq!(suggest_capacity(&[10, 10, 10], 2), Some(2));
    }

    #[test]
    fn never_silently_suggests_zero() {
        assert_eq!(suggest_capacity(&[0, 0, 0], 0), Some(1));
        assert_eq!(suggest_capacity(&[0, 0, 1], 3), Some(1));
    }

    #[test]
    fn attribution_names_every_contributing_sprint() {
        let why = attribution(&["S7".into(), "S8".into()]);
        assert!(why.contains("S7"));
        assert!(why.contains("S8"));
        assert!(why.contains('2'));
    }
}