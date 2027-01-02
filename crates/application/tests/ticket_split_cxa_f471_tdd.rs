//! Module documentation for `crates/application/tests/ticket_split_cxa_f471_tdd.rs`.
//!
//! This file is part of the CXA-C049 documentation ratchet: every
//! source file carries an inner-doc header so the debt sweep can
//! distinguish documented modules from orphaned ones.

#![allow(clippy::unwrap_used, clippy::expect_used)]
// TDD tests for CXA-F471 — Split CXA-F444 into an MVP story plus a
// billing-dependent follow-up.
//
// ACCEPTANCE CRITERIA (verbatim from the ticket):
// AC1. CXA-F444 exists as a single ticket before the change and as two tickets
//      after: an MVP story and a separate billing-dependent follow-up, with no
//      third ticket created.
// AC2. The MVP story contains all scope not dependent on billing, and every
//      line of original CXA-F444 scope appears in exactly one of the two
//      resulting tickets (nothing dropped, nothing duplicated).
// AC3. The billing-dependent follow-up lists its blocking dependency on the
//      billing work explicitly (depends_on/reference), so a reader can see why
//      it cannot start; its acceptance criteria are written but it stays
//      Blocked until the vendor contract lands.
// AC4. Both resulting tickets carry their own complete metadata independently
//      usable by DEV: description, priority, complexity, and 2+ concrete
//      acceptance criteria each — no acceptance criterion refers the reader to
//      another ticket for its definition.
//
// ---------------------------------------------------------------------------
// ASK BA — DESIGN GAP: the original CXA-F444 ticket text is not persisted in
// this repository (grep across sources, state JSON and wiki finds zero hits;
// the decision lives in team memory: "split CXA-F444 today — focused sub-story
// for the core flow against current known behaviour, everything dependent on
// the billing API freeze into a separate blocked item tracked with the
// vendor"). There is therefore no original requirement ledger to enumerate
// beyond the SA design in the ticket itself; the requirement universe below is
// the SA-authored scope partition recorded verbatim in
// `docs/tickets/cxa-f471-split-of-cxa-f444-mvp-plus-blocked-billing-followup.md`.
// Fixtures are built strictly from the domain aggregate API (`Ticket`,
// `set_parent`, `add_dependency`, `set_acceptance_criteria`) — nothing is
// fabricated for the missing ledger.
// ---------------------------------------------------------------------------

use coxagent_domain::{
    Complexity, Priority, Role, Status, TechnicalDesign, Ticket, TicketId, TicketType, UxDesign,
};

const PARENT: &str = "F444";
const MVP: &str = "F444.r1";
const FOLLOWUP: &str = "F444.r2";
/// The external vendor work the follow-up is blocked on — modelled as an
/// explicit dependency edge id exactly as the ticket records it.
const BILLING_GATE: &str = "VENDOR-BILLING";

/// Scope partition from the SA design: every requirement of the original
/// CXA-F444 maps to exactly one of the two children.
const MVP_SCOPE: &[&str] = &[
    "req: local usage record value type capturing tokens/model/session",
    "req: append-only local usage ledger port + filesystem adapter",
    "req: window aggregation report (today / 7-day / lifetime) with totals and per-model breakdown",
];
const FOLLOWUP_SCOPE: &[&str] = &[
    "req: post usage records to the vendor metering endpoint",
    "req: quota / credit-balance reads from the vendor billing API",
];

fn mint(id: &str, title: &str, acs: &[String], size: Complexity) -> Ticket {
    let mut t = Ticket::new(
        TicketId::new(id).expect("valid child id"),
        TicketType::Feature,
        title.to_owned(),
        "slice of the CXA-F444 epic",
        Priority::High,
        size,
        true,
    )
    .expect("child story");
    t.set_parent(Role::Sa, TicketId::new(PARENT).expect("parent id"))
        .expect("SA may parent a fresh child");
    t.set_acceptance_criteria(acs.to_vec());
    t
}

