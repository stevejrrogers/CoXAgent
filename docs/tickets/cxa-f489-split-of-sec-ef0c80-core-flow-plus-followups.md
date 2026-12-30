# CXA-F489 — Split SEC-EF0C80 into a core-flow story plus follow-ups

> Status: **split recorded — children minted here; SEC-EF0C80 becomes a
> tracking epic only.** The parent is not blocked; it was oversized. The split
> follows the repo's evidence-first split precedent
> (`docs/tickets/cxa-f471-split-of-cxa-f444-mvp-plus-blocked-billing-followup.md`,
> `crates/application/tests/ticket_split_cxa_f471_tdd.rs`) exactly: `Ticket`,
> `TicketId`, `set_parent`, `add_dependency`, `set_acceptance_criteria`,
> `TechnicalDesign`, `UxDesign` and `transition_to` already exist — no
> contracts/domain change.
>
> **Ledger note (ASK-BA, documented like CXA-F471):** SEC-EF0C80's original
> prose is not persisted in this checkout — `grep -rn "EF0C80" .` returns zero
> hits in sources, docs, `.coxagent/`, or `deploy/data/TL/state/state.json`
> (3 TL-* tickets only), while the ticket itself is not in this project's
> state. What IS in the tree is the authenticated security-sweep family
> evidence below and the design-context seams this split partitions. No
> fixture, transcript, source file or runtime state is invented: every child
> AC names behaviour observable at a file path that exists on this branch.
> The split is deliberately anchored to the security/OIDC/deploy surfaces the
> SEC family owns; it does not restate a parent body it cannot read.

## 0. The ordered child contract (AC1)

`SEC-EF0C80` is the epic. Its children, **in order**, are:

| # | Child id | One-line scope | Dependency (named gate / child) |
|---|----------|----------------|--------------------------------|
| 1 | **SEC-EF0C80.r1** | Core authentication/session path: extract the existing OIDC flow-lifecycle predicates into a pure `flow_lifecycle(now, created) -> FlowVerdict` and surface expired/used/unknown-state failure feedback distinctly. | none — unblocked, this sprint |
| 2 | **SEC-EF0C80.r2** | Deploy-surface edge cases: extend `compose_security_gate.rs` Rule set toward runtime/app-service credential coverage behind the same pure `(path, contents)` seam and split fixtures into their own file. | none — `.r1` is not required to begin; `.r3` does not gate it |
| 3 | **SEC-EF0C80.r3** | Restart-semantics follow-up: flow-state survival across a hub restart (single-hub restart currently means "retry the login"). | **STORAGE-DECISION-GATE** — blocked until the gate criterion below is met |

The order is contractual: the core-flow story is first so the sprint has a
shippable vertical slice; follow-ups never sit hidden inside SEC-EF0C80.
`.r1`/`.r2` have no dependency edges. `.r3` carries a Blocked disposition and
an explicit `depends_on: STORAGE-DECISION-GATE` edge. The gate is a named
**ticket** dependency, not a magic string: `ProjectState::validate` rejects
dangling `depends_on` ids, and `selection::deps_satisfied` only resolves
against a real ticket at `Done | Documented | Verified`, so
STORAGE-DECISION-GATE must exist in state (defaulted `Pending`) for `.r3` to
be honestly blocked, and closes only after the criterion below is logged.
Owner: SA. Unblock criterion verbatim:

> **Unblock criterion (verbatim):** "storage decision ratified AND a green
> `docker compose up` logged in-ticket".

"Attempted" is deliberately not the gate: the team lessons require a verified
working build before blocked work opens. No child inherits a dependency on the
epic itself (terminal-parent blockers can never schedule — the `CXA-F461`
lesson), and no external ticket is re-pointed at a child by this split.

## 1. SEC-EF0C80.r1 — Core flow (this sprint)

**Priority:** High · **Complexity:** Medium · **Status:** unblocked, ready to
start · **Depends on:** none.

### WHAT & WHY

The always-hit login/session path is `crates/presentation/src/server/oidc_routes.rs`
(409 lines, verified line-by-line): process-global in-memory `Flows` map
(`RwLock<HashMap<String, (String, String, Instant)>>`) pruned lazily by
`FLOW_TTL_SECS = 600` only on `oidc_login`; one-time state consumption in
`oidc_callback`; a TTL check that duplicates the prune predicate; hand-built
cookie string with the SameSite=Lax rationale comment. `oidc_login` and
`oidc_callback` route signatures stay unchanged (internal refactor only).

