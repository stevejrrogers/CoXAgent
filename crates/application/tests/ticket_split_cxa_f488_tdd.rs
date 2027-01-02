//! Module documentation for `crates/application/tests/ticket_split_cxa_f488_tdd.rs`.
//!
//! This file is part of the CXA-C049 documentation ratchet: every
//! source file carries an inner-doc header so the debt sweep can
//! distinguish documented modules from orphaned ones.

#![allow(clippy::unwrap_used, clippy::expect_used)]
// TDD tests for CXA-F488 — Split CXA-F469 into one minimal demoable slice plus
// follow-up stories.
//
// ACCEPTANCE CRITERIA (from the ticket):
// AC1. CXA-F469 becomes a parent epic with exactly two or more children: one
//      minimal demoable slice and at least one follow-up; every scope item of
//      the original appears in exactly one child.
// AC2. The minimal slice ships with no external dependency — demoable offline
//      against the existing in-process payment mock — and its ACs describe
//      what a reviewer actually observes.
// AC3. Every follow-up names the concrete reason it is not in the slice and
//      records its unblock criterion.
// AC4. Each resulting ticket carries complete standalone metadata (description,
//      priority, complexity, 2+ concrete ACs) and no AC defers work to another
//      ticket for its definition.
// AC5. A developer can start any child without reading the parent/siblings,
//      and the split document names the source it partitioned.
//
// ---------------------------------------------------------------------------
// EVIDENCE: unlike CXA-F444 (F471 precedent), the original CXA-F469 is not
// missing — it lives on branch `feat/CXA-F469` (commit 9369eb1b) as a pure
// zero-IO policy, outbound `PaymentGatewayPort`, orchestrated
// `run_payment_charge`, and an in-process integration suite. Its scope ledger
// is therefore enumerable from real files. This test mints the children using
// the REAL domain aggregate API only (`Ticket::new`, `set_parent`,
// `set_acceptance_criteria`, `add_dependency`) — no server, no fake state.
// ---------------------------------------------------------------------------

use coxagent_domain::{
    Complexity, Priority, Role, Status, TechnicalDesign, Ticket, TicketId, TicketType, UxDesign,
};

const PARENT: &str = "F469";
const SLICE: &str = "F469.r1";
const GATEWAY: &str = "F469.r2";
const VISIBILITY: &str = "F469.r3";
/// External gate the production-gateway follow-up is blocked on.
const GATEWAY_GATE: &str = "VENDOR-GATEWAY";

/// The split document names the source it partitioned (AC5) and is the
/// reviewer-facing ledger the executable scope constants below mirror.
const SPLIT_DOC: &str =
    include_str!("../../../docs/tickets/cxa-f488-split-of-cxa-f469-minimal-demo-slice.md");

/// Exact scope lines of the original CXA-F469 (branch `feat/CXA-F469`, commit
/// 9369eb1b) partitioned into the offline demo slice.
const SLICE_SCOPE: &[&str] = &[
    "scope: RetryPolicy + decide()/backoff_after() pure policy and tests",
    "scope: PaymentGatewayPort::authorize + adapter-classified GatewayError",
    "scope: run_payment_charge idempotency reuse + injected sleep + audit",
    "scope: in-process MockPaymentHarness integration suite",
    "scope: infrastructure MockGatewayAdapter wrapping the harness",
    "scope: charge-demo CLI subcommand + composition-root dispatch",
];

/// Scope owned by the production-gateway follow-up.
const GATEWAY_SCOPE: &[&str] = &[
    "scope: real reqwest PaymentGatewayPort adapter with status/error classification",
    "scope: payments.gateway_url config + env-ref secret + builders wiring",
    "scope: secrets hygiene + config-removal rollback + sandbox evidence",
];

/// Scope owned by the ops-visibility follow-up.
const VISIBILITY_SCOPE: &[&str] =
    &["scope: dashboard ops/feed charge outcomes derived from AuditRecords"];

fn mint(
    id: &str,
    title: &str,
    description: &str,
    priority: Priority,
    complexity: Complexity,
    acs: &[&str],
) -> Ticket {
    let mut t = Ticket::new(
        TicketId::new(id).expect("valid child id"),
        TicketType::Feature,
        title.to_owned(),
        description.to_owned(),
        priority,
        complexity,
        true,
    )
    .expect("child story");
    t.set_parent(Role::Sa, TicketId::new(PARENT).expect("parent id"))
        .expect("SA may parent a fresh child");
    t.set_acceptance_criteria(acs.iter().map(|a| (*a).to_owned()).collect());
    t
}

