//! Part of the cycle module split by concern — see cycle/mod.rs.
#![allow(clippy::wildcard_imports)]
//! Scrum ceremonies the cycle runs between agent passes: the standing scrum
//! topic, next-feature clarification, and the per-cycle activity record.

use super::*;

impl<S: StateStorePort, E: AgentEnginePort> RunCycleUseCase<S, E> {
    /// Whether the board has any recent team activity to hold a standup over —
    /// the gate that stops empty, token-wasting standups on a quiet board.
    pub(super) async fn has_recent_activity(&self) -> bool {
        self.store
            .load()
            .await
            .is_ok_and(|s| !s.activity.is_empty())
    }

    /// Pick the most pressing thing worth a team discussion this cycle, or `None`
    /// when there's nothing to talk about (so the team isn't noisy for no reason).
    /// Returns `(category, text)` — the category keys a once-per-day claim so the
    /// SAME kind of discussion isn't re-posted every cycle (the "47 open bugs"
    /// spam), while a genuinely different topic can still fire the same day.
    pub(super) fn scrum_topic(
        state: &crate::state::ProjectState,
        report: &CycleReport,
        cycle: u64,
        lang: crate::config::Language,
    ) -> Option<(&'static str, String)> {
        use coxagent_domain::{Status, TicketType};
        let vi = lang.is_vi();
        // A failed deploy is the loudest signal — discuss root cause + prevention.
        if report.errors.iter().any(|e| e.contains("DEPLOY")) || !report.bugs_filed.is_empty() {
            return Some((
                "deploy_fail",
                if vi {
                    "Lần deploy hoặc chạy test gần nhất phát sinh lỗi. Nguyên nhân gốc có thể là gì, \
                     và ta nên thay đổi gì để nó không tái diễn?"
                } else {
                    "The last deploy or test run surfaced failures. What's the likely root cause, \
                     and what should we change to stop it recurring?"
                }
                .to_owned(),
            ));
        }
        let open_bugs = state
            .tickets
            .iter()
            .filter(|t| t.ticket_type() == TicketType::Bug && t.status() == Status::Open)
            .count();
        if open_bugs >= 3 {
            return Some((
                "bug_backlog",
                if vi {
                    format!(
                    "Đang có {open_bugs} bug mở. Nên tạm dừng tính năng mới để dọn hết bug trước, \
                     hay tiếp tục ship? Quyết định đi, và nếu cần thì tạo ticket theo dõi."
                )
                } else {
                    format!(
                    "We have {open_bugs} open bugs. Should we pause new features and burn down the \
                     bug backlog first, or keep shipping? Decide and, if useful, create a tracking ticket."
                )
                },
            ));
        }
        // A stalled in-progress ticket is worth flagging as a possible blocker.
        if let Some(t) = state
            .tickets
            .iter()
            .find(|t| t.status() == Status::InProgress)
        {
            if cycle % 4 == 0 {
                return Some((
                    "stalled",
                    if vi {
                        format!(
                            "{} đã ở trạng thái đang làm khá lâu. Có bị block hay quá lớn không? \
                         Nên tách nhỏ hay gỡ block cho nó?",
                            t.id()
                        )
                    } else {
                        format!(
                            "{} has been in progress for a while. Is it blocked or too big? \
                         Should we split it or unblock it?",
                            t.id()
                        )
                    },
                ));
            }
        }
        // Otherwise a light periodic check-in keeps the sprint honest.
        if cycle % 6 == 0 {
            return Some((
                "checkin",
                if vi {
                    "Điểm tin sprint: có đang đúng hướng với mục tiêu sprint không? Có rủi ro, phình \
                     phạm vi, hay blocker nào cần nêu? Chốt một bước tiếp theo cụ thể."
                } else {
                    "Sprint check-in: are we on track for the sprint goal? Any risks, scope creep, \
                     or blockers to raise? Decide on one concrete next step."
                }
                .to_owned(),
            ));
        }
        None
    }

