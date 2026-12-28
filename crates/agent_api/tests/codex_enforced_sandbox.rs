#![cfg(all(unix, feature = "codex"))]
//! With a safety level that has a sandbox, saved allow rules must not open it: what Codex is told, and that
//! nothing runs when Codex says it would not hold.
use std::{path::Path, time::Duration};

use agent_api::{
    backends::codex::{CodexBackend, CodexBackendConfig},
    AgentWrapperBackend, AgentWrapperError, AgentWrapperErrorReason, AgentWrapperRunRequest,
};
use futures_util::StreamExt;
use serde_json::{json, Value};

const LEVEL: &str = "agent_api.exec.safety_level.v1";
const SOURCE: &str = "0199aaaa-1111-7111-8111-111111111111";

struct Ended {
    outcome: Result<(), (AgentWrapperErrorReason, String)>,
    programs: Vec<Vec<String>>,
    processes: usize,
}

async fn run(
    folder: &Path,
    env: &[(&str, &str)],
    options: &[(&str, Value)],
    timeout: Option<Duration>,
) -> Ended {
    let log = folder.join("programs");
    let _ = std::fs::remove_file(&log);
    let log_name = log.display().to_string();
    let log_setting = ("FAKE_CODEX_PROGRAM_LOG", &*log_name);
    let env = env.iter().chain([&log_setting]);
    let backend = CodexBackend::new(CodexBackendConfig {
        binary: Some(env!("CARGO_BIN_EXE_fake_codex_stream_exec_scenarios_agent_api").into()),
        env: env.map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        allow_external_sandbox_exec: true,
        ..Default::default()
    });
    let options = options.iter().cloned();
    let run = backend
        .run_control(AgentWrapperRunRequest {
            prompt: "hello".into(),
            working_dir: Some(folder.into()),
            timeout,
            extensions: options.map(|(key, value)| (key.into(), value)).collect(),
            ..Default::default()
        })
        .await
        .unwrap();
    let settled = run.cancel.process_settlement().unwrap();
    let mut events = run.handle.events;
    let reading = async { while events.next().await.is_some() {} };
    let ended = async { tokio::join!(reading, run.handle.completion, settled) };
    let ended = tokio::time::timeout(Duration::from_secs(20), ended).await;
    let ((), completion, settled) = ended.unwrap();
    assert!(settled.acknowledged);
    let programs = std::fs::read_to_string(&log).unwrap_or_default();
    let programs = programs.lines().map(|line| {
        let line: Value = serde_json::from_str(line).unwrap();
        serde_json::from_value(line["args"].clone()).unwrap()
    });
    Ended {
        outcome: completion.map(drop).map_err(|error| match error {
            AgentWrapperError::Backend { reason, message } => (reason, message),
            other => panic!("{other:?}"),
        }),
        programs: programs.collect(),
        processes: settled.observations.unwrap().len(),
    }
}

#[tokio::test]
async fn a_safety_level_with_a_sandbox_asks_first_and_runs_with_a_profile() {
    let folder = tempfile::tempdir().unwrap();
    let id = json!({"selector": "id", "id": SOURCE});
    let last = json!({"selector": "last"});
    for (how, more, programs) in [
        // The test of the sandbox, the question for the settings, and the run.
        ("", vec![], 3),
        (
            " resume",
            vec![("agent_api.session.resume.v1", id.clone())],
            3,
        ),
        (" fork", vec![("agent_api.session.fork.v1", id)], 3),
        // One more to find the session.
        (" fork", vec![("agent_api.session.fork.v1", last)], 4),
    ] {
        for (level, base) in [
            ("read_only", ":read-only"),
            ("workspace_write", ":workspace"),
        ] {
            let options = [vec![(LEVEL, json!(level))], more.clone()].concat();
            let scenario = if how == " fork" { "fork" } else { "ok" };
            let env = [("FAKE_CODEX_SCENARIO", scenario)];
            let ended = run(folder.path(), &env, &options, None).await;
            assert_eq!(ended.outcome, Ok(()), "{level}{how}");
            assert_eq!(ended.programs.len(), programs);
            assert_eq!(ended.processes, programs, "each is a process of the run");
            assert_eq!(ended.programs[0][0], "sandbox");
            let words = ended.programs.last().unwrap();
            let program = words.join(" ");
            assert!(program.contains(" default_permissions=\"unified_agent_api\" "));
            assert!(program.contains(base), "{program}");
            assert!(!words.contains(&"--sandbox".to_string()), "{program}");
            assert!(
                program.contains(" --ask-for-approval never exec "),
                "{program}"
            );
            assert!(program.contains(how), "{program}");
        }
    }
}

