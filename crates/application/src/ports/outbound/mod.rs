//! Outbound ports — interfaces the application needs the outside world to fulfil.

pub mod archive;
pub mod audit;
pub mod backup;
pub mod daily_recovery;
pub mod deploy;
pub mod deps;
pub mod doc_store;
pub mod email;
pub mod engine;
pub mod fold_freeze_source;
pub mod forge;
pub mod git;
pub mod janitor;
pub mod kv_doc;
pub mod merge_lock;
pub mod notify;
pub mod outbox;
pub mod overview_inventory;
pub mod payment_gateway;
pub mod pr_report;
pub mod probe;
pub mod screenshot;
pub mod secret_store;
pub mod state_store;
pub mod storage;
pub mod upload;
pub mod workspace;

pub use archive::ArchiveStorePort;
pub use audit::{AuditPort, AuditRecord, AuditVerification};
pub use backup::{
    archive_sha256, hex_decode, hex_encode, is_safe_archive_path, sha256_hex, validate_archive,
    ArchiveFile, ArchiveManifest, ArchiveRoot, BackupArchivePort, SecretChoice, WorkspaceArchive,
    ARCHIVE_SCHEMA_VERSION,
};
pub use deploy::{
    is_publishable_host_port, parse_deploy_host_port, verify_deploy_health,
    verify_deploy_health_probe, CrossCheck, DeployPort, DeployReport, LintReport,
};
pub use deps::{DependencyDiscoveryPort, Lockfile};
pub use doc_store::DocStorePort;
pub use email::{
    CapturedEmail, EmailAddress, EmailError, EmailMessage, EmailOutboxPort, EmailPort, EmailReceipt,
};
pub use engine::{AgentEnginePort, AgentOutcome, AgentRequest, SandboxStatus, Usage};
pub use forge::{ForgePort, IssueDraft, PrFeedback, PullRequest};
pub use git::{GitAuthor, GitPort, SyncBase, WorkingTreeDiff};
pub use janitor::ProcessJanitorPort;
pub use kv_doc::KvDocPort;
pub use merge_lock::{MergeLockHolder, MergeLockPort};
pub use notify::{ChatNotifier, FanoutNotifier, NotifierPort, NotifyEvent, NullNotifier};
pub use outbox::{MemoryOutboxStore, OutboxStorePort};
pub use overview_inventory::{LivePanelInventory, OverviewInventoryPort};
pub use payment_gateway::{
    AuthorizationApproved, AuthorizationRequest, GatewayError, GatewayErrorKind, PaymentGatewayPort,
};
pub mod fold_drift_source;
pub use fold_drift_source::FoldDriftSourcePort;
pub use pr_report::{NullPrReporter, PrOpen, PrReporterPort, StorePrReporter};
pub use probe::{ApiProbePort, ApiProof};
pub use screenshot::{AppShot, ScreenshotPort};
pub use secret_store::{NullSecretStore, SecretStorePort};
pub use state_store::{
    mutate_shard, mutate_state, GitCheck, QuarantineEntry, ShardData, ShardKind, StateShard,
    StateStorePort, WorkerCaps, WorkerEntry,
};
pub use storage::{StorageAppend, StoragePort};
pub use upload::{UploadSessionRecord, UploadSessionStorePort};
pub mod retry;
pub use retry::{FakeSleeper, SleeperPort};

pub use workspace::{FileMeta, WorkspaceFilesPort};
