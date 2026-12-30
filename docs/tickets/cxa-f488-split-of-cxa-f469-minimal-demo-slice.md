# CXA-F488 — Split CXA-F469 into a minimal demoable slice plus follow-up stories

**Source partitioned:** the full scope of the original **CXA-F469** as it exists
today on branch `feat/CXA-F469` (commit `9369eb1b`, not yet merged to
`origin/main`): the zero-IO retry policy, the `PaymentGatewayPort` outbound
port, the `run_payment_charge` orchestrated use case and its in-process
mock-harness integration suite.

**Why split:** that branch is +606 lines of pure, working engine with **no
composition-root wiring, no production adapter and no user-reachable surface**
(`grep` of `crates/app/src/builders.rs` finds zero `PaymentGatewayPort` hits;
`crates/presentation` has no payment surface). The retry engine is invisible, so
it cannot be demoed and the ticket stalls. Splitting follows the ratified
CXA-F444 → `r1`/`r2` pattern in
[`cxa-f471-split-of-cxa-f444-mvp-plus-blocked-billing-followup.md`](./cxa-f471-split-of-cxa-f444-mvp-plus-blocked-billing-followup.md):
one thin demoable slice ships now; externally-gated work freezes behind an
explicit gate with a verified-evidence unblock criterion; every child carries
standalone DEV-usable metadata.

## Resulting ticket family

| Ticket | Title | Status | Priority | Complexity | Gate |
|---|---|---|---|---|---|
| CXA-F469 | Payment retry orchestration (parent epic) | umbrella | High | Large | closes when slice moved |
| CXA-F469.r1 | Offline charge-demo: retry engine visible on the CLI | ready to start | High | Medium | none — dependency-free |
| CXA-F469.r2 | Production gateway adapter + config wiring | blocked | Medium | Medium | `VENDOR-GATEWAY` |
| CXA-F469.r3 | Ops visibility of charge outcomes | follow-up | Medium | Small | r1 audit rows feed it |

There is **no fourth child**: every line of F469 scope lands in exactly one of
r1/r2/r3 (scope ledger below).

## Scope ledger — exactly-once partition of CXA-F469

Each source scope line from `feat/CXA-F469` maps to exactly one child:

| Original CXA-F469 scope line | Child |
|---|---|
| `crates/application/src/payment_retry.rs` — `RetryPolicy`, `decide()`, `backoff_after()`, `RetryDecision`, deterministic tests | CXA-F469.r1 |
| `ports/outbound/payment_gateway.rs` — `PaymentGatewayPort::authorize`, adapter-classified `GatewayError`, mandatory idempotency key | CXA-F469.r1 |
| `use_cases/run_payment_charge.rs` — reuse caller key across retries, injected sleep, structured warn/error, terminal `AuditRecord` | CXA-F469.r1 |
| `crates/app/tests/payment_retry_cxa_f469_tdd.rs` — real use case against `MockPaymentHarness` | CXA-F469.r1 |
| Infrastructure `MockGatewayAdapter` wrapping the existing in-process mock, classifying scenarios at the boundary | CXA-F469.r1 |
| `coxagent charge-demo` CLI subcommand + composition-root dispatch; deterministic offline output and failure audit row | CXA-F469.r1 |
| Real gateway HTTP adapter implementing `PaymentGatewayPort` (adapter-side Transient/Permanent classification of HTTP status, connect errors and decline dialects) | CXA-F469.r2 |
| `payments.gateway_url` config key + env-ref secret, healed/validated at load; `builders.rs` wiring replacing mock when key present, mock when absent | CXA-F469.r2 |
| Secrets hygiene, rollback-by-config-removal, live sandbox evidence | CXA-F469.r2 |
| Dashboard ops/feed lane surfacing charge attempts, retry rate, mean attempts and last failure attribution from audit rows | CXA-F469.r3 |

## CXA-F469.r1 — Offline charge-demo (minimal demoable slice, unblocked)

**Description.** Land the already-written pure core from `feat/CXA-F469`
(policy, port, use case) unchanged, then close the one gap that makes it
visible: a deterministic offline charge demo. An infrastructure
`MockGatewayAdapter` wraps the existing `MockPaymentHarness` and classifies its
scenario output into `GatewayErrorKind` at the boundary. A CLI subcommand
`coxagent charge-demo` runs the real `run_payment_charge` use case and prints
the terminal `ChargeOutcome`, attempts consumed, total backoff, terminal error
code + provider message, and the human WHY line. No network, no secrets, no
wall-clock sleeping (sleep is the injected future factory), never binds `:4000`,
web/e2e untouched. This slice is deliberately the only story that must land
this sprint; it is demoable by running one command on a laptop in airplane mode.

**Priority / complexity:** High / Medium. **Dependencies:** none.

**Acceptance criteria (reviewer-visible, offline):**

- AC1 `coxagent charge-demo --scenario retryable --consumer cus_demo_42 --amount-minor 1999 --currency USD`
  runs fully offline and prints a terminal `Authorized { provider_txn_id, attempts, total_backoff }`
  block: a reviewer sees the transient first attempt retried and approved on
  attempt 2 with `total_backoff` 250ms and the SAME idempotency key reused on
  both attempts (double-charge guard), never a bare "success".
- AC2 `coxagent charge-demo --scenario permanent ...` prints
  `Failed { code, attempts: 1, last_error_kind: Permanent }` and the WHY line
  `card declined by issuer — hard refusal, no retry`; a reviewer sees zero
  sleeps/backoff and the provider message preserved. The terminal failure
  writes exactly one `AuditRecord` attributable to the supplied `--consumer`
  with attempts and reason.
