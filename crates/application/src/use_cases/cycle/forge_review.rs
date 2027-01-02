//! Part of the cycle module split by concern — see cycle/mod.rs.
//! SA reviews open PRs: verdicts, review records, blast-radius hints.

use super::{diff_has_conflict_markers, ReviewVerdict, RunCycleUseCase};
use crate::ports::outbound::{AgentEnginePort, AgentRequest, StateStorePort};
use crate::use_cases::merge_policy::{
    changed_files, competing_pr, needs_human_eyes, open_hold_expiry, resolve_competing,
    CompeteCandidate, CompeteOutcome, HoldExpiry,
};
use std::fmt::Write as _;

impl<S: StateStorePort, E: AgentEnginePort> RunCycleUseCase<S, E> {
    /// When `auto_merge` is on, the SA agent deep-dives each open PR (reads the
    /// diff, judges correctness/completeness/safety) and either merges it or
    /// requests changes — the automated stand-in for a human reviewer. Gated by
    /// CI (never merges a failing or conflicting PR) and bounded per cycle to
    /// keep cost predictable. Best-effort throughout.
    #[allow(clippy::too_many_lines)] // one review pass: gate, judge, verify, land
    pub(super) async fn review_open_prs(&self) {
        // `auto_review` (default on) drives SA review; `auto_merge` additionally
        // lets an approval merge. With neither, humans review by hand.
        let auto_merge = self.config.git.auto_merge;
        let auto_review = self.config.git.auto_review || auto_merge;
        if !self.config.git.enabled || !auto_review {
            return;
        }
        let Some(forge) = &self.forge else { return };
        let prs = match forge.list_open_prs().await {
            Ok(p) => p,
            Err(e) => {
                self.log_git(&format!("review: list PRs failed: {e}")).await;
                return;
            }
        };
        // Nothing open → say nothing. Reporting "reviewing PRs" here with an
        // empty queue is what made the SA card look busy-but-idle.
        if prs.iter().all(|p| p.base != self.flow_base()) {
            return;
        }
        self.report("SA", "reviewing PRs");
        let target = self.flow_base();
        // With full merge authority (auto_merge on) the SA owns the queue and
        // works it hard — draining the pile-up — rather than nibbling a few PRs.
        // As a suggestion-only reviewer it stays light. Bounded either way for cost.
        let batch = if auto_merge { 12 } else { 3 };
        // Tickets whose fix ALREADY landed. A bug sits at `fixed` until someone
        // verifies it, which is live work — so ticket status alone cannot tell
        // a redundant PR from a real one. What settles it is the forge: if a PR
        // for this ticket is already merged, a second branch for it is building
        // what main has. #36 was exactly that, opened hours after #34 merged.
        let merged: Vec<(u64, String)> = forge.recently_merged().await.unwrap_or_default();
        let merged_tickets: std::collections::BTreeSet<String> = merged
            .iter()
            .filter_map(|(_, head)| crate::use_cases::merge_policy::ticket_id_in(head))
            .collect();
        // Ticket ids visible in the open queue, for the competing-PR check.
        let open_titles: Vec<(u64, String)> =
            prs.iter().map(|p| (p.number, p.title.clone())).collect();
        // Mergeability per open PR, so a competing-PR resolution can tell
        // whether the *other* PR (not this loop's current) can actually land.
        let open_mergeable: std::collections::HashMap<u64, bool> =
            prs.iter().map(|p| (p.number, p.mergeable)).collect();
        // Host-log heartbeat: the SA's per-PR verdicts go to the activity feed
        // (log_git) + Review tab, never to hub.log — so an operator watching
        // the host could not tell the review lane was alive and working. Emit
        // one hub.log line naming the open queue into base, deduped
        // process-globally so an UNCHANGED queue does not reprint every 90s
        // pass (which would be pure noise over a multi-hour stuck queue). It
        // reprints only when a PR enters or leaves the queue.
        {
            static LAST: std::sync::OnceLock<std::sync::Mutex<String>> = std::sync::OnceLock::new();
            let mut into_base: Vec<u64> = prs
                .iter()
                .filter(|p| p.base == target)
                .map(|p| p.number)
                .collect();
            into_base.sort_unstable();
            let summary = into_base
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let cell = LAST.get_or_init(|| std::sync::Mutex::new(String::new()));
            if let Ok(mut last) = cell.lock() {
                if *last != summary {
                    tracing::info!(
                        "review lane: {} open PR(s) into {target} [{summary}]",
                        into_base.len()
                    );
                    *last = summary;
                }
            }
        }
        for pr in prs.into_iter().rev().take(batch) {
            // Only review PRs into the configured target branch; leave PRs aimed
            // elsewhere (e.g. an integration → main promotion) to humans.
            if pr.base != target {
                continue;
            }
            // One head-sha read, two consumers: the kept-OPEN hold accounting
            // below (CXA-C026 — it runs BEFORE the skip guard, which is the
            // only place those holds can be seen) and the skip guard itself.
            let head_sha = self.pr_head_sha(&pr.head).await;
            // These two run BEFORE the "head has not moved" guard below, and
            // that ordering is the whole point: a PR nobody should keep open
            // has a frozen head BY DEFINITION, so a check placed after the
            // guard never sees the PRs it exists for. Asked first, they cost
            // one diff read and end the queue's dead weight.
            // The ticket this PR names is already finished — by another PR, by
            // a human, by anything. Three such PRs held WIP slots here for a
            // week, blocking new dev work, for bugs that were verified days
            // earlier. Nobody had ever asked the board whether the work was
            // still wanted.
            if let Some(tid) = crate::use_cases::merge_policy::ticket_id_in(&pr.title) {
                if merged_tickets.contains(&tid) && !merged.iter().any(|(n, _)| *n == pr.number) {
                    // Another PR for this ticket merged — but a second PR can
                    // still carry work the first one lacks. Same burden of
                    // proof as the settled-status close below: only close when
                    // this diff's substance is verifiably on main already.
                    let diff_read = forge.pr_diff(pr.number).await;
                    let landed = match &diff_read {
                        Ok(d) => {
                            let mut on_main = std::collections::HashMap::new();
                            if let Some(files) = self.files.as_deref() {
                                for (rel, _) in
                                    crate::use_cases::merge_policy::added_lines_by_file(d)
                                {
                                    let path = self.work_dir.join(&rel);
                                    if let Some(body) = files.read(&path).await {
                                        on_main.insert(rel, body);
                                    }
                                }
                            }
                            crate::use_cases::merge_policy::diff_landed_on_main(d, |rel| {
                                on_main.get(rel).cloned()
                            })
                        }
                        Err(_) => false,
                    };
                    if landed {
                        let note = format!(
                            "Closing: a pull request for {tid} is already merged and this \
                             diff's content is present on main — this branch rebuilds what \
                             main has."
                        );
                        let _ = forge.comment_pr(pr.number, &note).await;
                        if forge.close_pr(pr.number).await.is_ok() {
                            self.announce_pr_close(
                                pr.number,
                                &pr.title,
                                &format!("{tid} already merged elsewhere and this diff is on main"),
                            )
                            .await;
                            self.log_git(&format!(
                                "review: closed PR #{} — {tid} already merged elsewhere",
                                pr.number
                            ))
                            .await;
                        }
                        continue;
                    }
                    // CXA-C026: this hold used to be re-logged identically
                    // every cycle with no counter and no exit (#605 hit eleven
                    // rounds) — the one path the head-sha dedup cannot reach,
                    // because it records no review. It now counts and EXPIRES:
                    // land it while the mechanical safeties hold, else close it
                    // in favor of the merge that already carried {tid}.
                    let landable = match &diff_read {
                        Ok(d) => {
                            pr.mergeable
                                && !diff_has_conflict_markers(d)
                                && crate::use_cases::merge_policy::commits_scratch(d).is_none()
                        }
                        Err(_) => false,
                    };
                    let reason = format!("{tid} merged elsewhere but this diff is NOT on main");
                    match self
                        .open_hold_round(pr.number, &reason, &head_sha, landable)
                        .await
                    {
                        HoldExpiry::Keep(rounds) => {
                            let at = self.hold_attribution(rounds);
                            self.log_git(&format!(
                                "review: PR #{} kept OPEN{at} — {tid} merged elsewhere but \
                                 this diff is NOT on main; letting review land it",
                                pr.number,
                            ))
                            .await;
                        }
                        HoldExpiry::Land(rounds) => {
                            if forge.merge_pr(pr.number).await.is_ok() {
                                let note = format!(
                                    "Merged after {rounds} rounds held open on the same hold: \
                                     {tid} is already merged elsewhere, review never landed \
                                     this diff, and it is mergeable, conflict-marker- and \
                                     scratch-free. Forcing the terminal decision instead of \
                                     re-logging the hold."
                                );
                                let _ = forge.comment_pr(pr.number, &note).await;
                                self.log_git(&format!(
                                    "review: merged PR #{} — held {rounds} rounds on the \
                                     merged-elsewhere hold; landed at expiry",
                                    pr.number
                                ))
                                .await;
                                continue;
                            }
                            // The forge refused the merge — fall through to
                            // the normal review path. The record is already
                            // cleared: a further hold starts a fresh chain.
                        }
                        HoldExpiry::Close(rounds) => {
                            let note = format!(
                                "Closing after {rounds} rounds held open on the same hold: \
                                 {tid} is already merged elsewhere and this diff is not on \
                                 main. Closing in favor of the merge that carried {tid}; \
                                 reopen a fresh branch off current main if any of this work \
                                 is still wanted."
                            );
                            let _ = forge.comment_pr(pr.number, &note).await;
                            if forge.close_pr(pr.number).await.is_ok() {
                                self.announce_pr_close(
                                    pr.number,
                                    &pr.title,
                                    &format!(
                                        "{rounds} rounds on the same hold: {tid} merged \
                                         elsewhere — closed in its favor"
                                    ),
                                )
                                .await;
                                self.log_git(&format!(
                                    "review: closed PR #{} — {tid} merged elsewhere, hold \
                                     expired after {rounds} rounds",
                                    pr.number
                                ))
                                .await;
                            }
                            continue;
                        }
                    }
                }
                let settled = self.store.load().await.ok().and_then(|s| {
                    s.tickets
                        .iter()
                        .find(|t| t.id().as_str() == tid)
                        .map(coxagent_domain::Ticket::status)
                });
                if matches!(
                    settled,
                    Some(
                        coxagent_domain::Status::Verified
                            | coxagent_domain::Status::Done
                            | coxagent_domain::Status::Documented
                            | coxagent_domain::Status::Rejected
                    )
                ) {
                    // A settled STATUS is not proof the code landed: tickets go
                    // Done/Verified through the dev flow while their PR merges
                    // separately, and closing on status alone threw away twelve
                    // PRs of real work in one night (#185–#196, 2026-08-16).
                    // Closing is the irreversible side, so it carries the
                    // burden of proof: only when the diff's substance is
                    // ALREADY on main is the branch superseded — otherwise the
                    // PR stays and the normal review flow merges it.
                    let landed = match forge.pr_diff(pr.number).await {
                        Ok(d) => {
                            // Pre-read main's version of every touched file so
                            // the containment check stays a pure function.
                            let mut on_main = std::collections::HashMap::new();
                            if let Some(files) = self.files.as_deref() {
                                for (rel, _) in
                                    crate::use_cases::merge_policy::added_lines_by_file(&d)
                                {
                                    let path = self.work_dir.join(&rel);
                                    if let Some(body) = files.read(&path).await {
                                        on_main.insert(rel, body);
                                    }
                                }
                            }
                            crate::use_cases::merge_policy::diff_landed_on_main(&d, |rel| {
                                on_main.get(rel).cloned()
                            })
                        }
                        Err(_) => false,
                    };
                    if landed {
                        let note = format!(
                            "Closing: {tid} is already {:?} and this diff's content is \
                             present on main — superseded. The branch stays in git if any \
                             of it is ever wanted.",
                            settled.unwrap_or(coxagent_domain::Status::Done)
                        );
                        let _ = forge.comment_pr(pr.number, &note).await;
                        if forge.close_pr(pr.number).await.is_ok() {
                            self.announce_pr_close(
                                pr.number,
                                &pr.title,
                                &format!("{tid} is settled and this diff is on main"),
                            )
                            .await;
                            self.log_git(&format!(
                                "review: closed PR #{} — {tid} settled and landed",
                                pr.number
                            ))
                            .await;
                        }
                        continue;
                    }
                    // "Letting review land it" assumed the reviewer WOULD. When
                    // the SA engine fails repeatedly (quota, outage), no verdict
                    // is ever recorded, the PR is re-reviewed every cycle
                    // forever, and — with the clean-base gate armed — one
                    // unlandable PR paused BOTH dev lanes for days (#363).
                    // A settled ticket already went through the dev flow's own
                    // gates; the review here is a second opinion, not the only
                    // door. So land it directly, provided the mechanical
                    // safeties hold: mergeable, no committed conflict markers,
                    // no scratch in the diff.
                    if pr.mergeable {
                        let safe = match forge.pr_diff(pr.number).await {
                            Ok(d) => {
                                !diff_has_conflict_markers(&d)
                                    && crate::use_cases::merge_policy::commits_scratch(&d).is_none()
                            }
                            Err(_) => false,
                        };
                        if safe && forge.merge_pr(pr.number).await.is_ok() {
                            let note = format!(
                                "Merged: {tid} is already settled — the dev flow's own gates \
                                 accepted this work — and the diff was not yet on main. \
                                 Landing it directly instead of waiting on a review round \
                                 that keeps failing to happen."
                            );
                            let _ = forge.comment_pr(pr.number, &note).await;
                            // Merged PRs can never be held open again (CXA-C026).
                            let _ =
                                crate::ports::outbound::mutate_state(self.store.as_ref(), |s| {
                                    s.pr_open_holds.remove(&pr.number);
                                    Ok(())
                                })
                                .await;
                            self.log_git(&format!(
                                "review: merged PR #{} — {tid} settled, diff not on main, \
                                 mergeable and marker/scratch-free",
                                pr.number
                            ))
                            .await;
                            continue;
                        }
                    }
                    // CXA-C026: the settled-ticket hold — same one-round
                    // expiry as the merged-elsewhere hold above. `landable`
                    // is false BY CONSTRUCTION here: the direct merge above
                    // (mergeable + marker/scratch-free) was just attempted
                    // and did not happen.
                    let reason = format!("{tid} is settled but the diff is NOT on main");
                    match self
                        .open_hold_round(pr.number, &reason, &head_sha, false)
                        .await
                    {
                        HoldExpiry::Close(rounds) => {
                            let note = format!(
                                "Closing after {rounds} rounds held open on the same hold: \
                                 {tid} is settled, this diff is not on main, and it cannot \
                                 land (conflicts or unsafe). The ticket's accepted work \
                                 stays; reopen a fresh branch off current main if anything \
                                 here is still missing."
                            );
                            let _ = forge.comment_pr(pr.number, &note).await;
                            if forge.close_pr(pr.number).await.is_ok() {
                                self.announce_pr_close(
                                    pr.number,
                                    &pr.title,
                                    &format!(
                                        "{rounds} rounds on the same hold: {tid} settled, \
                                         diff unlandable — terminal close"
                                    ),
                                )
                                .await;
                                self.log_git(&format!(
                                    "review: closed PR #{} — {tid} settled, hold expired \
                                     after {rounds} rounds",
                                    pr.number
                                ))
                                .await;
                            }
                            continue;
                        }
                        // `landable=false` means the pure core can never yield
                        // Land here; keep holding either way — the legacy path
                        // with round attribution, then the normal review below.
                        HoldExpiry::Keep(rounds) | HoldExpiry::Land(rounds) => {
                            let at = self.hold_attribution(rounds);
                            self.log_git(&format!(
                                "review: PR #{} kept OPEN{at} — {tid} is settled but the \
                                 diff is NOT on main; letting review land it",
                                pr.number,
                            ))
                            .await;
                        }
                    }
                    // fall through to the normal review path below
                }
            }
            // Scratch in the diff is wrong the moment it exists — there is no
            // staleness to wait out and no review round that fixes it. #28 was
            // ENTIRELY worktrees and state backups, claiming to fix a health
            // gate; the SA correctly refused it three times while it sat in the
            // queue holding a WIP slot.
            if let Ok(d) = forge.pr_diff(pr.number).await {
                if let Some(path) = crate::use_cases::merge_policy::commits_scratch(&d) {
                    let note = format!(
                        "Closing: this branch commits `{path}` — agent scratch, not product \
                         code. No review round fixes that. The ticket returns to the queue to \
                         be redone on a fresh branch off current main."
                    );
                    let _ = forge.comment_pr(pr.number, &note).await;
                    if forge.close_pr(pr.number).await.is_ok() {
                        self.announce_pr_close(
                            pr.number,
                            &pr.title,
                            &format!("commits agent scratch ({path}); ticket returns to the queue"),
                        )
                        .await;
                        self.log_git(&format!(
                            "review: closed PR #{} — commits scratch ({path})",
                            pr.number
                        ))
                        .await;
                    }
                    continue;
                }
            }
            // Skip PRs whose head has not moved since the last request-changes:
            // the verdict cannot change and the repeat comment is pure noise.
            if self.already_reviewed_at(pr.number, &head_sha).await {
                continue;
            }
            // Same dedup for the OTHER terminal the head-sha guard historically
            // missed: a PR already surfaced to a human because the SA kept
            // failing to render a verdict (the None branch below). Without this
            // it was re-reviewed every cycle at the same frozen head — each a
            // fresh failing LLM call and a duplicate surface line (#851 reached
            // 165 such skips). A new push (head moves) clears it and the SA
            // tries again.
            if self
                .already_parked_no_verdict_at(pr.number, &head_sha)
                .await
            {
                continue;
            }
            // Per-PR review lease: with a dedicated review runner per MACHINE
            // (event-dispatch P1) two machines can reach the same fresh head
            // at once — the head-sha guard only stops repeats after a verdict
            // is recorded. The stage-claim's TTL covers the reviewer dying
            // mid-review (the lease expires and the PR is picked up again).
            {
                let key = format!("PR-{}", pr.number);
                let worker = if self.worker.is_empty() {
                    "local".to_owned()
                } else {
                    self.worker.clone()
                };
                let Ok(key) = coxagent_domain::TicketId::new(&key) else {
                    continue;
                };
                let claimed = self
                    .store
                    .claim_stage(&key, "review", &worker, &crate::state::now_rfc3339())
                    .await
                    .unwrap_or(true);
                if !claimed {
                    continue; // another runner is reviewing this PR right now
                }
            }
            // With require_ci off (CI unavailable, e.g. Actions billing dead),
            // CI status is ignored entirely — local test/lint gates plus the
            // SA's diff judgement carry the review instead.
            let require_ci = self.config.git.require_ci;
            if require_ci && pr.ci == "pending" {
                continue; // wait for CI before judging
            }
            let blocked = if require_ci && pr.ci == "failing" {
                Some("CI is failing — fix the build/tests.".to_owned())
            } else if !pr.mergeable {
                Some("The branch has merge conflicts — rebase on the base branch.".to_owned())
            } else {
                None
            };
            if let Some(reason) = blocked {
                let _ = forge.request_changes(pr.number, &reason).await;
                self.record_review(pr.number, "request_changes", &reason, &head_sha)
                    .await;
                self.log_git(&format!(
                    "SA requested changes on PR #{} ({reason})",
                    pr.number
                ))
                .await;
                // Conflicts are resolved IN PLACE on the original branch by
                // address_pr_feedback — never filed as tickets: a ticket spawns
                // a NEW branch + PR, which is how a queue explodes.
                continue;
            }
            let Ok(diff) = forge.pr_diff(pr.number).await else {
                continue;
            };
            // Hard gate: a diff carrying committed conflict markers must NEVER
            // merge, no matter what the review says.
            if diff_has_conflict_markers(&diff) {
                let reason = "Committed git conflict markers found in the diff — the conflict \
                              was not actually resolved. Fix the affected files and push again.";
                let _ = forge.request_changes(pr.number, reason).await;
                self.record_review(pr.number, "request_changes", reason, &head_sha)
                    .await;
                self.log_git(&format!(
                    "SA blocked PR #{}: committed conflict markers",
                    pr.number
                ))
                .await;
                continue;
            }
            // SEC-diff gate (SPEC Phase A1): a PR claiming security work must
            // touch the flagged surface. Empty SEC diffs merged as #892/#893
            // and unrelated work shipped under a SEC title as #895 — each made
            // the audit trail report a fix that never happened. Deterministic,
            // runs BEFORE the engine, so a refused PR costs zero tokens.
            {
                let ticket_ref = crate::use_cases::merge_policy::ticket_id_in(&pr.head)
                    .or_else(|| crate::use_cases::merge_policy::ticket_id_in(&pr.title));
                if crate::sec_diff_gate::is_sec_claim(ticket_ref.as_deref(), &pr.title) {
                    let ticket_text = match (&ticket_ref, self.store.load().await) {
                        (Some(id), Ok(s)) => s
                            .tickets
                            .iter()
                            .find(|t| t.id().as_str() == id)
                            .map(|t| format!("{} {}", t.title(), t.description()))
                            .unwrap_or_default(),
                        _ => String::new(),
                    };
                    if let Some(reason) =
                        crate::sec_diff_gate::sec_diff_refusal(&ticket_text, &diff)
                    {
                        let _ = forge.request_changes(pr.number, &reason).await;
                        self.record_review(pr.number, "request_changes", &reason, &head_sha)
                            .await;
                        self.log_git(&format!("SA blocked PR #{}: SEC-diff gate", pr.number))
                            .await;
                        continue;
                    }
                }
            }
            // Project-boundary gate (SPEC Phase A2): a ticket's PR must land
            // in that ticket's project repository. Deterministic, pre-engine.
            if let Some(tref) = crate::use_cases::merge_policy::ticket_id_in(&pr.head)
                .or_else(|| crate::use_cases::merge_policy::ticket_id_in(&pr.title))
            {
                if let Some(reason) = crate::project_boundary::boundary_refusal(
                    &self.config.git.repo,
                    &tref,
                    &self.alias_repos,
                ) {
                    let _ = forge.request_changes(pr.number, &reason).await;
                    self.record_review(pr.number, "request_changes", &reason, &head_sha)
                        .await;
                    self.log_git(&format!(
                        "SA blocked PR #{}: project-boundary gate ({tref})",
                        pr.number
                    ))
                    .await;
                    continue;
                }
            }
            // Two open PRs solving the same ticket is a race, not twice the
            // work: whichever lands first leaves the other conflicting or
            // fixing it twice. Where the winner PROVABLY covers the loser, the
            // SA self-resolves — closes the duplicate and lets the winner ship,
            // instead of parking both on a human forever (which is also what
            // kept the scorecard's useful count at zero). It keeps the human
            // in the loop only when closing would DROP work or the change is
            // too load-bearing to auto-merge.
            if let Some(other) = competing_pr(pr.number, &pr.title, &open_titles) {
                // `diff` is the current PR's diff (already fetched and proven
                // conflict-marker-free by the hard gate above). Only the other
                // PR needs a fresh read.
                let Ok(other_diff) = forge.pr_diff(other).await else {
                    let reason = format!(
                        "PR #{other} is open for the same ticket. Could not read its diff to \
                         auto-resolve — close one or fold this into the other before either \
                         merges."
                    );
                    let _ = forge.request_changes(pr.number, &reason).await;
                    self.record_review(pr.number, "request_changes", &reason, &head_sha)
                        .await;
                    self.log_git(&format!(
                        "SA held PR #{}: competes with #{other} (unreadable)",
                        pr.number
                    ))
                    .await;
                    continue;
                };
                let max_changed_lines = self.config.git.max_changed_lines;
                let cand = |n: u64, d: &str| CompeteCandidate {
                    number: n,
                    files: Some(changed_files(d)),
                    unsafe_change: needs_human_eyes(d, max_changed_lines).is_some()
                        || crate::use_cases::merge_policy::commits_scratch(d).is_some(),
                };
                match resolve_competing(cand(pr.number, &diff), cand(other, &other_diff)) {
                    CompeteOutcome::MergeClose { winner, loser } => {
                        // Only close the duplicate once the winner can ACTUALLY
                        // land; otherwise the queue is left with no live PR.
                        let winner_ready = if winner == pr.number {
                            // this diff is conflict-free by the hard gate above
                            pr.mergeable
                        } else {
                            !diff_has_conflict_markers(&other_diff)
                                && open_mergeable.get(&winner).copied().unwrap_or(false)
                        };
                        if winner_ready {
                            let note = format!(
                                "Closing #{loser}: PR #{winner} already covers every file this \
                                 touches — a duplicate fix for the same ticket. Nothing here is \
                                 lost; the winner proceeds through review."
                            );
                            let _ = forge.comment_pr(loser, &note).await;
                            if forge.close_pr(loser).await.is_ok() {
                                let _ = crate::ports::outbound::mutate_state(
                                    self.store.as_ref(),
                                    |s| {
                                        s.seen_closed_prs.insert(loser);
                                        // Closed PRs can never be held open again (CXA-C026).
                                        s.pr_open_holds.remove(&loser);
                                        Ok(())
                                    },
                                )
                                .await;
                            }
                            if loser == pr.number {
                                self.log_git(&format!(
                                    "SA resolved competing PRs: closed #{loser} (duplicate), \
                                     keeping #{winner}"
                                ))
                                .await;
                                continue;
                            }
                            // This PR is the winner: drop the duplicate, then fall
                            // through to the normal review that lands this PR.
                            self.log_git(&format!(
                                "SA resolved competing PRs: closed #{loser} (duplicate); \
                                 reviewing #{winner}"
                            ))
                            .await;
                        } else {
                            let reason = format!(
                                "PR #{other} is open for the same ticket. The preferred fix \
                                 #{winner} is not currently landable (conflict/CI), so this is \
                                 left for a person rather than closing the only candidate."
                            );
                            let _ = forge.request_changes(pr.number, &reason).await;
                            self.record_review(pr.number, "request_changes", &reason, &head_sha)
                                .await;
                            self.log_git(&format!(
                                "SA held PR #{}: competes with #{other}",
                                pr.number
                            ))
                            .await;
                            continue;
                        }
                    }
                    CompeteOutcome::Proceed {
                        winner,
                        unsafe_other,
                    } => {
                        // The current PR is a SAFE, small subset of a
                        // load-bearing same-ticket competitor. It is not held
                        // hostage by that risk — it proceeds to the normal
                        // review below, where its own size/impact gates still
                        // apply, while the unsafe sibling waits for a person.
                        // (The resolver only ever yields Proceed for the safe
                        // PR, so `winner` is this PR; guard anyway.)
                        if winner != pr.number {
                            let reason = format!(
                                "PR #{other} is open for the same ticket. Holding for a person: \
                                 the safe candidate is not this PR. Close one or fold this in."
                            );
                            let _ = forge.request_changes(pr.number, &reason).await;
                            self.record_review(pr.number, "request_changes", &reason, &head_sha)
                                .await;
                            self.log_git(&format!(
                                "SA held PR #{}: competes with #{other}",
                                pr.number
                            ))
                            .await;
                            continue;
                        }
                        self.log_git(&format!(
                            "SA unblocked PR #{}: safe subset of load-bearing #{unsafe_other}; \
                             routing to normal review",
                            pr.number
                        ))
                        .await;
                    }
                    CompeteOutcome::Hold(why) => {
                        let reason = format!(
                            "PR #{other} is open for the same ticket. Holding for a person: \
                             {why}. Close one or fold this into the other."
                        );
                        let _ = forge.request_changes(pr.number, &reason).await;
                        self.record_review(pr.number, "request_changes", &reason, &head_sha)
                            .await;
                        self.log_git(&format!(
                            "SA held PR #{}: competes with #{other}",
                            pr.number
                        ))
                        .await;
                        continue;
                    }
                }
            }
            // Anti-starvation deadline: a CLEAN, mergeable PR that has sat open
            // with NO review verdict past `review_deadline_hours` is verified
            // and landed by the runner rather than waiting on a reviewer that
            // may never reach it. Same verify-then-merge path an approval
            // takes, so nothing red lands.
            if auto_merge
                && pr.mergeable
                && self.config.git.review_deadline_hours > 0
                && !self.has_review_for(pr.number).await
            {
                let deadline_secs = u64::from(self.config.git.review_deadline_hours) * 3600;
                if let Some(age_secs) = crate::use_cases::cycle::seconds_since(&pr.created) {
                    if age_secs >= deadline_secs {
                        let deadline_hold =
                            needs_human_eyes(&diff, self.config.git.max_changed_lines)
                                .or(self.fix_on_fix_hold(&pr.title).await);
                        if let Some(why) = deadline_hold {
                            self.log_git(&format!(
                                "PR #{} past review deadline but held for a human: {why}",
                                pr.number
                            ))
                            .await;
                        } else if let Err(why) = self.verify_merged_result(&pr.head, target).await {
                            self.log_git(&format!(
                                "PR #{} past review deadline, merged result failed \
                             verification: {why}",
                                pr.number
                            ))
                            .await;
                        } else {
                            match forge.merge_pr(pr.number).await {
                                Ok(()) => {
                                    self.log_git(&format!(
                                        "PR #{} auto-landed after {}h with no review (deadline)",
                                        pr.number,
                                        age_secs / 3600
                                    ))
                                    .await;
                                    self.reporter()
                                        .report_hold(
                                            pr.number,
                                            "landed via review-deadline (never reviewed)",
                                        )
                                        .await;
                                    // Merged PRs can never be held open again (CXA-C026).
                                    let _ = crate::ports::outbound::mutate_state(
                                        self.store.as_ref(),
                                        |s| {
                                            s.pr_open_holds.remove(&pr.number);
                                            Ok(())
                                        },
                                    )
                                    .await;
                                }
                                Err(e) => {
                                    self.log_git(&format!("merge PR #{} failed: {e}", pr.number))
                                        .await;
                                }
                            }
                        }
                        let _ = crate::ports::outbound::mutate_state(self.store.as_ref(), |s| {
                            s.pr_review_skips.remove(&pr.number);
                            Ok(())
                        })
                        .await;
                        continue;
                    }
                }
            }
            // Delivery integrity (A3): fetch the ticket's acceptance criteria
            // so the reviewer judges the diff against the PROMISE.
            let acceptance: Vec<String> = {
                let tref = crate::use_cases::merge_policy::ticket_id_in(&pr.head)
                    .or_else(|| crate::use_cases::merge_policy::ticket_id_in(&pr.title));
                match (tref, self.store.load().await) {
                    (Some(id), Ok(st)) => st
                        .tickets
                        .iter()
                        .find(|t| t.id().as_str() == id)
                        .map(|t| t.acceptance_criteria().to_vec())
                        .unwrap_or_default(),
                    _ => Vec::new(),
                }
            };
            match self
                .sa_review(&pr.title, &pr.head, &diff, &acceptance)
                .await
            {
                Some((true, summary, ac_unmet)) => {
                    let partial = !ac_unmet.is_empty();
                    if partial {
                        // Good code, unkept promise: the diff merges, the
                        // promise survives as a follow-up ticket (filed after
                        // a successful merge below). Recorded as "partial" so
                        // the audit trail never reads a fragment as done.
                        let list = ac_unmet
                            .iter()
                            .map(|a| format!("- {a}"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        let _ = forge
                            .comment_pr(
                                pr.number,
                                &format!(
                                    "PARTIAL delivery: mergeable, but these acceptance \
                                     criteria are not delivered by this diff — a follow-up \
                                     ticket will carry them:\n{list}"
                                ),
                            )
                            .await;
                    }
                    let _ = crate::ports::outbound::mutate_state(self.store.as_ref(), |s| {
                        s.pr_review_skips.remove(&pr.number);
                        Ok(())
                    })
                    .await;
                    self.record_review(
                        pr.number,
                        if partial { "partial" } else { "approve" },
                        &summary,
                        &head_sha,
                    )
                    .await;
                    if auto_merge {
                        // Size and blast radius the machine should not decide
                        // alone: a change this large, or one that edits how the
                        // project builds and deploys itself, gets a human even
                        // when every gate is green. The fix-on-fix brake joins
                        // the same hold: a SECOND PR for a ticket that merged
                        // within the last day is the stacked-chain smell
                        // (B036→B044; B065 landed twice in one night) — the
                        // machine does not auto-land another layer on a fix
                        // it just landed.
                        let fix_on_fix = self.fix_on_fix_hold(&pr.title).await;
                        if let Some(why) =
                            needs_human_eyes(&diff, self.config.git.max_changed_lines)
                                .or(fix_on_fix)
                        {
                            let msg = format!(
                                "Approved, but not auto-merging: {why}. Ask a human to land this."
                            );
                            let _ = forge.comment_pr(pr.number, &msg).await;
                            // Surface the hold on the hub so the Inbox can ask
                            // a person instead of the PR waiting silently —
                            // and ping the webhook so they hear about it away
                            // from the dashboard too.
                            self.reporter().report_hold(pr.number, &why).await;
                            self.notify(
                                "human_eyes",
                                format!("PR #{} approved but held for a human: {why}", pr.number),
                            )
                            .await;
                            self.log_git(&format!(
                                "PR #{} approved but held for a human: {why}",
                                pr.number
                            ))
                            .await;
                            continue;
                        }
                        // The DoD gates ran on the agent's branch, against the
                        // base as it was then. Between that and now the target
                        // has moved, and a PR that was green on an older main
                        // can still break it — the failure CI would normally
                        // catch, which is not available here. Build and test
                        // the MERGED result before landing it.
                        if let Err(why) = self.verify_merged_result(&pr.head, target).await {
                            let msg = format!(
                                "Approved, but the merged result does not build/test clean: \
                                 {why}. Rebase on {target} and fix it there — nothing lands red."
                            );
                            let _ = forge.request_changes(pr.number, &msg).await;
                            self.record_review(pr.number, "request_changes", &msg, &head_sha)
                                .await;
                            self.log_git(&format!(
                                "PR #{} held: merged result failed verification",
                                pr.number
                            ))
                            .await;
                            continue;
                        }
                        match forge.merge_pr(pr.number).await {
                            Ok(()) => {
                                // Merged PRs can never be held open again (CXA-C026).
                                let _ = crate::ports::outbound::mutate_state(
                                    self.store.as_ref(),
                                    |s| {
                                        s.pr_open_holds.remove(&pr.number);
                                        Ok(())
                                    },
                                )
                                .await;
                                self.log_git(&format!("SA approved & merged PR #{}", pr.number))
                                    .await;
                                if partial {
                                    self.file_partial_followup(&pr.title, &ac_unmet).await;
                                }
                            }
                            Err(e) => {
                                self.log_git(&format!("merge PR #{} failed: {e}", pr.number))
                                    .await;
                            }
                        }
                    } else {
                        // Suggestion only — the user merges from the Review tab.
                        self.log_git(&format!(
                            "SA approved PR #{} — awaiting your merge",
                            pr.number
                        ))
                        .await;
                    }
                }
                Some((false, comment, _)) => {
                    let _ = crate::ports::outbound::mutate_state(self.store.as_ref(), |s| {
                        s.pr_review_skips.remove(&pr.number);
                        Ok(())
                    })
                    .await;
                    let _ = forge.request_changes(pr.number, &comment).await;
                    self.record_review(pr.number, "request_changes", &comment, &head_sha)
                        .await;
                    self.log_git(&format!("SA requested changes on PR #{}", pr.number))
                        .await;
                }
                None => {
                    // SA failed to render a verdict (engine crash / bad JSON).
                    // Track consecutive failures so a PR the reviewer silently
                    // chokes on is surfaced to a human instead of starving
                    // forever; a successful verdict above resets this count.
                    let threshold = self.config.git.review_max_skips;
                    if threshold > 0 {
                        let _ = crate::ports::outbound::mutate_state(self.store.as_ref(), |s| {
                            let n = s.pr_review_skips.entry(pr.number).or_insert(0);
                            *n += 1;
                            Ok(())
                        })
                        .await;
                        let skips = self.store.load().await.map_or(0, |s| {
                            s.pr_review_skips.get(&pr.number).copied().unwrap_or(0)
                        });
                        if skips >= threshold {
                            self.reporter()
                                .report_hold(pr.number, "SA keeps failing to review this PR")
                                .await;
                            self.notify(
                                "human_eyes",
                                format!(
                                    "PR #{} — the SA reviewer keeps failing to render a \
                                     verdict; it may be stalled.",
                                    pr.number
                                ),
                            )
                            .await;
                            self.log_git(&format!(
                                "PR #{} surfaced: SA failed to review {threshold}+ times in a row",
                                pr.number
                            ))
                            .await;
                            // Park it at THIS head so the review loop stops
                            // re-picking it next cycle (the surface already
                            // asked a human). A push moves the head and the
                            // guard above lets the SA try the new diff. This is
                            // NOT a verdict: `has_review_for` excludes it, so
                            // the anti-starvation deadline still owns a clean PR.
                            self.record_review(
                                pr.number,
                                "parked_no_verdict",
                                "SA kept failing to render a verdict — surfaced to a human and \
                                 parked at this head until new commits.",
                                &head_sha,
                            )
                            .await;
                        } else {
                            self.log_git(&format!(
                                "review of PR #{} yielded no verdict (skip)",
                                pr.number
                            ))
                            .await;
                        }
                    }
                }
            }
        }
    }
    /// The `(hold 2/3)` round attribution appended to a kept-OPEN log line —
    /// how many identical rounds this hold has sat through and where the
    /// terminal fires. Empty when the brake is off (`hold_max_rounds == 0`):
    /// the legacy log shape must not advertise a cap that does not exist.
    fn hold_attribution(&self, rounds: u32) -> String {
        match self.config.git.hold_max_rounds {
            0 => String::new(),
            max => format!(" (hold {rounds}/{max})"),
        }
    }

    /// CXA-C026: account one round of a kept-OPEN hold and decide whether it
    /// expires. The DECISION is the pure [`open_hold_expiry`] in
    /// `merge_policy`; this method is its state side-effect: `Keep` upserts
    /// the round-attributed record, `Land`/`Close` clear it — the terminal
    /// action itself belongs to the caller, whose hold branch knows what
    /// landing and closing mean for that hold. With `git.hold_max_rounds == 0`
    /// the brake is off and nothing is ever written, so old stores stay
    /// byte-shaped.
    async fn open_hold_round(
        &self,
        number: u64,
        reason: &str,
        head_sha: &str,
        landable: bool,
    ) -> HoldExpiry {
        let max_rounds = self.config.git.hold_max_rounds;
        let prior = if max_rounds == 0 {
            None
        } else {
            self.store
                .load()
                .await
                .ok()
                .and_then(|s| s.pr_open_holds.get(&number).cloned())
        };
        let decision = open_hold_expiry(prior.as_ref(), reason, head_sha, landable, max_rounds);
        if max_rounds > 0 {
            let _ =
                crate::ports::outbound::mutate_state(self.store.as_ref(), |s| match &decision {
                    HoldExpiry::Keep(rounds) => {
                        let now = crate::state::now_rfc3339();
                        // The chain continues only when this round is the SAME
                        // hold on the SAME head. A reset (new reason, moved
                        // head) starts a fresh chain and must re-stamp
                        // `first_at` — inheriting the old hold's stamp would
                        // report an age the current hold never accumulated. An
                        // unreadable head (empty sha) neither advances nor
                        // breaks the chain, so it keeps the prior stamp.
                        let (first_at, prev_sha) = match prior.as_ref() {
                            Some(p)
                                if p.reason == reason
                                    && (head_sha.is_empty() || p.head_sha == head_sha) =>
                            {
                                (p.first_at.clone(), p.head_sha.clone())
                            }
                            _ => (now.clone(), String::new()),
                        };
                        s.pr_open_holds.insert(
                            number,
                            crate::state::PrOpenHold {
                                reason: reason.to_owned(),
                                rounds: *rounds,
                                // Preserve the prior head's attribution when this
                                // round's sha could not be read (git hiccup) —
                                // the chain must survive the outage untouched.
                                head_sha: if head_sha.is_empty() {
                                    prev_sha
                                } else {
                                    head_sha.to_owned()
                                },
                                first_at,
                                last_at: now,
                            },
                        );
                        Ok(())
                    }
                    HoldExpiry::Land(_) | HoldExpiry::Close(_) => {
                        s.pr_open_holds.remove(&number);
                        Ok(())
                    }
                })
                .await;
        }
        decision
    }

    /// Persist the SA's verdict so the Review tab can show it as a suggestion.
    /// The PR head's current commit sha via `git ls-remote` — cheap, no
    /// checkout. Empty when it cannot be established (then no skip happens).
    pub(super) async fn pr_head_sha(&self, head: &str) -> String {
        let Some(git) = &self.git else {
            return String::new();
        };
        let (ok, out) = git
            .raw(
                &self.work_dir,
                &["ls-remote", "origin", &format!("refs/heads/{head}")],
            )
            .await;
        if !ok {
            return String::new();
        }
        out.split_whitespace().next().unwrap_or("").to_owned()
    }

    /// A3: the follow-up ticket a PARTIAL merge leaves behind — the unmet
    /// acceptance criteria become the new ticket's checklist, so the promise
    /// outlives the merged fragment instead of silently dying with "done".
    /// Best-effort: a duplicate refusal means an earlier partial of the same
    /// theme already filed it, which is exactly right.
    pub(super) async fn file_partial_followup(&self, pr_title: &str, ac_unmet: &[String]) {
        let adder = crate::use_cases::AddTicketUseCase::new(std::sync::Arc::clone(&self.store));
        let title_tail: String = pr_title.chars().take(80).collect();
        let description = format!(
            "Filed automatically by the delivery-integrity gate (SPEC A3): \
             \"{pr_title}\" merged with a PARTIAL verdict — clean code, but the \
             acceptance criteria below were not delivered by that diff. This \
             ticket carries the rest of the promise.\n\nUnmet:\n{}",
            ac_unmet
                .iter()
                .map(|a| format!("- {a}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let outcome = adder
            .execute(crate::use_cases::AddTicketInput {
                ticket_type: coxagent_domain::TicketType::Feature,
                title: format!("Follow-up (partial delivery): {title_tail}"),
                description,
                priority: coxagent_domain::Priority::High,
                complexity: coxagent_domain::Complexity::Medium,
                has_ui: false,
                acceptance_criteria: ac_unmet.iter().take(5).cloned().collect(),
                goal: None,
                service_tag: None,
            })
            .await;
        match outcome {
            Ok(id) => {
                self.log_git(&format!("partial delivery: follow-up {id} filed"))
                    .await;
            }
            Err(e) => {
                let msg = e.to_string();
                if !msg.contains(crate::use_cases::add_ticket::DUPLICATE_REFUSED) {
                    self.log_git(&format!("partial follow-up not filed: {msg}"))
                        .await;
                }
            }
        }
    }

    /// Whether this PR already carries a verdict at exactly this head —
    /// nothing new to judge until someone pushes. Reads the persisted reviews
    /// from the hub over HTTP (the runner never writes the shared DB directly).
    pub(super) async fn already_reviewed_at(&self, number: u64, head_sha: &str) -> bool {
        if head_sha.is_empty() {
            return false;
        }
        // ANY real verdict at this exact head dedups, approve included: an
        // approved PR stuck behind a hold / red CI / the open-PR cap sat in
        // the 90s review loop being re-judged at a frozen head every pass —
        // the single largest engine-spend line (SA: 7,316 runs, $553). The
        // merge path acts on the RECORDED verdict; re-rendering it buys
        // nothing. A new push moves the head and reopens review. The
        // "parked_no_verdict" marker is not a verdict and keeps its own guard.
        self.reporter().fetch_reviews().await.iter().any(|r| {
            r.number == number && r.decision != "parked_no_verdict" && r.head_sha == head_sha
        })
    }

    /// Whether this PR was already surfaced-and-parked at exactly this head
    /// because the SA kept failing to render a verdict. Mirrors
    /// [`already_reviewed_at`] for the no-verdict terminal so the review loop
    /// stops re-picking a PR it already handed to a human; a new push (head
    /// moves) clears it. The `"parked_no_verdict"` marker is deliberately NOT a
    /// real verdict — see [`has_review_for`], which excludes it.
    pub(super) async fn already_parked_no_verdict_at(&self, number: u64, head_sha: &str) -> bool {
        if head_sha.is_empty() {
            return false;
        }
        self.reporter().fetch_reviews().await.iter().any(|r| {
            r.number == number && r.decision == "parked_no_verdict" && r.head_sha == head_sha
        })
    }

    /// Whether the SA has rendered ANY verdict (approve or request-changes)
    /// on this PR. A CLEAN PR with no verdict at all is a starvation candidate —
    /// the anti-starvation deadline and the "SA keeps failing" surface key off
    /// this so a never-touched PR can't wait forever undistributed. A
    /// `"parked_no_verdict"` marker is NOT a verdict: it records that the SA
    /// gave up at a head, so it must not suppress the anti-starvation deadline
    /// that lands a clean PR a failing reviewer can never judge.
    pub(super) async fn has_review_for(&self, number: u64) -> bool {
        self.reporter()
            .fetch_reviews()
            .await
            .iter()
            .any(|r| r.number == number && r.decision != "parked_no_verdict")
    }

    /// The fix-on-fix brake: `Some(reason)` when this PR's ticket already had
    /// a PR MERGE within the last 24h. A second layer landing that fast means
    /// the first fix missed the mechanism — a person should look before the
    /// chain grows (B036→B044 was nine layers; B065 landed twice in a night).
    async fn fix_on_fix_hold(&self, pr_title: &str) -> Option<String> {
        let tid = crate::use_cases::merge_policy::ticket_id_in(pr_title)?;
        let state = self.store.load().await.ok()?;
        let at = state.ticket_last_merge.get(&tid)?;
        let age = crate::use_cases::cycle::seconds_since(at)?;
        (age < 24 * 3600).then(|| {
            format!(
                "{tid} already merged a PR {}h ago — a second layer this fast usually \
                 means the first fix missed the mechanism",
                age / 3600
            )
        })
    }

    pub(super) async fn record_review(
        &self,
        number: u64,
        decision: &str,
        summary: &str,
        head_sha: &str,
    ) {
        self.reporter()
            .report_review(number, decision, summary, head_sha)
            .await;
    }
    /// From a unified diff, list the functions it touches and who calls them
    /// (from the code graph). Empty when no graph or nothing recognised — a
    /// best-effort blast-radius hint for the reviewer.
    pub(super) async fn diff_impact(&self, diff: &str) -> String {
        let Some(files) = self.files.as_deref() else {
            return String::new();
        };
        let Some(g) = crate::codegraph::CodeGraph::load(files, &self.work_dir).await else {
            return String::new();
        };
        // Files the diff changes (`+++ b/path`), normalised.
        let changed: std::collections::HashSet<String> = diff
            .lines()
            .filter_map(|l| l.strip_prefix("+++ b/").or_else(|| l.strip_prefix("+++ ")))
            .map(|p| p.trim().replace('\\', "/"))
            .collect();
        if changed.is_empty() {
            return String::new();
        }
        // Symbols defined in a changed file whose name appears on a changed line.
        let touched: Vec<&crate::codegraph::Symbol> = g
            .symbols
            .iter()
            .filter(|s| changed.iter().any(|c| c.ends_with(&s.file) || &s.file == c))
            .filter(|s| {
                diff.lines().any(|l| {
                    (l.starts_with('+') || l.starts_with('-')) && l.contains(s.name.as_str())
                })
            })
            .collect();
        let mut out = String::new();
        for s in touched.iter().take(10) {
            let callers = g.callers(&s.name);
            if callers.is_empty() {
                continue;
            }
            let who: Vec<String> = callers.into_iter().take(8).map(|(w, _, _)| w).collect();
            let _ = writeln!(out, "- `{}` is called by: {}", s.name, who.join(", "));
        }
        if out.is_empty() {
            String::new()
        } else {
            format!("\nCall-graph impact — verify the change does not break these callers:\n{out}")
        }
    }
    /// Run the SA engine as a code reviewer over a PR diff. Returns
    /// `Some((approved, comment))`, or `None` if the engine failed / was
    /// unparseable (in which case the PR is left untouched for a human).
    pub(super) async fn sa_review(
        &self,
        title: &str,
        head: &str,
        diff: &str,
        acceptance: &[String],
    ) -> Option<(bool, String, Vec<String>)> {
        use coxagent_domain::Role;
        let _ = self.config.engine.resolve(Role::Sa);
        // Cap the diff so a huge PR doesn't blow the prompt budget. With the
        // token-saver on, compress (dedupe + drop index noise) rather than a
        // blunt truncation, so more of the real change survives the cap.
        let saver = self.config.workflow.token_saver;
        let clipped: String = if saver {
            crate::tokens::compress_diff(diff, 16_000)
        } else {
            diff.chars().take(16_000).collect()
        };
        let terse = if saver { crate::tokens::TERSE } else { "" };
        // Call-graph impact: functions this diff touches, and who calls them —
        // so the reviewer checks the change doesn't break existing callers.
        let impact = self.diff_impact(diff).await;
        // Delivery integrity (SPEC Phase A3): the review judges the diff
        // against the ticket's PROMISE, not just its code. Skeleton PRs
        // (CXA-F011 types-only, CXA-F013 one icon under a full-feature title)
        // merged as done because nobody compared the diff to the acceptance
        // criteria. "partial" keeps good code mergeable while the unmet
        // promise is spelled out and survives as a follow-up ticket.
        let ac_block = if acceptance.is_empty() {
            String::new()
        } else {
            use std::fmt::Write as _;
            let mut list = String::new();
            for (i, a) in acceptance.iter().enumerate() {
                let _ = writeln!(list, "{}. {a}", i + 1);
            }
            format!(
                "\nThe ticket's acceptance criteria — check EACH against the diff:\n{list}\
                 Decide per criterion. ALL delivered → eligible for approve. Code is \
                 clean and mergeable but one or more criteria are NOT delivered by this \
                 diff → decision \"partial\" and list exactly those in ac_unmet (quote \
                 them verbatim). A title that promises the feature while the diff ships \
                 a fragment with no callers/wiring is PARTIAL at best, never approve.\n"
            )
        };
        let task = format!(
            "You are the SA with full merge authority on this pull request. Do a deep code review \
             for correctness, completeness, safety, and architecture fit. You may APPROVE (which \
             merges it) only when ALL hold: the change is functionally correct and will keep the \
             build/tests green after merge; it carries adequate tests for what it changes; and the \
             code is clean (clear naming, no dead code, follows the repo's conventions and the \
             established architecture). If it merely works but is untested, sloppy, or drifts from \
             the architecture, REQUEST_CHANGES with the concrete fixes — a green diff is not enough, \
             the merged code must be good. Judge the diff against the codebase AS IT IS NOW, not as \
             it was when the branch was cut: open the files it touches and check the change still \
             fits — right module, current structure, current conventions. When it no longer fits \
             (moved code, dead paths, superseded patterns — any reason), REQUEST_CHANGES and say \
             concretely what to change and where that code lives now, so the DEV can fix and you \
             re-review the corrected PR on the next pass. For any PR that adds or changes UI, also \
             hold it to the DEPTH BAR (operator mandate — no shallow features, however small): a \
             list view without filter/counts/pagination/empty-state, a number without its window \
             and trend, a state change without who/when/why attribution, or a destructive action \
             without a blast-radius confirm is grounds for REQUEST_CHANGES even when the code is \
             correct — name the missing depth items concretely.\n\nPR: {title}\nBranch: {head}\n\nUnified diff:\n```\n\
             {clipped}\n```\n{impact}{ac_block}\nRespond with ONLY JSON: {{\"decision\": \"approve\" | \
             \"partial\" | \"request_changes\", \"summary\": \"one short paragraph; if \
             request_changes, list the concrete fixes\", \"ac_unmet\": [\"each acceptance \
             criterion this diff does NOT deliver — required when decision is partial\"]}}.{terse}"
        );
        let request = AgentRequest {
            role: Role::Sa,
            system_prompt: crate::prompts::system_prompt(crate::prompts::SA),
            task_prompt: task,
            work_dir: self.work_dir.clone(),
            timeout: std::time::Duration::from_secs(600),
            escalation_level: 0,
            label: None,
        };
        let outcome = self.engine.run(request).await.ok()?;
        if !outcome.succeeded() {
            return None;
        }
        let raw = &outcome.stdout;
        let start = raw.find('{')?;
        let end = raw.rfind('}')?;
        let v: ReviewVerdict = serde_json::from_str(raw.get(start..=end)?).ok()?;
        let partial = v.decision.eq_ignore_ascii_case("partial");
        let approved = v.decision.eq_ignore_ascii_case("approve") || partial;
        let comment = if v.summary.trim().is_empty() {
            "Changes requested by the SA reviewer.".to_owned()
        } else {
            v.summary
        };
        // A partial verdict without the list is unusable — treat it as the
        // reviewer naming the whole checklist unmet rather than losing it.
        let ac_unmet = if partial && v.ac_unmet.is_empty() {
            acceptance.to_vec()
        } else if partial {
            v.ac_unmet
        } else {
            Vec::new()
        };
        Some((approved, comment, ac_unmet))
    }
}
