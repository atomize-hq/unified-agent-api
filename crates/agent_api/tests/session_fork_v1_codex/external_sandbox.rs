//! Codex backend tests for `agent_api.exec.external_sandbox.v1` mapping during fork flows.
//!
//! Normative sources:
//! - `docs/specs/codex-external-sandbox-mapping-contract.md` (ES-C04)
//! - `docs/specs/unified-agent-api/extensions-spec.md` (pinned warning + ordering)

use std::time::Duration;

use agent_api::{
    backends::codex::{CodexBackend, CodexBackendConfig},
    AgentWrapperBackend, AgentWrapperEventKind, AgentWrapperRunRequest,
};
use serde_json::{json, Value};

use crate::support::drain_to_none;

const PINNED_EXTERNAL_SANDBOX_WARNING: &str =
    "DANGEROUS: external sandbox exec policy enabled (agent_api.exec.external_sandbox.v1=true)";

#[tokio::test]
async fn fork_id_external_sandbox_pins_jsonrpc_params_and_emits_warning_before_handle_facet() {
    // Once a check of what the app server was asked. `codex exec` runs every such fork now, and the full
    // command line is in `codex_exec_fork.rs`.
    let prompt = "hello";
    let source_thread_id = "thread-123";

    let backend = CodexBackend::new(CodexBackendConfig {
        binary: Some(env!("CARGO_BIN_EXE_fake_codex_stream_exec_scenarios_agent_api").into()),
        allow_external_sandbox_exec: true,
        env: [("FAKE_CODEX_SCENARIO".to_string(), "fork".to_string())].into(),
        ..Default::default()
    });

    let handle = backend
        .run(AgentWrapperRunRequest {
            prompt: prompt.to_string(),
            extensions: [
                (
                    "agent_api.session.fork.v1".to_string(),
                    json!({"selector":"id","id": source_thread_id}),
                ),
                (
                    "agent_api.exec.external_sandbox.v1".to_string(),
                    json!(true),
                ),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        })
        .await
        .expect("run");

    let mut events = handle.events;
    let completion = handle.completion;

    let seen = drain_to_none(events.as_mut(), Duration::from_secs(2)).await;

    let warnings: Vec<(usize, &str)> = seen
        .iter()
        .enumerate()
        .filter(|(_, ev)| ev.kind == AgentWrapperEventKind::Status)
        .filter_map(|(idx, ev)| {
            let message = ev.message.as_deref()?;
            (message == PINNED_EXTERNAL_SANDBOX_WARNING && ev.data.is_none())
                .then_some((idx, message))
        })
        .collect();
    assert_eq!(
        warnings.len(),
        1,
        "expected exactly one pinned external sandbox warning Status event"
    );
    let idx_warning = warnings[0].0;

    let handle_events: Vec<(usize, &Value)> = seen
        .iter()
        .enumerate()
        .filter(|(_, ev)| ev.kind == AgentWrapperEventKind::Status)
        .filter_map(|(idx, ev)| {
            let data = ev.data.as_ref()?;
            (data
                .get("schema")
                .and_then(Value::as_str)
                .is_some_and(|schema| schema == "agent_api.session.handle.v1"))
            .then_some((idx, data))
        })
        .collect();
    assert_eq!(
        handle_events.len(),
        1,
        "expected exactly one Status event with the session handle facet"
    );
    let idx_handle = handle_events[0].0;

    assert!(
        idx_warning < idx_handle,
        "expected external sandbox warning to be emitted before session handle facet Status event (warning_idx={idx_warning}, handle_idx={idx_handle})"
    );

    let completion = tokio::time::timeout(Duration::from_secs(2), completion)
        .await
        .expect("completion resolves")
        .expect("completion ok");
    assert!(completion.status.success());
}
