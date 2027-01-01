//! The forge: how agent branches become main. Review, merge (with the
//! merged-tree verification), conflict rescue, hygiene over the open queue.
//!
//! Split from the cycle orchestrator: every PR-flow change used to conflict
//! with every ceremony change purely by sharing a file.

use super::RunCycleUseCase;
use crate::ports::outbound::{AgentEnginePort, AgentRequest, GitAuthor, StateStorePort};
use coxagent_domain::TicketId;
use std::path::PathBuf;

impl<S: StateStorePort, E: AgentEnginePort> RunCycleUseCase<S, E> {
    /// Ship a just-completed ticket through the git flow, when enabled:
    /// commit the work on a per-ticket branch (`feat/<id>`, stacked on the
    /// current tip so nothing is lost while PRs await review), push it, and —
    /// Finish an in-progress merge of `base` into `branch`: a DEV engine call
    /// reads both sides of every conflicted file, resolves preserving both
    /// intents, and completes the merge commit. Returns true only when the
    /// resolution is VERIFIED: no conflict markers left in the previously
    /// conflicted files and the base tip is an ancestor of HEAD.
    pub(super) async fn resolve_merge_in_progress(
        &self,
        branch: &str,
        base: &str,
        files: &[String],
    ) -> bool {
        self.report(
            "DEV-BUG",
            &format!("resolving {base} conflicts on {branch}"),
        );
        let listing = files
            .iter()
            .map(|f| format!("- {f}"))
            .collect::<Vec<_>>()
            .join("\n");
        let task = format!(
            "A `git merge origin/{base}` into branch `{branch}` is IN PROGRESS in this working \
             directory and stopped on conflicts in:\n{listing}\n\n\
             Resolve the merge INTELLIGENTLY:\n\
             1. For every conflicted file, read BOTH sides and understand what each change is \
             trying to do — then produce a resolution that preserves the intent of BOTH the \
             branch's work and what landed on {base}. Never blindly pick one side.\n\
             2. Remove every conflict marker (<<<<<<< ======= >>>>>>>), `git add` the files, and \
             complete the merge commit (`git commit --no-edit`).\n\
             3. Make sure the project still builds and its tests pass; fix fallout from the merge \
             if needed (as additional commits on this branch).\n\
             Do NOT switch branches, do NOT push, do NOT abort the merge."
        );
        let request = AgentRequest {
            role: coxagent_domain::Role::DevBug,
            system_prompt: crate::prompts::system_prompt(crate::prompts::DEV),
            task_prompt: task,
            work_dir: self.work_dir.clone(),
            timeout: std::time::Duration::from_secs(1200),
            escalation_level: 0,
            label: None,
        };
        let Ok(outcome) = self.engine.run(request).await else {
            return false;
        };
        if !outcome.succeeded() {
            return false;
        }
        // Trust nothing: verify markers are gone from the files git flagged.
        // Read through the port (`git show :file` = index content) — the same
        // truth the commit will carry, and no application-layer fs.
        let Some(git) = &self.git else { return false };
        for f in files {
            {
                let (_, text) = git.raw(&self.work_dir, &["show", &format!(":{f}")]).await;
                if text
                    .lines()
                    .any(|l| l.starts_with("<<<<<<< ") || l.starts_with(">>>>>>> "))
                {
                    return false;
                }
            }
        }
        // …and that the merge actually completed (base tip now an ancestor).
        let Some(git) = &self.git else { return false };
        matches!(
            git.sync_base(&self.work_dir, base).await,
            Ok(crate::ports::outbound::SyncBase::UpToDate)
        )
    }
    /// when `auto_pr` — open a PR into the default branch for a human to review.
    /// Best-effort at every step: any failure is logged and never stalls the
    /// cycle. `kind` is `feat`/`fix`.
    #[allow(clippy::too_many_lines)] // linear best-effort git/PR pipeline
    pub(super) async fn commit_for_ticket(&self, id: &TicketId, kind: &str) {
        if !self.config.git.enabled {
            return;
        }
        let Some(git) = &self.git else { return };
        if !git.is_repo(&self.work_dir).await {
            return;
        }
        let title = self
            .store
            .load()
            .await
            .ok()
            .and_then(|s| {
                s.tickets
                    .iter()
                    .find(|t| t.id() == id)
                    .map(|t| t.title().to_owned())
            })
            .unwrap_or_else(|| id.to_string());

        let branch = format!("{}{id}", self.config.git.branch_prefix);
        // Self-heal 1 of 2 — release a leftover squatter worktree:
        // an earlier agent run may have left a worktree behind that is still squatting
        // this branch (abandoned opencode temp checkouts are never `worktree remove`d).
        // Git then refuses every checkout of the branch and the ticket is mis-assigned
        // forever; release it once and retry before doing anything heavier.
        let mut result = git.checkout_branch(&self.work_dir, &branch).await;
        if let Err(err) = &result {
            if let Some(collision) = worktree_path_in_use(&err.to_string()) {
                self.log_git(&format!(
                    "branch {branch} held by leftover worktree {} — releasing and retrying",
                    collision.display()
                ))
                .await;
                let _ = git.worktree_remove(&self.work_dir, &collision).await;
                // Genuinely retry now that any colliding worktree is gone.
                result = git.checkout_branch(&self.work_dir, &branch).await;
            }
        }
        // Second escalation: `worktree_remove` cannot release a *main* working
        // tree — git refuses with "is a main working tree". That is exactly the
        // branch-squatting case a leftover checkout in the repo's primary
        // worktree causes (e.g. the shared codebase left sitting on a feature
        // branch). If the squatter is clean, relocate it onto the base branch to
        // free the branch; if it has uncommitted work, do NOT destroy it — log
        // and bail so the drain loop surfaces the ticket later instead of
        // retrying a doomed checkout every cycle.
        if let Err(err) = &result {
            if let Some(collision) = worktree_path_in_use(&err.to_string()) {
                let base = self.flow_base().to_owned();
                let clean = git
                    .working_tree(&collision)
                    .await
                    .is_ok_and(|wt| wt.changed_paths.is_empty());
                if clean {
                    let (ok, _) = git.raw(&collision, &["checkout", &base]).await;
                    if ok {
                        self.log_git(&format!(
                            "released {branch}: relocated clean worktree {} onto {base}",
                            collision.display()
                        ))
                        .await;
                        result = git.checkout_branch(&self.work_dir, &branch).await;
                    } else {
                        self.log_git(&format!(
                            "branch {branch} squatter {} is clean but relocation onto {base} failed",
                            collision.display()
                        ))
                        .await;
                    }
                } else {
                    self.log_git(&format!(
                        "branch {branch} still held by non-removable worktree {} with uncommitted work — skipping this cycle",
                        collision.display()
                    ))
                    .await;
                }
            }
        }
        // Self-heal 1.5 — mechanical, engine-FREE: a run that died mid-edit
        // (a lost-waker wedge or a dropped provider stream) leaves orphan
        // residue on the shared tree, so `checkout -b` fails with "local
        // changes / untracked working tree files would be overwritten". The
        // reconcile below can clear that too, but it drives a DEV agent — no use
        // when the ENGINE is what died, which is exactly when this residue
        // appears. We are at branch-START for this ticket, before any phase has
        // written, so dirt here is a dead run's leftovers: stash it (recoverable,
        // the same convention tree-hygiene uses) and retry the checkout with no
        // engine. Without this, one flapping engine stalled a whole week of
        // tickets — every branch blocked behind residue reconcile could not fix.
        if let Err(err) = &result {
            if checkout_blocked_by_dirty_tree(&err.to_string()) {
                let (ok, _) = git
                    .raw(
                        &self.work_dir,
                        &[
                            "stash",
                            "push",
                            "-u",
                            "-m",
                            "hygiene: residue blocking branch-start (engine died mid-run)",
                        ],
                    )
                    .await;
                if ok {
                    self.log_git(&format!(
                        "branch {branch}: stashed dead-run residue blocking checkout — \
                         recover with `git stash list` — retrying",
                    ))
                    .await;
                    result = git.checkout_branch(&self.work_dir, &branch).await;
                }
            }
        }
        let mut reconciled = false;

        if let Err(e) = result {
            // Self-heal 2 of 2 — reconcile residual tree debris: rejected-proposal
            // debris or leftover agent residue blocks even switching to this ticket's
            // branch once any stale worktree has been released above. Rather than blame
            // a Fixed/Done ticket forever (the repeated "branch failed" spam), hand the
            // tree to a DEV agent to reconcile it intelligently: keep THIS ticket's
            // legitimate work, drop debris from past attacks a human already rejected,
            // commit the survivor to `branch`, and leave it switchable. One bounded
            // attempt; if it still cannot ship, report and move on (no infinite loop).
            if !self.reconcile_tree_for_ship(id, &branch, &e).await {
                self.log_git(&format!("branch {branch} failed: {e}")).await;
                return;
            }
            // The reconcile agent already committed the ticket's work on
            // `branch` and left the tree switchable, so `commit_all` below will
            // find nothing NEW to stage — yet the branch is exactly the ship we
            // must push. Remember that so we still push + record it as swept
            // instead of bailing on the empty-commit and re-sweeping forever.
            reconciled = true;
        }
        let email = if self.config.git.commit_email.trim().is_empty() {
            "coxagent-bot@users.noreply.github.com".to_owned()
        } else {
            self.config.git.commit_email.clone()
        };
        let author = GitAuthor {
            name: "coxagent-bot".to_owned(),
            email,
        };
        let msg = format!("{kind}({id}): {title}");
        match git.commit_all(&self.work_dir, &msg, &author).await {
            Ok(Some(sha)) => self.log_git(&format!("committed {sha} on {branch}")).await,
            // Nothing new to stage. Normally that means no branch to push — but
            // if we just reconciled the tree, the reconcile agent already
            // committed the ticket's work on `branch`. Fall through so we push
            // that and record the ticket as swept; otherwise it is re-matched
            // and re-reconciled every cycle forever.
            Ok(None) if !reconciled => return,
            Ok(None) => {}
            Err(e) => {
                self.log_git(&format!("commit failed for {id}: {e}")).await;
                return;
            }
        }

        // Law: PRs are born mergeable. Bring the latest base INTO the branch
        // before pushing; a conflict is read, understood, and resolved HERE on
        // the branch — never left for the queue to discover.
        let base = self.flow_base().to_owned();
        match git.sync_base(&self.work_dir, &base).await {
            Ok(crate::ports::outbound::SyncBase::UpToDate) => {}
            Ok(crate::ports::outbound::SyncBase::Merged) => {
                self.log_git(&format!("merged latest {base} into {branch}"))
                    .await;
            }
            Ok(crate::ports::outbound::SyncBase::Conflicts(files)) => {
                self.log_git(&format!(
                    "{branch}: {} file(s) conflict with {base} — resolving on the branch",
                    files.len()
                ))
                .await;
                if self.resolve_merge_in_progress(&branch, &base, &files).await {
                    self.log_git(&format!(
                        "{branch}: conflicts with {base} resolved in place"
                    ))
                    .await;
                } else {
                    // Never push a half-done merge: restore the branch and let
                    // the drain loop (which re-runs this law) pick it up.
                    let _ = git.abort_merge(&self.work_dir).await;
                    self.log_git(&format!(
                        "{branch}: conflict resolution failed — merge aborted, drain will retry"
                    ))
                    .await;
                }
            }
            Err(e) => {
                self.log_git(&format!("sync {base} into {branch} failed: {e}"))
                    .await;
            }
        }

        if let Err(e) = git.push(&self.work_dir, &branch).await {
            self.log_git(&format!("push {branch} failed: {e}")).await;
            return;
        }
        self.log_git(&format!("pushed {branch}")).await;

        // The work has shipped to origin on its own branch — record it so the
        // end-of-cycle sweep never re-selects this ticket (it would otherwise
        // re-clone/re-push the same residue every cycle and, on a dirty tree,
        // log a fresh `checkout` failure each time).
        let _ = crate::ports::outbound::mutate_state(self.store.as_ref(), |s| {
            s.swept_tickets.insert(id.to_string());
            Ok(())
        })
        .await;

        if self.config.git.auto_pr {
            if let Some(forge) = &self.forge {
                let base = self.flow_base();
                let body = format!(
                    "Automated by CoXAgent for **{id}** — {title}.\n\nReview and merge to ship."
                );
                match forge.open_pr(&branch, base, &msg, &body).await {
                    Ok(pr) => {
                        self.log_git(&format!("opened PR #{} for {id}", pr.number))
                            .await;
                        if let Ok(mut s) = self.store.load().await {
                            s.post_comment(
                                "GIT",
                                &format!(
                                    "Opened PR #{} for {id} — awaiting review. {}",
                                    pr.number, pr.url
                                ),
                                Some(id.to_string()),
                            );
                            let _ = self.store.save(&s).await;
                        }
                        // Surface it where the human lives: the team chat.
                        self.notify(
                            "pr_opened",
                            format!(
                                "PR #{} ({id}) is awaiting your review — {}",
                                pr.number, pr.url
                            ),
                        )
                        .await;
                        // Publish the opened PR to the hub so every dashboard
                        // (any machine, any user) can show it — the runner owns
                        // the forge credentials, the hub just persists.
                        self.reporter()
                            .report_pr(crate::ports::outbound::PrOpen::from(pr))
                            .await;
                    }
                    Err(e) => self.log_git(&format!("open PR for {id} failed: {e}")).await,
                }
            }
        }
    }