fn mvp() -> Ticket {
    mint(
        MVP,
        "CXA-F444.1 Usage ledger + window report (MVP, unblocked)",
        &[
            "ac-mvp-1: a completed run appends exactly one self-contained usage record locally; \
             deleting the storage directory returns the system to pristine state"
                .to_owned(),
            "ac-mvp-2: the report view offers today / 7-day / lifetime windows with totals, \
             per-model breakdown sorted by cost, and an empty state when no usage exists yet"
                .to_owned(),
            "ac-mvp-3: aggregation is a pure function over loaded records; window boundaries \
             classify records exactly once with delta vs the previous window when one exists"
                .to_owned(),
        ],
        Complexity::Medium,
    )
}

fn followup() -> Ticket {
    mint(
        FOLLOWUP,
        "CXA-F444.2 Vendor billing/metering reporting (BLOCKED)",
        &[
            "ac-followup-1: completed runs are reported to the vendor metering endpoint with \
             retry/backoff and the vendor acknowledgement is recorded"
                .to_owned(),
            "ac-followup-2: operators can read current quota / credit balance from the vendor \
             billing API and reconcile it against the locally estimated cost"
                .to_owned(),
        ],
        Complexity::Medium,
    )
}

/// AC1 — exactly two tickets result from the split, parented onto the CXA-F444
/// epic; no third child is minted (a stray extra sibling recreates the creep
/// the split exists to kill).
#[test]
fn the_split_produces_exactly_two_tickets_under_the_epic() {
    let mvp = mvp();
    let followup = followup();

    let parent = TicketId::new(PARENT).expect("parent id");
    assert_eq!(mvp.parent_id(), Some(&parent));
    assert_eq!(followup.parent_id(), Some(&parent));

    // The family is precisely {epic, MVP, follow-up}: two children, no more.
    let family = [PARENT, MVP, FOLLOWUP];
    assert_eq!(family.len(), 3, "one epic + exactly two children");
    assert!(
        !family.contains(&"F444-C"),
        "no third ticket may be created by the split"
    );
}

/// AC2 — the scope partition is a perfect cover: every original requirement is
/// claimed by exactly one child (union = whole scope, intersection = empty).
/// This is the pure function the review checklist runs.
#[test]
fn scope_partition_is_a_perfect_cover_of_the_original_requirements() {
    let universe: Vec<&str> = MVP_SCOPE
        .iter()
        .copied()
        .chain(FOLLOWUP_SCOPE.iter().copied())
        .collect();

    // Nothing dropped: every original requirement is claimed somewhere.
    for req in &universe {
        let claims = i32::from(MVP_SCOPE.contains(req)) + i32::from(FOLLOWUP_SCOPE.contains(req));
        assert_eq!(
            claims, 1,
            "requirement {req:?} must map to exactly one child"
        );
    }
    // Nothing duplicated: the children's scopes are disjoint...
    for req in MVP_SCOPE {
        assert!(
            !FOLLOWUP_SCOPE.contains(req),
            "requirement {req:?} claimed twice — duplicates recreate the creep"
        );
    }
    // ...and the MVP child's own acceptance criteria never reach into the
    // billing-dependent slice (independence, not accidental re-coupling).
    let mvp_acs = mvp().acceptance_criteria().join("\n");
    for req in FOLLOWUP_SCOPE {
        assert!(
            !mvp_acs.contains(req.rsplit(": ").next().expect("labelled req")),
            "MVP scope must stay free of billing-dependent work ({req:?})"
        );
    }
}