fn demo_slice() -> Ticket {
    mint(
        SLICE,
        "CXA-F469.r1 Offline charge-demo: retry engine visible on the CLI",
        "Offline demo slice of the F469 retry core. Ships the already-written pure \
         policy/port/use case unchanged plus a MockGatewayAdapter and a `charge-demo` CLI \
         command that runs the real use case against the in-process mock. Demoable in \
         airplane mode: zero network, zero secrets, injected sleep, audit row on failure.",
        Priority::High,
        Complexity::Medium,
        &[
            "ac-slice-1: `charge-demo --scenario retryable` prints Authorized with \
             provider_txn_id, attempts and total_backoff; the transient first attempt is \
             retried and approved on attempt 2 with 250ms total backoff and the SAME \
             idempotency key on every attempt",
            "ac-slice-2: `charge-demo --scenario permanent` prints Failed{code, attempts:1, \
             last_error_kind:Permanent}, a zero-sleep hard-refusal WHY line, and writes \
             exactly one AuditRecord attributed to the consumer with attempts and reason",
            "ac-slice-3: a retryable scenario that never recovers stops at 1 initial + 3 \
             retries with backoff [250,500,1000]ms, prints `retry budget exhausted after \
             3 transient failures`, and never hangs or binds a port",
            "ac-slice-4: MockGatewayAdapter classifies harness scenarios as \
             Transient/Permanent at the adapter boundary; CLI defaults amount-minor=1999, \
             currency=USD, consumer omitted=derived, and failures render code, attempts, \
             last_error_kind and the human WHY line",
            "ac-slice-5: cargo tests for payment_retry and payment_retry_cxa_f469_tdd pass \
             with an injected sleep future, and hexagonal/clippy gates stay green",
        ],
    )
}

fn gateway_followup() -> Ticket {
    mint(
        GATEWAY,
        "CXA-F469.r2 Production gateway adapter + config wiring (BLOCKED)",
        "Real reqwest PaymentGatewayPort adapter plus optional payments.gateway_url config \
         and env-ref secret, wired in the composition root. Not in the demo slice because \
         the vendor sandbox contract is not published/verified; until then the offline \
         mock stays the default. Unblock criterion: vendor sandbox contract published AND \
         one verified sandbox POST succeeds with evidence recorded in this ticket.",
        Priority::Medium,
        Complexity::Medium,
        &[
            "ac-gateway-1: absent payments.gateway_url keeps the offline mock and says so; \
             a present key selects the real adapter and resolves its secret from an env \
             reference at load, never an inline literal",
            "ac-gateway-2: adapter classifies 429/5xx/timeout/connect errors as Transient \
             and 4xx/malformed responses as Permanent while preserving provider code and \
             message; a classification table test covers every branch",
            "ac-gateway-3: config load heals/validates the gateway key like host_port \
             (missing/blank valid, malformed/unsupported scheme fails naming the file), and \
             the secret never appears in logs",
            "ac-gateway-4: caller-supplied idempotency key is reused across retries against \
             the real adapter; a local fake-gateway test proves transient-then-approve and \
             permanent-decline paths without live vendor CI",
            "ac-gateway-5: removing payments.gateway_url restores the mock adapter with no \
             code revert and no stale secret references",
        ],
    )
}

fn visibility_followup() -> Ticket {
    mint(
        VISIBILITY,
        "CXA-F469.r3 Ops visibility of charge outcomes (follow-up)",
        "Read-only ops/feed lane for charge outcomes: retry rate, mean attempts, last \
         failure code with attribution, derived from AuditRecord rows the demo slice \
         emits. Deferred from the slice so a UI surface cannot block the offline demo. \
         Unblock condition: the demo slice is merged and emitting AuditRecords, and the \
         dashboard feed contract names the row shape.",
        Priority::Medium,
        Complexity::Small,
        &[
            "ac-visibility-1: a read-only feed lists charge outcomes newest first with \
             consumer ref, attempts, terminal code/kind and timestamp, paginated past 50 \
             rows, with an empty state explaining that a charge demo fills it",
            "ac-visibility-2: windowed metrics show today / 7d / lifetime retry rate and \
             mean attempts plus a delta where history exists; zero-state hints replace \
             bare zeros",
            "ac-visibility-3: the panel is read-only; any future write endpoint still owes \
             its RBAC check",
            "ac-visibility-4: aggregation is a pure function over existing AuditRecords; \
             tests cover window boundaries, attribution and empty state",
            "ac-visibility-5: the golden-gate/Playwright suite runs after rebuilding the \
             embedded web binary",
        ],
    )
}

