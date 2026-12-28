//! What the programs of a one-shot run are given, and when their output and their exit count.
use super::{fixture_binary, request, EXEC_SESSIONS};
use agent_api::{
    backends::codex::{CodexBackend, CodexBackendConfig},
    AgentWrapperBackend, AgentWrapperEvent, AgentWrapperEventKind,
};
use futures_util::StreamExt;
use std::{path::Path, time::Duration};

fn config(scenario: &str, session: Option<&str>) -> CodexBackendConfig {
    CodexBackendConfig {
        binary: Some(fixture_binary("fake_codex_stream_exec_scenarios_agent_api")),
        env: [
            ("FAKE_CODEX_SCENARIO".into(), scenario.into()),
            (
                "FAKE_CODEX_EXPECT_SESSION".into(),
                session.unwrap_or("new").into(),
            ),
        ]
        .into(),
        ..Default::default()
    }
}
fn path(path: &Path) -> String {
    path.to_str().unwrap().into()
}

/// Asking for one more folder first starts programs that find out whether Codex takes it. They must
/// be the same program, for the same home, folder and environment, or their answer is about another.
#[tokio::test]
async fn every_program_of_a_run_is_given_the_same_context() {
    // Codex 0.156.1 cannot list its features as JSON, so it is asked once more for the text.
    let runs = EXEC_SESSIONS.map(|session| [(session, false), (session, true)]);
    for (session, text) in runs.into_iter().flatten() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for name in ["work", "extra", "home"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
        let log = root.join("programs");
        let mut config = config("ok", session);
        config.codex_home = Some(root.join("configured-home"));
        config.env.extend([
            ("FAKE_CODEX_PROGRAM_LOG".into(), path(&log)),
            ("FAKE_CODEX_PROBE_VALUE".into(), "configured".into()),
        ]);
        if text {
            let as_text = ("FAKE_CODEX_FEATURES_AS_TEXT".into(), "1".into());
            config.env.extend([as_text]);
        }
        let binary = config.binary.clone().unwrap().canonicalize().unwrap();
        let mut request = request(session);
        request.working_dir = Some(root.join("work"));
        request.env.extend([
            ("CODEX_HOME".into(), path(&root.join("home"))),
            ("FAKE_CODEX_PROBE_VALUE".into(), "requested".into()),
        ]);
        request.extensions.insert(
            "agent_api.exec.add_dirs.v1".into(),
            serde_json::json!({"dirs":["../extra"]}),
        );
        let run = CodexBackend::new(config)
            .run_control(request)
            .await
            .unwrap();
        let settlement = run.cancel.process_settlement().unwrap();
        let (_, completion) =
            tokio::join!(run.handle.events.collect::<Vec<_>>(), run.handle.completion);
        assert!(completion.unwrap().status.success());
        let programs: Vec<serde_json::Value> = std::fs::read_to_string(log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let asked: Vec<_> = programs
            .iter()
            .map(|p| p["asked"].as_str().unwrap())
            .collect();
        let lists = vec!["features"; 1 + usize::from(text)];
        // Windows has no test of the sandbox.
        let sandbox = vec!["sandbox"; usize::from(!cfg!(windows))];
        let probes = [sandbox, vec!["--version"], lists, vec!["--help"]].concat();
        assert_eq!(asked[..asked.len() - 1], probes, "{asked:?}");
        for program in &programs {
            assert_eq!(program["program"], path(&binary));
            assert_eq!(program["cwd"], path(&root.join("work")));
            assert_eq!(program["home"], path(&root.join("home")));
            assert_eq!(program["own"], "requested");
        }
        // Each of them was waited for, not only the run itself.
        let exits = settlement.await.observations.unwrap();
        assert_eq!(exits.len(), programs.len());
        let failed = exits.iter().filter(|exit| !exit.status.unwrap().success());
        assert_eq!(failed.count(), usize::from(text));
    }
}

/// A reader that stops makes the program wait. Nothing is dropped, and nothing piles up.
#[tokio::test]
async fn unread_output_holds_the_program_back_and_is_not_lost() {
    const LINES: usize = 4_000;
    for session in EXEC_SESSIONS {
        let dir = tempfile::tempdir().unwrap();
        let progress = dir.path().join("progress");
        let mut config = config("flood", session);
        config
            .env
            .insert("FAKE_CODEX_PROGRESS_FILE".into(), path(&progress));
        let mut run = CodexBackend::new(config)
            .run(request(session))
            .await
            .unwrap();
        let first = run.events.next().await;
        assert!(first.is_some());
        let written = || -> usize {
            let text = std::fs::read_to_string(&progress).unwrap_or_default();
            text.parse().unwrap_or(0)
        };
        let stalled = async {
            let mut before = written();
            loop {
                tokio::time::sleep(Duration::from_millis(400)).await;
                let now = written();
                if now > 0 && now == before {
                    return now;
                }
                before = now;
            }
        };
        let stalled = tokio::time::timeout(Duration::from_secs(20), stalled)
            .await
            .expect("the program is held back");
        assert!(
            stalled < LINES / 4,
            "{session:?}: {stalled} lines were taken"
        );
        let (events, completion) = tokio::time::timeout(Duration::from_secs(30), async {
            tokio::join!(run.events.collect::<Vec<_>>(), run.completion)
        })
        .await
        .expect("the run goes on once its output is read");
        assert!(completion.unwrap().status.success());
        let texts = |event: &AgentWrapperEvent| event.text.as_ref().map(|text| text[..4].parse());
        let order: Vec<usize> = events
            .iter()
            .filter_map(texts)
            .map(Result::unwrap)
            .collect();
        assert!(order.into_iter().eq(1..=LINES), "{session:?}");
    }
}

/// The end of the output is not the end of the program: its exit decides, and is waited for.
#[cfg(unix)]
#[tokio::test]
async fn a_result_follows_the_exit_of_its_program_and_not_the_end_of_its_output() {
    for session in EXEC_SESSIONS {
        for status in [0, 7] {
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("exiting");
            let mut config = config("closes_its_output_first", session);
            config.env.extend([
                ("FAKE_CODEX_EXIT_MARKER".into(), path(&marker)),
                ("FAKE_CODEX_EXIT_STATUS".into(), status.to_string()),
            ]);
            let run = CodexBackend::new(config)
                .run_control(request(session))
                .await
                .unwrap();
            let settlement = run.cancel.process_settlement().unwrap();
            let mut events = run.handle.events;
            let mut ended = false;
            let reads = async {
                // The last thing the program says arrives while it still runs.
                while let Some(event) = events.next().await {
                    let plain = event.kind == AgentWrapperEventKind::Status && event.data.is_none();
                    ended |= plain && !marker.exists();
                }
            };
            let (_, completion) = tokio::join!(reads, run.handle.completion);
            assert!(ended, "{session:?}: the end of the turn was reported late");
            assert!(
                marker.exists(),
                "{session:?}: the program was still running"
            );
            match completion {
                Ok(completion) => assert_eq!((completion.status.code(), status), (Some(0), 0)),
                Err(error) => {
                    assert_ne!(status, 0, "{error}");
                    assert!(
                        error.to_string().contains("codex exited non-zero"),
                        "{error}"
                    );
                }
            }
            let observed = futures_util::FutureExt::now_or_never(settlement)
                .expect("the exit was read before the result arrived");
            let exits = observed.observations.unwrap();
            assert_eq!(exits.len(), if cfg!(windows) { 1 } else { 2 });
            let run = exits.last().unwrap();
            assert_eq!(run.status.unwrap().code(), Some(status));
        }
    }
}