This is the parent's primary user-visible behaviour: a user can start SSO,
return to the callback, and either establish a session or learn why the flow
failed. The depth bar requires the failure to say WHY. The existing handler can
already distinguish expired state, one-time-used state, and unknown state
server-side, but today all prune/expiry paths collapse into one
"unknown or expired state" response with no operator-visible attribution.

### Scope (exact)

1. Extract the existing predicates into pure functions in `oidc_routes.rs`:
   `flow_fresh(created, now) -> bool`, a pure
   `flow_lifecycle(now, created) -> FlowVerdict` (fresh / expired / consumed),
   and a state-lookup verdict that distinguishes unknown from consumed state
   using the existing `Flows` map state. Handlers consume the pure verdict; IO
   stays where it is (hexagonal-gate clean, no new port).
2. Consolidate the duplicated TTL logic: lazy prune and callback expiry use
   the SAME pure predicate so the two can never disagree.
3. Surface the three failure causes distinctly at the callback response, with
   an operator-visible reason (`expired` vs `already used` vs `unknown`) —
   no silent failure. Session creation and the `SameSite=Lax` cookie contract
   are unchanged.

### Acceptance criteria

- **AC-r1.1 (pure lifecycle contract):** `oidc_login` and `oidc_callback` keep
  their route signatures and use the extracted pure `flow_lifecycle` verdict;
  stale flow pruning and callback expiry use one predicate, preserving
  `FLOW_TTL_SECS = 600` and the exact tuple shape
  `HashMap<String, (verifier, nonce, created)>`.
- **AC-r1.2 (failure feedback):** a failed callback reports WHY the state
  failed — expired / already used / unknown — using the verdict the server
  already distinguishes; the user and the operator-visible response are no
  longer silent about the cause. The success path is unchanged.
- **AC-r1.3 (regression tests):** pure verdict tests cover fresh, stale,
  consumed/replayed, and unknown state, superseding the placeholder
  `flows_prune_keeps_only_fresh_entries` boolean pair; no browser/OIDP
  dependency is faked in unit tests.
- **AC-r1.4 (self-containment):** `.r1` ships, demos and closes without `.r2`
  or `.r3`; no code path may require a flow persistence store introduced only
  by `.r3`.

### Test plan (pure functions over existing state)

- Fresh flow → fresh verdict; 601s-old flow → expired, matching the existing
  prune boundary.
- Consumed state (removed by callback) → already-used; never-seen state →
  unknown, per the one-time-use contract.
- `cargo test -p coxagent-presentation` + `cargo clippy --all-targets` green;
  no UI/embedding change (Playwright goldens unaffected).

---

## 2. SEC-EF0C80.r2 — Deploy-surface follow-up (next up, unblocked)

**Priority:** High (inherits parent) · **Complexity:** Medium ·
**Depends on:** none — **not** blocked by `.r1` or `.r3`.

### WHAT & WHY

`crates/app/tests/compose_security_gate.rs` (825 lines today) is the
COX-C012 security gate: a pure `(path, contents)` predicate over real
`docker-compose*.yml` files, with fixtures for Rule 1 (`${VAR:?msg}` required
marker), Rule 2 (default passwords), Rule 3 (hardcoded `POSTGRES_PASSWORD`)
and Rule 4 (`requirepass`). Its Rule set stops at the DB/message-bus compose
surface. Runtime/app-service credentials that the hub itself injects are not
yet covered by the same gate, so a deployed app can still carry a credential
shape the gate does not inspect.

This is genuinely separate from `.r1`: the user-visible capability is
**deploy-time credential safety**, not login-time flow behaviour. `.r1` does
not deliver it; `.r3` does not gate it.

### Scope (exact)

1. Extend the `compose_security_gate` Rule set toward runtime/app-service
   credential coverage, keeping the SAME pure `(path, contents)` function
   seam (no IO inside the predicate; the file-reading driver stays as-is).
2. Split fixtures into their own file so `compose_security_gate.rs` returns
   under the ~500-line seam rule, preserving every planted-fixture assertion
   and the COX-C012 Rules 1–4 behaviour.

### Acceptance criteria

- **AC-r2.1 (coverage):** app-service credential coverage is added behind
  the existing pure `(path, contents)` seam; Rules 1–4 keep their current
  clean/violating fixture outcomes verbatim.
