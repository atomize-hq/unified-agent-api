use super::{backend, config, request, Begin};
use agent_api::backends::codex::CodexInteractionReply;
use std::{
    io::{Read, Write},
    os::unix::net::UnixListener,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::oneshot;
struct Dropped(Option<oneshot::Sender<()>>);
impl Drop for Dropped {
    fn drop(&mut self) {
        if let Some(sender) = self.0.take() {
            let _ = sender.send(());
        }
    }
}
async fn gated(begin: Begin, scenario: &str) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("gate");
    let listener = UnixListener::bind(&socket).unwrap();
    let _wake = super::support::WakeGate(socket.clone());
    let gate = tokio::task::spawn_blocking(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut ready = [0; 5];
        stream.read_exact(&mut ready).unwrap();
        assert_eq!(&ready, b"ready");
        stream
    });
    let (ready_tx, ready_rx) = oneshot::channel();
    let ready = Arc::new(Mutex::new(Some(ready_tx)));
    let (drop_tx, drop_rx) = oneshot::channel();
    let dropped = Arc::new(Mutex::new(Some(drop_tx)));
    let mut config = config(begin, scenario);
    config
        .env
        .insert("NATIVE_GATE".into(), socket.display().to_string());
    let replies = dir.path().join("replies");
    config
        .env
        .insert("NATIVE_REPLY_LOG".into(), replies.display().to_string());
    let backend = super::CodexBackend::new(config).with_interaction_handler(move |_| {
        let ready = ready.clone();
        let dropped = dropped.clone();
        async move {
            let _guard = Dropped(dropped.lock().unwrap().take());
            let _ = ready.lock().unwrap().take().unwrap().send(());
            std::future::pending::<Result<CodexInteractionReply, super::CodexInteractionError>>()
                .await
        }
    });
    let run = super::AgentWrapperBackend::run(&backend, request(begin))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), ready_rx)
        .await
        .unwrap()
        .unwrap();
    let mut gate = tokio::time::timeout(Duration::from_secs(3), gate)
        .await
        .unwrap()
        .unwrap();
    gate.write_all(b"x").unwrap();
    // Host work must be cancelled while the public event consumer is still unpolled.
    tokio::time::timeout(Duration::from_secs(3), drop_rx)
        .await
        .unwrap()
        .unwrap();
    drop(run.events);
    let completion = tokio::time::timeout(Duration::from_secs(3), run.completion)
        .await
        .unwrap();
    // A lost connection is no refusal. What native did to the proposal it asked about is one.
    let expected = match scenario {
        s if s.contains("resolved") || s.contains("terminal") => None,
        s if s.contains("disconnect") => Some("backend error: codex app-server rpc error"),
        _ => Some("backend error: approval required"),
    };
    let failure = completion.err().map(|error| error.to_string());
    let reason = failure.as_deref().and_then(|error| error.split(';').next());
    assert_eq!(reason, expected, "{begin:?} {scenario}: {failure:?}");
    let replies = std::fs::read_to_string(replies).unwrap_or_default();
    assert!(
        !replies.contains("\"result\""),
        "late native result: {replies}"
    );
}
#[tokio::test]
async fn changed_completed_resolved_terminal_disconnect_cancel_owned_handler() {
    for begin in Begin::EACH_OPERATION {
        for scenario in [
            "file_drift",
            "file_replacement",
            "file_completed",
            "file_resolved",
            "file_terminal",
            "file_disconnect",
            "file_closed",
            "mcp_null_resolved",
            "mcp_absent_terminal",
            "mcp_null_closed",
            "mcp_absent_disconnect",
        ] {
            gated(begin, scenario).await;
        }
    }
}
/// The application never answers. The run still ends for its own reason, its program is gone by then,
/// and the two reasons stay distinct.
#[tokio::test]
async fn cancel_and_timeout_drop_file_and_standalone_handlers_without_event_polling() {
    let mut cases = Vec::new();
    for begin in Begin::EACH_OPERATION {
        for scenario in [
            "file_wait",
            "file_output_wait",
            "mcp_absent_wait",
            "mcp_null_wait",
        ] {
            for cancelled in [true, false] {
                cases.push(unanswered(begin, scenario, cancelled));
            }
        }
    }
    futures_util::future::join_all(cases).await;
}
async fn unanswered(begin: Begin, scenario: &str, cancelled: bool) {
    let what = format!("{begin:?}/{scenario}/cancelled={cancelled}");
    let (ready_tx, ready_rx) = oneshot::channel();
    let ready = Arc::new(Mutex::new(Some(ready_tx)));
    let (drop_tx, drop_rx) = oneshot::channel();
    let dropped = Arc::new(Mutex::new(Some(drop_tx)));
    let backend = backend(begin, scenario).with_interaction_handler(move |_| {
        let ready = ready.clone();
        let dropped = dropped.clone();
        async move {
            let _guard = Dropped(dropped.lock().unwrap().take());
            let _ = ready.lock().unwrap().take().unwrap().send(());
            std::future::pending::<Result<CodexInteractionReply, super::CodexInteractionError>>()
                .await
        }
    });
    let mut request = request(begin);
    request.timeout = Some(if cancelled {
        Duration::ZERO
    } else {
        Duration::from_secs(3)
    });
    let run = super::AgentWrapperBackend::run_control(&backend, request)
        .await
        .unwrap();
    let settlement = run.cancel.process_settlement().unwrap();
    tokio::time::timeout(Duration::from_secs(5), ready_rx)
        .await
        .unwrap()
        .unwrap();
    if cancelled {
        run.cancel.cancel();
    }
    tokio::time::timeout(Duration::from_secs(5), drop_rx)
        .await
        .unwrap()
        .unwrap();
    drop(run.handle.events);
    let completion = tokio::time::timeout(Duration::from_secs(5), run.handle.completion)
        .await
        .unwrap();
    let expected = if cancelled {
        "backend error: cancelled"
    } else {
        "backend error: codex backend error: timeout (details redacted when unsafe)"
    };
    assert_eq!(completion.unwrap_err().to_string(), expected, "{what}");
    let observed = settlement.await;
    assert!(observed.acknowledged, "{what}");
    let waits = observed.observations.unwrap();
    assert_eq!(waits.len(), 1, "{what}");
    assert!(
        waits[0].status.is_some(),
        "{what}: the program was not reaped"
    );
}
