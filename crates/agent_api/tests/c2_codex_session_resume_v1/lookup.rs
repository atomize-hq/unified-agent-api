//! The session lookup belongs to the run: its time limit, its cancellation and its processes.
use std::{sync::Arc, time::Duration};

#[cfg(target_os = "linux")]
use agent_api::AgentWrapperBackend;
use agent_api::{AgentWrapperError, AgentWrapperGateway, AgentWrapperKind, AgentWrapperRunControl};
use futures_util::StreamExt;
use serde_json::json;

use super::support::{base_env, build_backend, run_request, STREAM_TIMEOUT};

async fn start(scenario: &str, limit: Option<Duration>) -> AgentWrapperRunControl {
    resume(scenario, limit, json!({"selector": "last"})).await
}
async fn resume(
    scenario: &str,
    limit: Option<Duration>,
    selector: serde_json::Value,
) -> AgentWrapperRunControl {
    let mut env = base_env();
    env.insert("FAKE_CODEX_SCENARIO".to_string(), scenario.to_string());
    env.insert("FAKE_CODEX_EXPECT_PROMPT".to_string(), "hello".to_string());
    let mut gateway = AgentWrapperGateway::new();
    gateway
        .register(Arc::new(build_backend(env, None, false)))
        .unwrap();
    let mut request = run_request(
        "hello",
        [("agent_api.session.resume.v1".to_string(), selector)],
    );
    request.timeout = limit;
    gateway
        .run_control(&AgentWrapperKind::new("codex").unwrap(), request)
        .await
        .unwrap()
}

/// How each process of the attempt ended: the lookup, then the run. Between them comes the test of the
/// sandbox, which passed and is left out here. Windows has none.
async fn finish(run: AgentWrapperRunControl) -> (Result<(), String>, Vec<Option<i32>>) {
    finish_with(run, 1).await
}
async fn finish_with(
    run: AgentWrapperRunControl,
    sandbox_test: usize,
) -> (Result<(), String>, Vec<Option<i32>>) {
    let processes = run.cancel.process_settlement().unwrap();
    let (_, completion) = tokio::time::timeout(STREAM_TIMEOUT * 2, async {
        tokio::join!(run.handle.events.collect::<Vec<_>>(), run.handle.completion)
    })
    .await
    .expect("the run ends");
    let outcome = completion.map(|_| ()).map_err(|error| match error {
        AgentWrapperError::Backend { message, .. } => message,
        other => panic!("expected Backend error, got: {other:?}"),
    });
    // The completion comes last, so nothing is left to wait for.
    let processes = futures_util::FutureExt::now_or_never(processes).expect("every exit was read");
    assert!(processes.acknowledged);
    assert_eq!(processes.closed_before_any_spawn, Some(false));
    let ends = processes.observations.unwrap();
    let ends = ends.iter().map(|end| end.status.unwrap().code());
    let mut ends: Vec<_> = ends.collect();
    if !cfg!(windows) {
        assert_eq!(ends.remove(sandbox_test), Some(0));
    }
    (outcome, ends)
}

#[tokio::test]
async fn the_lookup_and_the_resumed_run_are_both_observed() {
    let run = start("resume_last_assert", None).await;
    assert_eq!(finish(run).await, (Ok(()), vec![Some(0), Some(0)]));
}