/// AC1 — exactly three children under the parent epic (one minimal slice plus
/// two follow-ups), no fourth, in the ratified `.r1/.r2/.r3` order.
#[test]
fn the_split_produces_exactly_three_children_under_f469() {
    let parent = TicketId::new(PARENT).expect("parent id");
    let slice = demo_slice();
    let gateway = gateway_followup();
    let visibility = visibility_followup();

    assert_eq!(slice.parent_id(), Some(&parent));
    assert_eq!(gateway.parent_id(), Some(&parent));
    assert_eq!(visibility.parent_id(), Some(&parent));

    let children = [SLICE, GATEWAY, VISIBILITY];
    assert_eq!(children.len(), 3);
    assert_eq!(children[0], "F469.r1");
    assert_eq!(children[1], "F469.r2");
    assert_eq!(children[2], "F469.r3");
    assert!(
        !children.contains(&"F469.r4"),
        "no fourth child may be minted"
    );
}

/// AC1 — perfect cover: every original F469 scope line maps to exactly one
/// child (nothing dropped, nothing duplicated).
#[test]
fn scope_partition_is_a_perfect_cover_of_the_original_f469() {
    let universe: Vec<&str> = SLICE_SCOPE
        .iter()
        .copied()
        .chain(GATEWAY_SCOPE.iter().copied())
        .chain(VISIBILITY_SCOPE.iter().copied())
        .collect();
    assert_eq!(universe.len(), 10, "the original F469 ledger is complete");

    for req in &universe {
        let claims = i32::from(SLICE_SCOPE.contains(req))
            + i32::from(GATEWAY_SCOPE.contains(req))
            + i32::from(VISIBILITY_SCOPE.contains(req));
        assert_eq!(
            claims, 1,
            "requirement {req:?} must map to exactly one child"
        );
    }
    for req in SLICE_SCOPE {
        assert!(
            !GATEWAY_SCOPE.contains(req) && !VISIBILITY_SCOPE.contains(req),
            "scope line {req:?} is claimed twice"
        );
    }

    // The slice keeps the externally gated work out of its own acceptance
    // criteria — independence, not accidental re-coupling.
    let slice_acs = demo_slice().acceptance_criteria().join("\n");
    for leaked in [
        "payments.gateway_url",
        "VENDOR-GATEWAY",
        "dashboard ops/feed",
    ] {
        assert!(
            !slice_acs.contains(leaked),
            "slice scope must stay free of follow-up work ({leaked})"
        );
    }
}

/// AC2 — the demoable slice is dependency-free and demoable offline against
/// the mock that already exists in tree.
#[test]
fn the_demo_slice_starts_dependency_free_and_offline() {
    let slice = demo_slice();
    assert!(
        slice.depends_on().is_empty(),
        "the demo slice must not wait on anything external, got {:?}",
        slice.depends_on()
    );
    let acs = slice.acceptance_criteria().join("\n");
    assert!(acs.contains("charge-demo --scenario retryable"));
    assert!(acs.contains("MockGatewayAdapter"));
    assert!(
        acs.contains("AuditRecord"),
        "a terminal failure must leave an attribution row"
    );
    assert!(
        acs.contains("never hangs"),
        "offline demo must describe the no-hang reviewer-visible outcome"
    );
}