    /// Clarification loop: if the next ready feature has no acceptance criteria,
    /// DEV-FEATURE "raises it" on the ticket thread and the BA jumps in to pin
    /// down the definition of done — so nobody builds against a fuzzy spec.
    /// Best-effort, at most one clarification per cycle.
    pub(super) async fn clarify_next_feature(&self) {
        use coxagent_domain::ticket::{Status, TicketType};
        let Ok(state) = self.store.load().await else {
            return;
        };
        let Some((id, title)) = state
            .tickets
            .iter()
            .find(|t| {
                t.ticket_type() == TicketType::Feature
                    && t.status() == Status::Ready
                    && t.acceptance_criteria().is_empty()
            })
            .map(|t| (t.id().clone(), t.title().to_owned()))
        else {
            return;
        };

        // DEV flags it — in a human tone — on the ticket thread.
        if let Ok(mut s) = self.store.load().await {
            s.post_comment(
                "DEV-FEATURE",
                &format!(
                    "Hold on — {id} has no acceptance criteria. I'm not going to guess what \
                     \"done\" means and risk building the wrong thing. BA, can you pin it down?"
                ),
                Some(id.to_string()),
            );
            let _ = self.store.save(&s).await;
        }

        // BA answers by generating concrete criteria.
        let request = AgentRequest {
            role: coxagent_domain::Role::Ba,
            system_prompt: crate::prompts::system_prompt(crate::prompts::BA),
            task_prompt: format!(
                "A developer flagged that ticket {id} (\"{title}\") has no acceptance criteria \
                 and won't start without them. Write 2-5 concrete, testable acceptance criteria \
                 (user-visible behaviour, not implementation). Respond with ONLY a JSON array of \
                 strings."
            ),
            work_dir: self.work_dir.clone(),
            timeout: std::time::Duration::from_secs(300),
            escalation_level: 0,
            label: Some(id.to_string()),
        };
        let Ok(outcome) = self.engine.run(request).await else {
            return;
        };
        if !outcome.succeeded() {
            return;
        }
        let Ok(criteria) = crate::parsing::parse_string_list(&outcome.stdout) else {
            return;
        };
        let criteria: Vec<String> = criteria.into_iter().take(5).collect();
        if criteria.is_empty() {
            return;
        }
        if let Ok(mut s) = self.store.load().await {
            if let Some(t) = s.ticket_mut(&id) {
                t.set_acceptance_criteria(criteria.clone());
            }
            s.post_comment(
                "BA",
                &format!(
                    "Good catch — my bad for leaving {id} fuzzy. Definition of done: {}. \
                     Updated the ticket, you're clear to build.",
                    criteria.join("; ")
                ),
                Some(id.to_string()),
            );
            s.log_activity("BA", "clarified acceptance criteria", Some(id.to_string()));
            let _ = self.store.save(&s).await;
        }
    }

