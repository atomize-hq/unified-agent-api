#![cfg(all(unix, feature = "codex", feature = "claude_code"))]
//! Why a run failed, and what it lost on the way. The programs are small scripts, so that each one says
//! or does exactly one thing.
#[path = "support/fake_sandbox_claude.rs"]
mod fake_sandbox;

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
    std::fs::write(
        &binary,
        format!("#!/bin/bash\n[ \"$1\" = sandbox ] && exit 0\ncat > /dev/null\n{body}\n"),
    )
    .unwrap();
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
    fake_sandbox::claude(ClaudeCodeBackendConfig {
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

const CLAUDE_STARTED: &str = r#"echo '{"type":"system","subtype":"init","session_id":"s"}'"#;
const CLAUDE_ANSWER: &str = r#"echo '{"type":"assistant","session_id":"s","parent_tool_use_id":null,"message":{"content":[{"type":"text","text":"done"}]}}'
echo '{"type":"result","subtype":"success","is_error":false,"session_id":"s","result":"done","modelUsage":{"m":{"inputTokens":1,"cacheReadInputTokens":4,"cacheCreationInputTokens":0,"outputTokens":3,"thinkingTokens":2}}}'"#;

/// The provider's refusal comes as a message with one of Claude Code's own words, and then as a result.
#[tokio::test]
async fn a_failed_claude_run_says_why() {
    let refused = |word: &str| {
        format!(
            "{CLAUDE_STARTED}\necho '{{\"type\":\"assistant\",\"session_id\":\"s\",\"parent_tool_use_id\":null,\"error\":\"{word}\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"SECRET\"}}]}}}}'\n\
             echo '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":true,\"session_id\":\"s\",\"result\":\"SECRET\"}}'\nexit 1"
        )
    };
    let ended = |subtype: &str| {
        format!(
            "{CLAUDE_STARTED}\necho '{{\"type\":\"result\",\"subtype\":\"{subtype}\",\"is_error\":true,\"session_id\":\"s\",\"errors\":[\"SECRET\"]}}'\nexit 1"
        )
    };
    let cases = [
        (refused("authentication_failed"), Reason::SignIn),
        (refused("oauth_org_not_allowed"), Reason::SignIn),
        (refused("rate_limit"), Reason::UsageLimit),
        (refused("billing_error"), Reason::UsageLimit),
        (refused("model_not_found"), Reason::RejectedModel),
        (refused("server_error"), Reason::Other),
        (refused("a_new_word"), Reason::Other),
        (ended("error_during_execution"), Reason::Other),
        (ended("error_max_turns"), Reason::Other),
        // What it got over is not why it failed in the end.
        (
            refused("rate_limit").replace("exit 1", &ended("error_during_execution")),
            Reason::Other,
        ),
        (format!("{CLAUDE_STARTED}\nkill -9 $$"), Reason::Crashed),
        (format!("{CLAUDE_STARTED}\nexit 1"), Reason::Other),
        // It says nothing at all about how the run went.
        (format!("{CLAUDE_STARTED}\nexit 0"), Reason::Other),
    ];
    for (body, expected) in cases {
        let home = tempfile::tempdir().unwrap();
        let backend = claude(home.path(), program(home.path(), &body));
        let ended = run(&backend, request(home.path())).await;
        let (reason, message) = why(&ended);
        assert_eq!(reason, expected, "{body}");
        let last = ended.0.last().unwrap();
        assert_eq!(last.message.as_ref(), Some(&message), "{body}");
        let errors = ended.0.iter().filter(|event| event.kind == Kind::Error);
        assert_eq!(errors.count(), 1, "{body}");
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
        std::fs::write(
            &binary,
            format!("#!/bin/bash\n[ \"$1\" = sandbox ] && exit 0\n{body}\n"),
        )
        .unwrap();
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
    const LOST: &str = "echo 'SECRET {'\nprintf 'SECRET \\377\\n'";
    for (started, answer, is_codex) in [
        (STARTED, ANSWER, true),
        (CLAUDE_STARTED, CLAUDE_ANSWER, false),
    ] {
        for (lost, count) in [(LOST, 2), ("", 0)] {
            let home = tempfile::tempdir().unwrap();
            let binary = program(home.path(), &format!("{started}\n{lost}\n{answer}"));
            let backend: Box<dyn AgentWrapperBackend> = if is_codex {
                Box::new(codex(home.path(), binary))
            } else {
                Box::new(claude(home.path(), binary))
            };
            let (events, completion) = run(&*backend, request(home.path())).await;
            let errors = events.iter().filter(|event| event.kind == Kind::Error);
            assert_eq!(errors.count(), count, "{events:?}");
            assert!(!format!("{events:?}").contains("SECRET"));
            let check = |completion: AgentWrapperCompletion| {
                assert_eq!(completion.lost_events, count as u64);
                assert_eq!(completion.final_text.as_deref(), Some("done"));
                assert_eq!(completion.usage.unwrap().input_tokens, 5);
            };
            check(completion.unwrap());

            // Also for a caller that never listened.
            let run = backend.run(request(home.path())).await.unwrap();
            drop(run.events);
            check(run.completion.await.unwrap());
        }
    }
}

/// Claude Code does not wait for its reader. This one leaves the rest of its output behind when nobody
/// has taken it after a second, as the real one does.
#[tokio::test]
async fn a_caller_that_reads_late_gets_all_of_claude_code() {
    let body = format!(
        "{CLAUDE_STARTED}\n(\nfor i in $(seq 4000); do\n\
         echo '{{\"type\":\"system\",\"subtype\":\"status\",\"session_id\":\"s\",\"fill\":\"0123456789012345678901234567890123456789\"}}'\n\
         done\n{CLAUDE_ANSWER}\n) &\nwriter=$!\n\
         for _ in 1 2 3 4 5 6 7 8 9 10; do sleep 0.1; kill -0 $writer 2>/dev/null || exit 0; done\n\
         kill $writer\nexit 0"
    );
    let home = tempfile::tempdir().unwrap();
    let backend = claude(home.path(), program(home.path(), &body));
    let run = backend.run(request(home.path())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
    let completion = completion.unwrap();
    assert_eq!(completion.lost_events, 0);
    assert_eq!(completion.final_text.as_deref(), Some("done"));
    let told = Some("system status");
    let status = events
        .iter()
        .filter(|event| event.message.as_deref() == told);
    assert_eq!(status.count(), 4000);
}
