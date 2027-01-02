//! Module documentation for `crates/application/tests/ticket_split_cxa_f489_tdd.rs`.
//!
//! This file is part of the CXA-C049 documentation ratchet: every
//! source file carries an inner-doc header so the debt sweep can
//! distinguish documented modules from orphaned ones.

#![allow(clippy::unwrap_used, clippy::expect_used)]
// TDD tests for CXA-F489 — Split SEC-EF0C80 into a slim core-flow story plus
// follow-up stories for the remaining edge cases.
//
// ACCEPTANCE CRITERIA (ticket CXA-F489):
// AC1. SEC-EF0C80 shows an explicit, ordered child list — the core-flow story
//      first, then follow-ups — each with its own id, one-line scope and
//      stated dependencies; every acceptance criterion maps to exactly one
//      child.
// AC2. The core-flow child is self-contained and startable: it can be built,
//      demoed and closed without any follow-up child being done, and it keeps
//      the parent's primary user-visible behaviour end to end.
// AC3. The follow-ups are genuinely separate: each states the user-visible
//      capability the core does not deliver, lists the child id it depends on,
//      and is blocked-by that dependency.
// AC4. SEC-EF0C80 cannot close while any child is open; the confirmation names
//      the unfinished child ids, and closes as a tracking ticket once every
//      child is closed.
// AC5. Nothing invents data, state or behaviour that does not exist today —
//      every child AC references only entities/states/behaviour already in the
//      tree, and the parent id itself is traceable to the existing SEC-EF0C80
//      security-sweep work.
//
// Scope partitions are pure functions over real domain types only (no IO, no
// fixtures that pretend a missing ticket body exists): the shipped `Ticket`
// aggregate (`set_parent`, `add_dependency`, `set_acceptance_criteria`,
// `set_technical_design`, `transition_to`) plus `selection` semantics already
// in `crates/application/src/selection.rs` for deps. Domain-layer code is
// untouched — no production type is added or modified.

use coxagent_application::dependency_radar::blocked_by;
use coxagent_application::ProjectState;
use coxagent_domain::{
    Complexity, Priority, Role, Status, TechnicalDesign, Ticket, TicketId, TicketType,
};

const PARENT: &str = "SEC-EF0C80";
const CORE: &str = "SEC-EF0C80.r1";
const FOLLOWUP_DEPLOY: &str = "SEC-EF0C80.r2";
const FOLLOWUP_RESTART: &str = "SEC-EF0C80.r3";
const STORAGE_GATE: &str = "STORAGE-DECISION-GATE";

/// The exact ordered child contract: core-flow first, then follow-ups, each
/// with a one-line scope and stated dependencies (child id + why).
struct ChildSpec {
    id: &'static str,
    scope: &'static str,
    depends_on: &'static [&'static str],
    acs: &'static [&'static str],
}

const ORDERED_CHILDREN: &[ChildSpec] = &[
    ChildSpec {
        id: CORE,
        scope: "core login/session flow: extract the shipped flow-lifecycle verdict and surface expired/used/unknown state feedback",
        depends_on: &[],
        acs: &[
            "ac1: in oidc_routes.rs the oidc_login/oidc_callback route signatures stay unchanged while flow freshness, one-time-use and expiry are extracted into a pure flow_lifecycle verdict",
            "ac2: a failed callback reports WHY — expired state, already-used state, or unknown state — distinctly, using the verdicts the server can already distinguish",
            "ac3: the flow map's stored tuple shape and FLOW_TTL_SECS=600 prune semantics are unchanged and are covered by pure fresh/used/stale/replayed verdict tests",
        ],
    },
    ChildSpec {
        id: FOLLOWUP_DEPLOY,
        scope: "deploy-surface credential coverage: extend compose_security_gate Rule 1 toward runtime/app-service credentials and split its fixtures below the ~500-line seam",
        depends_on: &[],
        acs: &[
            "ac1: app-service credential coverage is added behind the existing pure (path, contents) compose_security_gate function seam, preserving Rules 1-4",
            "ac2: fixtures move into their own file so compose_security_gate.rs falls back under the ~500-line seam without changing the planted-fixture assertions",
        ],
    },
    ChildSpec {
        id: FOLLOWUP_RESTART,
        scope: "restart-semantics edge case: flow-state survival across a hub restart, blocked on a ratifiable storage decision",
        depends_on: &[STORAGE_GATE],
        acs: &[
            "ac1: with a ratified flow-storage decision, a login started before a single-hub restart has a documented outcome after the restart",
            "ac2: until then the shipped in-memory retry-the-login semantics are preserved; this child does not begin until the storage gate clears",
        ],
    },
];