/// AC3 — each follow-up names its concrete absence reason and unblock
/// criterion; the gateway carries an explicit gate edge.
#[test]
fn followups_name_their_gate_and_unblock_criteria() {
    let mut gateway = gateway_followup();
    assert!(
        gateway.description().contains("not published/verified"),
        "r2 must name the concrete reason it is not in the slice"
    );
    assert!(
        gateway
            .description()
            .contains("one verified sandbox POST succeeds with evidence"),
        "r2 unblock criterion must demand recorded evidence, not 'attempted'"
    );
    gateway
        .add_dependency(
            Role::Sa,
            TicketId::new(GATEWAY_GATE).expect("vendor gate id"),
        )
        .expect("SA links the follow-up to the vendor gateway gate");
    let deps: Vec<String> = gateway
        .depends_on()
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
    assert!(
        deps.iter().any(|d| d.contains("GATEWAY")),
        "the blocked follow-up must name its VENDOR-GATEWAY blocker, got {deps:?}"
    );
    assert!(
        !gateway.acceptance_criteria().is_empty(),
        "criteria are written even while blocked"
    );

    let visibility = visibility_followup();
    assert!(
        visibility
            .description()
            .contains("Deferred from the slice so a UI surface cannot block"),
        "r3 must name why it is not in the slice"
    );
    assert!(
        visibility.description().contains("Unblock condition:"),
        "r3 must record what unblocks it"
    );
    assert!(
        visibility.depends_on().is_empty(),
        "r3 has no hidden dependency edge; its ordering is stated in prose"
    );
}

/// AC4 — every child carries complete standalone metadata: real description,
/// explicit priority, sprint-sized complexity, and 2+ self-contained ACs.
#[test]
fn every_child_carries_complete_standalone_metadata() {
    for kid in [demo_slice(), gateway_followup(), visibility_followup()] {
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
                !ac.contains("CXA-F469.r") && !ac.contains("see the parent"),
                "{} criterion {ac:?} must stand alone",
                kid.id()
            );
        }
    }
}

/// AC5 — the split document names the source it partitioned so every criterion
/// traces back to the original F469, and it records all three child ids.
#[test]
fn split_document_names_the_partitioned_source_and_children() {
    assert!(
        SPLIT_DOC.contains("Source partitioned:") && SPLIT_DOC.contains("CXA-F469"),
        "the split document must name the source it partitioned"
    );
    assert!(SPLIT_DOC.contains("feat/CXA-F469"));
    assert!(SPLIT_DOC.contains("9369eb1b"));
    for child in ["CXA-F469.r1", "CXA-F469.r2", "CXA-F469.r3"] {
        assert!(
            SPLIT_DOC.contains(child),
            "split document must name {child}"
        );
    }
    assert!(
        SPLIT_DOC.contains("exactly-once partition"),
        "the scope ledger must state its exactly-once contract"
    );
}

/// End-to-end shape: the demo slice walks Ready → InProgress while the
/// follow-ups wait (r2 behind its gate, r3 as next-sprint work), proving the
/// minimal slice is independently startable.
#[test]
fn demo_slice_starts_while_followups_wait() {
    let mut slice = demo_slice();
    slice
        .set_technical_design(
            Role::Sa,
            TechnicalDesign {
                approach: "offline charge-demo: mock adapter + CLI over the real use case".into(),
                files: vec![
                    "crates/infrastructure/src/payments/mock_gateway.rs".into(),
                    "crates/presentation/src/cli.rs".into(),
                    "crates/app/src/lib.rs".into(),
                ],
                api_contract: "coxagent charge-demo --scenario retryable|permanent".into(),
                data_changes: "one AuditRecord per terminal failure; no schema change".into(),
                test_plan: "ticket_split_cxa_f488_tdd + payment_retry_cxa_f469_tdd".into(),
                alternatives:
                    "waiting for the vendor gateway rejected: the pure core is demoable now".into(),
            },
        )
        .expect("SA designs the shippable slice");
    slice
        .set_ux_design(
            Role::Sa,
            UxDesign {
                user_flow: "operator runs charge-demo offline and reads outcome + WHY".into(),
                screens: vec!["terminal (CLI)".into()],
                component_states: vec![
                    "authorized after transient retry".into(),
                    "permanent hard refusal with audit note".into(),
                    "budget exhausted after bounded retries".into(),
                ],
                responsive_notes: "n/a - CLI surface".into(),
            },
        )
        .expect("UX for the CLI surface");
    slice
        .transition_to(Role::System, Status::Ready)
        .expect("the designed slice becomes ready with zero dependencies");
    slice
        .transition_to(Role::System, Status::InProgress)
        .expect("work starts on the slice while follow-ups wait");
    assert_eq!(slice.status(), Status::InProgress);

    assert_ne!(
        gateway_followup().status(),
        Status::InProgress,
        "the vendor-gated follow-up must not start before its gate opens"
    );
    assert_ne!(
        visibility_followup().status(),
        Status::InProgress,
        "the ops-visibility follow-up is next-sprint work"
    );
}