#[tokio::test]
async fn a_lookup_that_never_gets_ready_fails_the_run_and_starts_nothing() {
    let run = start("resume_last_lookup_refuses", None).await;
    let (outcome, ends) = finish(run).await;
    let message = "codex app-server handshake failed";
    assert_eq!(outcome, Err(message.to_string()));
    assert_eq!(ends.len(), 1, "only the lookup ran");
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

/// Codex was told which session to resume, so a run in another one is stopped and never succeeds.
#[tokio::test]
async fn resuming_another_session_than_the_one_found_fails_the_run() {
    refuses_another_session(json!({"selector": "last"}), 2).await;
}

/// An id that Codex does not know may not turn into a new session either.
#[tokio::test]
async fn resuming_another_session_than_the_one_named_fails_the_run() {
    let id = "0199aaaa-1111-7111-8111-111111111111";
    for id in [id.to_string(), id.replace('-', ""), format!("{{{id}}}")] {
        refuses_another_session(json!({"selector": "id", "id": id}), 1).await;
    }
}

async fn refuses_another_session(selector: serde_json::Value, programs: usize) {
    let mut run = resume("resume_last_other_session", None, selector).await;
    let events = std::mem::replace(
        &mut run.handle.events,
        Box::pin(futures_util::stream::empty()),
    );
    let events = tokio::spawn(events.collect::<Vec<_>>());
    // A run by id has no lookup before the test.
    let (outcome, ends) = finish_with(run, programs - 1).await;
    assert_eq!(ends.len(), programs);
    assert_ne!(ends[programs - 1], Some(0));
    assert_eq!(
        outcome,
        Err("codex resumed a different session".to_string())
    );
    let events = format!("{:?}", events.await.unwrap());
    assert!(!events.contains("someone-elses"), "{events}");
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
/// Returns how long the run took until then.
#[cfg(target_os = "linux")]
async fn ends_after_its_process_is_gone(
    prompt: &str,
    env: [(&str, &str); 2],
    pid: &str,
    limit: Duration,
) -> Duration {
    let folder = tempfile::tempdir().unwrap();
    let pid_file = folder.path().join("program.pid");
    let mut vars = base_env();
    vars.extend(env.map(|(name, value)| (name.to_string(), value.to_string())));
    vars.insert(pid.into(), pid_file.to_str().unwrap().into());
    let mut request = run_request(
        prompt,
        [(
            "agent_api.session.resume.v1".to_string(),
            json!({"selector": "last"}),
        )],
    );
    if pid == "FAKE_CODEX_CHECK_PID_FILE" {
        // Only a run with extra folders asks Codex what it supports first.
        let folders = json!({"dirs": [folder.path()]});
        let name = "agent_api.exec.add_dirs.v1".to_string();
        request.extensions.insert(name, folders);
    }
    request.timeout = Some(limit);
    let started = std::time::Instant::now();
    let run = build_backend(vars, None, false).run(request).await.unwrap();
    let (_, completion) = tokio::time::timeout(limit + STREAM_TIMEOUT * 2, async {
        tokio::join!(run.events.collect::<Vec<_>>(), run.completion)
    })
    .await
    .expect("the run ends");
    let took = started.elapsed();
    let pid = std::fs::read_to_string(pid_file).unwrap();
    let gone = !std::path::Path::new("/proc").join(pid.trim()).exists();
    assert!(gone, "the program was still there at the end");
    assert!(completion.unwrap_err().to_string().contains("timeout"));
    took
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn running_out_of_time_is_reported_after_the_lookup_is_gone() {
    ends_after_its_process_is_gone(
        "hello",
        [
            ("FAKE_CODEX_SCENARIO", "resume_last_lookup_hangs"),
            ("FAKE_CODEX_LOOKUP_DELAY_MS", "0"),
        ],
        "FAKE_CODEX_LOOKUP_PID_FILE",
        Duration::from_millis(600),
    )
    .await;
}

/// The lookup takes half of the limit, so a run with a limit of its own would end at 4.5 seconds, and
/// one without any would not end.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_lookup_and_the_run_share_one_time_limit() {
    let took = ends_after_its_process_is_gone(
        "hello",
        [
            ("FAKE_CODEX_SCENARIO", "resume_last_run_hangs"),
            ("FAKE_CODEX_LOOKUP_DELAY_MS", "1500"),
        ],
        "FAKE_CODEX_RUN_PID_FILE",
        Duration::from_secs(3),
    )
    .await;
    assert!(took < Duration::from_millis(4200), "took {took:?}");
}

/// With extra folders several programs run before the lookup, and they count as well.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn running_out_of_time_before_the_lookup_is_reported_after_that_program_is_gone() {
    ends_after_its_process_is_gone(
        "hello",
        [
            ("FAKE_CODEX_SCENARIO", "resume_last_assert"),
            ("FAKE_CODEX_LOOKUP_DELAY_MS", "0"),
        ],
        "FAKE_CODEX_CHECK_PID_FILE",
        Duration::from_millis(600),
    )
    .await;
}

/// A prompt larger than the pipe keeps the start itself waiting.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn running_out_of_time_during_the_start_is_reported_after_the_run_is_gone() {
    ends_after_its_process_is_gone(
        &"x".repeat(1 << 20),
        [
            ("FAKE_CODEX_SCENARIO", "resume_last_run_hangs"),
            ("FAKE_CODEX_LOOKUP_DELAY_MS", "0"),
        ],
        "FAKE_CODEX_RUN_PID_FILE",
        Duration::from_millis(1500),
    )
    .await;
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