/// AC1 topology test fixture: mint a child exactly like the shipped split path
/// (`split_oversize_ticket`, CXA-F381) — plain `Ticket::new`, SA-set parent,
/// standalone metadata + acceptance criteria + dependency edges.
fn child(spec: &ChildSpec) -> Ticket {
    let mut t = Ticket::new(
        TicketId::new(spec.id).expect("valid child id"),
        TicketType::Feature,
        format!("{}: {}", spec.id, spec.scope),
        spec.scope,
        Priority::High,
        Complexity::Medium,
        false,
    )
    .expect("child story");
    t.set_parent(Role::Sa, TicketId::new(PARENT).expect("parent id"))
        .expect("SA may parent a fresh child");
    t.set_acceptance_criteria(spec.acs.iter().map(|a| (*a).to_owned()).collect());
    for dep in spec.depends_on {
        t.add_dependency(Role::Sa, TicketId::new(*dep).expect("valid dep id"))
            .expect("SA may add design dependency");
    }
    t
}

fn id_of(t: &Ticket) -> String {
    t.id().to_string()
}

fn is_closed(t: &Ticket) -> bool {
    // Same terminal-set the production dependency gate treats as resolved
    // (`selection::deps_satisfied`): Done | Documented | Verified.
    matches!(
        t.status(),
        Status::Done | Status::Documented | Status::Verified
    )
}

/// AC4 — the close guard as a pure function over the family: the parent may
/// close only when no child is still open, and the confirmation text names the
/// unfinished ids explicitly. Rejecting a split parent is the terminal state
/// `SEC-EF0C80` reaches only after the guard passes.
#[derive(Debug, PartialEq, Eq)]
struct CloseConfirmation {
    can_close: bool,
    unfinished: Vec<String>,
    message: String,
}

fn close_confirmation(children: &[Ticket]) -> CloseConfirmation {
    let unfinished: Vec<String> = children
        .iter()
        .filter(|t| !is_closed(t))
        .map(id_of)
        .collect();
    let can_close = unfinished.is_empty();
    let message = if can_close {
        format!(
            "{PARENT} closes as a tracking ticket — all children closed: {}",
            children.iter().map(id_of).collect::<Vec<_>>().join(", ")
        )
    } else {
        format!(
            "{PARENT} cannot close — unfinished child ids: {}",
            unfinished.join(", ")
        )
    };
    CloseConfirmation {
        can_close,
        unfinished,
        message,
    }
}

/// AC1 — exact ordered topology: core first, then its follow-ups; no stray
/// sibling; each child is parented to SEC-EF0C80 and carries exactly its
/// one-line scope and stated dependencies.
#[test]
fn ac1_ordered_three_child_topology_with_scope_and_deps() {
    let parent = TicketId::new(PARENT).expect("parent id");
    let kids: Vec<Ticket> = ORDERED_CHILDREN.iter().map(child).collect();

    let ids: Vec<&str> = ORDERED_CHILDREN.iter().map(|s| s.id).collect();
    assert_eq!(
        ids,
        vec![CORE, FOLLOWUP_DEPLOY, FOLLOWUP_RESTART],
        "core-flow first, then the follow-up stories"
    );
    assert_eq!(kids.len(), 3, "exactly three children, no stray sibling");

    for (spec, kid) in ORDERED_CHILDREN.iter().zip(&kids) {
        assert_eq!(kid.parent_id(), Some(&parent));
        assert_eq!(kid.description(), spec.scope, "{} one-line scope", spec.id);
        assert!(!kid.title().is_empty() && !kid.description().is_empty());
        let deps: Vec<String> = kid
            .depends_on()
            .iter()
            .map(std::string::ToString::to_string)
            .collect();
        let expected: Vec<String> = spec.depends_on.iter().map(|d| (*d).to_owned()).collect();
        assert_eq!(deps, expected, "{} stated dependencies", spec.id);
    }
}