    /// Append a human-readable activity trail plus drain the spend meter into
    /// state. Returns whether accumulated spend has crossed the budget cap.
    /// Best-effort: a failure here never fails a cycle.
    /// Fold the spend meter's since-last-cycle deltas into persistent state and
    /// reset it, returning this cycle's cost. Kept separate so `record_activity`
    /// stays a readable list of what happened, not a ledger.
    pub(crate) fn drain_meter(
        &self,
        state: &mut crate::state::ProjectState,
    ) -> (f64, u64, std::collections::BTreeMap<String, f64>) {
        let mut cycle_cost = 0.0;
        let mut cycle_runs = 0u64;
        let mut cycle_by_role = std::collections::BTreeMap::new();
        if let Some(meter) = &self.meter {
            if let Ok(mut m) = meter.lock() {
                // CXA-F448 billing bug 2 (double-drain): snapshot every delta
                // into locals FIRST, then reset the accumulator BEFORE folding
                // anything into persistent state. The previous order folded
                // straight into `state.spend` and only reset `*m` at the end,
                // so a leader crash or poisoned lock between fold and save left
                // the meter intact and the next cycle re-folded the SAME
                // deltas — inflating lifetime/daily totals until budget pause
                // tripped falsely. Resetting up front makes the drain
                // idempotent per cycle ("since last successful snapshot", the
                // semantics documented on `Spend::step_provenance`): a partial
                // failure now under-counts (self-healing direction) but can
                // never double-count.
                cycle_cost = m.total_cost_usd;
                cycle_runs = m.runs;
                let total_cost = m.total_cost_usd;
                let input_tokens = m.input_tokens;
                let output_tokens = m.output_tokens;
                let runs = m.runs;
                let by_role = std::mem::take(&mut m.by_role);
                let runs_by_role = std::mem::take(&mut m.runs_by_role);
                let metered_cost_by_role = std::mem::take(&mut m.metered_cost_by_role);
                let prompt_chars_by_role = std::mem::take(&mut m.prompt_chars_by_role);
                let engine_by_role = std::mem::take(&mut m.engine_by_role);
                let step_provenance = std::mem::take(&mut m.step_provenance);
                *m = Spend::default();

                state.spend.total_cost_usd += total_cost;
                state.spend.input_tokens += input_tokens;
                state.spend.output_tokens += output_tokens;
                state.spend.runs += runs;
                for (role, cost) in by_role {
                    cycle_by_role.insert(role.clone(), cost);
                    *state.spend.by_role.entry(role).or_default() += cost;
                }
                for (role, n) in runs_by_role {
                    *state.spend.runs_by_role.entry(role).or_default() += n;
                }
                for (role, cost) in metered_cost_by_role {
                    *state.spend.metered_cost_by_role.entry(role).or_default() += cost;
                }
                for (role, chars) in prompt_chars_by_role {
                    *state.spend.prompt_chars_by_role.entry(role).or_default() += chars;
                }
                // Live engine per role (last-wins), plus the operator that ran it
                // — so each agent card can name its real engine and its user.
                for (role, eng) in engine_by_role {
                    if !self.worker.is_empty() {
                        state
                            .spend
                            .operator_by_role
                            .insert(role.clone(), self.worker.clone());
                    }
                    state.spend.engine_by_role.insert(role, eng);
                }
                // Per-step engine/model provenance (CXA-F257): one bounded
                // record per captured run, appended to its ticket's log.
                // Unlabeled runs (ceremonies, session resumes) carry no ticket
                // and are dropped — provenance is per-ticket work.
                for ms in step_provenance {
                    if let Some(ticket) = ms.ticket {
                        state.record_step_provenance(&ticket, ms.step);
                    }
                }
                // Attribute this cycle's spend to the operator that ran it, so
                // each user's token usage is measurable in a shared project.
                //
                // WHY (CXA-F448 billing bug 3 — per-operator pollution): the
                // fold used to run unconditionally whenever `worker` was set,
                // even for a ceremony cycle with ZERO cost and ZERO runs,
                // materialising an empty (0.0) row in `by_operator` per worker
                // and skewing per-operator averages downstream
                // (`integrity.rs` only flags NEGATIVE operator cost
                // post-hoc). Skip the fold when nothing was metered; the
                // integrity invariant stays authoritative.
                if !self.worker.is_empty() && (total_cost != 0.0 || runs != 0) {
                    let op = state
                        .spend
                        .by_operator
                        .entry(self.worker.clone())
                        .or_default();
                    op.cost_usd += total_cost;
                    op.input_tokens += input_tokens;
                    op.output_tokens += output_tokens;
                    op.runs += runs;
                }
            }
        }
        (cycle_cost, cycle_runs, cycle_by_role)
    }