- AC3 A retryable scenario that never recovers terminates at
  exactly 1 initial + 3 retries with backoff `[250, 500, 1000]` ms (bounded by
  `max_backoff_ms`), prints `retry budget exhausted after 3 transient failures`,
  and never hangs, binds a port, or requires network/credentials.
- AC4 Adapter and CLI contracts: `MockGatewayAdapter` classifies harness
  scenario outputs into `Transient`/`Permanent` at the adapter boundary
  (application stays zero-IO); the CLI defaults are `--amount-minor 1999`,
  `--currency USD`, and a consumer ref derived when `--consumer` is omitted;
  failures render `code`, `attempts`, `last_error_kind`, and WHY.
- AC5 Verification: `cargo test -p coxagent-application payment_retry` and
  `cargo test -p coxagent-app --test payment_retry_cxa_f469_tdd` pass; the
  composition path drives the REAL use case through `MockGatewayAdapter` with
  an injected sleep future (no real IO besides the port), and regression gates
  (`hexagonal_gate`, `cargo clippy --all-targets`, MSRV 1.80) stay green.

## CXA-F469.r2 — Production gateway adapter + config wiring (BLOCKED on VENDOR-GATEWAY)

**Description.** Add the real reqwest-based `PaymentGatewayPort` adapter and
wire it at the composition root behind optional config. Until the vendor
sandbox is proven, this story stays out of the sprint. Removing the config key
restores the mock adapter, so rollback is one config change.

**Priority / complexity:** Medium / Medium.
**Blocked-on edge:** depends on `VENDOR-GATEWAY` (external gate ticket id).
**Unblock criterion (verified evidence, not "attempted"):** the vendor
sandbox contract is published AND a single sandbox `POST` succeeds against it
with the request/response evidence recorded in this ticket. Only then does the
implementer start.

**Acceptance criteria:**

- AC1 With `payments.gateway_url` absent the composition root keeps the
  offline mock adapter and says so in output; with the key present the real
  adapter is selected, and the secret is resolved from an environment
  reference at load (never an inline literal, gitleaks-clean).
- AC2 The adapter classifies HTTP 429/5xx/timeouts/connect failures as
  `Transient` and 4xx hard declines / malformed-gateway responses as
  `Permanent` at the adapter boundary, preserving provider code and message;
  a classification table test covers each branch.
- AC3 Config load heals/validates `payments.gateway_url` like the existing
  `host_port` precedent (missing/blank is a valid mock state; malformed or
  unsupported scheme fails load naming the file and error); the secret value
  never appears in logs or rendered config.
- AC4 Retry orchestration is unchanged: caller-supplied idempotency key is
  reused across retries against the real adapter; a local fake-gateway
  integration test proves transient-then-approve and permanent-decline paths
  without depending on live vendor uptime in CI.
- AC5 Rollback is demonstrated: removing `payments.gateway_url` restores the
  mock adapter with no code revert and no stale secret references.

## CXA-F469.r3 — Ops visibility of charge outcomes (follow-up, next sprint)

**Description.** Surface charge attempt outcomes on the dashboard ops/feed
lane (retry rate, mean attempts, last failure code with attribution), derived
from the audit rows the demo slice emits. This is deliberately separated so a
UI ticket cannot block the offline demo.

**Priority / complexity:** Medium / Small.
**Unblock condition:** the offline demo slice is merged and emitting
`AuditRecord` rows; the dashboard feed contract inventory names the row shape
before implementation starts.

**Acceptance criteria:**

- AC1 A read-only feed panel lists recent charge outcomes (consumer ref,
  attempts, terminal code/kind, timestamp) newest first, paginated past 50
  rows, with an empty state explaining that running a charge demo fills it.
- AC2 Windowed metrics show today / 7d / lifetime retry rate and mean attempts
  plus a delta versus the previous window when history exists; zero-state
  hints replace bare zeros.
- AC3 The panel is read-only (no mutation endpoints); any future write endpoint
  still owes its RBAC check per project convention.
- AC4 The backend derives rows solely from existing `AuditRecord`s (no new
  persistence in this story); a pure aggregation test covers window
  boundaries, attribution, and the empty state.
- AC5 UI verification runs the golden-gate/Playwright suite after rebuilding
  the embedded web binary; no acceptance criterion defers its meaning to a
  sibling ticket.

## Sequencing / merge precondition (evidence recorded)

r1 opens by merging/rebasing `feat/CXA-F469` (pure core) onto the working
branch first: the split cannot demo code that is not on the branch. Verified
locally for this split: `git merge-base --is-ancestor 9369eb1b origin/main`
was false (core not on main), and the pure policy tests
(`cargo test -p coxagent-application --lib payment_retry`) plus the existing
`crates/app/tests/payment_retry_cxa_f469_tdd.rs` suite pass after the merge.
Then the adapter + CLI delta lands on top. The only conflict encountered was
the `ports/outbound/mod.rs` append seam, resolved by keeping the new
`payment_gateway` export (the older `payments` skeleton was already removed on
main and has zero callers).

## Split-family gate

`crates/application/tests/ticket_split_cxa_f488_tdd.rs` is the executable
contract: it mints the three children with the domain aggregate API and
asserts the exact parent/child shape, exactly-once scope cover, r2's
`VENDOR-GATEWAY` dependency and evidence-based unblock criterion, r1's
dependency-free start, standalone metadata (description, priority,
complexity, 2+ self-contained ACs, no cross-ticket references), and that this
document names the partitioned source.