/// AC1/AC5 — perfect scope cover: every SEC-EF0C80 edge-case seam maps to
/// exactly one child; siblings are disjoint; the core carries the primary
/// user-visible behaviour and no follow-up concern.
#[test]
fn ac1_scope_partition_is_a_perfect_cover() {
    // The three seams the split partitions — the only SEC-EF0C80-adjacent
    // behaviour reachable in this tree today.
    let owned_by = |seam: &str| -> Vec<&'static str> {
        ORDERED_CHILDREN
            .iter()
            .filter(|s| s.acs.iter().any(|ac| ac.contains(seam)))
            .map(|s| s.id)
            .collect()
    };

    let seams = [
        ("flow_lifecycle", CORE),
        ("compose_security_gate", FOLLOWUP_DEPLOY),
        ("hub restart", FOLLOWUP_RESTART),
    ];
    for (seam, expected_owner) in seams {
        assert_eq!(
            owned_by(seam),
            vec![expected_owner],
            "{seam} must be claimed by exactly its one child"
        );
    }

    let core = &ORDERED_CHILDREN[0];
    assert!(core
        .acs
        .iter()
        .any(|ac| ac.contains("oidc_login") && ac.contains("oidc_callback")));
    assert!(
        !core.acs.iter().any(|ac| ac.contains("restart")),
        "core must stay free of the blocked slice"
    );
    assert!(
        !core
            .acs
            .iter()
            .any(|ac| ac.contains("compose_security_gate")),
        "core must stay free of the deploy follow-up"
    );
}

/// AC2 — the core is self-contained and startable with no dependency edge, and
/// can walk Ready → InProgress on its own merits while a follow-up is blocked.
#[test]
fn ac2_core_flow_starts_and_ships_without_followups() {
    let mut core = child(&ORDERED_CHILDREN[0]);
    assert!(
        core.depends_on().is_empty(),
        "core starts dependency-free, got {:?}",
        core.depends_on()
    );

    // Design completion is what makes a non-UI ticket Ready in this codebase
    // (run_sa gates Pending → Ready on TechnicalDesign presence).
    core.set_technical_design(
        Role::Sa,
        TechnicalDesign {
            approach: "extract flow_lifecycle pure predicate; surface distinct failure verdicts"
                .into(),
            files: vec!["crates/presentation/src/server/oidc_routes.rs".into()],
            api_contract: "oidc_login/oidc_callback signatures unchanged".into(),
            data_changes: "none — Flows tuple shape unchanged, no persistence".into(),
            test_plan: "pure fresh/used/stale/replayed flow-lifecycle predicate tests".into(),
            alternatives: "persistence is deferred to .r3, not attempted here".into(),
        },
    )
    .expect("SA may attach core design");
    core.transition_to(Role::Sa, Status::Ready)
        .expect("designed core is startable without follow-ups");
    core.transition_to(Role::DevFeature, Status::InProgress)
        .expect("ready core starts on its own merit");
    assert_eq!(core.status(), Status::InProgress);

    // The core's user-visible behaviour is complete in itself: login/session
    // lifecycle verdicts, not dependent on deploy or restart follow-ups.
    let joined = core.acceptance_criteria().join("\n");
    assert!(joined.contains("oidc_login"));
    assert!(joined.contains("failed callback reports WHY"));
}

/// The named gate `.r3` waits on. A dependency edge must name a real ticket in
/// `ProjectState` (validate rejects dangling deps), so the blocked follow-up
/// family is only representable with this gate in state.
fn storage_gate() -> Ticket {
    Ticket::new(
        TicketId::new(STORAGE_GATE).expect("gate id"),
        TicketType::Chore,
        "STORAGE-DECISION-GATE: ratify the OIDC flow-storage decision",
        "named gate for SEC-EF0C80.r3 — storage decision + verified compose",
        Priority::High,
        Complexity::Small,
        false,
    )
    .expect("gate ticket")
}

fn parent_epic() -> Ticket {
    Ticket::new(
        TicketId::new(PARENT).expect("parent id"),
        TicketType::Feature,
        format!("{PARENT}: security sweep epic (tracking only)"),
        "parent epic — closes as a tracking ticket once all split children close",
        Priority::High,
        Complexity::Medium,
        false,
    )
    .expect("parent epic ticket")
}

fn family_state() -> ProjectState {
    let mut state = ProjectState::default();
    state.tickets.push(parent_epic());
    state.tickets.push(storage_gate());
    state.tickets.extend(ORDERED_CHILDREN.iter().map(child));
    state
}

