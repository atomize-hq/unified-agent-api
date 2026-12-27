//! Tells the person that a run has ended, which can be hours after they started it.

use std::{
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(5);

/// Shows a notification with what the system has. When there is none, nothing happens.
pub fn show(title: &str, text: &str) {
    let mut command = if cfg!(target_os = "macos") {
        let mut command = Command::new("osascript");
        // The words come as arguments, so that nothing in them is read as a script.
        for line in [
            "on run words",
            "display notification (item 2 of words) with title (item 1 of words)",
            "end run",
        ] {
            command.args(["-e", line]);
        }
        command
    } else {
        let mut command = Command::new("notify-send");
        command.args(["--app-name", "agent update", "--"]);
        command
    };
    let quiet = command
        .args([title, text])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = quiet.spawn() else {
        return;
    };
    let started = Instant::now();
    while matches!(child.try_wait(), Ok(None)) {
        if started.elapsed() > LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
}