    /// Deterministic per-cycle scorecard — zero tokens, graded from what the
    /// cycle actually recorded. "Was the cycle worth its cost?" as chartable
    /// data instead of a feeling. Bounded history, newest last.
    fn record_cycle_score(
        state: &mut crate::state::ProjectState,
        report: &CycleReport,
        cost_usd: f64,
        runs: u64,
        phase_secs: std::collections::BTreeMap<String, u64>,
        phase_cost: std::collections::BTreeMap<String, f64>,
    ) {
        use crate::state::CycleScore;
        let shipped =
            u64::from(report.feature_done.is_some()) + u64::from(report.bug_fixed.is_some());
        let useful = shipped
            + report.ba_created.len() as u64
            + u64::from(report.sa_readied.is_some())
            + u64::from(report.pd_designed.is_some())
            + u64::from(report.documented.is_some())
            + report.bugs_filed.len() as u64;
        let errors = report
            .errors
            .iter()
            .filter(|e| !e.contains("paused by self-tuning") && !e.contains("skipped"))
            .count() as u64;
        // Feed per-role health from the error strings ("ROLE: message").
        for e in report
            .errors
            .iter()
            .filter(|e| !e.contains("paused by self-tuning") && !e.contains("skipped"))
        {
            let Some((role, msg)) = e.split_once(':') else {
                continue;
            };
            let role = role.trim().to_owned();
            if role.contains(' ') {
                continue; // not a role prefix
            }
            let h = state.role_health.entry(role).or_default();
            h.errors += 1;
            let m = msg.trim();
            if m.to_ascii_lowercase().contains("timed out")
                || m.to_ascii_lowercase().contains("timeout")
            {
                h.timeouts += 1;
            }
            h.last_error = m.chars().take(160).collect();
            h.last_error_at = crate::state::now_rfc3339();
        }
        let incidents = state.engine_incidents.len() as u64;
        let grade = CycleScore::grade_of(shipped, runs, useful, incidents, errors);
        // The cycle counter is per-RUNNER (local, starts at 1 in the app loop).
        // When the leader lease hands over — another runner takes the wheel, or
        // the same runner restarts mid-run — its counter resets, so 'cycle 1'
        // gets scored again and again. Each of those is a DIFFERENT runner's
        // fresh-work cycle, but collapsing them all under the same number floods
        // the bounded history with duplicate-number noise and evicts the real
        // scores. Keep the number spending-monotonic: only accept a cycle that
        // advances past the largest already scored. The runner's local counter
        // is still used everywhere else (scrum/sprint/debt cadence); only the
        // scored *history key* is deduped so the chart reflects project cycles,
        // not leader churn.
        let scored_max = state.cycle_scores.iter().map(|c| c.cycle).max();
        if !should_record_cycle(scored_max, report.cycle) {
            return;
        }
        // CXA-F232 delivery gate: only healthy-delivery cycles (grade 'A' or
        // 'B') are finalized into the authoritative history. An idle-but-clean
        // 'C' or a churn/incident 'D' used to be appended exactly like a
        // shipping cycle — permanent delivery-history rows for idle churn,
        // inflating C while shipped stayed 0. A refused cycle records WHY on
        // the activity trail and stops here; a later cycle that scores 'A'/'B'
        // passes and is finalized as today (blocking is per-cycle grade, at
        // decision time). Role-health accounting above and the metering in
        // `record_activity` are untouched — the gate refuses only the append.
        if !crate::metrics::can_finalize_cycle(shipped, runs, useful, incidents, errors) {
            state.log_activity(
                "GATE",
                &format!(
                    "cycle {} scored {grade} — blocked from delivery history (shipped \
                     {shipped}, useful {useful}/{runs} runs, errors {errors}, incidents \
                     {incidents})",
                    report.cycle
                ),
                None,
            );
            return;
        }
        // Governance-attention delta (CXA-F230): the human gate decisions that
        // landed since the previous scorecard — so each scorecard carries the
        // operator attention its cycle consumed, chartable like the spend.
        // Only computed once the cycle is accepted, so a rejected re-score
        // (leader handover) burns no work.
        let last_scored_at = state
            .cycle_scores
            .iter()
            .filter(|c| c.cycle < report.cycle)
            .map(|c| c.at.clone())
            .max()
            .unwrap_or_default();
        let (attention_by_area, attention_by_kind) = state.attention_delta_since(&last_scored_at);
        state.cycle_scores.push(CycleScore {
            cycle: report.cycle,
            at: crate::state::now_rfc3339(),
            runs,
            useful,
            cost_usd,
            shipped,
            incidents,
            errors,
            grade,
            phase_secs,
            phase_cost,
            attention_by_area,
            attention_by_kind,
        });
        let overflow = state.cycle_scores.len().saturating_sub(100);
        if overflow > 0 {
            state.cycle_scores.drain(0..overflow);
        }
    }

