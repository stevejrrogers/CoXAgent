# CXA-F497 — release-candidate verification report

**Verdict: NO-GO.** Candidate `ee48ad737334f6fe4ce500f85dba9c4c9d2c47f8`
(Cargo **2.38.0**) passed the REST store auth matrix, the presentation
auth/dispatch gates, the local v1 Playwright suite and the auth Playwright
suite. Two independent release-blocking issues prevent sign-off:

1. **CXA-B497-1** — `cargo test --workspace` hangs in
   `coxagent-infra-telemetry::init_guard_test::otlp_exporter_with_an_unreachable_collector_does_not_abort_init`;
   no trustworthy full-suite exit code/summary was produced. An isolated
   `timeout 40s` rerun of that exact test also failed to complete (exit 124),
   so this is a reproducible defect, not a one-off scheduling flake.

Local default startup **passed** on the corrected probe:
`COXAGENT_REMOTE_STORE_URL` unset, file store, open auth, UI served, health
and readiness 200, and clean shutdown on non-hub ports. An earlier draft
recorded a false CXA-B497-2 failure by polling `/api/auth/status` (not a route)
and then by tripping the auth rate limiter; that bug is now explicitly
resolved as a probe error and is **not** a candidate blocker.

Under the F497 rule, `unrun` is not `pass`, and every required gate must be
`pass`. No production code, API, schema, or fixture was changed by this
verification. No P4 direct-DB neutralization or M6 discussion scope is included.

## Immutable candidate identity

| Field | Value |
|---|---|
| Git SHA | `ee48ad737334f6fe4ce500f85dba9c4c9d2c47f8` |
| Cargo version | `2.38.0` |
| Binary | `target/debug/coxagent` (197,675,160 bytes) |
| Binary SHA-256 | `b8264dfef7716b7cdc7ec2fee81b71c640cb5e268e09451a32c43ae80bb9a634` |
| Fixture aggregate SHA-256 | `0929406d60cd5c24175c34c95b400d42d4fdae41156eea75239432768ffaeea3` |
| Worktree | clean at freeze and before evidence write |
| Recorded at | `2027-01-02T03:15:00Z` |
| Environment | macOS 26.5 (Darwin 25.5.0), arm64, cargo 1.93.0 |

Fixture hash inputs: `e2e/fixtures/**`, `e2e/run-server.sh`,
`e2e/run-server-auth.sh`, `e2e/fixture-guard.sh`,
`e2e/playwright.config.ts`, `e2e/playwright.auth.config.ts`,
`e2e/package.json` (sorted file SHA-256 aggregate).

The binary was rebuilt with `cargo build --bin coxagent` immediately before the
Playwright run. Port 4000 was not bound by any verification command; a
pre-existing hub `cox-serve` (pid 63506) remained running and is not evidence
of a verification boot. Fixture scripts retained their cleanup authority; no
real credentials or production DSNs were used or recorded.

## Per-gate result

| Gate | Status | Counts | Evidence |
|---|---|---|---|
| `rust-store-auth-matrix` | **pass** | 20 passed, 0 failed | `/tmp/cxa-f497-cargo-store-gates.log` (exit 0, sha256 `7a1ddf2f…`) |
| `presentation-store-rpc-gates` | **pass** | 21 passed, 0 failed | three logs, exit 0 each (`02b82504…`, `57faaa0d…`, `389068c4…`) |
| `ci-wiring-gates` | **pass** | 37 passed, 0 failed | `/tmp/cxa-f497-ci-wiring-gates.log` (exit 0, sha256 `7cb398ce…`) |
| `local-v1-playwright` | **pass** | 56 passed, 0 failed, 195.6s | `/tmp/cxa-f497-local-v1-playwright.log` (exit 0, sha256 `1b3338f7…`) |
| `auth-playwright` | **pass** | 26 passed (8 store-auth), 0 failed, 56.4s | `/tmp/cxa-f497-auth-playwright.log` (exit 0, sha256 `b15d59a7…`) |
| `cargo-test-workspace` | **fail** | 138 binaries completed: 2428 passed, 0 failed, 2 ignored; telemetry binary incomplete | `/tmp/cxa-f497-workspace-tests.log`; no final exit code; see CXA-B497-1 |
| `local-default-store` | **pass** | 1/1 corrected boot probe | `/tmp/cxa-f497-local-default-me.log` (sha256 `352a40dc…`) |

Totals across completed/declared gates: **2563 passed, 0 failed, 2 ignored**,
plus one incomplete workspace test binary (the release blocker).
The machine manifest at `docs/evidence/CXA-F497.json` is the authoritative
per-gate record; the prose here is a summary.

## Required REST `/store` auth observations

The gateway contract and browser suite (all green) cover the auth boundary.
Observations:

