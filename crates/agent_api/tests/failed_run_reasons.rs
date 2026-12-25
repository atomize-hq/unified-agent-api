#![cfg(all(unix, feature = "codex", feature = "claude_code"))]
//! Why a run failed, and what it lost on the way. The programs are small scripts, so that each one says
//! or does exactly one thing.
use std::{os::unix::fs::PermissionsExt, path::Path, time::Duration};

use agent_api::{
    backends::{
        claude_code::{ClaudeCodeBackend, ClaudeCodeBackendConfig},
        codex::{CodexBackend, CodexBackendConfig},
    },
    AgentWrapperBackend, AgentWrapperCompletion, AgentWrapperError,
    AgentWrapperErrorReason as Reason, AgentWrapperEvent, AgentWrapperEventKind as Kind,
    AgentWrapperRunRequest,
};
use futures_util::StreamExt;

const STARTED: &str = r#"echo '{"type":"thread.started","thread_id":"t"}'
echo '{"type":"turn.started"}'"#;
/// Codex also writes its answer to the file its caller names.
const ANSWER: &str = r#"while [ $# -gt 0 ]; do
  if [ "$1" = --output-last-message ]; then printf done > "$2"; fi
  shift
done
echo '{"type":"item.completed","item":{"id":"i","type":"agent_message","text":"done"}}'
echo '{"type":"turn.completed","usage":{"input_tokens":5,"cached_input_tokens":4,"output_tokens":3,"reasoning_output_tokens":2}}'"#;

fn program(home: &Path, body: &str) -> std::path::PathBuf {
    let binary = home.join("agent");
    std::fs::write(&binary, format!("#!/bin/bash\ncat > /dev/null\n{body}\n")).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    binary
}
fn codex(home: &Path, binary: std::path::PathBuf) -> CodexBackend {
    CodexBackend::new(CodexBackendConfig {
        binary: Some(binary),
        codex_home: Some(home.join("codex")),
        ..Default::default()
    })
}
fn claude(home: &Path, binary: std::path::PathBuf) -> ClaudeCodeBackend {
    ClaudeCodeBackend::new(ClaudeCodeBackendConfig {
        binary: Some(binary),
        claude_home: Some(home.join("claude")),
        ..Default::default()
    })
}
fn request(home: &Path) -> AgentWrapperRunRequest {
    AgentWrapperRunRequest {
        prompt: "hello".into(),
        working_dir: Some(home.to_owned()),
        timeout: Some(Duration::from_secs(20)),
        ..Default::default()
    }
}
type Ended = (
    Vec<AgentWrapperEvent>,
    Result<AgentWrapperCompletion, AgentWrapperError>,
);
async fn run(backend: &dyn AgentWrapperBackend, request: AgentWrapperRunRequest) -> Ended {
    let run = backend.run(request).await.unwrap();
    tokio::join!(run.events.collect::<Vec<_>>(), run.completion)
}
fn why((events, completion): &Ended) -> (Reason, String) {
    let Err(AgentWrapperError::Backend { message, reason }) = completion else {
        panic!("{completion:?}");
    };
    assert!(
        !format!("{events:?}{message}").contains("SECRET"),
        "{events:?}"
    );
    (*reason, message.clone())
}

#[tokio::test]
async fn a_failed_codex_run_says_why() {
    let report = |text: &str| {
        format!(
            "{STARTED}\necho '{{\"type\":\"error\",\"message\":\"{text}\"}}'\n\
             echo '{{\"type\":\"turn.failed\",\"error\":{{\"message\":\"{text}\"}}}}'"
        )
    };
    let cases = [
        (
            report("unexpected status 401 Unauthorized: SECRET") + "\nexit 1",
            Reason::SignIn,
        ),
        (
            report("You have hit your usage limit. SECRET") + "\nexit 1",
            Reason::UsageLimit,
        ),
        (
            report("model_not_found SECRET") + "\nexit 1",
            Reason::RejectedModel,
        ),
        (report("something else SECRET") + "\nexit 1", Reason::Other),
        (
            report("something else SECRET") + "\nkill -9 $$",
            Reason::Crashed,
        ),
        // An early failure that Codex got over is not why the run failed in the end.
        (
            format!(
                "{}\n{}\nexit 1",
                report("401 Unauthorized"),
                report("stream lost")
            ),
            Reason::Other,
        ),
        (format!("{STARTED}\nkill -9 $$"), Reason::Crashed),
        ("echo SECRET >&2\nexit 7".into(), Reason::Crashed),
        // The line that nobody could read may have said it.
        (
            format!("{STARTED}\necho 'SECRET {{'\nexit 1"),
            Reason::Other,
        ),
    ];
    for (body, expected) in cases {
        let home = tempfile::tempdir().unwrap();
        let backend = codex(home.path(), program(home.path(), &body));
        let ended = run(&backend, request(home.path())).await;
        let (reason, message) = why(&ended);
        assert_eq!(reason, expected, "{body}");
        // The last event says it in the same words.
        assert_eq!(
            ended.0.last().unwrap().message.as_ref(),
            Some(&message),
            "{body}"
        );
    }
}

