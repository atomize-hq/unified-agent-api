#![cfg(feature = "codex")]

include!("support/cargo_profile.rs");

use std::{path::PathBuf, pin::Pin, sync::Arc, time::Duration};

use agent_api::{
    backends::codex::{CodexBackend, CodexBackendConfig},
    AgentWrapperBackend, AgentWrapperError, AgentWrapperEvent, AgentWrapperGateway,
    AgentWrapperKind, AgentWrapperRunRequest,
};
use futures_core::Stream;

const FIRST_EVENT_TIMEOUT: Duration = Duration::from_secs(5);
const CANCEL_TERMINATION_TIMEOUT: Duration = Duration::from_secs(3);
const DROP_COMPLETION_TIMEOUT: Duration = Duration::from_secs(3);
const STDERR_SECRET_SENTINEL: &str = "RAW-STDERR-SECRET-CANCEL";

fn fake_codex_binary() -> PathBuf {
    // Resolve Cargo's sibling binary at runtime so the test executable has no temporary
    // target-directory literal; isolated evidence mappings bind its reproducible hash.
    cargo_profile_dir().join(format!(
        "fake_codex_stream_exec_scenarios_agent_api{}",
        std::env::consts::EXE_SUFFIX
    ))
}

fn any_event_contains(events: &[AgentWrapperEvent], needle: &str) -> bool {
    events.iter().any(|ev| {
        ev.message
            .as_deref()
            .is_some_and(|message| message.contains(needle))
            || ev.text.as_deref().is_some_and(|text| text.contains(needle))
            || ev
                .data
                .as_ref()
                .and_then(|data| serde_json::to_string(data).ok())
                .is_some_and(|data| data.contains(needle))
    })
}

async fn drain_to_none(
    mut stream: Pin<&mut (dyn Stream<Item = AgentWrapperEvent> + Send)>,
) -> Vec<AgentWrapperEvent> {
    let mut out = Vec::new();
    while let Some(ev) = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
        out.push(ev);
    }
    out
}

/// A new session, and one that is resumed. The stand-in refuses the other kind.
const SESSIONS: [Option<&str>; 2] = [None, Some("0199bbbb-0000-7000-8000-000000000001")];

fn backend(scenario: &str, session: Option<&str>) -> CodexBackend {
    CodexBackend::new(CodexBackendConfig {
        binary: Some(fake_codex_binary()),
        env: [
            ("FAKE_CODEX_SCENARIO".to_string(), scenario.to_string()),
            (
                "FAKE_CODEX_EXPECT_SESSION".to_string(),
                session.unwrap_or("new").to_string(),
            ),
        ]
        .into(),
        ..Default::default()
    })
}

fn request(session: Option<&str>) -> AgentWrapperRunRequest {
    let mut request = AgentWrapperRunRequest {
        prompt: "hello".to_string(),
        ..Default::default()
    };
    if let Some(id) = session {
        request.extensions.insert(
            "agent_api.session.resume.v1".into(),
            serde_json::json!({"selector":"id","id":id}),
        );
    }
    request
}

/// The program of this run was waited for, not just told to stop. Before it came the test of the sandbox.
#[cfg(unix)]
fn assert_reaped(observed: agent_api::AgentWrapperProcessSettlementObservation) {
    assert!(observed.acknowledged);
    assert_eq!(observed.closed_before_any_spawn, Some(false));
    let waits = observed.observations.expect("observed waits");
    assert_eq!(waits.len(), 2);
    assert!(waits[0].status.is_some_and(|status| status.success()));
    assert!(waits[1].status.is_some_and(|status| !status.success()));
}

fn codex_gateway_block_until_killed(
    session: Option<&str>,
) -> (AgentWrapperGateway, AgentWrapperKind) {
    let backend = Arc::new(backend("block_until_killed", session));

    let mut gateway = AgentWrapperGateway::new();
    gateway.register(backend).expect("register codex backend");

    let kind = AgentWrapperKind::new("codex").expect("valid agent kind");
    assert!(
        gateway
            .backend(&kind)
            .expect("codex backend registered")
            .capabilities()
            .contains("agent_api.control.cancel.v1"),
        "expected codex backend to advertise explicit cancellation"
    );

    (gateway, kind)
}