| Case | Expected | Observed | Result |
|---|---|---|---|
| No credentials while auth configured, every op | 401 before dispatch; state untouched | 401; no state mutation | **pass** |
| Authenticated non-manage/write-tier caller, every op | 403 from manage/write gate; no op reaches store | 403 | **pass** |
| Manage-tier member with personal bearer token | authn + manage/write gate pass; 12-op round-trip; no repeated sign-in | round-trip success; `Authorization: Bearer` presented | **pass** |
| Manage-tier non-member / unregistered project | 404 after authz, proving 401/403 did not fire | membership refusal / 404 after authz | **pass** |
| Open mode (auth not configured) | unchanged unauthenticated acceptance | acceptance unchanged | **pass** |
| Stale `expected_revision` on save | 409 → `PortError::Conflict`; no clobber | Conflict | **pass** |
| All 12 store ops | gateway round-trip (incl. coordination) | all dispatch/round-trip tests green | **pass** |

Named proof from the run:

- `store_auth_e2e_f285_tdd` (7): `ac1_without_credentials_every_store_op_is_refused_401_and_state_survives`,
  `ac2_authenticated_without_manage_rights_on_the_project_is_403_and_reaches_no_op`,
  `ac3_personal_token_of_a_manage_tier_member_completes_the_full_round_trip`,
  `ac4_open_mode_still_accepts_unauthenticated_ops_exactly_as_before_p5a`,
  `ac5_run_store_credentials_authenticate_with_member_identity`,
  `ac6_run_credentials_fail_closed_when_auth_store_is_not_shared`,
  `ac7_invalid_token_is_refused_401_without_minting_access`.
- `store_rpc_auth_gate` (2): manage-tier gate for every op + open-mode execution.
- `rest_state_store_contract` (4): 12-op/contract round-trip over the gateway,
  coordination ops, stale revision Conflict, bearer-token presentation/gated
  adapter behaviour.
- Presentation (21): auth-before-dispatch, 404-after-authz, audit/heal refusal,
  unknown-store/negative dispatch cases, and stale-revision dispatch.
- `e2e/specs-auth/store-auth.spec.ts` (8 of the 26 auth specs): no-credential
  401 with state untouched, forged bearer 401, admin personal-token wire shape
  + project headers, browser read-modify-write, write-tier member 403,
  manage non-member refusal, member-persona exclusion, lead-token membership
  inheritance, and runner env-token round-trip (AC1/AC2/AC3 plus F350
  regressions). Browser evidence showed no repeated sign-in prompt on valid
  credentials.

**Acceptance AC1 (valid REST credentials):** pass at the REST adapter/gateway
and auth-enabled browser seams. No production regression was found in valid
credential flow, manage-tier access, or bearer presentation.

**Acceptance AC2 (missing/invalid/expired credentials):** pass. Missing and
forged/invalid credentials yield 401 with no protected state mutation; 403
correctly distinguishes authenticated-but-unauthorized callers; open mode is
unchanged. The `RestStateStore` adapter maps non-2xx responses to the existing
store-port errors (including 401/403/409) without exposing protected data.

## Local v1 workflow evidence

- **Local v1 Playwright (56/56, pass):** `cd e2e && npx playwright test` on the
  rebuilt binary. Golden screenshots and console-error gate passed. The run
  includes the local sprint state round-trip/restore and hold/filter/resume
  workflow specs; fixture teardown completed through `fixture-guard.sh`.
- **Durable state semantics:** the gateway/state-store contract tests passed
  for round-trip, overwrite, validation, reload, and claim persistence, using
  the real store ports/local adapters rather than fabricated fixtures.
- **Invalid credentials do not corrupt state:** AC1/AC2 assert untouched state
  after rejected writes; the auth Playwright spec asserts the same in a browser.
- **Local default startup (pass):** with `COXAGENT_REMOTE_STORE_URL` unset and
  ambient auth/DSN vars cleared, the candidate booted the local file store on
  4535/4536 in 3s, logged `no auth configured — running open`, and returned
  `GET /api/auth/me` 200 `{"auth":false}`, `GET /api/ready` 200
  `{"status":"ready","version":"2.38.0","backend":"file"}`, `GET /api/health`
  200, `GET /api/projects` 200 and the embedded UI 200. SIGTERM stopped it
  cleanly; port 4000 remained the pre-existing hub, untouched.
  `CXA-B497-2` is the retained record of two invalid earlier probes; the
  corrected probe supersedes them.

## Failures / sprint bugs

- [CXA-B497-1](../bugs/CXA-B497-1.md) — telemetry OTLP unreachable-collector
  test hangs the full workspace suite. Owner: telemetry.
  Repro: `cargo test -p coxagent-infra-telemetry --test init_guard_test`.
- [CXA-B497-2](../bugs/CXA-B497-2.md) — **resolved probe error, not a
  blocker.** Records the corrected local-default evidence and why the earlier
  `/api/auth/status` and 45-poll probes were invalid.

## Release decision and next action

**NO-GO.** The candidate must not be signed off as "verified" until CXA-B497-1
is fixed and the full workspace suite completes. After that fix, rerun **all**
gates on a new immutable candidate (SHA + Cargo version + binary + fixture
hashes), including the REST auth matrix, both Playwright suites, the local
default startup probe, and the CI wiring guards. The verified REST store auth
and local v1 evidence may be reused as context, but release sign-off requires
a completed full workspace suite on the new candidate, not a carry-over of
this evidence. The local-default probe must use `/api/auth/me` with a bounded
request count (`CXA-B497-2` records why).