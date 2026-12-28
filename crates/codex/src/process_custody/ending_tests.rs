//! Asking a child to end, killing it, and ending what a crashed one left.
use super::*;
#[cfg(target_os = "linux")]
use tokio::io::AsyncReadExt;

/// The agent gets the time to end its commands, and no more than that.
#[tokio::test]
async fn test_termination_interrupts_first_and_kills_what_does_not_end() {
    use std::os::unix::process::ExitStatusExt;
    use tokio::io::AsyncBufReadExt;
    for (script, code, signal) in [
        (
            "trap 'exit 3' INT; echo ready; /bin/sleep 30 & wait",
            Some(3),
            None,
        ),
        ("trap '' INT; echo ready; exec /bin/sleep 30", None, Some(9)),
    ] {
        let custody = ExecProcessCustody::new();
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let (child, owner) = custody.spawn(&mut command, Path::new("/bin/sh")).unwrap();
        let (ready_tx, _ready_rx) = oneshot::channel();
        let (trapped_tx, trapped_rx) = oneshot::channel();
        let driver = tokio::spawn(drive_child(
            child,
            owner,
            None,
            true,
            None,
            false,
            false,
            ready_tx,
            |stdout| async move {
                let mut lines = tokio::io::BufReader::new(stdout).lines();
                lines.next_line().await?;
                trapped_tx.send(()).unwrap();
                lines.next_line().await
            },
        ));
        trapped_rx.await.unwrap();
        custody.request_termination();
        let ended = tokio::time::timeout(INTERRUPT_LIMIT * 2, driver).await;
        let status = ended.unwrap().unwrap().status.unwrap();
        assert_eq!((status.code(), status.signal()), (code, signal), "{script}");
        custody.settle().await.unwrap();
    }
}

/// A crashed agent cannot end what it started. Another run's processes are not touched.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn test_a_crash_ends_what_the_child_started_and_nothing_else() {
    let alive = |id: &str| {
        let stat = std::fs::read_to_string(format!("/proc/{id}/stat")).unwrap_or_default();
        stat.contains("(sleep)") && !stat.contains(") Z ")
    };
    let mut lasting = Vec::new();
    for (end, stays) in [("exit 0", true), ("kill -9 $$", false)] {
        let script =
            format!("setsid /bin/sleep 30 >/dev/null 2>&1 & echo $!; /bin/sleep 0.2; {end}");
        let custody = ExecProcessCustody::new();
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", &script])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let (child, owner) = custody.spawn(&mut command, Path::new("/bin/sh")).unwrap();
        let (ready_tx, _ready_rx) = oneshot::channel();
        let driver = drive_child(
            child,
            owner,
            None,
            true,
            None,
            false,
            false,
            ready_tx,
            |mut stdout| async move {
                let mut text = String::new();
                stdout.read_to_string(&mut text).await?;
                Ok(text.trim().to_string())
            },
        );
        let id = driver.await.stdout.unwrap().unwrap();
        for _ in 0..50 {
            if alive(&id) == stays {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(alive(&id), stays, "{end}");
        lasting.extend(stays.then_some(id));
        custody.settle().await.unwrap();
    }
    for id in lasting {
        assert!(alive(&id), "the other run's process was ended too");
        Command::new("kill").arg(id).status().await.unwrap();
    }
}