- **AC-r2.2 (size + depth):** fixture fixtures live in their own file,
  `compose_security_gate.rs` is under ~500 lines, and a planted
  app-service credential violation is caught with a message naming the
  offending service + key (attribution, not a bare failure).
- **AC-r2.3 (independence):** `.r2` builds, tests and closes without `.r1`
  or `.r3` being done; it does not depend on the OIDC predicate refactor.

### Test plan

- Pure tests over `(path, contents)` for the new app-service rule, plus the
  existing before/after fixture pairs.
- `cargo test -p coxagent-app --test compose_security_gate` and
  `cargo clippy --all-targets` green.

---

## 3. SEC-EF0C80.r3 — Restart-semantics follow-up (blocked)

**Priority:** High (inherits parent) · **Complexity:** Small (AC-complete but
Blocked) · **Depends on:** **STORAGE-DECISION-GATE**.

### WHAT & WHY

`.r1` deliberately keeps the in-memory `Flows` map. The in-file comment in
`oidc_routes.rs` already defines current single-hub restart semantics:
"login retries cost one extra hop and no user data." Persisting flow state
across a hub restart changes that contract (a returning browser could resume
or must retry), and that needs a storage decision the codebase has not made.
This child is **genuinely separate**: `.r1` and `.r2` do not deliver
restart-survival behaviour, and `.r3` cannot be honestly scoped until a flow
store exists.

### Gate (unblock criterion, verbatim)

> "storage decision ratified AND a green `docker compose up` logged in-ticket"

Owner: SA (storage is an architecture call). Until both halves are recorded,
`.r3` stays below its gate; nothing in its ACs presumes an attempted-but-
unverified fix.

### Acceptance criteria

- **AC-r3.1:** with a ratified flow-storage decision, the outcome of a
  login flow started before a single-hub restart is documented and tested for
  the post-restart callback (resume or explicit retry), matching the
  chosen store.
- **AC-r3.2:** until `.r3` ships, current in-memory semantics remain
  unchanged — a restart invalidates in-flight flows and the user retries;
  no `.r1`/`.r2` behaviour may be made dependent on this future store.
- **AC-r3.3 (gate proof):** the child may start only after
  `STORAGE-DECISION-GATE` is satisfied with a logged green
  `docker compose up`; blocked status does not justify missing ACs.

---

## 4. Traceability: where every SEC-EF0C80 concern lands (AC1/AC5)

| Source seam in tree today | Child owner | Why this seam is real |
|---------------------------|-------------|-----------------------|
| `crates/presentation/src/server/oidc_routes.rs` — `Flows`, `FLOW_TTL_SECS=600`, one-time state consumption, TTL check, SameSite=Lax cookie | `.r1` | shipped OIDC login/callback path |
| `crates/app/tests/compose_security_gate.rs` — pure `(path, contents)` Rules 1–4, 825 lines | `.r2` | shipped deploy security gate, oversized |
| `oidc_routes.rs` in-file restart comment + absent flow persistence | `.r3` | the only edge case whose premise is external/unbuilt |

Disjointness: `.r1` owns OIDC lifecycle verdicts; `.r2` owns compose
credential coverage; `.r3` owns restart survival. No scope line sits under two
siblings; `.r1` carries the primary user-visible login/session behaviour; no
follow-up capability is silently required for the core demo.

No child references entities, states, or behaviour that do not exist in the
tree today: `Flows`, `FlowVerdict`, `flow_lifecycle` as the extraction target,
`FLOW_TTL_SECS`, `oidc_login`, `oidc_callback`, `compose_security_gate`,
`set_parent`, `add_dependency`, `set_acceptance_criteria`, `TechnicalDesign`,
`UxDesign`, `transition_to`, `Ticket`/`TicketId`, `Complexity`, `Priority`,
`Status` are either already present or are the explicitly-named pure
extraction the ticket itself authorizes. `STORAGE-DECISION-GATE` is a
named gate dependency whose `Ticket` must be present in `ProjectState` for
`.r3`'s edge to validate; it is a dependency handle used by the real
dependency radar (`dependency_radar::blocked_by`), not a fabricated user
story.

## 5. Epic close guard (AC4)

SEC-EF0C80 is a tracking epic only. Its closure is guarded by the same family
contract the split tests encode:

- **Blocked close:** SEC-EF0C80 cannot close while any child is open. The
  close confirmation names the unfinished child ids explicitly (for example,
  `unfinished child ids: SEC-EF0C80.r2, SEC-EF0C80.r3`), never a bare count.
