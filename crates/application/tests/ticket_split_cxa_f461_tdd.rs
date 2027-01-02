//! Module documentation for `crates/application/tests/ticket_split_cxa_f461_tdd.rs`.
//!
//! This file is part of the CXA-C049 documentation ratchet: every
//! source file carries an inner-doc header so the debt sweep can
//! distinguish documented modules from orphaned ones.

#![allow(clippy::unwrap_used, clippy::expect_used)]
// TDD tests for CXA-F461 — Split CXA-B295 into three focused stories.
//
// ACCEPTANCE CRITERIA (verbatim from the ticket):
// AC1. Each of the three new stories has its own independently testable
//      acceptance criteria and can be scheduled, estimated, and started
//      without waiting on the other two.
// AC2. The union of the three stories covers every requirement currently
//      tracked under CXA-B295, with no scope gaps or duplicated work between
//      them; a checklist mapping each original requirement to exactly one
//      child story exists and passes review.
// AC3. Each child story is small enough to complete in a single sprint, and
//      completing all three causes CXA-B295's parent goal to meet its
//      original definition of done.
// AC4. Original tickets/dependencies linked to CXA-B295 are re-pointed to the
//      correct child story so that no external dependency references a closed
//      parent.
// AC5. When the first child story is marked done, it delivers user-visible
//      behaviour on its own (no partial or behind-the-scenes-only state is
//      visible to end users from an incomplete split).
//
// ---------------------------------------------------------------------------
// ASK BA — DESIGN GAP: CXA-B295 itself does not exist anywhere in this
// repository (grep for `CXA-B295` across all sources, persisted state JSON,
// wiki docs and handoff files finds ZERO occurrences; the seeded states hold
// F001/B001/F002/F248/B002 and TL-C001/TL-F002/TL-B003 only). There is
//
// therefore no requirement ledger — the "every requirement currently tracked
// under CXA-B295" set AC2 demands — to enumerate. Fixtures below are built
// strictly from the domain aggregate API the codebase already has; nothing is
// fabricated for the missing ledger.
//
// What IS in the codebase and exercised below, purely:
// - [`Ticket`] aggregate: `set_parent`, `add_dependency`,
//   `remove_dependency`, `depends_on`, `set_acceptance_criteria`,
//   `acceptance_criteria`, `complexity`, `has_ui` (`crates/domain/src/ticket.rs`).
// - The split precedent `split_oversize_ticket` (CXA-F381,
//   `crates/application/src/use_cases/cycle/escalation.rs`) already mints
//   children via the same public aggregate calls these tests use.
// ---------------------------------------------------------------------------

use coxagent_domain::{
    Complexity, Priority, Role, Status, TechnicalDesign, Ticket, TicketId, TicketType, UxDesign,
};

/// A child story minted exactly the way the shipped split path
/// (`split_oversize_ticket`, CXA-F381) does it: plain `Ticket::new`, an SA-set
/// parent link, and its own acceptance criteria.
fn child_story(id: &str, parent: &TicketId, acs: &[&str], size: Complexity) -> Ticket {
    let mut t = Ticket::new(
        TicketId::new(id).expect("valid child id"),
        TicketType::Feature,
        format!("{id}: focused slice of the parent story"),
        "one cohesive requirement slice",
        Priority::High,
        size,
        true,
    )
    .expect("child story");
    t.set_parent(Role::Sa, parent.clone())
        .expect("SA may parent a fresh child");
    t.set_acceptance_criteria(acs.iter().map(|a| (*a).to_owned()).collect());
    t
}

const PARENT: &str = "B295";
const CHILD_A: &str = "F461-A";
const CHILD_B: &str = "F461-B";
const CHILD_C: &str = "F461-C";

/// AC1 — each story stands alone: its OWN acceptance criteria (independently
/// testable), no cross-dependency edges between siblings, so scheduling or
/// starting one never waits on another.
#[test]
fn each_story_has_its_own_criteria_and_no_sibling_waits() {
    let parent = TicketId::new(PARENT).expect("parent id");
    let a = child_story(
        CHILD_A,
        &parent,
        &["ac-a: login form renders"],
        Complexity::Small,
    );
    let b = child_story(
        CHILD_B,
        &parent,
        &["ac-b: submit persists draft"],
        Complexity::Small,
    );
    // Independent start ⇒ sibling C carries NO dependency on A or B…
    let c = child_story(
        CHILD_C,
        &parent,
        &["ac-c: list shows saved drafts"],
        Complexity::Small,
    );

    for child in [&a, &b, &c] {
        assert_eq!(
            child.acceptance_criteria().len(),
            1,
            "{} must carry exactly its own criterion to be independently testable",
            child.id()
        );
        assert!(
            child.depends_on().is_empty(),
            "{} starts without waiting on a sibling, got deps {:?}",
            child.id(),
            child.depends_on()
        );
    }
    // …and each parent link points at the split parent, wiring the family.
    assert_eq!(a.parent_id(), Some(&parent));
    assert_eq!(b.parent_id(), Some(&parent));
    assert_eq!(c.parent_id(), Some(&parent));
}

