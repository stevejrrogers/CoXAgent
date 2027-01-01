//! Use cases — application services orchestrating domain + ports.

pub mod add_ticket;
pub mod analyze_attachment;
pub mod approval_memory;
pub mod approval_policy;
pub mod approval_risk;
pub mod backup;
pub mod ceremony;
pub mod claims;
pub mod conformance_check;
pub mod coverage;
pub mod cycle;
pub mod daily_recovery;
pub mod duplicate_radar;
pub mod freeze_fold_inventory;
pub mod generate_docs;
pub mod global_search;
pub mod json_repair;
pub mod list_panels;
pub mod manual_rollback;
pub mod merge_gate;
pub mod merge_policy;
pub mod merge_sweep;
pub mod overview_contracts;
pub(crate) mod qa_scope;
pub mod question_batching;
pub mod readiness_preflight;
pub mod recover;
pub mod refine_ticket;
pub mod reset_sprint_commitment;
pub mod release_assembly;
pub mod repro_url;
pub mod restore;
pub mod run_ba;
pub mod run_chat_reply;
pub mod run_design_system;
pub mod run_dev;
pub mod run_discussion;
pub mod run_docs;
pub mod run_grooming;
pub mod run_milestones;
pub mod run_payment_charge;
pub mod run_pd;
pub mod run_planning;
pub mod run_releases;
pub mod run_reviews;
pub mod run_sa;
pub mod run_standup;
pub mod run_test;
pub mod runner;
pub mod scan_deps;

pub use add_ticket::{AddTicketInput, AddTicketUseCase};
pub use analyze_attachment::{AnalyzeAttachmentUseCase, ReadableAttachment};
pub use approval_memory::{announce, rule_for, ApprovalSample, Rule};
pub use approval_policy::{
    gate_allows, policy_overview, ExpiredApproval, GateDecision, PolicyOverview, ShapePolicy,
    ShapeSamples, UndoableApproval,
};
pub use backup::{
    is_excluded, path_stamp, rel_from, secret_statement, BackupOutcome, BackupRequest,
    BackupWorkspaceUseCase,
};
pub use claims::{may_touch_claim, ClaimError, ClaimsUseCase, HandbackOutcome, TakeoverOutcome};
pub mod upload;

pub use conformance_check::RunConformanceUseCase;
pub use coverage::{match_score, matches_criterion, record_verdicts};
pub use cycle::{CycleReport, RunCycleUseCase};
pub use duplicate_radar::{
    find_cross_project_duplicates, pair_key, DuplicatePair, RadarTicket, TicketSnapshot,
};
pub use freeze_fold_inventory::{freeze_inventory, FrozenInventory, OVERVIEW_ROUTE};
pub mod fold_drift_gate;
pub use daily_recovery::{
    daily_recovery_plan, recovery_eligibility, RecoveryBlock, RecoveryPlan, RecoverySnapshot,
    RecoveryVerdict, DAILY_RECOVERY_FLOOR, SWEEP_ACTOR,
};
pub use fold_drift_gate::{run_fold_drift_gate, FoldDriftVerdict, REFREEZE_COMMAND};
pub use generate_docs::GenerateDocsUseCase;
pub use global_search::{
    global_search, global_search_many, GroupedSearch, SearchGroup, SearchHit, SearchKind,
    MAX_PER_KIND, MAX_QUERY_LEN, MAX_TOTAL, MIN_QUERY_LEN,
};
pub use json_repair::repair_json;
pub use list_panels::{list_panels, PanelSlotFilter};
pub use manual_rollback::{known_good_target, ManualRollbackInput, RollbackOutcome};
pub use merge_gate::{clamp_lease_ttl, decide as merge_lock_decision, MergeDecision};
pub use merge_policy::{
    competing_pr, escalation_route, needs_human_eyes, route_from_failures, EscalationRoute,
    MAX_TICKET_RESCUES,
};
pub use merge_sweep::{merge_sweep, SweepOutcome};
pub use overview_contracts::{
    all_overview_contracts, overview_contracts, OverviewContractRow, OverviewContracts,
};
pub use question_batching::{flush_batches, select_deferred, should_defer};
pub use readiness_preflight::{
    run_preflight, PreflightItem, PreflightProbe, PreflightReport, PreflightSnapshot,
};
pub use recover::RecoverUseCase;
pub use refine_ticket::{FeasLane, Feasibility, RefineTicketUseCase, RefinedTicket, TeamNote};
pub use release_assembly::{
    assemble, cut_manifest, extract_ticket_refs, filter_verified_subjects, is_verified_complete,
    rc_members, verified_complete_ids, BlockedCandidate, CutManifest, RcAssembly, RcBundle,
    SubjectManifest,
};
pub use repro_url::{
    resolve_repro_url, ReproSource, ReproUrl, ReproUrlSnapshot, ResolveReproUrlUseCase,
};
pub use reset_sprint_commitment::{
    apply_plan, plan_reset, undo_reset, ApplyPlan, CommitmentHistoryEntry, CommitmentRecord,
    CommitmentState, CommitmentStorePort, ResetError, UndoEntry, WorkLogPort,
};
pub use restore::{RestoreOutcome, RestoreRequest, RestoreWorkspaceUseCase};
pub use run_ba::RunBaUseCase;
pub use run_chat_reply::{ImportProjectFn, NewProjectFn, RunChatReplyUseCase};
pub use run_design_system::RunDesignSystemUseCase;
pub use run_dev::{DevMode, RunDevUseCase};
pub use run_discussion::{DiscussionOutcome, RunDiscussionUseCase};
pub use run_docs::RunDocsUseCase;
pub use run_grooming::RunGroomingUseCase;
pub use run_milestones::RunMilestonesUseCase;
pub use run_payment_charge::{run_payment_charge, ChargeOutcome};
pub use run_pd::RunPdUseCase;
pub use run_planning::RunPlanningUseCase;
pub use run_releases::RunReleasesUseCase;
pub use run_reviews::{RunArchitectureAuditUseCase, RunDocsAuditUseCase};
pub use run_sa::RunSaUseCase;
pub use run_standup::RunStandupUseCase;
pub use run_test::RunTestUseCase;
pub use runner::{cycle_may_run, run_forever, RunnerHandle, RunnerSnapshot};
pub use scan_deps::{FindingReport, ScanDependenciesUseCase, ScanDepsInput, ScanDepsOutcome};
pub use upload::{
    upload_error_code, AbortUploadUseCase, PutUploadCommand, PutUploadOutcome, PutUploadReceipt,
    PutUploadUseCase, ResumeUploadUseCase, UploadProgress, UPLOAD_SESSION_TTL_SECS,
};
pub mod upload_retry;
pub mod upload_retry_operation;
pub use upload_retry::{
    RetryAttribution, RetryUploadUseCase, UploadRetryFailure, UploadRetryInput, UploadRetryOutcome,
};
pub use upload_retry_operation::{
    attempt_once, classify_upload_error, classify_upload_error_class, execute_with_retry,
};

#[cfg(test)]
mod mod_guard_tests;
#[cfg(test)]
mod release_assembly_tests;
#[cfg(test)]
mod run_releases_tdd_tests;
#[cfg(test)]
mod run_releases_tests;
#[cfg(test)]
mod run_test_tdd_tests;
