#![cfg(all(unix, feature = "claude_code"))]
//! A shared option that only some agents have must be refused by the others, never ignored.
use std::os::unix::fs::PermissionsExt;

use agent_api::{
    backends::claude_code::{ClaudeCodeBackend, ClaudeCodeBackendConfig},
    AgentWrapperBackend, AgentWrapperError, AgentWrapperRunRequest,
};
use serde_json::json;

#[tokio::test]
async fn claude_code_refuses_options_it_does_not_have_before_launch() {
    let home = tempfile::tempdir().unwrap();
    let binary = home.path().join("must-not-start");
    let started = home.path().join("started");
    let script = format!("#!/bin/sh\n: > '{}'\n", started.display());
    std::fs::write(&binary, script).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let backend = ClaudeCodeBackend::new(ClaudeCodeBackendConfig {
        binary: Some(binary),
        claude_home: Some(home.path().join("claude")),
        ..Default::default()
    });
    for (key, value) in [
        ("agent_api.tools.contents.v1", json!(true)),
        ("agent_api.config.effort.v1", json!("high")),
        ("agent_api.exec.safety_level.v1", json!("workspace_write")),
        ("agent_api.exec.project_settings.v1", json!(false)),
        ("backend.codex.config.v1", json!({})),
    ] {
        assert!(!backend.capabilities().contains(key), "{key}");
        let request = AgentWrapperRunRequest {
            prompt: "hello".into(),
            working_dir: Some(home.path().to_owned()),
            extensions: [(key.to_string(), value)].into(),
            ..Default::default()
        };
        let refusals = [
            backend.run(request.clone()).await.err(),
            backend.run_control(request).await.err(),
        ];
        for refusal in refusals {
            assert!(
                matches!(&refusal, Some(AgentWrapperError::UnsupportedCapability { agent_kind, capability })
                    if agent_kind == "claude_code" && capability == key),
                "{key}: {refusal:?}"
            );
        }
        assert!(!started.exists(), "{key} started the CLI");
    }
}
