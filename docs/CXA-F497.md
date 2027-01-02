# CXA-F497 — release-candidate verification runbook

## Verdict rule

CXA-F497 is **go only when every required gate is `pass`**. `fail` and `unrun`
are both blocking; the evidence contract in
`crates/application/src/rc_verification.rs` enforces that rule, and
`crates/app/tests/release_evidence_f497_gate.rs` keeps it executable. A failure
is attributed to its owning suite, not hidden behind an aggregate green.

Candidate identity is `git SHA + Cargo version + target/debug/coxagent SHA-256
+ e2e fixture SHA-256`. Freeze it before testing; verify on a clean worktree,
rebuild the binary from that source, and recompute the hashes after the gates.
Never overwrite an earlier report with a later attempt: add a dated attempt
section/artifact or preserve the previous report in git history.

## Gates and commands

Run from the repository root. Capture stdout/stderr, exit code, start/finish
UTC timestamps and test counts. Set `RC_LOG` to an append-only evidence
location outside the worktree (the release run used `/tmp/cxa-f497-*.log`).

```sh
# 1. REST store gateway, bearer adapter, 401/403/manage/open modes, 12-op and
#    stale-revision contract. Also includes the pure evidence-contract gate.
cargo test -p coxagent-app \
  --test release_evidence_f497_gate \
  --test rest_state_store_contract \
  --test store_auth_e2e_f285_tdd \
  --test store_rpc_auth_gate

# 2. Presentation dispatch/auth ordering and dispatch/audit/telemetry gates.
cargo test -p coxagent-presentation store_rpc_auth_enforcement_tests
cargo test -p coxagent-presentation store_rpc_audit_tests
cargo test -p coxagent-presentation store_rpc_stale_revision_tests

# 3. Rebuild the embedded web assets, then run the non-auth local v1 suite.
cargo build --bin coxagent
cd e2e && npx playwright test

# 4. Hermetic auth/RBAC browser suite (fixture on 4518, never hub 4000).
cd e2e && npm run test:auth

# 5. Local workflow/CI wiring guards.
cd .. && cargo test -p coxagent-app \
  --test ci_availability_gate --test e2e_acceptance_gate --test visual_qa_gate

# 6. Full workspace release hygiene. This is a required gate: a run that
#    orphans a test binary before cargo emits its final summary is not green.
cargo test --workspace
```

Verification-only probes, also required:

- `GET /api/auth/me`, `GET /api/ready`, `GET /api/health`,
  `GET /api/projects`, and `GET /` against a local store with
  `COXAGENT_REMOTE_STORE_URL` unset (also clear ambient DB/auth/Redis DSNs).
  Use a disposable state copy and non-hub ports; wait for the TCP listener
  without spending the auth rate-limit bucket, issue each request once, retain
  the log, and confirm clean SIGTERM. `/api/auth/me` is the real open-mode auth
  endpoint (`{"auth":false}`); `/api/auth/status` is not a route (404), and
  per-second polling hits the rate limiter (429) — do not treat those probe
  errors as product failures. JSON-store round-trip tests provide the strict
  read/write/reload/overwrite/no-loss proof; boot may normalize the fixture
  into the current schema.
- The REST auth matrix is proved in-process at the real gateway seam:
  missing credential => 401 and no state mutation, authenticated member-tier
  => 403 and no op dispatch, manage-tier member => full twelve-op round-trip,
  unregistered manage project => 404-after-authz (auth passed, no project
  exposure), open mode => unchanged. Browser auth specs additionally prove
  no-credential/forged-credential 401s, write-tier 403, member persona
  exclusion, admin token wire format, read-modify-write, and runner env-token
  round-trip.
- REST credentials must never be printed into the report. The two bug reports
  for the current candidate's blockers live under `docs/bugs/` and are linked
  from the evidence bundle.

## Evidence contract

`docs/evidence/CXA-F497.json` records:

- `ticket`, `attempt`, `verdict`, `summary`;
- `candidate.{git_sha, cargo_version, binary_sha256, fixture_sha256,
  dirty_worktree}` and environment (OS/arch, toolchain);
- each gate's `id`, `name`, `status`, exact `command`, `started_at`,
  `finished_at`, exit code (or an explicit null where no exit was captured),
  counts and artifact paths;
- per-operation/auth-boundary observations with `pass|fail|unrun`;
- failures as named bugs with reproduction, observed, expected, environment,
  evidence and next owner.

`unrun` is never a pass. A failed, unrun, or unverifiable gate makes the
release candidate no-go. Rerun the whole gate after its owning bug is fixed,
then rerun the full workspace and e2e gates on the new immutable candidate.

## Latest result

See [docs/evidence/CXA-F497.md](evidence/CXA-F497.md) and
[docs/evidence/CXA-F497.json](evidence/CXA-F497.json). Candidate
`ee48ad737334f6fe4ce500f85dba9c4c9d2c47f8`, Cargo 2.38.0, is **NO-GO** solely
because the workspace suite's telemetry test hangs (CXA-B497-1). REST auth,
both Playwright suites, and the corrected local-default startup probe passed.
CXA-B497-2 records the probe-design correction and is not a product blocker.