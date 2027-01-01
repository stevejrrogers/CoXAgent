//! CoXAgent domain layer — DDD core with no IO and no dependency on any other
//! CoXAgent crate. The dependency rule is enforced by Cargo: this crate cannot
//! reach outward, so business invariants stay pure and testable.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod artifact;
pub mod coverage;
pub mod debt;
pub mod depth;
pub mod error;
pub mod events;
pub mod goal;
pub mod ids;
pub mod kinds;
pub mod overview_panel;
pub mod overview_panel_contract;
pub mod panel;
/// Panel-inventory drift (CXA-B301) — pure frozen-vs-live diff + report.
pub mod panel_drift;
pub mod panel_inventory_entry;
/// Panel terminal-state contract (CXA-B192) — pure types + transition fn.
pub mod panel_terminal_state;
/// Per-panel terminal-state contract core (CXA-B252) — pure value types.
pub mod telemetry_config;
pub mod terminal_state;
pub mod test_case;
pub mod throughput;
pub mod ticket;
pub mod trace;
pub mod transitions;
/// Upload write-path aggregate + idempotent part apply (CXA-F492).
pub mod upload;
/// Pure retry policy for transient upload failures (CXA-F493).
pub mod upload_retry;

pub mod version;
pub mod wip_checkpoint;

pub use artifact::ArtifactVersion;
pub use coverage::{CoverageEntry, CoverageStatus};
pub use debt::{DebtSignal, DebtSignalKind};
pub use error::DomainError;
pub use events::{DesignPart, DomainEvent, EventKind};
pub use goal::{Goal, GoalStatus};
pub use ids::{GoalId, TicketId, WorkerId};
pub use overview_panel::OverviewPanelId;
pub use panel_drift::{panel_inventory_drift, render_drift_report, DriftFinding, DriftReport};
pub use panel_inventory_entry::{fnv1a_64_hex, PanelInventoryEntry};
// Value objects (kind/priority/sizing/status/role) come from `kinds`; the
// aggregate and its design structs come from `ticket`.
pub use kinds::{Complexity, InterventionKind, Priority, Role, Status, TicketType};
pub use panel::{
    Panel, PanelLayoutSlot, PanelListing, PanelRegistry, PanelRegistryError, PanelVisibility,
    UnknownSlot,
};
pub use telemetry_config::{
    TelemetryBackend, TelemetryConfig, TelemetryConfigError, DEFAULT_MAX_ATTR_LEN,
};
pub use ticket::{Design, TechnicalDesign, Ticket, UxDesign};
pub use trace::{child_of, mint_root, SpanId, TraceContextError, TraceFlags, TraceId, TraceParent};
pub use version::{Bump, SemVer};
pub use wip_checkpoint::WipCheckpoint;