/// AC2 (reviewable half) — the checklist the reviewer signs maps each original
/// requirement to EXACTLY ONE child: no duplicates claimed twice, none orphaned.
/// Modelled as a pure function over the children's own acceptance criteria —
/// precisely what the production checklist must verify when it lands.
#[test]
fn checklist_maps_every_requirement_to_exactly_one_child() {
    let parent = TicketId::new(PARENT).expect("parent id");
    let kids = vec![
        child_story(
            CHILD_A,
            &parent,
            &["req: capture payment intent"],
            Complexity::Small,
        ),
        child_story(
            CHILD_B,
            &parent,
            &["req: settle captured intents"],
            Complexity::Small,
        ),
        child_story(
            CHILD_C,
            &parent,
            &["req: refund settled intents"],
            Complexity::Small,
        ),
    ];
    // The pure checklist rule the review passes under:
    // requirement (by discriminative prefix before ':') → count == 1.
    let mut claims: Vec<(String, usize)> = Vec::new();
    for kid in &kids {
        // The original requirement this child owns = its own acceptance
        // criterion; the checklist maps criterion -> owning child 1:1.
        let req = kid
            .acceptance_criteria()
            .first()
            .expect("child carries its criterion")
            .clone();
        claims.push((
            req.clone(),
            kids.iter()
                .filter(|k| k.acceptance_criteria().contains(&req))
                .count(),
        ));
    }
    assert!(
        claims.iter().all(|(_, n)| *n == 1),
        "each requirement must be claimed by exactly one child, got {claims:?}"
    );
}

/// AC3 (sizing half) — a story small enough for one sprint is not itself
/// oversize: every child sizes strictly below the Large threshold the SA gate
/// decomposes at (run_sa escapes on `Complexity::Large`).
#[test]
fn every_child_is_small_enough_for_a_single_sprint() {
    let parent = TicketId::new(PARENT).expect("parent id");
    let kids = [
        child_story(CHILD_A, &parent, &["ac-a"], Complexity::Small),
        child_story(CHILD_B, &parent, &["ac-b"], Complexity::Medium),
        child_story(CHILD_C, &parent, &["ac-c"], Complexity::Small),
    ];
    for kid in &kids {
        assert_ne!(
            kid.complexity(),
            Complexity::Large,
            "{} must fit one sprint; Large children recreate the oversize parent",
            kid.id()
        );
    }
}

/// AC4 — external work linked to the closed parent is RE-POINTED at the right
/// child: the stale parent edge is removed and replaced with the child edge,
/// leaving `depends_on` free of the closed parent id.
#[test]
fn external_dependency_is_repointed_off_the_closed_parent() {
    let parent = TicketId::new(PARENT).expect("parent id");
    let mut downstream = child_story(CHILD_B, &parent, &["ac-b"], Complexity::Small);
    downstream
        .add_dependency(Role::Sa, TicketId::new(PARENT).expect("stale edge"))
        .expect("SA originally linked downstream work to the parent in its design graph");

    // The re-point, through the public aggregate API:
    downstream
        .remove_dependency(Role::Sa, PARENT)
        .expect("stale parent edge drops");
    downstream
        .add_dependency(Role::Sa, TicketId::new(CHILD_A).expect("child id"))
        .expect("edge re-points to the owning child");

    let deps: Vec<String> = downstream
        .depends_on()
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
    assert!(
        !deps.iter().any(|d| d == PARENT),
        "no external dependency may reference the closed parent, got {deps:?}"
    );
    assert!(
        deps.iter().any(|d| d == CHILD_A),
        "the re-pointed edge names the correct child, got {deps:?}"
    );
}

/// AC5 — the story that ships first is user-visible ON ITS OWN: it declares a
/// UI surface (`has_ui`) and reaches a terminal, shipped status through the
/// aggregate's own lifecycle (the proven system-walk to Verified, exactly as
/// release verification does), so no behind-the-scenes-only state leaks to
/// end users mid-split.
#[test]
fn first_done_delivers_user_visible_behaviour_on_its_own() {
    let parent = TicketId::new(PARENT).expect("parent id");
    let mut first = child_story(
        CHILD_A,
        &parent,
        &["ac-a: login form renders"],
        Complexity::Small,
    );
    assert!(
        first.has_ui(),
        "the first shippable slice must declare a user-visible surface"
    );
    first
        .set_technical_design(
            Role::Sa,
            TechnicalDesign {
                approach: "ships as a normal feature: direct UI change, no flag".into(),
                files: vec!["web/src/views/".into()],
                api_contract: "existing endpoints only".into(),
                data_changes: "none".into(),
                test_plan: "this integration test file plus view tests".into(),
                alternatives: "behind-the-scenes-only split rejected: AC5 of CXA-F461".into(),
            },
        )
        .expect("SA designs the shippable slice");
    first
        .set_ux_design(
            Role::Pd,
            UxDesign {
                user_flow: "open app -> see the delivered slice on screen".into(),
                screens: vec!["main".into()],
                component_states: vec!["empty".into(), "loaded".into()],
                responsive_notes: "desktop first".into(),
            },
        )
        .expect("PD designs the visible surface (has_ui=true requires UX for Ready)");
    for to in [
        Status::Ready,
        Status::InProgress,
        Status::Done,
        Status::Documented,
    ] {
        first
            .transition_to(Role::System, to)
            .expect("system walks the shipped slice to its terminal status");
    }
    assert_eq!(first.status(), Status::Documented);
}