/// The client itself gives up on output it cannot read. That is no crash of Codex.
#[tokio::test]
async fn a_session_list_that_nobody_can_read_is_no_crash_but_a_closed_connection_is() {
    for (list, expected) in [
        ("echo 'SECRET {'\ncat >/dev/null", Reason::Other),
        ("exit 0", Reason::Crashed),
    ] {
        let body = format!(
            "[[ \"$*\" == *app-server* ]] || exit 9\nread -r _\necho '{{\"id\":1,\"result\":{{}}}}'\nread -r _\n{list}"
        );
        let home = tempfile::tempdir().unwrap();
        let binary = program(home.path(), "");
        std::fs::write(&binary, format!("#!/bin/bash\n{body}\n")).unwrap();
        let backend = codex(home.path(), binary);
        let mut request = request(home.path());
        let last = serde_json::json!({"selector": "last"});
        let resume = "agent_api.session.resume.v1".to_string();
        request.extensions.insert(resume, last);
        let (reason, message) = why(&run(&backend, request).await);
        assert_eq!(reason, expected, "{list}");
        assert_eq!(message, "codex app-server rpc error");
    }
}

#[tokio::test]
async fn both_agents_tell_a_failed_start_a_timeout_a_cancel_and_a_kill_apart() {
    for (body, expected) in [
        (None, Reason::NotStarted),
        (Some("sleep 30"), Reason::TimedOut),
        (Some("sleep 30"), Reason::Cancelled),
        (Some("kill -9 $$"), Reason::Crashed),
    ] {
        let home = tempfile::tempdir().unwrap();
        let binary = match body {
            Some(body) => program(home.path(), body),
            None => home.path().join("no-such-program"),
        };
        let backends: [Box<dyn AgentWrapperBackend>; 2] = [
            Box::new(codex(home.path(), binary.clone())),
            Box::new(claude(home.path(), binary)),
        ];
        for backend in backends {
            let mut request = request(home.path());
            if expected == Reason::TimedOut {
                request.timeout = Some(Duration::from_millis(300));
            }
            let run = backend.run_control(request).await.unwrap();
            if expected == Reason::Cancelled {
                tokio::time::sleep(Duration::from_millis(100)).await;
                run.cancel.cancel();
            }
            let ended = tokio::join!(run.handle.events.collect::<Vec<_>>(), run.handle.completion);
            assert_eq!(why(&ended).0, expected, "{:?}", backend.kind());
        }
    }
}

/// Neither line can be read. The second is not even text. Everything after them still counts.
#[tokio::test]
async fn lost_lines_are_counted_and_cost_nothing_else() {
    let body = format!("{STARTED}\necho 'SECRET {{'\nprintf 'SECRET \\377\\n'\n{ANSWER}");
    let home = tempfile::tempdir().unwrap();
    let backend = codex(home.path(), program(home.path(), &body));
    let (events, completion) = run(&backend, request(home.path())).await;
    let errors = events.iter().filter(|event| event.kind == Kind::Error);
    assert_eq!(errors.count(), 2, "{events:?}");
    assert!(!format!("{events:?}").contains("SECRET"));
    let check = |completion: AgentWrapperCompletion| {
        assert_eq!(completion.lost_events, 2);
        assert_eq!(completion.final_text.as_deref(), Some("done"));
        assert_eq!(completion.usage.unwrap().input_tokens, 5);
    };
    check(completion.unwrap());

    // Also for a caller that never listened.
    let run = backend.run(request(home.path())).await.unwrap();
    drop(run.events);
    check(run.completion.await.unwrap());

    let whole = codex(
        home.path(),
        program(home.path(), &format!("{STARTED}\n{ANSWER}")),
    );
    let (_, completion) = self::run(&whole, request(home.path())).await;
    assert_eq!(completion.unwrap().lost_events, 0);
}
