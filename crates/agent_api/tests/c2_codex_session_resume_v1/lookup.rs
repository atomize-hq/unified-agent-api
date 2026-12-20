//! The session lookup belongs to the run: its time limit, its cancellation and its processes.
use std::{sync::Arc, time::Duration};

use agent_api::{
    AgentWrapperBackend, AgentWrapperError, AgentWrapperGateway, AgentWrapperKind,
    AgentWrapperRunControl,
};
use futures_util::StreamExt;
use serde_json::json;

use super::support::{base_env, build_backend, run_request, STREAM_TIMEOUT};

async fn start(scenario: &str, limit: Option<Duration>) -> AgentWrapperRunControl {
    let mut env = base_env();
    env.insert("FAKE_CODEX_SCENARIO".to_string(), scenario.to_string());
    env.insert("FAKE_CODEX_EXPECT_PROMPT".to_string(), "hello".to_string());
    let mut gateway = AgentWrapperGateway::new();
    gateway
        .register(Arc::new(build_backend(env, None, false)))
        .unwrap();
    let mut request = run_request(
        "hello",
        [(
            "agent_api.session.resume.v1".to_string(),
            json!({"selector": "last"}),
        )],
    );
    request.timeout = limit;
    gateway
        .run_control(&AgentWrapperKind::new("codex").unwrap(), request)
        .await
        .unwrap()
}

/// How each process of the attempt ended, in the order the run owned them.
async fn finish(run: AgentWrapperRunControl) -> (Result<(), String>, Vec<Option<i32>>) {
    let processes = run.cancel.process_settlement().unwrap();
    let (_, completion) = tokio::time::timeout(STREAM_TIMEOUT * 2, async {
        tokio::join!(run.handle.events.collect::<Vec<_>>(), run.handle.completion)
    })
    .await
    .expect("the run ends");
    let outcome = completion.map(|_| ()).map_err(|error| match error {
        AgentWrapperError::Backend { message } => message,
        other => panic!("expected Backend error, got: {other:?}"),
    });
    let processes = processes.await;
    assert!(processes.acknowledged);
    assert_eq!(processes.closed_before_any_spawn, Some(false));
    let ends = processes.observations.unwrap();
    (
        outcome,
        ends.iter().map(|end| end.status.unwrap().code()).collect(),
    )
}

#[tokio::test]
async fn the_lookup_and_the_resumed_run_are_both_observed() {
    let run = start("resume_last_assert", None).await;
    assert_eq!(finish(run).await, (Ok(()), vec![Some(0), Some(0)]));
}

#[tokio::test]
async fn a_lookup_that_exits_badly_fails_the_run_and_starts_nothing() {
    let run = start("resume_last_lookup_exits_badly", None).await;
    let (outcome, ends) = finish(run).await;
    assert_eq!(outcome, Err("codex app-server rpc error".to_string()));
    assert_eq!(ends, [Some(3)]);
}

#[tokio::test]
async fn a_session_id_that_reads_as_an_option_is_never_passed_on() {
    let run = start("resume_last_lookup_names_an_option", None).await;
    let (outcome, ends) = finish(run).await;
    assert_eq!(outcome, Err("codex app-server rpc error".to_string()));
    assert_eq!(ends, [Some(0)], "only the lookup ran");
}

#[tokio::test]
async fn without_a_session_only_the_lookup_ran() {
    let run = start("resume_last_no_session", None).await;
    assert_eq!(
        finish(run).await,
        (Err("no session found".to_string()), vec![Some(0)])
    );
}

#[tokio::test]
async fn the_time_limit_covers_the_lookup() {
    let run = start("resume_last_lookup_hangs", Some(Duration::from_millis(300))).await;
    let (outcome, ends) = finish(run).await;
    assert!(outcome.unwrap_err().contains("timeout"));
    assert_eq!(ends, [None], "the lookup is stopped and nothing follows it");
}

/// Without a control handle the completion is all a caller sees, so it must not come first.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn running_out_of_time_is_reported_after_the_lookup_is_gone() {
    let folder = tempfile::tempdir().unwrap();
    let pid_file = folder.path().join("lookup.pid");
    let mut env = base_env();
    env.insert(
        "FAKE_CODEX_SCENARIO".into(),
        "resume_last_lookup_hangs".into(),
    );
    env.insert(
        "FAKE_CODEX_LOOKUP_PID_FILE".into(),
        pid_file.to_str().unwrap().into(),
    );
    let mut request = run_request(
        "hello",
        [(
            "agent_api.session.resume.v1".to_string(),
            json!({"selector": "last"}),
        )],
    );
    request.timeout = Some(Duration::from_millis(600));
    let run = build_backend(env, None, false).run(request).await.unwrap();
    let (_, completion) = tokio::time::timeout(STREAM_TIMEOUT * 2, async {
        tokio::join!(run.events.collect::<Vec<_>>(), run.completion)
    })
    .await
    .expect("the run ends");
    assert!(completion.unwrap_err().to_string().contains("timeout"));
    let pid = std::fs::read_to_string(pid_file).unwrap();
    assert!(
        !std::path::Path::new("/proc").join(pid.trim()).exists(),
        "the lookup was still there when its timeout was reported"
    );
}

#[tokio::test]
async fn cancelling_stops_the_lookup_and_starts_nothing() {
    let run = start("resume_last_lookup_hangs", None).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    run.cancel.cancel();
    let (outcome, ends) = finish(run).await;
    assert_eq!(outcome, Err("cancelled".to_string()));
    assert_eq!(ends, [None], "the lookup is stopped and nothing follows it");
}
