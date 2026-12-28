//! A run whose test wrote every line it prints, with the pauses in between.
//!
//! Like Codex, it leaves its last message in the file that `--output-last-message` names.
use std::{env, io, process::Command, time::Duration};

/// Prints each line of the file named by `FAKE_CODEX_SCRIPT`. A line with `wait_ms` is a pause, and one
/// with `die` ends the process the way a killed one ends.
pub(super) fn play(out: &mut impl io::Write) -> io::Result<()> {
    let script = env::var("FAKE_CODEX_SCRIPT").map_err(io::Error::other)?;
    let mut last = String::new();
    for line in std::fs::read_to_string(script)?.lines() {
        let step: serde_json::Value = serde_json::from_str(line)?;
        if let Some(pause) = step["wait_ms"].as_u64() {
            std::thread::sleep(Duration::from_millis(pause));
        } else if step["die"] == true {
            let own = std::process::id().to_string();
            Command::new("kill").args(["-KILL", &own]).status()?;
            std::thread::sleep(Duration::from_secs(60));
        } else {
            super::support::emit_jsonl(out, line)?;
            let item = &step["item"];
            if step["type"] == "item.completed" && item["type"] == "agent_message" {
                last = item["text"].as_str().unwrap_or_default().to_string();
            }
        }
    }
    let args: Vec<String> = env::args().collect();
    if let Some(file) = super::support::flag_value(&args, "--output-last-message") {
        std::fs::write(file, last)?;
    }
    Ok(())
}