- **Tracking close:** once every child is closed, SEC-EF0C80 closes as a
  tracking ticket, with the confirmation naming all three closed children.
  "Closed" means `Done | Documented | Verified` (the shipped terminal set),
  excluding `Rejected` unless the split is explicitly cancelled.
- **Where the family lives:** this split is an **epic contract**, exactly like
  CXA-F471/CXA-F461. This checkout does not contain SEC-EF0C80 in
  `ProjectState`, so registration of the epic row (or its equivalent in the
  project's tracker) and the ordered child list is the closure's social
  guard; no state fixture is invented here. In the implementation, child
  `parent_id` is set with `set_parent(Role::Sa, SEC-EF0C80)`, which is the
  link the shipped subtask/hygiene logic reads.
- **Registration in state:** a `ProjectState` that holds the family also
  contains an epic row `SEC-EF0C80` (non-UI Feature, tracking only) and a
  `STORAGE-DECISION-GATE` row; child `parent_id`s point at the epic. The
  family test proves the whole state passes `ProjectState::validate()` and
  that the parent's close decision (pure function over its registered
  children) flips only after all three child rows are terminal.
- **Not a domain change:** `Ticket`, `parent_id`, `set_parent`, dependency
  edges and terminal status semantics already exist; this ticket adds no new
  production path, no schema, no migration. The family contract exercises
  those existing aggregate types directly in
  `crates/application/tests/ticket_split_cxa_f489_tdd.rs`. The runtime
  continues to use the existing parent/subtask semantics (CXA-F381
  `parent_id`, `has_live_children` hygiene, `deps_satisfied` gate); this
  split does not add a new close-gate route or a UI confirm dialog.

## 6. Acceptance mapping (ticket AC → test)

| Ticket AC | Proof |
|-----------|-------|
| AC1 ordered child list, ids, one-line scope, stated dependencies, perfect cover | `ac1_ordered_three_child_topology_with_scope_and_deps`, `ac1_scope_partition_is_a_perfect_cover` |
| AC2 core self-contained/startable, primary behaviour end-to-end | `ac2_core_flow_starts_and_ships_without_followups` |
| AC3 follow-ups separate, capability + child/gate dependency + blocked | `ac3_followups_are_separate_and_blocked_by_named_dependencies` |
| AC4 close guard names unfinished ids; tracking close after all closed | `ac4_parent_close_guard_names_unfinished_children_then_closes`, `end_to_end_family_walk_matches_the_split_topology` |
| AC5 no invented data/state/behaviour | `ac5_children_are_standalone_and_only_reference_shipped_seams` |

## 7. Non-goals / scope freeze

- No OIDC behaviour rewrite in this split ticket itself (that is `.r1`), no
  compose-rule rewrite in the split ticket itself (`.r2`), no persistence
  design (`.r3` gate).
- No domain/contracts change, no HTTP/API surface change, no UI or embedded
  asset change, no Playwright golden change.
- No "full-fat SSO" edge cases hidden in the core; `.r3`'s restart semantics
  stay out of `.r1`.
- Deploy constraint for any child that binds the app: host port **8101** only
  (`8101:<container-port>` in docker-compose); never bind hub port 4000 from
  a trial build.

## 8. Ticket metadata (standalone, consumable by DEV)

| id | type | priority | complexity | disposition |
|----|------|----------|------------|-------------|
| SEC-EF0C80 | epic (tracking) | High | Medium | open until all children closed |
| SEC-EF0C80.r1 | Feature | High | Medium | Ready once design attached; no deps |
| SEC-EF0C80.r2 | Feature | High | Medium | unblocked; no deps |
| SEC-EF0C80.r3 | Feature | High | Small | Blocked on STORAGE-DECISION-GATE; ACs complete |

A runnable registration is `ProjectState` = `{parent epic SEC-EF0C80, gate
STORAGE-DECISION-GATE, children .r1/.r2/.r3 with parent_id=SEC-EF0C80}`; the
family test builds exactly this and validates it. `.r3`'s status in state
is `Pending` (the gate is unratified); "Blocked" is its delivery
disposition, expressed by the unresolved `depends_on` edge, which is what the
production `deps_satisfied`/dependency-radar gates read.

Each child is minted via `Ticket::new` as a non-UI Feature with standalone
description + ≥2 concrete ACs, then `set_parent(Role::Sa, SEC-EF0C80)` and
`add_dependency` for stated edges. Children carry `parent_id =
SEC-EF0C80`; the epic owns the close guard, not the reverse.
