//! Best-of-N candidate selection (SPEC Phase F4).
//!
//! The thesis CoXAgent wins on is organisation, not per-decision brilliance — but
//! a *linear* design→code→test→review pipeline hands review exactly one attempt
//! per ticket, while a strong single session quietly self-corrects many times.
//! The proven way to recover that edge (Trae's generate→prune→select, Agentless's
//! multi-candidate-then-filter) is to run several DEV attempts and let **execution**
//! pick the winner — never an LLM's opinion of a diff.
//!
//! This module is only the *decision*: given the execution outcome of N candidate
//! attempts at one ticket, choose which to land and which to discard, or report
//! that none is green so the caller falls back to repair / deep-session (F2).
//! Spawning the N attempts is runner wiring; keeping the choice pure means it is a
//! function of a snapshot, testable with struct literals, and identical on every
//! host — exactly like `merge_policy`.
//!
//! This is distinct from [`crate::use_cases::merge_policy::resolve_competing`],
//! which dedups two PRs that *happened* to race by file coverage. Here the N
//! attempts are deliberate and the judge is the test suite, not the diff shape.

/// One candidate attempt's execution signals. Every field is an observed fact
/// from running the candidate, not a judgement — the adapter fills it once.
#[allow(clippy::struct_excessive_bools)] // independent execution facts, not a state machine
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Leg / PR / branch identifier, unique within the set.
    pub id: u64,
    /// The candidate compiled.
    pub build_ok: bool,
    /// The FULL prior suite passed — regression gating (PASS_TO_PASS), not just
    /// the ticket's new test. A candidate green only on its own test but red on
    /// the existing suite is not a winner.
    pub suite_passed: bool,
    /// Every acceptance-criterion `check:` command (SPEC F3) ran and passed in
    /// the merged worktree. `true` when the ticket declares no checks.
    pub ac_checks_passed: bool,
    /// No gate tripped — not oversized / load-bearing (`needs_human_eyes`), no
    /// committed scratch, SEC-diff / project-boundary clean.
    pub gates_clean: bool,
    /// Files the candidate's diff touches — the tie-break: between two correct
    /// fixes, the smaller one is the better change.
    pub changed_files: usize,
}

impl Candidate {
    /// A candidate is selectable only when execution says so on every axis.
    #[must_use]
    pub fn is_green(&self) -> bool {
        self.build_ok && self.suite_passed && self.ac_checks_passed && self.gates_clean
    }
}

/// The lossless outcome of a best-of-N round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Land `winner`; close/discard the rest (`discard`, ascending).
    Winner { winner: u64, discard: Vec<u64> },
    /// No candidate passed execution — hand the ticket to repair / deep-session
    /// (F2) rather than merge a red attempt. `attempts` is how many ran, so the
    /// caller can decide retry-vs-escalate.
    NoGreen { attempts: usize },
}

/// Pick the winner among N candidate attempts by **execution signal only**.
///
/// Rule, in order:
/// 1. Keep only green candidates ([`Candidate::is_green`]).
/// 2. Among green, prefer the smallest diff (`changed_files`) — the more surgical
///    correct fix — breaking ties by lowest `id` so the choice is deterministic
///    and replayable.
/// 3. No green candidate ⇒ [`Selection::NoGreen`]; merging a red attempt is the
///    one thing best-of-N must never do.
#[must_use]
pub fn select_best(candidates: &[Candidate]) -> Selection {
    let attempts = candidates.len();
    let winner = candidates
        .iter()
        .filter(|c| c.is_green())
        .min_by(|a, b| {
            a.changed_files
                .cmp(&b.changed_files)
                .then_with(|| a.id.cmp(&b.id))
        });
    match winner {
        Some(w) => {
            let discard: Vec<u64> = {
                let mut ids: Vec<u64> =
                    candidates.iter().map(|c| c.id).filter(|id| *id != w.id).collect();
                ids.sort_unstable();
                ids
            };
            Selection::Winner {
                winner: w.id,
                discard,
            }
        }
        None => Selection::NoGreen { attempts },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn green(id: u64, changed_files: usize) -> Candidate {
        Candidate {
            id,
            build_ok: true,
            suite_passed: true,
            ac_checks_passed: true,
            gates_clean: true,
            changed_files,
        }
    }

    #[test]
    fn the_only_green_candidate_wins_and_the_rest_are_discarded() {
        let red = Candidate {
            build_ok: false,
            ..green(2, 1)
        };
        let out = select_best(&[green(1, 3), red, Candidate { suite_passed: false, ..green(3, 1) }]);
        assert_eq!(
            out,
            Selection::Winner {
                winner: 1,
                discard: vec![2, 3]
            }
        );
    }

    #[test]
    fn among_green_the_smallest_diff_wins() {
        // id 7 is green with 2 files; id 4 green with 5 files — surgical wins.
        let out = select_best(&[green(4, 5), green(7, 2)]);
        assert_eq!(out, Selection::Winner { winner: 7, discard: vec![4] });
    }

    #[test]
    fn equal_size_breaks_to_lowest_id_deterministically() {
        let out = select_best(&[green(9, 2), green(3, 2), green(5, 2)]);
        assert_eq!(
            out,
            Selection::Winner {
                winner: 3,
                discard: vec![5, 9]
            }
        );
    }

    #[test]
    fn a_candidate_red_on_the_full_suite_never_wins_even_if_smaller() {
        // The smaller attempt passes its own AC check but breaks the suite —
        // regression gating must reject it in favour of the larger green one.
        let regressing = Candidate {
            suite_passed: false,
            ..green(1, 1)
        };
        let out = select_best(&[regressing, green(2, 4)]);
        assert_eq!(out, Selection::Winner { winner: 2, discard: vec![1] });
    }

    #[test]
    fn a_dirty_gate_disqualifies_an_otherwise_green_candidate() {
        let unsafe_one = Candidate {
            gates_clean: false,
            ..green(1, 1)
        };
        assert_eq!(select_best(&[unsafe_one]), Selection::NoGreen { attempts: 1 });
    }

    #[test]
    fn all_red_is_no_green_not_a_forced_merge() {
        let a = Candidate { build_ok: false, ..green(1, 1) };
        let b = Candidate { ac_checks_passed: false, ..green(2, 1) };
        assert_eq!(select_best(&[a, b]), Selection::NoGreen { attempts: 2 });
    }

    #[test]
    fn an_empty_round_is_no_green_with_zero_attempts() {
        assert_eq!(select_best(&[]), Selection::NoGreen { attempts: 0 });
    }

    #[test]
    fn a_single_green_candidate_wins_with_nothing_to_discard() {
        assert_eq!(
            select_best(&[green(42, 9)]),
            Selection::Winner {
                winner: 42,
                discard: vec![]
            }
        );
    }
}