/// The parent epic is in state; closing the epic while children are open is
/// the guard, and after all three children land terminal the same state is a
/// valid closed family (tracking-ticket close).
fn epic_closure_after_children(state: &ProjectState) -> CloseConfirmation {
    let parent = TicketId::new(PARENT).expect("parent id");
    let kids: Vec<Ticket> = ORDERED_CHILDREN
        .iter()
        .filter_map(|spec| {
            let id = TicketId::new(spec.id).ok()?;
            state.ticket(&id).cloned()
        })
        .collect();
    // A child not registered in state is unfinished, never silently absent.
    assert_eq!(
        kids.len(),
        ORDERED_CHILDREN.len(),
        "every ordered child must be registered under {parent}"
    );
    for kid in &kids {
        assert_eq!(kid.parent_id(), Some(&parent));
    }
    close_confirmation(&kids)
}

/// AC3 — each follow-up states the user-visible capability the core does not
/// deliver, names its dependency child/gate, and is blocked by it.
#[test]
fn ac3_followups_are_separate_and_blocked_by_named_dependencies() {
    let core = child(&ORDERED_CHILDREN[0]);
    let deploy = child(&ORDERED_CHILDREN[1]);
    let restart = child(&ORDERED_CHILDREN[2]);

    // .r2 adds deploy-surface capability the core does not deliver, and is
    // deliberately NOT dependent on the unfinished restart gate.
    let deploy_joined = deploy.acceptance_criteria().join("\n");
    assert!(deploy_joined.contains("app-service credential coverage"));
    assert!(!core
        .acceptance_criteria()
        .join("\n")
        .contains("compose_security_gate"));

    // .r3 names its gate explicitly (dependency edge), can start only once the
    // gate is satisfied, and carries full ACs even while blocked.
    assert_eq!(
        restart
            .depends_on()
            .iter()
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>(),
        vec![STORAGE_GATE.to_owned()]
    );
    assert!(
        !restart.acceptance_criteria().is_empty(),
        "blocked follow-up is AC-complete"
    );
    // The production dependency radar (`dependency_radar::blocked_by`, the
    // same resolved predicate the DEV gate uses) reports `.r3`'s named gate
    // while it is unfinished, and reports no blocker for the independent
    // core/deploy children.
    let mut state = family_state();
    assert!(
        state.validate().is_ok(),
        "dependency edges must resolve to real tickets: {:?}",
        state.validate()
    );
    let restart_id = TicketId::new(FOLLOWUP_RESTART).expect("restart id");
    let core_id = TicketId::new(CORE).expect("core id");
    let deploy_id = TicketId::new(FOLLOWUP_DEPLOY).expect("deploy id");
    let blockers = blocked_by(&state, &restart_id);
    assert_eq!(
        blockers
            .iter()
            .map(|b| b.ticket.to_string())
            .collect::<Vec<_>>(),
        vec![STORAGE_GATE.to_owned()],
        "r3 is blocked-by its named dependency, which is live in state"
    );
    assert_eq!(blockers[0].status, Status::Pending);
    assert!(blocked_by(&state, &core_id).is_empty());
    assert!(blocked_by(&state, &deploy_id).is_empty());

    // Clearing the gate releases exactly .r3, via the same radar.
    let gate_id = TicketId::new(STORAGE_GATE).expect("gate id");
    state
        .ticket_mut(&gate_id)
        .expect("gate in state")
        .force_status_for_test(Status::Done);
    assert!(
        blocked_by(&state, &restart_id).is_empty(),
        "gate done unblocks r3"
    );
}

/// AC4 — the close guard names unfinished children explicitly and lets the
/// parent close as a tracking ticket only once every child is closed.
#[test]
fn ac4_parent_close_guard_names_unfinished_children_then_closes() {
    let mut core = child(&ORDERED_CHILDREN[0]);
    let mut deploy = child(&ORDERED_CHILDREN[1]);
    let mut restart = child(&ORDERED_CHILDREN[2]);

    let state = family_state();
    assert!(state.validate().is_ok());
    let first = epic_closure_after_children(&state);
    assert!(!first.can_close, "parent cannot close with any child open");
    assert_eq!(
        first.unfinished,
        vec![
            CORE.to_owned(),
            FOLLOWUP_DEPLOY.to_owned(),
            FOLLOWUP_RESTART.to_owned()
        ],
        "confirmation names every unfinished child id"
    );
    for id in [CORE, FOLLOWUP_DEPLOY, FOLLOWUP_RESTART] {
        assert!(first.message.contains(id), "confirmation names {id}");
    }

    // Direct family form stays equivalent (pure over the three children).
    let first_direct = close_confirmation(&[core.clone(), deploy.clone(), restart.clone()]);
    assert_eq!(first_direct, first);

    for t in [&mut core, &mut deploy, &mut restart] {
        t.force_status_for_test(Status::Done);
    }
    let last = close_confirmation(&[core, deploy, restart]);
    assert!(last.can_close, "parent closes once every child is closed");
    assert!(last.unfinished.is_empty());
    assert!(last.message.contains("tracking ticket"));
}

