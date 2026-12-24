//! What happens between starting Codex and its first turn: slow replies and unknown sessions.
use super::{request, Begin, CodexBackend, CodexBackendConfig};
use agent_api::{AgentWrapperBackend, AgentWrapperError};
use futures_util::StreamExt;
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn a_slow_start_is_waited_for_but_a_turn_is_accepted_promptly() {
    // A resumed session keeps its identity. A fork takes a new one.
    let run = |slow: &'static str, selector: Option<&'static str>| async move {
        let source = match selector {
            Some("agent_api.session.resume.v1") => "owned",
            _ => "source",
        };
        let backend = CodexBackend::new(CodexBackendConfig {
            binary: Some(env!("CARGO_BIN_EXE_fake_codex_native_bridge").into()),
            env: [
                ("NATIVE_SLOW_METHOD".into(), slow.into()),
                ("NATIVE_SOURCE".into(), source.into()),
            ]
            .into(),
            ..Default::default()
        });
        let mut request = request(Begin::Initial);
        request.timeout = Some(Duration::from_secs(30));
        if let Some(selector) = selector {
            request
                .extensions
                .insert(selector.into(), json!({"selector":"id","id":source}));
        }
        let run = backend.run(request).await.unwrap();
        let (_, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
        completion.is_ok_and(|completion| completion.status.success())
    };
    let resume = Some("agent_api.session.resume.v1");
    let ended = tokio::join!(
        run("initialize", None),
        run("config/read", None),
        run("configRequirements/read", resume),
        run("thread/start", None),
        run("thread/resume", resume),
        run("thread/fork", Some("agent_api.session.fork.v1")),
        run("turn/start", None),
    );
    assert_eq!(ended, (true, true, true, true, true, true, false));
}

#[tokio::test]
async fn interactive_resume_of_an_unknown_id_reports_session_not_found() {
    let backend = CodexBackend::new(CodexBackendConfig {
        binary: Some(env!("CARGO_BIN_EXE_fake_codex_native_bridge").into()),
        env: [("NATIVE_NO_ROLLOUT".into(), "1".into())].into(),
        ..Default::default()
    });
    let mut request = request(Begin::Initial);
    request.extensions.insert(
        "agent_api.session.resume.v1".into(),
        json!({"selector":"id","id":"source"}),
    );
    let run = backend.run(request).await.unwrap();
    let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
    assert_eq!(
        events.last().unwrap().message.as_deref(),
        Some("session not found")
    );
    assert!(
        matches!(completion, Err(AgentWrapperError::Backend { message, .. }) if message == "session not found")
    );
}