    /// When a ticket's branch cannot be checked out because the working tree
    /// is dirty (uncommitted edits, untracked debris — typically residue from
    /// past attempts a human already rejected, see the ticket journal), ask a
    /// DEV agent to reconcile the tree intelligently and commit this ticket's
    /// legitimate work onto its branch. Returns whether `branch` can now be
    /// checked out. Bounded: exactly one reconciliation attempt per call, so a
    /// genuinely-blocked tree surfaces as a single logged failure, never a loop.
    async fn reconcile_tree_for_ship(
        &self,
        id: &TicketId,
        branch: &str,
        err: &crate::PortError,
    ) -> bool {
        let Some(git) = &self.git else { return false };
        // Only worth the agent call when the tree genuinely has residue.
        if let Ok(tree) = git.working_tree(&self.work_dir).await {
            if tree.changed_paths.is_empty() {
                return false;
            }
        }
        // Journal hints tell the agent what a human already rejected, so it
        // does not resurrect a superseded design as "new" work.
        let journal = self
            .store
            .load()
            .await
            .ok()
            .map(|s| {
                s.ticket_journal
                    .get(id.as_str())
                    .cloned()
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let notes = if journal.is_empty() {
            "(none)".to_owned()
        } else {
            let items: Vec<String> = journal
                .iter()
                .enumerate()
                .map(|(i, j)| format!("  {}. {j}", i + 1))
                .collect();
            format!("\n{}", items.join("\n"))
        };
        let title = self
            .store
            .load()
            .await
            .ok()
            .and_then(|s| {
                s.tickets
                    .iter()
                    .find(|t| t.id() == id)
                    .map(|t| t.title().to_owned())
            })
            .unwrap_or_else(|| id.to_string());
        self.report("DEV", &format!("reconciling dirty worktree to ship {id}"));
        let task = format!(
            "Checkout of branch `{branch}` just FAILED in this working directory:\n{err}\n\
             because there are uncommitted changes and/or untracked files that git refuses \
             to overwrite. This is residue cluttering a tree whose ticket `{id}` — \"{title}\" — \
             is finished and needs to ship ON `{branch}`.\n\n\
             Reconcile the tree INTELLIGENTLY and exactly once:\n\
             1. Inspect every modified and untracked path (`git status`, and read the actual \
             files before judging).\n\
             2. KEEP and commit any change that is legitimate NEW work belonging to ticket \
             `{id}` — commit it on `{branch}` (create it with `git checkout -b {branch}` AFTER \
             the tree is clean, or as applicable).\n\
             3. DISCARD/remove residue that is stale debris from past attempts this ticket \
             already superseded — especially anything the ticket journal flags as rejected \
             (journal below). Never keep two copies of the same fix.\n\
             4. Untracked scratch/wiki files that are NOT this ticket's work must be removed \
             or moved aside so the branch switch is not blocked.\n\
             5. Leave the tree switched to `{branch}` with everything for this ticket committed \
             and NO working-tree changes blocking a branch switch, then confirm the build still \
             compiles if you touched code (`cargo check --workspace`).\n\
             Do NOT push, do NOT open a PR, do NOT touch other branches — just reconcile and \
             commit THIS ticket's work on `{branch}`.\n\n\
             Prior-attempt journal for {id} (what a human already rejected — do not redo):\n{notes}"
        );
        let request = crate::ports::outbound::AgentRequest {
            role: coxagent_domain::Role::DevFeature,
            system_prompt: crate::prompts::system_prompt(crate::prompts::DEV),
            task_prompt: task,
            work_dir: self.work_dir.clone(),
            timeout: std::time::Duration::from_secs(900),
            escalation_level: 0,
            label: None,
        };
        match self.engine.run(request).await {
            Ok(outcome) if outcome.succeeded() => {
                // Trust nothing: the branch must be reachable now, or we report
                // failure (the caller logs it and moves on — no loop).
                git.checkout_branch(&self.work_dir, branch).await.is_ok()
            }
            _ => false,
        }
    }

    /// End-of-cycle safety net ("agents don't sleep"). The normal ship path
    /// commits a completed ticket inline right after DEV returns — but if that
    /// window is interrupted (a process crash between the Done/Fixed transition
    /// and [`Self::commit_for_ticket`], or a transient git failure inside it),
    /// verified-green work can sit UNCOMMITTED on main indefinitely.
    ///
    /// This re-runs shipping at the END of each leader cycle for exactly the
    /// tickets whose Definition-of-Done formally passed (status `Done` /
    /// `Fixed`) — "clearly-finished feature/bug work". Calling [`Self::commit_
    /// for_ticket`] on them is idempotent: once their residue is committed on
    /// their own branch, `commit_all` reports nothing changed and returns early,
    /// so an already-shipped ticket is never re-pushed or double-PR'd.
    ///
    /// Scope guardrail: only terminal-success statuses are swept. Tickets still
    /// `Ready`/`Open`, human-assigned tickets, and unclaimed scratch edits from
    /// self-heal/boot passes have NO formal pass signal, so sweeping them would
    /// risk committing arbitrary or concurrent-workstream edits — we deliberately
    /// leave those alone.
    pub(super) async fn sweep_unshipped_work(&self) {
        if !self.config.git.enabled {
            return;
        }
        let Some(git) = &self.git else { return };
        if !git.is_repo(&self.work_dir).await {
            return;
        }
        // Respect PR-queue backpressure: sweeping new branches while over the WIP
        // limit would only multiply merge conflicts — same law as normal dev work.
        if self.pr_queue_full().await {
            return;
        }
        // One snapshot of the uncommitted tree; nothing to ship when it's clean.
        let Ok(tree) = git.working_tree(&self.work_dir).await else {
            return;
        };
        if tree.changed_paths.is_empty() {
            return;
        }
        let Ok(state) = self.store.load().await else {
            return;
        };
        for (id, kind) in unshipped_candidates(&state) {
            self.commit_for_ticket(&id, kind).await;
        }
    }

    /// Whether the open-PR queue blocks NEW branch work. Normally that's the
    /// WIP limit (`git.max_open_prs`); but when the team is about to
    /// RESTRUCTURE (refactor mode, or a sprint goal that says so), the bar is a
    /// CLEAN BASE — every open PR must merge or close first, because branches
    /// cut before a restructure can never merge sanely after it.
    pub(super) async fn pr_queue_full(&self) -> bool {
        let limit = self.config.git.max_open_prs;
        if !self.config.git.enabled || limit == 0 {
            return false;
        }
        let Some(forge) = &self.forge else {
            return false;
        };
        let Ok(prs) = forge.list_open_prs().await else {
            return false;
        };
        let target = self.flow_base();
        // Only PRs the AGENTS can still act on count against the queue. A PR
        // that exhausted the fix→rescue ladder has been handed to a human
        // (pr_stuck in the inbox) — counting it here left the clean-base gate
        // waiting on a PR no agent may touch, which locked ALL dev work behind
        // one human decision indefinitely.
        let (handed_off, in_flight) = match self.store.load().await {
            Ok(s) => {
                let handed: std::collections::BTreeSet<u64> = s
                    .pr_fix_attempts
                    .iter()
                    .filter(|(_, n)| **n > 2)
                    .map(|(k, _)| *k)
                    .collect();
                // Every claimed (InProgress) ticket is a PR that hasn't
                // opened yet. Counting only OPEN PRs was a 20-minute TOCTOU:
                // three workers all passed the check at open=5 and the queue
                // landed at 9 over a limit of 6. Reserve their slots now.
                let flying = s
                    .tickets
                    .iter()
                    .filter(|t| t.status() == coxagent_domain::Status::InProgress)
                    .count();
                (handed, flying)
            }
            Err(_) => (std::collections::BTreeSet::new(), 0),
        };
        let open = prs
            .iter()
            .filter(|p| p.base == target && !handed_off.contains(&p.number))
            .count();
        if open == 0 && in_flight == 0 {
            return false;
        }
        if self.clean_base_required().await {
            tracing::info!("clean-base gate: {open} open PR(s) must merge before refactor work");
            self.announce_drain_hold(open).await;
            return true;
        }
        open + in_flight >= limit as usize
    }
    /// The SA says the quiet part out loud, once per sprint: the refactor is ON
    /// HOLD until every open PR merges — posted to the Scrum feed AND #agents
    /// so the human sees the plan instead of a silently paused team.
    /// Open PRs into the flow base, when git+forge are configured.
    pub(super) async fn open_pr_count(&self) -> Option<usize> {
        if !self.config.git.enabled || self.config.git.max_open_prs == 0 {
            return None;
        }
        let forge = self.forge.as_ref()?;
        let prs = forge.list_open_prs().await.ok()?;
        let target = self.flow_base();
        Some(prs.iter().filter(|p| p.base == target).count())
    }
    pub(super) async fn announce_drain_hold(&self, open: usize) {
        let Ok(state) = self.store.load().await else {
            return;
        };
        let sprint_no = state.sprint.as_ref().map_or(0, |s| s.number);
        if state.drain_notice_sprint == sprint_no {
            return;
        }
        drop(state);
        let vi = self.config.workflow.language.is_vi();
        let msg = if vi {
            format!(
                "🏗️ Sprint refactor tạm HOÃN khởi công: còn {open} PR đang mở — refactor trên nền \
                 chưa merge sạch sẽ làm các PR đó không thể merge nổi sau này. Kế hoạch: team dồn \
                 toàn lực merge/đóng hết queue (fix conflict 2 PR/cycle, cũ nhất trước), queue sạch \
                 là refactor bắt đầu ngay. Bạn có thể tự merge các PR xanh trong tab Review để đẩy \
                 nhanh."
            )
        } else {
            format!(
                "🏗️ Refactor sprint ON HOLD: {open} PR(s) still open — restructuring on an \
                 unmerged base would make them unmergeable. Plan: the team drains the whole queue \
                 first (2 conflict-fixes per cycle, oldest first); the refactor starts the moment \
                 it's empty. You can speed this up by merging green PRs in the Review tab."
            )
        };
        let ok = crate::ports::outbound::mutate_state(self.store.as_ref(), |s| {
            if s.drain_notice_sprint == sprint_no {
                return Ok(()); // another operator announced first
            }
            s.drain_notice_sprint = sprint_no;
            s.post_comment("SM", &msg, None);
            s.post_chat_in("SM", &msg, crate::state::AGENTS_CHANNEL, Vec::new());
            Ok(())
        })
        .await;
        if ok.is_ok() {
            tracing::info!("SA announced clean-base drain hold for sprint {sprint_no}");
        }
    }
}

/// Extract the path of a worktree that git says is squatting a branch, from its
/// "already used by worktree at '<path>'" diagnostic. Pure string parsing — no
/// IO — so it is unit-testable without any port double. Used to release a
/// leftover worktree and retry a branch checkout.
fn worktree_path_in_use(err: &str) -> Option<PathBuf> {
    let marker = "is already used by worktree at '";
    let start = err.find(marker)? + marker.len();
    let path = err[start..].split('\'').next()?;
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

/// Whether a `checkout`/`checkout -b` failed ONLY because the working tree
/// holds residue git would clobber — "local changes … would be overwritten",
/// "untracked working tree files would be overwritten", or git's own "commit
/// your changes or stash them" hint. A mechanical `git stash push -u` clears
/// exactly this class, so the branch can be cut without a live engine. A real
/// merge conflict or any other failure is deliberately NOT matched — those
/// still fall through to the engine-driven reconcile.
fn checkout_blocked_by_dirty_tree(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    // Tracked residue: "Your local changes …" / "changes to the following
    // files". Untracked residue: "The following untracked working tree files
    // would be overwritten by checkout". Both are the same mechanical class —
    // a dead run's files the checkout would clobber — so both must hit the
    // stash-and-retry self-heal. Keep the `working tree` guard on the second
    // family so a foreign `untracked … files` message elsewhere cannot trigger
    // a stash loop.
    let worktree_residue = (e.contains("changes to the following files")
        || e.contains("untracked working tree files would be overwritten"))
        && e.contains("working tree");
    e.contains("local changes") || worktree_residue
}

/// The tickets whose finished-but-uncommitted residue an end-of-cycle sweep may
/// ship: those whose Definition-of-Done formally passed (`Done` feature/chore,
/// `Fixed` bug). Ordered oldest-first so stranded work ships in commit order.
/// Pure over state — no IO — so it's unit-testable without any port double.
#[must_use]
fn unshipped_candidates(state: &crate::state::ProjectState) -> Vec<(TicketId, &'static str)> {
    use coxagent_domain::{Status, TicketType};
    // Only tickets whose Definition-of-Done formally passed are candidates:
    // their finished-but-uncommitted residue is unambiguous ("clearly-finished"
    // feature/bug work). Everything else is deliberately out of scope — a bare
    // Ready/Open ticket or an unclaimed scratch edit carries no proof of a pass.
    //
    // A ticket whose residue the sweep ALREADY shipped (pushed a branch) is
    // excluded: the sweep is the only consumer, and re-selecting it every cycle
    // would re-clone/re-push the work forever (the duplicate-PR / repeated
    // `checkout`-failure spam). The shipped marker is set on the successful
    // push, so shipping stays exactly-once even though the ticket remains in a
    // terminal status waiting on its PR to merge.
    let mut matched: Vec<(TicketId, &'static str)> = state
        .tickets
        .iter()
        .filter(|t| !state.swept_tickets.contains(t.id().as_str()))
        .filter_map(|t| match (t.ticket_type(), t.status()) {
            (TicketType::Feature | TicketType::Chore, Status::Done) => {
                Some((t.id().clone(), "feat"))
            }
            (TicketType::Bug, Status::Fixed) => Some((t.id().clone(), "fix")),
            _ => None,
        })
        .collect();
    matched.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    matched
}

#[cfg(test)]
mod tests {
    use super::{checkout_blocked_by_dirty_tree, unshipped_candidates, worktree_path_in_use};
    use crate::state::ProjectState;

    #[test]
    fn dirty_tree_checkout_failures_are_recognised_for_a_mechanical_stash() {
        for msg in [
            // Tracked residue: a modified tracked file blocks the checkout.
            "error: Your local changes to the following files would be overwritten by checkout:\n\tsrc/a.rs\nPlease commit your changes or stash them before you switch branches.",
            // Untracked residue: a dead run's untracked file would be clobbered.
            "error: The following untracked working tree files would be overwritten by checkout:\n\tb.rs\nPlease move or remove them before you switch branches.",
            "untracked working tree files would be overwritten by checkout",
            // Predicate is case-insensitive.
            "ERROR: THE FOLLOWING UNTRACKED WORKING TREE FILES WOULD BE OVERWRITTEN BY CHECKOUT",
        ] {
            assert!(checkout_blocked_by_dirty_tree(msg), "should stash-and-retry: {msg:?}");
        }
    }

    #[test]
    fn dirty_tree_predicate_matches_only_residue_wording_not_any_overwritten_file() {
        // The guard keeps the stash path narrow: only git's working-tree residue
        // diagnostics qualify, not every error that happens to say "overwritten".
        assert!(!checkout_blocked_by_dirty_tree(
            "error: some unrelated file would be overwritten by a plugin"
        ));
        assert!(!checkout_blocked_by_dirty_tree(
            "hint: use 'git worktree remove' for a stale worktree"
        ));
    }

    #[test]
    fn non_dirty_checkout_failures_are_left_for_reconcile() {
        for msg in [
            "error: pathspec 'main' did not match any file(s) known to git",
            "fatal: 'feat/x' is already used by worktree at '/tmp/wt'",
            "CONFLICT (content): Merge conflict in src/a.rs",
            "",
        ] {
            assert!(
                !checkout_blocked_by_dirty_tree(msg),
                "should NOT stash: {msg:?}"
            );
        }
    }
    use coxagent_domain::{
        Complexity, Priority, Role, Status, TechnicalDesign, Ticket, TicketId, TicketType,
    };

    fn ticket(id: &str, kind: TicketType) -> Ticket {
        Ticket::new(
            TicketId::new(id).expect("id"),
            kind,
            id,
            "desc",
            Priority::Medium,
            Complexity::Medium,
            false,
        )
        .expect("ticket")
    }

    /// Drive a feature/chore to Done through the valid lifecycle.
    fn done(mut t: Ticket) -> Ticket {
        t.set_technical_design(
            Role::Sa,
            TechnicalDesign {
                approach: "do it".to_owned(),
                ..TechnicalDesign::default()
            },
        )
        .expect("design");
        t.transition_to(Role::Sa, Status::Ready).expect("ready");
        t.transition_to(Role::DevFeature, Status::InProgress)
            .expect("in progress");
        t.transition_to(Role::DevFeature, Status::Done)
            .expect("done");
        t
    }

    /// Drive a bug to Fixed through its valid lifecycle (Open -> InProgress -> Fixed).
    fn fixed(mut t: Ticket) -> Ticket {
        t.transition_to(Role::DevBug, Status::InProgress)
            .expect("in progress");
        t.transition_to(Role::DevBug, Status::Fixed).expect("fixed");
        t
    }

    #[test]
    fn done_feature_and_fixed_bug_surface_with_kinds() {
        let state = ProjectState {
            tickets: vec![
                done(ticket("C-1", TicketType::Feature)),
                fixed(ticket("C-2", TicketType::Bug)),
                ticket("C-3", TicketType::Feature), // Pending — not Done
                ticket("C-4", TicketType::Bug),     // Open — not Fixed
            ],
            ..ProjectState::default()
        };
        assert_eq!(
            unshipped_candidates(&state),
            vec![
                (TicketId::new("C-1").expect("id"), "feat"),
                (TicketId::new("C-2").expect("id"), "fix"),
            ]
        );
    }

    #[test]
    fn already_swept_ticket_is_not_re_armed() {
        // A `Fixed`/`Done` ticket the sweep already shipped (pushed a branch)
        // must not be re-selected every cycle — that was the repeated
        // branch-failure / duplicate-PR loop.
        let state = ProjectState {
            tickets: vec![
                done(ticket("C-1", TicketType::Feature)),
                fixed(ticket("C-2", TicketType::Bug)),
            ],
            swept_tickets: ["C-1".to_owned(), "C-2".to_owned()].into_iter().collect(),
            ..ProjectState::default()
        };
        assert!(unshipped_candidates(&state).is_empty());
    }

    #[test]
    fn swept_only_excludes_the_recorded_ticket() {
        let state = ProjectState {
            tickets: vec![
                done(ticket("A-1", TicketType::Feature)),
                fixed(ticket("B-2", TicketType::Bug)),
            ],
            swept_tickets: ["A-1".to_owned()].into_iter().collect(),
            ..ProjectState::default()
        };
        assert_eq!(
            unshipped_candidates(&state),
            vec![(TicketId::new("B-2").expect("id"), "fix")]
        );
    }

    #[test]
    fn done_feature_assigned_to_operator_is_still_shipped() {
        let mut t = done(ticket("C-1", TicketType::Feature));
        t.assign_to_human("root");
        let state = ProjectState {
            tickets: vec![t],
            ..ProjectState::default()
        };
        // The assignee is an ownership label ("who owns it"), not a scheduler
        // block — the operator's team still ships finished work it was handed.
        assert_eq!(
            unshipped_candidates(&state),
            vec![(TicketId::new("C-1").expect("id"), "feat")]
        );
    }

    #[test]
    fn candidates_are_sorted_by_ticket_id_ascending() {
        let state = ProjectState {
            tickets: vec![
                done(ticket("B-001", TicketType::Feature)),
                done(ticket("A-001", TicketType::Feature)),
            ],
            ..ProjectState::default()
        };
        assert_eq!(
            unshipped_candidates(&state),
            vec![
                (TicketId::new("A-001").expect("id"), "feat"),
                (TicketId::new("B-001").expect("id"), "feat"),
            ]
        );
    }

    #[test]
    fn worktree_path_in_use_extracts_the_colliding_path_from_git_error() {
        let err = "fatal: 'feat/CXA-B043' is already used by worktree at \
                   '/private/var/folders/8c/p43zxq5n49q853zck6hywldm0000gn/T/opencode/wt-b043'";
        assert_eq!(
            worktree_path_in_use(err).map(|p| p.to_string_lossy().into_owned()),
            Some(
                "/private/var/folders/8c/p43zxq5n49q853zck6hywldm0000gn/T/opencode/wt-b043"
                    .to_owned()
            )
        );
    }

    #[test]
    fn worktree_path_in_use_is_none_when_not_a_worktree_collision() {
        assert!(worktree_path_in_use("fatal: cannot lock ref").is_none());
        assert!(worktree_path_in_use("branch already exists").is_none());
        assert!(worktree_path_in_use("already used by worktree at ''").is_none());
    }
}
