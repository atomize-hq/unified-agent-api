#![cfg(all(unix, feature = "codex", feature = "claude_code"))]
//! A failed run can end without a completion, so its exit status has to be somewhere else.
#[path = "support/fake_sandbox_claude.rs"]
mod fake_sandbox;

use std::{os::unix::fs::PermissionsExt, time::Duration};

use agent_api::{
    backends::{
        claude_code::ClaudeCodeBackendConfig,
        codex::{CodexBackend, CodexBackendConfig},
    },
    AgentWrapperBackend, AgentWrapperError, AgentWrapperRunRequest,
};
use futures_util::StreamExt;

#[tokio::test]
async fn the_exit_status_of_a_failed_run_is_in_its_process_settlement() {
    let home = tempfile::tempdir().unwrap();
    let binary = home.path().join("fails");
    std::fs::write(
        &binary,
        "#!/bin/sh\n[ \"$1\" = sandbox ] && exit 0\necho 'SECRET' >&2\nexit 7\n",
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let backends: [Box<dyn AgentWrapperBackend>; 2] = [
        Box::new(CodexBackend::new(CodexBackendConfig {
            binary: Some(binary.clone()),
            codex_home: Some(home.path().join("codex")),
            ..Default::default()
        })),
        Box::new(fake_sandbox::claude(ClaudeCodeBackendConfig {
            binary: Some(binary),
            claude_home: Some(home.path().join("claude")),
            ..Default::default()
        })),
    ];
    for backend in backends {
        let agent = backend.kind().as_str().to_string();
        let run = backend
            .run_control(AgentWrapperRunRequest {
                prompt: "hello".into(),
                working_dir: Some(home.path().to_owned()),
                timeout: Some(Duration::from_secs(20)),
                ..Default::default()
            })
            .await
            .unwrap();
        let settlement = run.cancel.process_settlement().expect("offered");
        let events: Vec<_> = run.handle.events.collect().await;
        let completion = run.handle.completion.await;
        assert!(
            matches!(&completion, Err(AgentWrapperError::Backend { .. })),
            "{agent}: a failed exit is never a completion: {completion:?}"
        );
        assert!(!format!("{events:?} {completion:?}").contains("SECRET"));
        let settled = tokio::time::timeout(Duration::from_secs(5), settlement)
            .await
            .unwrap();
        assert!(settled.acknowledged, "{agent}");
        assert_eq!(settled.closed_before_any_spawn, Some(false), "{agent}");
        let last = settled.observations.unwrap().pop().expect("one process");
        let code = last.status.and_then(|status| status.code());
        assert_eq!(code, Some(7), "{agent} ended with {completion:?}");
    }
}
