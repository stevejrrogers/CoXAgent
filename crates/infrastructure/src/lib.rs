//! CoXAgent infrastructure layer — outbound adapters implementing application
//! ports (state stores, engines, deploy, git, event bus). M0 ships the JSON
//! state store.

#![allow(clippy::expect_used, clippy::unwrap_used)]
// In-process adapters: a poisoned lock is unrecoverable for this process, so
// expect() is the honest failure mode in non-test code too.

pub mod app_shot;
pub mod archive_memory;
pub mod archive_mongo;
pub mod audit_chain;
pub mod audit_sink;
pub mod audit_stream;
pub mod auth;
pub mod backup_archive;
pub mod cleanup;
pub mod db_dump;
pub mod deploy;
pub mod deps_discovery;
pub mod docs_store;
pub mod email_stub;
pub mod engine;
pub mod forge;
pub mod git;
pub mod keychain;
pub mod kv_doc;
pub mod kv_merge_lock;
pub mod notifier;
pub mod oidc_auth;
pub mod outbox;
pub mod payments;
mod pg;
pub mod pr_report;
pub mod probe;
pub mod proc;
pub mod screenshot;
pub mod sql_auth;
pub mod state;
pub mod storage;
pub mod totp;
pub mod workspace_files;

pub use archive_memory::MemoryArchiveStore;
pub use archive_mongo::MongoTicketArchive;
pub use audit_sink::{MemoryAuditSink, SqlAuditSink};
pub use audit_stream::StreamingAuditSink;
pub use auth::FileAuthService;
pub use backup_archive::JsonHubArchive;
pub use cleanup::OsProcessJanitor;
pub use deploy::DockerComposeDeploy;
pub use deps_discovery::FsLockfileDiscovery;
pub use docs_store::MongoDocStore;
pub use email_stub::{CapturedEmail, FailureScript, StubMailer};
pub use engine::{
    discover, discover_opencode_models, discover_tooling, extend_path, AnyEngine, ClaudeEngine,
    DetectedEngine, DetectedTool, MockEngine, OpencodeEngine, Tooling,
};
pub use forge::{github_forge, probe_git_access, GhApiForge, GhForge, GlForge};
pub use git::SystemGit;
pub use kv_doc::PgKvDoc;
pub use kv_merge_lock::{merge_lock_key, KvMergeLock};
pub use notifier::{spawn_outbox_flusher, WebhookNotifier};
pub use outbox::{spool_in_dir, FileOutboxStore};
pub use payments::{ChargeScenario, MockGatewayAdapter};
pub use pr_report::HttpPrReporter;
pub mod retry_sleeper;
pub use retry_sleeper::TokioSleeper;

pub use sql_auth::SqlAuthService;
pub use state::{AnyStateStore, JsonStateStore, RestConfig, RestStateStore, SqlStateStore};
pub use storage::{LocalStorage, S3Storage};
pub use workspace_files::FsWorkspaceFiles;
