# CXA-F471 — Split CXA-F444 into an MVP story plus a blocked billing-dependent follow-up

**Status:** split recorded, awaiting SM ratification · **Parent:** CXA-F444 (tracking epic only)
**Design source of truth:** the SA design in ticket CXA-F471 + the recorded team decision
("PO sees size creep, SA sees an external dependency… split CXA-F444 today — create a focused
sub-story for the core flow against current known behaviour, move everything dependent on the
billing API freeze into a separate blocked item tracked with the vendor"). Rules quoted below are
traced to code that exists on this branch today; nothing in the split invents new state.

## 0. Naming & ordering contract

`CXA-F444` becomes the parent epic and gains exactly two children:

| Order | Id | Slice | Deps |
|---|---|---|---|
| 1 | **CXA-F444.r1** | Local usage ledger + window report (MVP) | none — shippable this sprint |
| 2 | **CXA-F444.r2** | Vendor billing/metering reporting | **BLOCKED**: depends_on the vendor billing work (`VENDOR-BILLING` gate). Unblock criterion, written here per the sprint-open path-to-done lesson: *"vendor billing API contract published AND a verified sandbox POST succeeds (recorded evidence)"* — replacing "attempted fix"-style assumptions. Named owner chases the vendor weekly. |

No third ticket is created by this split (no `.r3`). Every line of original CXA-F444 scope lands
under at least one child below; no scope line appears under two siblings.

---

## 1. CXA-F444.r1 — Local usage ledger + usage report (MVP, unblocked)

### WHAT & WHY
Ship the core flow entirely against current known behaviour: only data already produced locally
(`TokenUsage` per run, `RunOutcome`, model id). No network, no vendor API, nothing gated.

### Scope claimed from the original F444 (exactly-once cover)
- local usage record value type capturing tokens / model / session;
- append-only local usage ledger port + filesystem adapter;
- window aggregation report (today / 7-day / lifetime) with totals and per-model breakdown.

### Seam (evidence in tree today)
- Domain-first, mirroring the CXA-B252 terminal-state-types precedent: pure value types first,
  zero deps, wiring later. New VO `UsageRecord { session_id, started_at, ended_at, model,
  input_tokens, output_tokens, reasoning_tokens, estimated_cost_usd }` plus
  `externally_reported: Option<bool>` (absent-for-now field ⇒ forward-compatible jsonl so r2 adds
  reporting without migrating the format).
- Port `UsageLedgerPort { append(&UsageRecord), load_window(since) }` in domain; adapter
  `JsonlUsageLedger` appending to `~/.harxes/usage/usage.jsonl` — one record per COMPLETED run,
  written once at `RunOutcome`, never mid-turn, truncated trailing lines skipped on read, records
  older than 90 days pruned from aggregation windows (nothing deleted from disk).
- Application use case `UsageReport::execute(window)` around the PURE aggregate function over
  records the port returns — IO lives only in the fs adapter, hexagonal_gate stays green.
- CLI `/usage [today|7d|lifetime]`: totals + delta + per-model rows sorted cost desc, zero-state
  ("no usage yet — run a prompt"), empty/nonexistent file reads as empty not error.
- Rollback = delete `~/.harxes/usage/`; zero other state touched. Privacy: usage never leaves
  the machine.

### Contract for implementers
- Acceptance criteria stand alone (2+ concrete, nothing deferred to r2):
  1. a completed run appends exactly one self-contained usage record locally; deleting the
     storage directory returns the system to pristine state;
  2. the report view offers today/7d/lifetime windows with totals, per-model breakdown sorted by
     cost, and an empty state when no usage exists yet;
  3. aggregation is a pure function over loaded records; window boundaries classify records
     exactly once, with delta vs the previous window when one exists.
- Priority High · complexity Medium (one sprint) · description carries all of the above.

---

## 2. CXA-F444.r2 — Vendor billing/metering reporting (BLOCKED)

### WHAT & WHY
Everything requiring the frozen billing API: posting usage records to the vendor metering
endpoint, quota/credit-balance reads, reconciliation of our estimates against vendor-billed
amounts.

### Scope claimed from the original F444 (exactly-once cover)
- post usage records to the vendor metering endpoint;
- quota / credit-balance reads from the vendor billing API.

### Contract for implementers (unlocked ONLY after the gate passes)
- Acceptance criteria stand alone despite Blocked status:
  1. completed runs are reported to the vendor metering endpoint with retry/backoff and the
     vendor acknowledgement is recorded;
  2. operators can read current quota/credit balance from the vendor billing API and reconcile it
     against the locally estimated cost.
- Design stub only until the gate opens: port `BillingReportPort { report(&[UsageRecord]),
  credit_balance() }`, HTTP adapter behind the existing reqwest-based llm/web infrastructure
  patterns, opt-in config key `billing.report_url`. NO code or tests before the vendor gate
  passes (no fabricated fixtures).
- Priority Medium · complexity Medium (re-estimated at unblock).

### Test plan (pure functions over real types, `crates/application/tests/ticket_split_cxa_f471_tdd.rs`)
The family contract for the split itself — parent + exactly two children, perfect scope cover,
explicit blocker edge on r2 while r1 starts dependency-free, complete standalone metadata on both
children, and r1 walking its system-walk while r2 waits behind its gate.

---
