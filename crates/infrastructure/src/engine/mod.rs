//! Agent-engine adapters and discovery.

pub mod any;
pub mod claude;
pub mod copilot;
pub mod failover;
#[cfg(feature = "harxes")]
pub mod harxes;
pub mod hermes;
pub mod http_engine;
pub mod http_loop;
pub mod http_tools;
pub(crate) mod live;
pub mod metering;
pub mod mock;
pub mod opencode;
pub mod precheck;
pub mod registry;
pub mod routing;
pub mod scripted;
pub mod transcript;

pub use any::AnyEngine;
pub use claude::ClaudeEngine;
pub use copilot::CopilotEngine;
pub use failover::{is_quota_wall, FailoverEngine, ALL_EXHAUSTED};
#[cfg(feature = "harxes")]
pub use harxes::HarxesEngine;
pub use hermes::HermesEngine;
pub use http_engine::HttpEngine;
pub use metering::{Meter, MeteringEngine};
pub use mock::MockEngine;
pub use opencode::OpencodeEngine;
pub use registry::{
    discover, discover_in, discover_opencode_models, discover_tooling, extend_path, DetectedEngine,
    DetectedTool, Tooling,
};
pub use routing::RoutingEngine;
pub use scripted::ScriptedEngine;
pub use transcript::TranscriptEngine;

/// Loopback access to this project's own CoXAgent MCP endpoint (`/api/mcp`,
/// see `crates/presentation/src/server.rs`), handed to an engine adapter so a
/// spawned agent CLI can query the native code graph (`search_symbols`,
/// `symbol_refs`, ...) live instead of relying only on the static repo-map /
/// focus-block text baked into the prompt. `None` when no hub is reachable
/// for this run (e.g. a bare `coxagent check`).
#[derive(Debug, Clone)]
pub struct McpAccess {
    /// e.g. `http://127.0.0.1:4000/api/mcp`.
    pub url: String,
    /// Bearer token, when the hub has RBAC configured. `None` in open/local
    /// mode, where `/api/mcp` accepts unauthenticated loopback calls.
    pub token: Option<String>,
    /// This project's id, passed as the `project` argument on every tool call.
    pub project: String,
}

/// Prepend the command-output shim dir (from `COXAGENT_SHIM_DIR`) to the agent
/// subprocess's PATH, so heavy tool output the agent triggers is compressed
/// (rtk-style). No-op when unset. Applied to the agent process only — never the
/// hub itself, so CoXAgent's own git/tooling is unaffected.
/// The serde key for a role (e.g. `DEV-FEATURE`), used for per-role log files.
pub(crate) fn role_key(role: coxagent_domain::Role) -> String {
    serde_json::to_value(role)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned())
}

pub(crate) fn apply_shim_path(cmd: &mut tokio::process::Command) {
    if let Ok(shim) = std::env::var("COXAGENT_SHIM_DIR") {
        if !shim.is_empty() {
            let path = std::env::var("PATH").unwrap_or_default();
            cmd.env("PATH", format!("{shim}:{path}"));
        }
    }
    // Agents never talk to the hub's infrastructure directly — state flows
    // through the hub. Inheriting the live DSNs let an agent's cleanroom
    // tests write `qab` project rows straight into the production Postgres
    // (and handed every agent the hub's credentials). Strip them at the one
    // choke point every engine spawn passes through.
    for var in [
        "COXAGENT_DB_DSN",
        "COXAGENT_AUTH_DSN",
        "COXAGENT_REDIS_URL",
        "COXAGENT_REMOTE_STORE_URL",
        "COXAGENT_ADMIN_USER",
        "COXAGENT_ADMIN_PASSWORD",
    ] {
        cmd.env_remove(var);
    }
}

/// Resolve an agent-CLI binary (`opencode`, `claude`, `hermes`, ...) to an
/// absolute path. Prefer whatever `PATH` already resolves (a caller may set a
/// rich PATH), then fall back to the common install locations keyed off
/// `$HOME` — this keeps app-spawned operators working even when their inherited
/// PATH omits e.g. `~/.opencode/bin`. Returns the bare name only when nothing
/// is found anywhere, so resolution failures degrade exactly as before.
pub(crate) fn resolve_engine_binary(name: &str) -> String {
    // One resolver for spawn AND discovery — registry::resolve_binary. Two
    // hand-maintained lists drifted once already: the runner could spawn
    // opencode while the settings page said it was not installed.
    crate::engine::registry::resolve_binary(name)
        .map_or_else(|| name.to_owned(), |p| p.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_engine_binary_returns_absolute_path_when_installed() {
        // At least one agent CLI is installed on this machine; the resolver must
        // return an absolute path (never a bare name) when it finds one.
        for name in ["opencode", "claude", "hermes"] {
            let bin = resolve_engine_binary(name);
            if bin == name {
                continue; // not installed here — nothing to assert
            }
            let p = std::path::Path::new(&bin);
            assert!(
                p.is_absolute(),
                "expected absolute path for {name}, got {bin}"
            );
            assert!(p.exists(), "resolved {name} should exist: {bin}");
        }
    }
}