    pub(super) async fn record_activity(&self, report: &CycleReport, leader: bool) -> bool {
        let Ok(mut state) = self.store.load().await else {
            return false;
        };
        for id in &report.ba_created {
            state.log_activity("BA", "proposed feature", Some(id.to_string()));
        }
        if let Some(id) = &report.sa_readied {
            state.log_activity("SA", "designed (technical)", Some(id.to_string()));
        }
        if report.design_system_created {
            state.log_activity("PD", "established design system", None);
        }
        if let Some(id) = &report.pd_designed {
            state.log_activity("PD", "designed UX & readied", Some(id.to_string()));
        }
        if let Some(id) = &report.bug_fixed {
            state.log_activity("DEV-BUG", "fixed bug", Some(id.to_string()));
        }
        if let Some(id) = &report.feature_done {
            state.log_activity("DEV-FEATURE", "implemented feature", Some(id.to_string()));
        }
        if let Some(id) = &report.documented {
            state.log_activity("DOCS", "documented", Some(id.to_string()));
        }
        for id in &report.bugs_filed {
            state.log_activity("TEST", "filed bug", Some(id.to_string()));
        }

        // Drain the spend meter (deltas since last cycle) into persistent state.
        let (cycle_cost, cycle_runs, cycle_by_role) = self.drain_meter(&mut state);
        // LEADER-ONLY: every runner passes through here, and the workers cycle
        // every few seconds — letting them all score flooded the history with
        // duplicate/no-op rows within minutes of the feature shipping.
        if leader {
            Self::record_cycle_score(
                &mut state,
                report,
                cycle_cost,
                cycle_runs,
                self.take_phase_secs(),
                cycle_by_role,
            );
        }
        let spent_today = state.add_daily_spend(cycle_cost);

        // Effective caps: the live cell (adjustable without restart) when present,
        // otherwise the caps from the loaded config.
        let (lifetime_cap, daily_cap) = self.budget.as_ref().map_or_else(
            || {
                (
                    self.config.workflow.budget_usd,
                    self.config.policy.daily_budget_usd,
                )
            },
            |b| {
                b.lock().map_or(
                    (
                        self.config.workflow.budget_usd,
                        self.config.policy.daily_budget_usd,
                    ),
                    |caps| (caps.lifetime_usd, caps.daily_usd),
                )
            },
        );
        // Pause on either the lifetime cap or the per-day cap.
        let over_lifetime =
            lifetime_cap.is_some_and(|cap| cap > 0.0 && state.spend.total_cost_usd >= cap);
        let over_daily = daily_cap.is_some_and(|cap| cap > 0.0 && spent_today >= cap);
        if over_daily {
            state.log_activity("POLICY", "daily budget cap reached", None);
        }

        let warn_pct = self.config.policy.budget_warn_pct;
        let (new_lifetime_warning, new_daily_warning) = apply_budget_warnings(
            &mut state,
            warn_pct,
            lifetime_cap,
            daily_cap,
            spent_today,
            over_lifetime,
            over_daily,
        );

        let _ = self.store.save(&state).await;
        self.notify_budget_warnings(new_lifetime_warning, new_daily_warning, warn_pct)
            .await;

        over_lifetime || over_daily
    }
}

/// Pure gate deciding whether a freshly-scored cycle advances the bounded
/// history. The scored *key* (`report.cycle`) must be strictly greater than
/// every cycle already in the buffer; a duplicate or stale number (a leader
/// handover / runner restart renumbering from 1) is dropped so it can't evict
/// a real score. Split out of `record_cycle_score` so the dedupe policy is
/// testable without a store/engine.
fn should_record_cycle(scored_max: Option<u64>, new_cycle: u64) -> bool {
    // MSRV 1.80 predates Option::is_none_or.
    scored_max.map_or(true, |m| new_cycle > m)
}

#[cfg(test)]
mod tests {
    use super::should_record_cycle;
    use crate::ports::outbound::{AgentEnginePort, AgentOutcome, AgentRequest, StateStorePort};
    use crate::state::{CycleScore, EngineIncident, ProjectState, Spend};
    use crate::use_cases::cycle::{CycleReport, RunCycleUseCase};
    use crate::Config;
    use crate::PortError;
    use coxagent_domain::TicketId;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    #[test]
    fn accepts_first_cycle_when_buffer_empty() {
        assert!(should_record_cycle(None, 1));
    }

    #[test]
    fn accepts_monotonic_advancing_cycles() {
        assert!(should_record_cycle(Some(1), 2));
        assert!(should_record_cycle(Some(41), 42));
    }

    #[test]
    fn rejects_duplicate_and_stale_cycles() {
        // Duplicate of the current max — a leader handover renames a fresh
        // run's work back to the same number.
        assert!(!should_record_cycle(Some(3), 3));
        // Stale re-run of an early number after a restart.
        assert!(!should_record_cycle(Some(42), 1));
        assert!(!should_record_cycle(Some(42), 41));
    }

    // --- CXA-F232 delivery gate -------------------------------------------------

    /// Port doubles existing only to name the use-case's type parameters:
    /// `record_cycle_score` mutates the passed state directly and never
    /// touches either port (same minimal-MemStore pattern as sibling mods).
    struct UnusedStore;

    #[async_trait::async_trait]
    impl StateStorePort for UnusedStore {
        async fn load(&self) -> Result<ProjectState, PortError> {
            Ok(ProjectState::default())
        }
        async fn save(&self, _state: &ProjectState) -> Result<(), PortError> {
            Ok(())
        }
    }