/// Test-only terminal advance: the family-topology tests need terminal child
/// statuses to prove the close guard, without walking each child's individual
/// lifecycle (covered end-to-end for the core in AC2).
trait ForceStatus {
    fn force_status_for_test(&mut self, status: Status);
}

impl ForceStatus for Ticket {
    fn force_status_for_test(&mut self, status: Status) {
        let bytes = serde_json::to_value(&*self).expect("ticket serializes");
        let mut value = bytes;
        value["status"] = serde_json::to_value(status).expect("status serializes");
        *self = serde_json::from_value(value).expect("ticket round-trips");
    }
}

/// AC5 — every child carries standalone, concretely-testable metadata (2+
/// ACs, no cross-referencing ACs, ≤ Medium, explicit priority), and no child
/// references data that does not exist in the tree today.
#[test]
fn ac5_children_are_standalone_and_only_reference_shipped_seams() {
    for spec in ORDERED_CHILDREN {
        let kid = child(spec);
        assert!(
            kid.acceptance_criteria().len() >= 2,
            "{} needs >=2 concrete ACs",
            kid.id()
        );
        assert_eq!(kid.priority(), Priority::High);
        assert_ne!(
            kid.complexity(),
            Complexity::Large,
            "{} must fit a sprint",
            kid.id()
        );
        assert!(!kid.has_ui(), "no UI/embedding surface is in scope");
        for ac in kid.acceptance_criteria() {
            assert!(
                !ac.to_lowercase().contains("see the other ticket"),
                "{} ACs must stand alone: {ac}",
                kid.id()
            );
        }
        let joined = kid.acceptance_criteria().join("\n");
        // Existing seams only: oidc_routes.rs, compose_security_gate.rs, and
        // the shipped retry-the-login restart behaviour are real today.
        assert!(
            joined.contains("oidc_routes.rs")
                || joined.contains("compose_security_gate")
                || joined.contains("in-memory retry-the-login"),
            "{} references only shipped behaviour",
            kid.id()
        );
    }

    // Non-UI scope is real: the children are `has_ui=false`, so the PD/UX
    // design guard is not part of any child's path to Ready.
    for spec in ORDERED_CHILDREN {
        assert!(!child(spec).has_ui(), "{} must stay non-UI", spec.id);
    }
}

/// End-to-end topology walk: r1 and r2 are ready to start; r3 rests below its
/// gate; the parent closes only after all three reach a terminal child status.
#[test]
fn end_to_end_family_walk_matches_the_split_topology() {
    let mut state = family_state();
    assert!(state.validate().is_ok());
    let mut kids: Vec<Ticket> = ORDERED_CHILDREN.iter().map(child).collect();
    assert_eq!(kids[0].id().as_str(), CORE);
    assert!(kids[0].depends_on().is_empty());
    assert!(kids[1].depends_on().is_empty());
    assert_eq!(kids[2].depends_on().len(), 1);

    assert!(!close_confirmation(&kids).can_close);
    for kid in &mut kids {
        kid.force_status_for_test(Status::Done);
    }
    let closed = close_confirmation(&kids);
    assert!(closed.can_close);
    assert!(
        closed.message.contains(CORE)
            && closed.message.contains(FOLLOWUP_DEPLOY)
            && closed.message.contains(FOLLOWUP_RESTART)
    );

    // The production state accepts the same family: the gate exists, so
    // `depends_on` never dangles and no child blocks itself. Mirror the
    // terminal child statuses into state and validate the whole
    // family: the gate resolves a real dependency edge, no child dangles.
    for kid in kids {
        let id = kid.id().clone();
        state
            .ticket_mut(&id)
            .expect("child in state")
            .force_status_for_test(kid.status());
    }
    assert!(
        state.validate().is_ok(),
        "closed family validates: {:?}",
        state.validate()
    );
    let after = epic_closure_after_children(&state);
    assert!(after.can_close, "registered closed children close the epic");
    assert!(after.message.contains("tracking ticket"));
}