#[tokio::test]
async fn other_runs_ask_nothing_and_get_no_profile() {
    let folder = tempfile::tempdir().unwrap();
    for (options, tested) in [
        (vec![], true),
        (vec![(LEVEL, json!("full_access"))], false),
        (
            vec![("backend.codex.exec.sandbox_mode", json!("read-only"))],
            true,
        ),
        (
            vec![("agent_api.exec.external_sandbox.v1", json!(true))],
            false,
        ),
    ] {
        let ended = run(
            folder.path(),
            &[("FAKE_CODEX_SCENARIO", "ok")],
            &options,
            None,
        )
        .await;
        assert_eq!(ended.outcome, Ok(()));
        assert_eq!(ended.programs.len(), 1 + usize::from(tested));
        assert_eq!(ended.programs[0][0] == "sandbox", tested);
        let run = ended.programs.last().unwrap().join(" ");
        assert!(!run.contains("permissions"), "{run}");
    }
}

#[tokio::test]
async fn an_administrators_limit_fails_the_run_before_it_starts() {
    let folder = tempfile::tempdir().unwrap();
    let env = [(
        "FAKE_CODEX_LIMITS",
        r#"{"allowedPermissionProfiles":{":workspace":true}}"#,
    )];
    let level = [(LEVEL, json!("workspace_write"))];
    let ended = run(folder.path(), &env, &level, None).await;
    let (reason, message) = ended.outcome.unwrap_err();
    assert_eq!(reason, AgentWrapperErrorReason::NotStarted);
    let expected = "the sandbox cannot be enforced: an administrator limits permission profiles \
                    and does not allow unified_agent_api";
    assert!(message.ends_with(expected), "{message}");
    assert_eq!(ended.programs.len(), 2);
    assert_eq!(ended.programs[1].last().unwrap(), "app-server");
}

#[tokio::test]
async fn one_time_limit_covers_the_question_and_the_run() {
    let folder = tempfile::tempdir().unwrap();
    let id = json!({"selector": "id", "id": SOURCE});
    let options = [
        (LEVEL, json!("read_only")),
        ("agent_api.session.fork.v1", id),
    ];
    for (scenario, programs) in [("question_hangs", 2), ("fork_hangs", 3)] {
        let env = [("FAKE_CODEX_SCENARIO", scenario)];
        let limit = Some(Duration::from_millis(900));
        let ended = run(folder.path(), &env, &options, limit).await;
        let (reason, _) = ended.outcome.unwrap_err();
        assert_eq!(reason, AgentWrapperErrorReason::TimedOut, "{scenario}");
        assert_eq!(ended.programs.len(), programs, "{scenario}");
        assert_eq!(ended.processes, programs, "{scenario}");
    }
}

#[tokio::test]
async fn a_sandbox_that_cannot_start_stops_the_run_unless_told_otherwise() {
    const OPTION: &str = "agent_api.exec.sandbox_unavailable.v1";
    let folder = tempfile::tempdir().unwrap();
    let env = [
        ("FAKE_CODEX_SCENARIO", "ok"),
        ("FAKE_CODEX_NO_SANDBOX", "SECRET\nbwrap: No permission"),
    ];
    for level in [vec![], vec![(LEVEL, json!("read_only"))]] {
        for more in [vec![], vec![(OPTION, json!("refuse"))]] {
            let options = [level.clone(), more].concat();
            let ended = run(folder.path(), &env, &options, None).await;
            let (reason, message) = ended.outcome.unwrap_err();
            assert_eq!(reason, AgentWrapperErrorReason::NotStarted);
            assert!(
                message.ends_with("the sandbox cannot start: bwrap: No permission"),
                "{message}"
            );
            assert_eq!(ended.programs.len(), 1, "only the test");
        }
        let without = vec![(OPTION, json!("run_without_sandbox"))];
        let options = [level, without].concat();
        let ended = run(folder.path(), &env, &options, None).await;
        assert_eq!(ended.outcome, Ok(()));
        let [test, run] = &ended.programs[..] else {
            panic!("{:?}", ended.programs)
        };
        assert_eq!(test[0], "sandbox");
        let run = run.join(" ");
        assert!(run.contains(" --sandbox danger-full-access "), "{run}");
        assert!(!run.contains("permissions"), "{run}");
    }
}
