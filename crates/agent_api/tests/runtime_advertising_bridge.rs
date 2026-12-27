#![cfg(all(feature = "codex", feature = "claude_code"))]

#[path = "runtime_advertising/expected.rs"]
mod baseline;

use agent_api::{
    backends::{claude_code::*, codex::*},
    AgentWrapperBackend,
};

#[test]
fn actual_backends_preserve_complete_baseline_sets_and_identity() {
    for write in [false, true] {
        for (sandbox, hooks) in [(false, false), (true, false), (false, true), (true, true)] {
            let backends: Vec<(&str, Box<dyn AgentWrapperBackend>)> = vec![
                (
                    "codex",
                    Box::new(CodexBackend::new(CodexBackendConfig {
                        allow_mcp_write: write,
                        allow_external_sandbox_exec: sandbox,
                        allow_approval_hooks: hooks,
                        ..Default::default()
                    })),
                ),
                (
                    "claude_code",
                    Box::new(ClaudeCodeBackend::new(ClaudeCodeBackendConfig {
                        allow_mcp_write: write,
                        allow_external_sandbox_exec: sandbox,
                        allow_approval_hooks: hooks,
                        ..Default::default()
                    })),
                ),
            ];
            for (id, backend) in backends {
                assert_eq!(backend.kind().as_str(), id);
                let expected = baseline::expected(
                    id,
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    write,
                    sandbox,
                    hooks,
                );
                let mut gateway = agent_api::AgentWrapperGateway::new();
                let backend: std::sync::Arc<dyn AgentWrapperBackend> =
                    std::sync::Arc::from(backend);
                gateway.register(backend.clone()).unwrap();
                let resolved = gateway
                    .backend(&agent_api::AgentWrapperKind::new(id).unwrap())
                    .expect("canonical gateway identity");
                assert_eq!(resolved.capabilities().ids, expected);
                assert_eq!(
                    backend.capabilities().ids,
                    baseline::expected(
                        id,
                        std::env::consts::OS,
                        std::env::consts::ARCH,
                        write,
                        sandbox,
                        hooks
                    ),
                    "{id}, write={write}, sandbox={sandbox}, hooks={hooks}"
                );
            }
        }
    }
    assert!(!CodexBackendConfig::default().allow_mcp_write);
    assert!(!CodexBackendConfig::default().allow_external_sandbox_exec);
    assert!(!ClaudeCodeBackendConfig::default().allow_mcp_write);
    assert!(!ClaudeCodeBackendConfig::default().allow_external_sandbox_exec);
    assert!(!CodexBackendConfig::default().allow_approval_hooks);
    assert!(!ClaudeCodeBackendConfig::default().allow_approval_hooks);
}
