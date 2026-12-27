#![cfg(all(unix, feature = "codex", feature = "claude_code"))]
//! A process that the agent leaves behind can hold the agent's output open after the agent is gone.
//! The run ends anyway, and the caller still gets all that the agent said.
#[path = "support/fake_sandbox_claude.rs"]
mod fake_sandbox;

use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use agent_api::{
    backends::{
        claude_code::ClaudeCodeBackendConfig,
        codex::{CodexBackend, CodexBackendConfig},
    },
    AgentWrapperBackend, AgentWrapperRunRequest,
};
use futures_util::StreamExt;

/// How long the process that is left behind lives. A run that waits for it takes at least as long.
const LEFTOVER: u64 = 25;
/// More than fits between the agent and a caller who isn't reading.
const ANSWERS: usize = 400;

const CODEX: [&str; 3] = [
    "{\"type\":\"thread.started\",\"thread_id\":\"t\"}\n{\"type\":\"turn.started\"}",
    r#"{"type":"item.completed","item":{"id":"i","type":"agent_message","text":"answer"}}"#,
    r#"{"type":"turn.completed","usage":{"input_tokens":1,"cached_input_tokens":0,"output_tokens":1}}"#,
];
const CLAUDE: [&str; 3] = [
    r#"{"type":"system","subtype":"init","session_id":"s"}"#,
    r#"{"type":"assistant","session_id":"s","message":{"role":"assistant","content":[{"type":"text","text":"answer"}]}}"#,
    r#"{"type":"result","subtype":"success","session_id":"s","is_error":false,"result":"answer"}"#,
];

type Agent = (
    [&'static str; 3],
    fn(PathBuf) -> Arc<dyn AgentWrapperBackend>,
);

fn agents() -> [Agent; 2] {
    [
        (CODEX, |program| {
            Arc::new(CodexBackend::new(CodexBackendConfig {
                codex_home: program.parent().map(Into::into),
                binary: Some(program),
                ..Default::default()
            }))
        }),
        (CLAUDE, |program| {
            Arc::new(fake_sandbox::claude(ClaudeCodeBackendConfig {
                claude_home: program.parent().map(Into::into),
                binary: Some(program),
                ..Default::default()
            }))
        }),
    ]
}

/// What an agent leaves behind goes on, so the test stops it.
struct Leftover(PathBuf);
impl Drop for Leftover {
    fn drop(&mut self) {
        let Ok(pid) = std::fs::read_to_string(&self.0) else {
            return;
        };
        for (program, args) in [
            ("pkill", vec!["-P", pid.trim()]),
            ("kill", vec![pid.trim()]),
        ] {
            let _ = std::process::Command::new(program).args(args).status();
        }
    }
}

async fn ends_with_everything(controlled: bool, caller_waits: Duration) {
    for ([first, answer, last], backend) in agents() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("agent");
        let answers = format!("{answer}\n").repeat(ANSWERS);
        // The process left behind holds the output and the error output, and says something itself.
        let script = format!(
            "#!/bin/sh\n[ \"$1\" = sandbox ] && exit 0\ncat >/dev/null\ncat <<'END'\n{first}\n{answers}{last}\nEND\n\
             (sleep 0.2; echo; sleep {LEFTOVER}) &\necho $! >leftover\nexit 0\n"
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let backend = backend(program);
        let agent = backend.kind();
        let request = AgentWrapperRunRequest {
            prompt: "hi".into(),
            working_dir: Some(folder.path().into()),
            ..Default::default()
        };
        let _leftover = Leftover(folder.path().join("leftover"));
        let started = Instant::now();
        let run = if controlled {
            backend.run_control(request).await.unwrap().handle
        } else {
            backend.run(request).await.unwrap()
        };
        tokio::time::sleep(caller_waits).await;
        let (events, completion) = tokio::time::timeout(Duration::from_secs(LEFTOVER), async {
            tokio::join!(run.events.collect::<Vec<_>>(), run.completion)
        })
        .await
        .unwrap_or_else(|_| panic!("{agent:?}: the run waits for the process left behind"));
        assert!(
            started.elapsed() < Duration::from_secs(LEFTOVER),
            "{agent:?}"
        );
        let completion = completion.unwrap();
        assert!(completion.status.success(), "{agent:?}");
        assert_eq!(completion.lost_events, 0, "{agent:?}");
        let texts = events
            .iter()
            .filter(|e| e.text.as_deref() == Some("answer"));
        assert_eq!(texts.count(), ANSWERS, "{agent:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_ends_although_its_output_is_held_open() {
    ends_with_everything(false, Duration::ZERO).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_controlled_run_ends_although_its_output_is_held_open() {
    ends_with_everything(true, Duration::ZERO).await;
}

/// The agent is long gone when the caller starts reading.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_caller_loses_nothing_when_the_output_is_held_open() {
    ends_with_everything(true, Duration::from_secs(3)).await;
}

/// A cancelled agent may say goodbye politely, or have to be killed. A command that it started in a session of
/// its own, and that never stops writing, neither keeps the run open nor goes on. Only Linux can find it.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_run_ends_and_leaves_no_command_that_writes_without_end() {
    for on_signal in ["exit 0", ""] {
        for ([first, ..], backend) in agents() {
            let folder = tempfile::tempdir().unwrap();
            let program = folder.path().join("agent");
            let script = format!(
                "#!/bin/sh\n[ \"$1\" = sandbox ] && exit 0\ntrap '{on_signal}' INT TERM\ncat >/dev/null\n\
                 cat <<'END'\n{first}\nEND\n\
                 setsid sh -c 'trap \"\" PIPE; echo $$ >command; while echo; do :; done; sleep {LEFTOVER}' 2>/dev/null &\n\
                 while :; do sleep 0.05; done\n"
            );
            std::fs::write(&program, script).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let backend = backend(program);
            let case = format!("{:?}, on a signal: {on_signal:?}", backend.kind());
            let request = AgentWrapperRunRequest {
                prompt: "hi".into(),
                working_dir: Some(folder.path().into()),
                ..Default::default()
            };
            let run = backend.run_control(request).await.unwrap();
            let events = tokio::spawn(run.handle.events.collect::<Vec<_>>());
            let command = folder.path().join("command");
            let _command = Leftover(command.clone());
            let id = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    match std::fs::read_to_string(&command) {
                        Ok(id) if id.ends_with('\n') => break id.trim().to_string(),
                        _ => tokio::time::sleep(Duration::from_millis(20)).await,
                    }
                }
            });
            let id = id.await.expect("the command starts");
            run.cancel.cancel();
            let ended = tokio::time::timeout(Duration::from_secs(20), run.handle.completion);
            assert!(ended.await.is_ok(), "{case}: the run goes on");
            events.await.unwrap();
            let process = std::path::Path::new("/proc").join(id).join("cmdline");
            // One that has ended, and that nobody asked about yet, has no command line.
            let alive = std::fs::read(process).is_ok_and(|line| !line.is_empty());
            assert!(!alive, "{case}: the command goes on");
        }
    }
}
