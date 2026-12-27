//! Reuse production adapter assertions; all subprocesses below are explicitly synthetic.
#![cfg(all(feature = "codex", target_os = "linux", target_arch = "x86_64"))]
#[path = "c1_codex_stream_exec_adapter.rs"]
mod adapter;
#[path = "c3_explicit_cancellation.rs"]
mod cancel;
include!("support/cargo_profile.rs");
#[path = "c2_codex_stream_exec_parity.rs"]
mod parity;
#[path = "c1_codex_exec_policy.rs"]
mod policy;

use agent_api::{
    backends::codex::{CodexBackend, CodexBackendConfig},
    AgentWrapperBackend, AgentWrapperEventKind, AgentWrapperRunRequest,
};
use std::{path::PathBuf, time::Duration};

#[test]
fn pinned_upstream_grammar_and_applicability() {
    let snapshot: serde_json::Value = serde_json::from_str(include_str!(
        "../../../cli_manifests/codex/snapshots/0.156.1/x86_64-unknown-linux-musl.json"
    ))
    .unwrap();
    let binary = &snapshot["binary"];
    assert_eq!(binary["semantic_version"], "0.156.1");
    assert_eq!(binary["target_triple"], "x86_64-unknown-linux-musl");
    assert_eq!(
        binary["sha256"],
        "0b2e9301d6100dddda3b9d5c80ebaeaa3a2f1962388f2f36f6b96a9f08b1f33f"
    );
    let exec = snapshot["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["path"] == serde_json::json!(["exec"]))
        .unwrap();
    assert!(exec["flags"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["long"] == "--json"));
    assert_eq!(std::env::consts::ARCH, "x86_64");
}

/// Exec carries new and resumed sessions. The stand-in refuses the other kind.
const EXEC_SESSIONS: [Option<&str>; 2] = [None, Some("0199bbbb-0000-7000-8000-000000000001")];
const RESUME: &str = "agent_api.session.resume.v1";
const FORK: &str = "agent_api.session.fork.v1";

fn request(session: Option<&str>) -> AgentWrapperRunRequest {
    let mut request = AgentWrapperRunRequest {
        prompt: "depth-core-prompt".into(),
        ..Default::default()
    };
    if let Some(id) = session {
        request
            .extensions
            .insert(RESUME.into(), serde_json::json!({"selector":"id","id":id}));
    }
    request
}

async fn fixture(
    large: bool,
    cwd: Option<&std::path::Path>,
    session: Option<&str>,
) -> (
    Vec<agent_api::AgentWrapperEvent>,
    agent_api::AgentWrapperCompletion,
) {
    let mut config = CodexBackendConfig {
        binary: Some(fixture_binary("fake_codex_depth_core")),
        ..Default::default()
    };
    config.env.insert(
        "DEPTH_CORE_EXPECT_SESSION".into(),
        session.unwrap_or("new").into(),
    );
    if large {
        config.env.insert("DEPTH_CORE_LARGE".into(), "1".into());
    }
    if let Some(cwd) = cwd {
        config
            .env
            .insert("DEPTH_CORE_EXPECT_CWD".into(), cwd.to_str().unwrap().into());
        config.env.insert(
            "DEPTH_CORE_CREDENTIAL".into(),
            "SYNTHETIC_DEPTH_CREDENTIAL".into(),
        );
    }
    let handle = CodexBackend::new(config)
        .run(AgentWrapperRunRequest {
            working_dir: cwd.map(Into::into),
            ..request(session)
        })
        .await
        .unwrap();
    let mut events = handle.events;
    tokio::time::timeout(Duration::from_secs(5), async move {
        let collect = async {
            let mut seen = vec![];
            while let Some(e) = std::future::poll_fn(|cx| events.as_mut().poll_next(cx)).await {
                seen.push(e);
            }
            seen
        };
        let (seen, result) = tokio::join!(collect, handle.completion);
        let result = result.unwrap();
        assert!(result.status.success());
        (seen, result)
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn credential_sentinel_is_not_projected() {
    let cwd = tempfile::tempdir().unwrap();
    let parent = std::env::var_os("DEPTH_CORE_CREDENTIAL");
    for session in EXEC_SESSIONS {
        let (seen, result) = fixture(false, Some(cwd.path()), session).await;
        // The lines that carried it were seen and reported, only without their contents.
        let errors: Vec<_> = seen
            .iter()
            .filter(|e| e.kind == AgentWrapperEventKind::Error)
            .map(|e| (e.channel.as_deref(), e.message.as_deref()))
            .collect();
        assert!(errors
            .iter()
            .all(|(channel, message)| *channel == Some("error")
                && message.is_some_and(|message| !message.is_empty())));
        // Codex's own words are never passed on. A resumed run holds its `error` event back.
        let own = (Some("error"), Some("codex stream error (details redacted)"));
        let reported = errors.iter().filter(|error| **error == own).count();
        assert_eq!(reported, if session.is_none() { 5 } else { 4 }, "{seen:?}");
        // The line that is not JSON is the only other error. JSON nobody can read is kept as unknown:
        // a type nobody knows, a `thread.started` without its id, and the ordinary unknown event.
        assert_eq!(errors.len(), reported + 1, "{seen:?}");
        let unknown = seen
            .iter()
            .filter(|e| e.kind == AgentWrapperEventKind::Unknown);
        let unknown: Vec<_> = unknown.map(|e| e.message.as_deref()).collect();
        assert_eq!(
            unknown,
            [
                Some("unknown codex event: depth.future.leak"),
                Some("codex event with an unexpected shape: thread.started"),
                Some("unknown codex event: depth.future.unknown"),
            ],
            "{seen:?}"
        );
        assert!(seen
            .iter()
            .any(|e| e.kind == AgentWrapperEventKind::ToolResult));
        assert!(!format!("{seen:?}").contains("SYNTHETIC_DEPTH_CREDENTIAL"));
        assert!(!format!("{result:?}").contains("SYNTHETIC_DEPTH_CREDENTIAL"));
        assert_eq!(std::env::var_os("DEPTH_CORE_CREDENTIAL"), parent);
        assert_eq!(std::fs::read_dir(cwd.path()).unwrap().count(), 0);
    }
}
#[tokio::test]
async fn projected_text_is_bounded() {
    for session in EXEC_SESSIONS {
        let (seen, result) = fixture(true, None, session).await;
        let text: Vec<_> = seen.iter().filter_map(|e| e.text.as_ref()).collect();
        assert!(text.len() > 1 && text.iter().all(|s| s.len() <= 65_536));
        assert_eq!(text.iter().map(|s| s.len()).sum::<usize>(), 131_072);
        // Facts that do not fit are dropped, visibly.
        let tool = seen
            .iter()
            .find(|e| e.kind == AgentWrapperEventKind::ToolResult)
            .expect("the oversized tool event is still reported");
        assert_eq!(
            tool.data,
            Some(serde_json::json!({"dropped":{"reason":"oversize"}}))
        );
        for e in &seen {
            assert!(e.message.as_ref().map_or(true, |s| s.len() <= 4_096));
            assert!(e
                .data
                .as_ref()
                .map_or(true, |d| serde_json::to_vec(d).unwrap().len() <= 65_536));
        }
        let answer = result.final_text.expect("final text");
        assert!(answer.len() <= 65_536 && answer.ends_with("(truncated)"));
    }
}
#[tokio::test]
async fn stdin_prompt_and_unknown_event_are_handled() {
    for session in EXEC_SESSIONS {
        let (seen, result) = fixture(false, None, session).await;
        assert_eq!(result.final_text.as_deref(), Some("depth-result"));
        let text = seen
            .iter()
            .position(|e| e.kind == AgentWrapperEventKind::TextOutput)
            .unwrap();
        let unknown = seen
            .iter()
            .position(|e| {
                matches!(
                    e.kind,
                    AgentWrapperEventKind::Unknown | AgentWrapperEventKind::Error
                )
            })
            .expect("unknown event is reported");
        assert!(unknown < text);
        assert_eq!(seen.last().unwrap().kind, AgentWrapperEventKind::Status);
        assert!(seen[..text]
            .iter()
            .any(|e| e.kind == AgentWrapperEventKind::Status));
        assert!(seen
            .iter()
            .any(|e| format!("{e:?}").contains("0199bbbb-0000-7000-8000-000000000001")));
    }
}
#[tokio::test]
async fn spawn_and_timeout_are_distinct() {
    let missing = tempfile::tempdir().unwrap();
    for session in EXEC_SESSIONS {
        let handle = CodexBackend::new(CodexBackendConfig {
            binary: Some(missing.path().join("absent")),
            ..Default::default()
        })
        .run(request(session))
        .await
        .unwrap();
        let mut events = handle.events;
        let drain = async {
            while std::future::poll_fn(|cx| events.as_mut().poll_next(cx))
                .await
                .is_some()
            {}
        };
        let (_, spawn) = tokio::join!(drain, handle.completion);
        let spawn = format!("{}", spawn.unwrap_err());
        assert!(spawn.contains("spawn"), "{session:?}: {spawn}");
        let run = CodexBackend::new(CodexBackendConfig {
            binary: Some(fixture_binary("fake_codex_stream_exec_scenarios_agent_api")),
            env: [
                ("FAKE_CODEX_SCENARIO".into(), "block_until_killed".into()),
                (
                    "FAKE_CODEX_EXPECT_SESSION".into(),
                    session.unwrap_or("new").into(),
                ),
            ]
            .into(),
            ..Default::default()
        })
        .run_control(AgentWrapperRunRequest {
            timeout: Some(Duration::from_millis(400)),
            ..request(session)
        })
        .await
        .unwrap();
        let settlement = run.cancel.process_settlement().unwrap();
        let mut events = run.handle.events;
        let drain = async {
            while std::future::poll_fn(|cx| events.as_mut().poll_next(cx))
                .await
                .is_some()
            {}
        };
        let (_, timeout) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(drain, run.handle.completion)
        })
        .await
        .unwrap();
        let timeout = format!("{}", timeout.unwrap_err());
        assert!(timeout.contains("timeout"));
        assert_ne!(spawn, timeout);
        // Running out of time stops the program and waits for it.
        let observed = settlement.await;
        assert_eq!(observed.closed_before_any_spawn, Some(false));
        let waits = observed.observations.unwrap();
        // The test of the sandbox comes first, where there is one.
        assert_eq!(waits.len(), if cfg!(windows) { 1 } else { 2 });
        let run = waits.last().unwrap();
        assert!(run.status.is_some_and(|status| !status.success()));
    }
}

/// A run that names no limit of its own ends at the configured one, and one that names a limit, or
/// none at all, does not.
#[tokio::test]
async fn the_configured_time_limit_applies_unless_the_request_names_its_own() {
    for session in EXEC_SESSIONS {
        for (scenario, default, own, ends) in [
            ("block_until_killed", 400, None, false),
            ("ok", 1, Some(Duration::from_secs(20)), true),
            ("ok", 1, Some(Duration::ZERO), true),
        ] {
            let run = CodexBackend::new(CodexBackendConfig {
                binary: Some(fixture_binary("fake_codex_stream_exec_scenarios_agent_api")),
                default_timeout: Some(Duration::from_millis(default)),
                env: [
                    ("FAKE_CODEX_SCENARIO".into(), scenario.into()),
                    (
                        "FAKE_CODEX_EXPECT_SESSION".into(),
                        session.unwrap_or("new").into(),
                    ),
                ]
                .into(),
                ..Default::default()
            })
            .run(AgentWrapperRunRequest {
                timeout: own,
                ..request(session)
            })
            .await
            .unwrap();
            let mut events = run.events;
            let drain = async {
                while std::future::poll_fn(|cx| events.as_mut().poll_next(cx))
                    .await
                    .is_some()
                {}
            };
            let ended = async { tokio::join!(drain, run.completion).1 };
            let ended = tokio::time::timeout(Duration::from_secs(10), ended)
                .await
                .expect("the run ends");
            match ended {
                Ok(done) => assert!(ends && done.status.success(), "{session:?} {own:?}"),
                Err(error) => {
                    assert!(
                        !ends && error.to_string().contains("timeout"),
                        "{own:?}: {error}"
                    );
                }
            }
        }
    }
}

/// Keeping the event stream holds the result back, also once the program itself has ended.
#[tokio::test]
async fn completion_waits_for_the_kept_event_stream() {
    for session in EXEC_SESSIONS {
        let run = CodexBackend::new(CodexBackendConfig {
            binary: Some(fixture_binary("fake_codex_depth_core")),
            env: [(
                "DEPTH_CORE_EXPECT_SESSION".into(),
                session.unwrap_or("new").into(),
            )]
            .into(),
            ..Default::default()
        })
        .run_control(request(session))
        .await
        .unwrap();
        let (mut events, mut completion) = (run.handle.events, run.handle.completion);
        let ended = run.cancel.process_settlement().unwrap();
        tokio::time::timeout(Duration::from_secs(5), ended)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_millis(200), &mut completion)
            .await
            .expect_err("the result arrived before its events were read");
        while std::future::poll_fn(|cx| events.as_mut().poll_next(cx))
            .await
            .is_some()
        {}
        let result = tokio::time::timeout(Duration::from_secs(5), completion)
            .await
            .unwrap();
        assert!(result.unwrap().status.success());
    }
}

#[path = "depth_ci_core/programs.rs"]
mod programs;

fn fixture_binary(name: &str) -> PathBuf {
    cargo_profile_dir().join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn marker_backend(marker: &std::path::Path) -> CodexBackend {
    CodexBackend::new(CodexBackendConfig {
        binary: Some(fixture_binary("fake_codex_depth_core")),
        env: [(
            "DEPTH_CORE_SPAWN_MARKER".into(),
            marker.to_str().unwrap().into(),
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    })
}

#[tokio::test]
async fn valid_request_observes_spawn_marker() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("spawned");
    let handle = marker_backend(&marker)
        .run(AgentWrapperRunRequest {
            prompt: "depth-core-prompt".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let mut events = handle.events;
    let drain = async {
        while std::future::poll_fn(|cx| events.as_mut().poll_next(cx))
            .await
            .is_some()
        {}
    };
    let (_, completion) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(drain, handle.completion)
    })
    .await
    .unwrap();
    assert!(completion.unwrap().status.success());
    assert_eq!(std::fs::read(&marker).unwrap(), b"spawned");
}

/// Every kind of run is refused for the same reason, and no program is started for any of them.
async fn refuses_without_spawning(
    change: impl Fn(&mut AgentWrapperRunRequest),
    expected: impl Fn(&agent_api::AgentWrapperError) -> bool,
) {
    let last = || serde_json::json!({"selector":"last"});
    let id = || serde_json::json!({"selector":"id","id":"0199bbbb-0000-7000-8000-000000000001"});
    for session in [
        None,
        Some((RESUME, last())),
        Some((RESUME, id())),
        Some((FORK, last())),
        Some((FORK, id())),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("spawned");
        let mut refused = request(None);
        if let Some((key, selector)) = session.clone() {
            refused.extensions.insert(key.into(), selector);
        }
        change(&mut refused);
        let err = marker_backend(&marker).run(refused).await.unwrap_err();
        assert!(expected(&err), "{session:?}: {err:?}");
        // Allow a wrongly started child to run its first instruction before observing absence.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!marker.exists(), "{session:?}: started the executable");
    }
}

#[tokio::test]
async fn empty_prompt_rejection_does_not_spawn() {
    refuses_without_spawning(
        |request| request.prompt = "   ".into(),
        |err| matches!(err, agent_api::AgentWrapperError::InvalidRequest { .. }),
    )
    .await;
}

#[tokio::test]
async fn invalid_extension_type_rejection_does_not_spawn() {
    refuses_without_spawning(
        |request| {
            request.extensions.insert(
                "agent_api.exec.non_interactive".into(),
                serde_json::json!("true"),
            );
        },
        |err| matches!(err, agent_api::AgentWrapperError::InvalidRequest { .. }),
    )
    .await;
}

#[tokio::test]
async fn unknown_extension_rejection_does_not_spawn() {
    refuses_without_spawning(
        |request| {
            request.extensions.insert(
                "backend.codex.exec.unknown_key".into(),
                serde_json::json!(true),
            );
        },
        |err| {
            matches!(err, agent_api::AgentWrapperError::UnsupportedCapability { capability, .. }
            if capability == "backend.codex.exec.unknown_key")
        },
    )
    .await;
}