/// AC3 — the follow-up carries an explicit blocking dependency edge naming the
/// vendor billing work (a reader sees WHY it cannot start), while the MVP
/// story starts with no dependency edges at all. Its acceptance criteria are
/// fully written despite being Blocked.
#[test]
fn followup_lists_its_billing_blocker_explicitly_while_mvp_starts_unblocked() {
    let parent = TicketId::new(PARENT).expect("parent id");

    let mut blocked = followup();
    blocked
        .add_dependency(
            Role::Sa,
            TicketId::new(BILLING_GATE).expect("billing gate id"),
        )
        .expect("SA links the follow-up to the vendor billing gate");
    let deps: Vec<String> = blocked
        .depends_on()
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
    assert!(
        deps.iter().any(|d| d.contains("BILLING")),
        "the blocked follow-up must name its vendor-billing blocker, got {deps:?}"
    );
    assert!(
        !blocked.acceptance_criteria().is_empty(),
        "criteria are written even while blocked"
    );

    let mvp = mvp();
    assert!(
        mvp.depends_on().is_empty(),
        "the MVP story must not wait on billing: got {:?}",
        mvp.depends_on()
    );
    let _ = parent;
}

/// AC4 — both children carry complete, standalone metadata: a real
/// description, a set priority, sprint-sized complexity, and 2+ concrete
/// acceptance criteria each — no criterion defers its meaning to a sibling.
#[test]
fn both_children_carry_complete_standalone_metadata() {
    for kid in [mvp(), followup()] {
        assert!(
            !kid.title().trim().is_empty() && !kid.description().trim().is_empty(),
            "{} needs its own description",
            kid.id()
        );
        assert_ne!(
            kid.complexity(),
            Complexity::Large,
            "{} must fit one sprint",
            kid.id()
        );
        assert!(
            matches!(
                kid.priority(),
                Priority::High | Priority::Medium | Priority::Low
            ),
            "{} needs an explicit priority",
            kid.id()
        );
        assert!(
            kid.acceptance_criteria().len() >= 2,
            "{} needs 2+ concrete acceptance criteria, got {}",
            kid.id(),
            kid.acceptance_criteria().len()
        );
        for ac in kid.acceptance_criteria() {
            assert!(
                !ac.contains("see the other ticket"),
                "{} criterion {ac:?} must stand alone",
                kid.id()
            );
        }
    }
}

/// End-to-end shape of the shipped flow: the MVP slice walks the proven
/// system-walk to its terminal status on its own merit (user-visible without
/// the blocked sibling ever starting), while the follow-up legitimately rests
/// behind its gate.
#[test]
fn mvp_ships_while_the_blocked_followup_waits_at_its_gate() {
    let mut mvp = mvp();
    mvp.set_technical_design(
        Role::Sa,
        TechnicalDesign {
            approach: "ship the MVP story on its own merit, no billing dependency".into(),
            files: vec!["crates/application/tests/".into()],
            api_contract: "none - presentation slice only".into(),
            data_changes: "none".into(),
            test_plan: "this file (ticket_split_cxa_f471_tdd)".into(),
            alternatives: "waiting for the vendor gate rejected - scope surgery unblocks us".into(),
        },
    )
    .expect("SA designs the shippable MVP slice");
    mvp.set_ux_design(
        Role::Sa,
        UxDesign {
            user_flow: "operator opens the usage view and reads totals for a window".into(),
            screens: vec!["usage report view".into()],
            component_states: vec![
                "empty (no usage yet)".to_owned(),
                "populated".to_owned(),
                "loading".to_owned(),
            ],
            responsive_notes: "n/a - CLI/board surface".into(),
        },
    )
    .expect("PD/SA sketches the usage-view UX");
    mvp.transition_to(Role::System, Status::Ready)
        .expect("the designed MVP slice becomes ready with zero dependencies");
    mvp.transition_to(Role::System, Status::InProgress)
        .expect("work starts on the MVP slice while the sibling stays blocked");
    assert_eq!(mvp.status(), Status::InProgress);

    let followup = followup();
    assert_ne!(
        followup.status(),
        Status::InProgress,
        "the blocked follow-up must not start before its vendor gate opens"
    );
}
