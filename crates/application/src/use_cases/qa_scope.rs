//! What the TEST agent is asked to look at: the delivered work whose criteria
//! nobody has demonstrated yet, and the work it must not report as broken.

use crate::state::ProjectState;
use coxagent_domain::{Status, Ticket, TicketType};
use std::fmt::Write as _;

/// Tickets listed per run. The rest wait for the next one, newest first.
const SHIPPED_PER_RUN: usize = 6;
const KNOWN_PER_RUN: usize = 40;

/// Delivered, with at least one criterion no passing case demonstrates.
/// DOCS runs before TEST and moves a feature on to `Documented`, so status
/// alone would hide every feature from the tester.
fn awaits_verification(t: &Ticket) -> bool {
    match t.status() {
        Status::Done | Status::Fixed => true,
        Status::Documented => {
            !coxagent_domain::coverage::uncovered(t.acceptance_criteria(), t.test_cases())
                .is_empty()
        }
        _ => false,
    }
}

/// The delivered tickets to verify, with their criteria word for word: the
/// verdicts are matched back to the criteria by that text.
#[must_use]
pub fn shipped_block(state: &ProjectState) -> String {
    let mut out = String::new();
    for t in state
        .tickets
        .iter()
        .rev()
        .filter(|t| awaits_verification(t))
        .take(SHIPPED_PER_RUN)
    {
        let _ = writeln!(out, "- {} {}", t.id(), t.title());
        for c in t.acceptance_criteria() {
            let _ = writeln!(out, "    AC: {c}");
        }
    }
    if out.is_empty() {
        return out;
    }
    format!("\n\nJUST SHIPPED — verify each against its acceptance criteria first:\n{out}")
}

/// Work that is planned but not delivered, and bugs already on file. Without
/// it the tester reports a feature nobody has built yet as missing, and the
/// team pays to build it twice.
#[must_use]
pub fn known_block(state: &ProjectState) -> String {
    let mut out = String::new();
    for t in state
        .tickets
        .iter()
        .rev()
        .filter(|t| {
            matches!(
                t.status(),
                Status::Pending
                    | Status::Ready
                    | Status::InProgress
                    | Status::OnHold
                    | Status::Open
            )
        })
        .take(KNOWN_PER_RUN)
    {
        let kind = if t.ticket_type() == TicketType::Bug {
            "known bug"
        } else {
            "not built yet"
        };
        let _ = writeln!(out, "- {} ({kind}) {}", t.id(), t.title());
    }
    if out.is_empty() {
        return out;
    }
    format!(
        "\n\nALREADY ON THE BOARD — not findings. Never report a feature listed here as \
         missing, nor a bug listed here again:\n{out}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use coxagent_domain::{Complexity, Priority, TicketId};

    fn ticket(id: &str, kind: TicketType, title: &str) -> Ticket {
        Ticket::new(
            TicketId::new(id).unwrap(),
            kind,
            title,
            "",
            Priority::Medium,
            Complexity::Small,
            false,
        )
        .unwrap()
    }

    fn documented(id: &str, title: &str, criterion: &str) -> Ticket {
        let mut t = ticket(id, TicketType::Feature, title);
        t.set_acceptance_criteria(vec![criterion.to_owned()]);
        let mut stored = serde_json::to_value(&t).unwrap();
        stored["status"] = "documented".into();
        serde_json::from_value(stored).unwrap()
    }

    #[test]
    fn a_documented_feature_is_verified_until_its_criteria_pass() {
        let long = "x".repeat(300);
        let mut state = ProjectState::default();
        state
            .tickets
            .push(documented("P-F001", "Sign-up form", &long));
        let block = shipped_block(&state);
        assert!(block.contains("P-F001"), "{block}");
        assert!(block.contains(&long), "the criterion is never cut");

        let t = &mut state.tickets[0];
        t.ensure_test_cases_from_acceptance();
        t.set_test_case_result(&long, true, None, None, "2026-12-25T00:00:00Z".to_owned());
        assert_eq!(shipped_block(&state), "", "demonstrated work is left alone");
    }

    #[test]
    fn planned_work_and_open_bugs_are_named_as_known() {
        let mut state = ProjectState::default();
        state
            .tickets
            .push(ticket("P-F002", TicketType::Feature, "Admin page"));
        state
            .tickets
            .push(ticket("P-B001", TicketType::Bug, "Button is grey"));
        state
            .tickets
            .push(documented("P-F001", "Sign-up form", "it saves"));
        let block = known_block(&state);
        assert!(
            block.contains("P-F002 (not built yet) Admin page"),
            "{block}"
        );
        assert!(
            block.contains("P-B001 (known bug) Button is grey"),
            "{block}"
        );
        assert!(!block.contains("P-F001"), "delivered work is not listed");
    }
}