    struct UnusedEngine;

    #[async_trait::async_trait]
    impl AgentEnginePort for UnusedEngine {
        fn id(&self) -> &'static str {
            "unused"
        }
        async fn run(&self, _request: AgentRequest) -> Result<AgentOutcome, PortError> {
            Err(PortError::Backend(
                "record_cycle_score never runs agents".into(),
            ))
        }
    }

    /// Drive the REAL scoring path (the same one `record_activity` calls) with
    /// an explicit runs count, so each test tuple is expressed as the cycle
    /// would actually have been recorded.
    fn score_with(state: &mut ProjectState, cycle: u64, runs: u64, mut report: CycleReport) {
        report.cycle = cycle;
        RunCycleUseCase::<UnusedStore, UnusedEngine>::record_cycle_score(
            state,
            &report,
            0.0,
            runs,
            BTreeMap::new(),
            BTreeMap::new(),
        );
    }

    fn shipped_report() -> CycleReport {
        CycleReport {
            feature_done: Some(TicketId::new("F001").expect("id")),
            ..CycleReport::default()
        }
    }

    #[test]
    fn idle_but_clean_cycle_is_refused_with_the_reason_recorded() {
        // Nothing done, three runs, no errors or incidents → grade 'C'.
        let mut state = ProjectState::default();
        score_with(&mut state, 7, 3, CycleReport::default());
        assert!(
            state.cycle_scores.is_empty(),
            "an idle-but-clean cycle must not be finalized into delivery history"
        );
        let rejection = state
            .activity
            .iter()
            .find(|a| a.agent == "GATE")
            .expect("the rejection must be recorded on the cycle");
        assert!(
            rejection.action.contains("cycle 7") && rejection.action.contains("scored C"),
            "the rejection names the cycle and the refusing grade: {}",
            rejection.action
        );
    }

    #[test]
    fn shipped_and_useful_majority_cycles_still_finalize() {
        let mut state = ProjectState::default();
        score_with(&mut state, 7, 4, shipped_report());
        assert_eq!(
            state.cycle_scores.len(),
            1,
            "'A' finalizes exactly as before"
        );
        assert_eq!(state.cycle_scores[0].grade, "A");
        assert_eq!(state.cycle_scores[0].cycle, 7);
        assert!(!state.activity.iter().any(|a| a.agent == "GATE"));

        // 'B' at the exact majority boundary: 2 useful of 4 runs, zero errors.
        let useful = CycleReport {
            bugs_filed: vec![
                TicketId::new("B001").expect("id"),
                TicketId::new("B002").expect("id"),
            ],
            ..CycleReport::default()
        };
        score_with(&mut state, 8, 4, useful);
        assert_eq!(state.cycle_scores.len(), 2);
        assert_eq!(state.cycle_scores[1].grade, "B");
        assert!(!state.activity.iter().any(|a| a.agent == "GATE"));
    }

    #[test]
    fn churn_and_incident_cycles_are_blocked_too() {
        let mut state = ProjectState::default();
        // 'D' by churn: four-plus runs, nothing useful came of them.
        score_with(&mut state, 9, 4, CycleReport::default());
        assert!(state.cycle_scores.is_empty());
        assert!(
            state
                .activity
                .iter()
                .any(|a| a.agent == "GATE" && a.action.contains("scored D")),
            "churn refusal recorded with its grade"
        );

        // 'D' by incident: even shipped work is not finalized while an engine
        // incident is open at scoring time.
        let mut state = ProjectState::default();
        state.engine_incidents.push(EngineIncident {
            engine: "stub".into(),
            reason: "engine down".into(),
            role: "DEV-BUG".into(),
            since: "2026-08-30T00:00:00Z".to_owned(),
            hits: 1,
        });
        score_with(&mut state, 10, 4, shipped_report());
        assert!(state.cycle_scores.is_empty());
    }

    #[test]
    fn a_blocked_cycle_does_not_poison_the_next_healthy_one() {
        // Blocking is per-cycle grade at decision time: once completed work
        // lifts a later cycle's score above 'C', that score passes and is
        // finalized — the refused cycle never blocks the history.
        let mut state = ProjectState::default();
        score_with(&mut state, 7, 3, CycleReport::default());
        assert!(state.cycle_scores.is_empty());
        score_with(&mut state, 8, 4, shipped_report());
        assert_eq!(state.cycle_scores.len(), 1);
        assert_eq!(state.cycle_scores[0].cycle, 8);
        assert_eq!(state.cycle_scores[0].grade, "A");
    }

    #[test]
    fn a_duplicate_re_score_is_still_dropped_before_the_gate() {
        // Dedupe stays separate from the gate and runs first: a leader-handover
        // re-score of an already-scored number is dropped by the monotonic
        // check exactly as before — no new row and no duplicate rejection
        // record, whatever the grade.
        let mut state = ProjectState::default();
        state.cycle_scores.push(CycleScore {
            cycle: 4,
            ..CycleScore::default()
        });
        score_with(&mut state, 4, 3, CycleReport::default());
        assert_eq!(state.cycle_scores.len(), 1);
        assert!(!state.activity.iter().any(|a| a.agent == "GATE"));
    }

    #[test]
    fn the_gate_changes_only_the_history_append_not_the_accounting() {
        // The same error-bearing cycle on both sides of the gate: role-health
        // accounting and the spend ledger are identical whether the row is
        // written or refused — only the delivery-history append differs.
        let erroring = || CycleReport {
            errors: vec!["TEST: assertion window closed".to_owned()],
            ..CycleReport::default()
        };

        let mut blocked = ProjectState::default();
        score_with(&mut blocked, 7, 3, erroring()); // useful 0 of 3 runs, 1 error → 'C'
        assert!(blocked.cycle_scores.is_empty());
        assert_eq!(blocked.role_health["TEST"].errors, 1);
        assert_eq!(blocked.spend, Spend::default());

        let mut accepted = ProjectState::default();
        let accepted_report = CycleReport {
            errors: vec!["TEST: assertion window closed".to_owned()],
            ..shipped_report()
        };
        score_with(&mut accepted, 7, 3, accepted_report); // shipped → 'A'
        assert_eq!(accepted.cycle_scores.len(), 1);
        assert_eq!(accepted.role_health["TEST"].errors, 1);
        assert_eq!(accepted.spend, Spend::default());
    }

    // CXA-F448 billing bug 2 regression (double-drain on crash): snapshot
    // then reset now happens BEFORE the fold into persistent state, so a
    // leader crash or poisoned lock between drain and save can never re-fold
    // the same deltas and inflate lifetime totals. Red before the fix: the
    // old order folded from `*m` and only cleared it last.
    #[test]
    fn f448_drain_meter_folds_each_delta_exactly_once_across_repeated_calls() {
        let meter = Spend {
            total_cost_usd: 0.75,
            input_tokens: 100,
            output_tokens: 200,
            runs: 3,
            by_role: BTreeMap::from([("dev".to_owned(), 0.75)]),
            ..Spend::default()
        };
        let meter = Arc::new(std::sync::Mutex::new(meter));

        let mut uc = RunCycleUseCase::new(
            Arc::new(crate::use_cases::cycle::cycle_tests::MemStore::default()),
            Arc::new(crate::use_cases::cycle::cycle_tests::RoleAwareEngine),
            Config::default(),
            std::env::temp_dir().join(format!("f448drain-{}", std::process::id())),
            "goal".to_owned(),
        )
        .with_meter(Arc::clone(&meter));
        uc.set_worker("alice@host");

        let mut state = ProjectState::default();

        // First drain: everything folds once.
        let (cost, runs, by_role) = uc.drain_meter(&mut state);
        assert!((cost - 0.75).abs() < f64::EPSILON);
        assert_eq!(runs, 3);
        assert!((by_role["dev"] - 0.75).abs() < f64::EPSILON);
        assert!((state.spend.total_cost_usd - 0.75).abs() < f64::EPSILON);
        assert_eq!(state.spend.runs, 3);

        // The accumulator is fully reset — nothing is left to re-fold.
        {
            let m = meter.lock().expect("lock");
            assert_eq!(*m, Spend::default(), "meter must be empty after a drain");
        }

        // Simulated recovery path (crash between drain and save → next cycle
        // drains again): totals must NOT inflate.
        let second = uc.drain_meter(&mut state);
        assert_eq!(second, (0.0, 0, BTreeMap::default()));
        assert!((state.spend.total_cost_usd - 0.75).abs() < f64::EPSILON);
        assert_eq!(state.spend.runs, 3);
        assert!(
            (uc.drain_meter(&mut state).0 - 0.0).abs() < f64::EPSILON,
            "third drain stays zero"
        );
    }
}
