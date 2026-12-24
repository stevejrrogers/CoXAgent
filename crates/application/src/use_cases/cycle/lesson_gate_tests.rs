//! The daily lesson→gate pass spends a run only on failures this project had.

use super::cycle_tests::MemStore;
use super::*;
use crate::ports::outbound::{AgentOutcome, AgentRequest, SandboxStatus};
use crate::PortError;

/// Always proposes one gate, so a ticket on the board means the engine ran.
struct ProposesAGate;

#[async_trait::async_trait]
impl AgentEnginePort for ProposesAGate {
    fn id(&self) -> &'static str {
        "proposes-a-gate"
    }
    async fn run(&self, _: AgentRequest) -> Result<AgentOutcome, PortError> {
        Ok(AgentOutcome {
            stdout: r#"[{"title":"gate: every module is registered","description":"one test"}]"#
                .to_owned(),
            stderr: String::new(),
            exit_code: Some(0),
            usage: None,
            trace: String::new(),
            session_id: None,
            sandbox: SandboxStatus::default(),
            engine: String::new(),
            model: String::new(),
            attempts: Vec::new(),
        })
    }
}

async fn gates_filed(state: crate::state::ProjectState) -> usize {
    let store = Arc::new(MemStore::default());
    store.save(&state).await.expect("save");
    RunCycleUseCase::new(
        Arc::clone(&store),
        Arc::new(ProposesAGate),
        Config::default(),
        PathBuf::from("/tmp"),
        "test".to_owned(),
    )
    .lesson_to_gate_pass()
    .await;
    store.load().await.expect("load").tickets.len()
}

fn failure() -> crate::state::AttemptFailure {
    serde_json::from_value(serde_json::json!({
        "attempt": 1, "layer": "gate", "gate": "tests",
        "detail": "module billing.js is missing from the web bundle"
    }))
    .expect("failure")
}

#[tokio::test]
async fn seeded_lessons_alone_build_no_gate() {
    let mut state = crate::state::ProjectState::default();
    state
        .lessons
        .push("keep build outputs out of the repo".to_owned());
    state.record_attempt_failure("P-F001", failure());
    assert_eq!(gates_filed(state).await, 0, "one ticket is not a pattern");
}

#[tokio::test]
async fn a_failure_seen_on_two_tickets_builds_one() {
    let mut state = crate::state::ProjectState::default();
    state.record_attempt_failure("P-F001", failure());
    state.record_attempt_failure("P-F002", failure());
    assert_eq!(gates_filed(state).await, 1);
}
