# CXA-F476 — reporting-extras split (BLOCKED: parent body unavailable)

Status: **blocked pending authoritative CXA-F452 reporting body**. No child tickets
were minted and CXA-F452 was not rescoped. This is a record of evidence, not a
completed split.

## What was verified in this workspace

- The live hub (`http://localhost:4000`, project alias `cxa`, ticket CXA-F476 is
  `in_progress`) holds **CXA-F452 as a different ticket**:
  “Split CXA-F418 payment-CI-isolation into three staged tickets and land
  port+stub first” (`pending`, `parent_id = null`). It has four payment-CI ACs
  and no export/reporting scope.
- The F476 ticket names CXA-F452 and a reporting/export body, but no repository
  file, prior split document, or live ticket contains the reporting-extras body.
  `/cost`, exit summary and session logs are only examples in F476's text; the
  product implementation is not present (`harxes` occurs only in the agent
  runtime/evals), so those examples must not be converted into asserted scope.
- F476's own BA Q&A on the live hub explicitly answered that F452 is the wrong
  parent and that no authoritative replacement reporting ticket/body is
  available. Acting on F452 would falsely attach reporting children to the
  payment-CI split.
- F476's previous DEV-FEATURE attempt reached the same conclusion; it wrote no
  child tickets and did not mutate F452.

## Consequence for the split

Do **not** invent the two reporting extras, their user-facing surfaces, or child
ids. F452's title/description must not be overwritten until the authoritative
reporting parent body is supplied. No source/export/behaviour code is changed by
a backlog split, so the `harxes --resume <id>` / `/cost` output-equivalence AC
is not falsified and no application code is touched.

## Scope note (for CXA-F476)

- **Items moved out of the reporting parent:** none. The two reporting extras
  cannot be named from an authoritative ticket body, so no scope was invented
  and no child ticket ids exist.
- **Retained core:** none of CXA-F452 was rewritten. F452 remains the
  independently valid payment-CI staged-split ticket until a correct reporting
  parent is supplied. "No rewrite" here is deliberate: narrowing F452's payment
  ACs to a guessed export core would destroy real scope, not perform this
  ticket's reporting split.
- **Preserved behaviour:** this branch is docs-only; no resume/session-cost
  code or output format changes.

## Required next step (backlog owner / BA)

Supply the authoritative reporting parent ticket ID/body, including the exact
reporting-extras capabilities and their user-facing surfaces (for example
`/cost`, exit summary, or session logs), and record it on CXA-F476. The
CXA-F476 scope note already records the blocked state and BA Q&A from the live
hub; this artifact is the durable repository hand-off.

Once that source exists, perform the split through the hub API (create tickets
in `pending`, parent link to the correct reporting parent, no sprint
assignment), update the parent to core-only with a CXA-F476 cross-reference,
then append the exact child ids and surfaces here and verify live state before
claiming done.
