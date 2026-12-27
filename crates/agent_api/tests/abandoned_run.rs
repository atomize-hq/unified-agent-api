#![cfg(all(unix, feature = "codex", feature = "claude_code"))]
//! A run is stopped when its caller has dropped the events, the completion and every clone of the cancel
//! handle, and not before.
#[path = "support/fake_sandbox_claude.rs"]
mod fake_sandbox;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use agent_api::{
    backends::{
        claude_code::ClaudeCodeBackendConfig,
        codex::{run_control_with_mcp_observations, CodexBackend, CodexBackendConfig},
    },
    AgentWrapperBackend, AgentWrapperRunRequest,
};

/// Long enough to notice a run that is stopped although somebody still holds it.
const STILL_THERE: Duration = Duration::from_millis(700);
const GONE: Duration = Duration::from_secs(10);

struct Agent {
    folder: tempfile::TempDir,
}

impl Agent {
    /// A program that writes down its process id and then waits.
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("agent");
        let script = "#!/bin/sh\n[ \"$1\" = sandbox ] && exit 0\necho $$ >pid.new\nmv pid.new pid\nexec sleep 60\n";
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self { folder }
    }
    fn program(&self) -> PathBuf {
        self.folder.path().join("agent")
    }
    fn codex(&self) -> CodexBackend {
        CodexBackend::new(CodexBackendConfig {
            binary: Some(self.program()),
            codex_home: Some(self.folder.path().into()),
            ..Default::default()
        })
    }
    fn backends(&self) -> [Arc<dyn AgentWrapperBackend>; 2] {
        [
            Arc::new(self.codex()),
            Arc::new(fake_sandbox::claude(ClaudeCodeBackendConfig {
                binary: Some(self.program()),
                claude_home: Some(self.folder.path().into()),
                ..Default::default()
            })),
        ]
    }
    fn request(&self) -> AgentWrapperRunRequest {
        AgentWrapperRunRequest {
            prompt: "hi".into(),
            working_dir: Some(self.folder.path().into()),
            ..Default::default()
        }
    }
    async fn pid(&self) -> String {
        let file = self.folder.path().join("pid");
        let started = Instant::now();
        while !file.exists() {
            assert!(started.elapsed() < GONE, "the agent did not start");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let pid = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(file).unwrap();
        pid.trim().into()
    }
}

fn alive(pid: &str) -> bool {
    let probe = Command::new(Path::new("/bin/sh"))
        .args(["-c", &format!("kill -0 {pid} 2>/dev/null")])
        .status();
    probe.unwrap().success()
}

/// Drops what is held one after the other. Only the last one may stop the run.
async fn only_the_last_one_stops_it(what: &str, pid: &str, held: Vec<Box<dyn std::any::Any>>) {
    for one in held {
        tokio::time::sleep(STILL_THERE).await;
        assert!(
            alive(pid),
            "{what}: stopped although something was still held"
        );
        drop(one);
    }
    let dropped = Instant::now();
    while alive(pid) {
        assert!(
            dropped.elapsed() < GONE,
            "{what}: goes on although nothing is held"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_run_lives_as_long_as_its_events_or_its_completion() {
    let agent = Agent::new();
    for backend in agent.backends() {
        for events_last in [false, true] {
            let run = backend.run(agent.request()).await.unwrap();
            let pid = agent.pid().await;
            let mut held: Vec<Box<dyn std::any::Any>> =
                vec![Box::new(run.events), Box::new(run.completion)];
            if events_last {
                held.reverse();
            }
            let what = format!("{:?}, events last: {events_last}", backend.kind());
            only_the_last_one_stops_it(&what, &pid, held).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_clone_of_the_cancel_handle_keeps_a_run_alive_and_watching_does_not() {
    let agent = Agent::new();
    for backend in agent.backends() {
        let run = backend.run_control(agent.request()).await.unwrap();
        let pid = agent.pid().await;
        // Whoever only watches still hears how it ended.
        let disposal = run.cancel.disposal_requested().unwrap();
        let settlement = run.cancel.settlement().unwrap();
        let processes = run.cancel.process_settlement().unwrap();
        // Dropping a watcher is nothing to the run.
        drop(run.cancel.settlement());
        let held: Vec<Box<dyn std::any::Any>> = vec![
            Box::new(run.cancel.clone()),
            Box::new(run.handle),
            Box::new(run.cancel),
        ];
        only_the_last_one_stops_it(&format!("{:?}", backend.kind()), &pid, held).await;
        let watched = async { (disposal.await, settlement.await, processes.await) };
        let (_, settled, processes) = tokio::time::timeout(GONE, watched).await.unwrap();
        settled.unwrap();
        assert!(processes.acknowledged);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_observed_run_follows_the_same_rule() {
    let agent = Agent::new();
    let backend = agent.codex();
    let run = run_control_with_mcp_observations(&backend, "server", agent.request())
        .await
        .unwrap();
    let pid = agent.pid().await;
    let held: Vec<Box<dyn std::any::Any>> = vec![
        Box::new(run.handle.events),
        Box::new(run.cancel),
        Box::new(run.handle.completion),
    ];
    only_the_last_one_stops_it("observed", &pid, held).await;
}