async fn first_event(
    events: &mut Pin<Box<dyn Stream<Item = AgentWrapperEvent> + Send>>,
) -> AgentWrapperEvent {
    tokio::time::timeout(
        FIRST_EVENT_TIMEOUT,
        std::future::poll_fn(|cx| events.as_mut().poll_next(cx)),
    )
    .await
    .expect("first event should arrive")
    .expect("events stream ended before the first event")
}

#[tokio::test]
async fn explicit_cancel_terminates_blocking_backend_and_completion_is_cancelled() {
    for session in SESSIONS {
        let (gateway, kind) = codex_gateway_block_until_killed(session);
        let run = gateway
            .run_control(&kind, request(session))
            .await
            .expect("run_control");
        let agent_api::AgentWrapperRunControl { handle, cancel } = run;
        let agent_api::AgentWrapperRunHandle {
            mut events,
            completion,
        } = handle;
        #[cfg(unix)]
        let settlement = cancel.process_settlement().expect("process settlement");

        let mut seen = vec![first_event(&mut events).await];
        cancel.cancel();
        cancel.cancel();

        let (rest, completion_outcome) = tokio::time::timeout(CANCEL_TERMINATION_TIMEOUT, async {
            tokio::join!(drain_to_none(events.as_mut()), completion)
        })
        .await
        .expect("cancellation should terminate the backend and close the event stream");
        seen.extend(rest);

        assert!(
            !any_event_contains(&seen, STDERR_SECRET_SENTINEL),
            "expected backend stderr to never leak into message/text/data"
        );
        match completion_outcome {
            Err(AgentWrapperError::Backend { ref message, .. }) if message == "cancelled" => {}
            other => panic!("expected cancelled completion error, got {other:?}"),
        }
        #[cfg(unix)]
        assert_reaped(settlement.await);
    }
}

#[tokio::test]
async fn dropping_events_does_not_prevent_explicit_cancel() {
    for session in SESSIONS {
        let (gateway, kind) = codex_gateway_block_until_killed(session);
        let run = gateway
            .run_control(&kind, request(session))
            .await
            .expect("run_control");
        let agent_api::AgentWrapperRunControl { handle, cancel } = run;
        let agent_api::AgentWrapperRunHandle {
            mut events,
            completion,
        } = handle;
        #[cfg(unix)]
        let settlement = cancel.process_settlement().expect("process settlement");

        // The program is running, so this cancels a run and not a start.
        first_event(&mut events).await;
        drop(events);
        tokio::task::yield_now().await;
        cancel.cancel();
        cancel.cancel();

        let completion_outcome = tokio::time::timeout(CANCEL_TERMINATION_TIMEOUT, completion)
            .await
            .expect("completion resolves after cancel");
        match completion_outcome {
            Err(AgentWrapperError::Backend { ref message, .. }) if message == "cancelled" => {}
            other => panic!("expected cancelled completion error, got {other:?}"),
        }
        #[cfg(unix)]
        assert_reaped(settlement.await);
    }
}

#[tokio::test]
async fn dropping_events_does_not_deadlock_completion() {
    for session in SESSIONS {
        let handle = backend("many_events_then_exit", session)
            .run(request(session))
            .await
            .expect("run");
        let agent_api::AgentWrapperRunHandle {
            mut events,
            completion,
        } = handle;

        first_event(&mut events).await;
        drop(events);
        tokio::task::yield_now().await;

        let completion = tokio::time::timeout(DROP_COMPLETION_TIMEOUT, completion)
            .await
            .expect("completion should resolve after dropping events")
            .expect("completion resolves successfully");
        assert!(completion.status.success());
    }
}
