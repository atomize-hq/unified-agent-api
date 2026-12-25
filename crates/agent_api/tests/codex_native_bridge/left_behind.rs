//! Interactive runs whose server is gone, or whose caller is.
use super::*;
use std::{os::unix::fs::PermissionsExt, path::Path, time::Instant};

/// The server, started by a script that leaves a process behind, which holds the server's output open.
fn leaving(begin: Begin, folder: &Path, scenario: &str) -> CodexBackend {
    let mut config = config(begin, scenario);
    let server = config.binary.take().unwrap();
    let script = format!(
        "#!/bin/sh\nsleep 40 &\necho $! >'{0}/leftover'\necho $$ >'{0}/server'\nexec '{1}' \"$@\"\n",
        folder.display(),
        server.display()
    );
    let program = folder.join("codex");
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    config.binary = Some(program);
    CodexBackend::new(config)
}

/// Whether the process is still there. `signal` 0 only asks.
fn kill(folder: &Path, who: &str, signal: &str) -> bool {
    let pid = std::fs::read_to_string(folder.join(who)).unwrap();
    let kill = std::process::Command::new("kill")
        .args([signal, pid.trim()])
        .output();
    kill.unwrap().status.success()
}

#[tokio::test]
async fn a_run_ends_although_the_servers_output_is_held_open() {
    let folder = tempfile::tempdir().unwrap();
    let begin = Begin::Initial;
    let mut request = request(begin);
    request.timeout = Some(Duration::from_secs(60));
    let backend = leaving(begin, folder.path(), "");
    let run = backend.run(request).await.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(run.events.collect::<Vec<_>>(), run.completion)
    })
    .await;
    assert!(
        kill(folder.path(), "leftover", "-9"),
        "it was there all along"
    );
    let (events, completion) = ended.expect("the run waits for the process left behind");
    assert!(completion.unwrap().status.success());
    let answer =
        |event: &agent_api::AgentWrapperEvent| event.text.as_deref() == Some("native final");
    assert!(events.iter().any(answer));
}

#[tokio::test]
async fn dropping_a_plain_run_stops_the_server() {
    let folder = tempfile::tempdir().unwrap();
    let begin = Begin::Initial;
    // A turn that says nothing and never ends.
    let backend = leaving(begin, folder.path(), "scripted");
    let mut request = request(begin);
    request.env.insert("NATIVE_SCRIPT".into(), "[]".into());
    request.timeout = Some(Duration::from_secs(60));
    let mut run = backend.run(request).await.unwrap();
    run.events.next().await.expect("the run is under way");
    assert!(kill(folder.path(), "server", "-0"));
    drop(run.events);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        kill(folder.path(), "server", "-0"),
        "the completion is held"
    );
    drop(run.completion);
    let dropped = Instant::now();
    while kill(folder.path(), "server", "-0") {
        assert!(dropped.elapsed() < Duration::from_secs(15), "it goes on");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    kill(folder.path(), "leftover", "-9");
}
