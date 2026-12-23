//! Project-boundary gate (SPEC §5 Phase A2): a ticket belongs to ONE
//! project, and its PR must land in that project's repository. The incident:
//! a managed project's billing tickets (MYP-B001…B008) were implemented
//! inside the hub's own codebase and merged there — work the customer repo
//! never received, plus foreign code in the hub.
//!
//! The rule is repo-aware, not alias-naive: two projects legitimately share
//! one repository on this very hub (COX and CXA both target the same GitHub
//! repo from two machines), so "foreign alias ⇒ refuse" would block every
//! legitimate cross-machine review. Refusal needs BOTH: the alias is a known
//! project's, and that project's repository differs from the one under
//! review. An alias the map does not know stays reviewable — the gate must
//! never quarantine work over an incomplete map.

use std::collections::HashMap;

/// The ticket alias (`"MYP"` from `"MYP-B001"`), when the ref looks like one.
#[must_use]
pub fn ticket_alias(ticket_ref: &str) -> Option<&str> {
    let (alias, rest) = ticket_ref.split_once('-')?;
    let ok_alias = !alias.is_empty() && alias.chars().all(|c| c.is_ascii_alphanumeric());
    // The tail must look like a ticket number (`F206`, `B001`), not a branch
    // word — "feat-cleanup" is not a ticket ref.
    let ok_rest = rest.len() >= 2
        && rest
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        && rest.chars().skip(1).all(|c| c.is_ascii_digit());
    (ok_alias && ok_rest).then_some(alias)
}

/// `Some(reason)` when `ticket_ref` names a ticket of a project whose
/// repository is NOT `this_repo`. `alias_repos` maps each known project
/// alias (uppercase) to its configured repository slug.
#[must_use]
pub fn boundary_refusal<S: std::hash::BuildHasher>(
    this_repo: &str,
    ticket_ref: &str,
    alias_repos: &HashMap<String, String, S>,
) -> Option<String> {
    let alias = ticket_alias(ticket_ref)?;
    let owner_repo = alias_repos.get(&alias.to_uppercase())?;
    if owner_repo.eq_ignore_ascii_case(this_repo) || this_repo.trim().is_empty() {
        return None;
    }
    Some(format!(
        "ticket {ticket_ref} belongs to project '{alias}' whose repository is \
         {owner_repo} — this PR targets {this_repo}. Work filed under one \
         project must land in that project's repo (the MYP-B001…8 incident \
         merged a customer project's fixes into the hub); move the change or \
         re-file the ticket under the right project"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> HashMap<String, String> {
        HashMap::from([
            ("COX".into(), "stevejrrogers/CoXAgent".into()),
            ("CXA".into(), "stevejrrogers/CoXAgent".into()),
            ("MYP".into(), "customer/my-payments".into()),
        ])
    }

    #[test]
    fn a_foreign_projects_ticket_in_this_repo_is_refused() {
        // The incident shape: MYP work merged into the hub's repo.
        let r = boundary_refusal("stevejrrogers/CoXAgent", "MYP-B001", &map());
        assert!(r.is_some_and(|m| m.contains("customer/my-payments")));
    }

    #[test]
    fn two_projects_sharing_one_repo_review_each_other_freely() {
        // COX and CXA both target the hub repo — never a violation.
        assert_eq!(
            boundary_refusal("stevejrrogers/CoXAgent", "CXA-F420", &map()),
            None
        );
        assert_eq!(
            boundary_refusal("stevejrrogers/CoXAgent", "COX-F206", &map()),
            None
        );
    }

    #[test]
    fn an_unknown_alias_or_non_ticket_ref_passes() {
        assert_eq!(
            boundary_refusal("stevejrrogers/CoXAgent", "ZZZ-F001", &map()),
            None,
            "an incomplete map must never quarantine work"
        );
        assert_eq!(
            boundary_refusal("stevejrrogers/CoXAgent", "feat-cleanup", &map()),
            None
        );
    }

    #[test]
    fn an_unconfigured_local_repo_never_refuses() {
        assert_eq!(boundary_refusal("", "MYP-B001", &map()), None);
    }

    #[test]
    fn alias_parsing_rejects_branch_words() {
        assert_eq!(ticket_alias("MYP-B001"), Some("MYP"));
        // "PR-314" is the review-lease key, not a project ticket: its number
        // part has no letter prefix, so it must not parse as an alias.
        assert_eq!(ticket_alias("PR-314"), None);
        assert_eq!(ticket_alias("release/v2.38.0"), None);
    }
}
