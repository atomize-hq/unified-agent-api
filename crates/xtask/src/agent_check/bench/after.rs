//! What a run leaves behind: processes, and changes in the user's home.
use std::{
    process::Command,
    time::{Duration, Instant},
};

use super::{home, names, signal, Launch, World, SETTLE_LIMIT};

impl World<'_> {
    /// Waits for the CLI and everything it started to go, then stops and names what did not.
    pub(super) fn settle(&self, launches: &[Launch]) -> Vec<String> {
        let started = Instant::now();
        loop {
            let alive = self.alive(launches);
            if alive.is_empty() || started.elapsed() > SETTLE_LIMIT {
                for (pid, _) in &alive {
                    signal("-KILL", pid);
                }
                return alive.into_iter().map(|(_, command)| command).collect();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Every other run has cleaned up when it says how it ended. A dropped one tells nobody, and does it soon after
    /// its last process is gone. What is still there after the wait counts.
    pub(super) fn wait_for_cleanup(&self) {
        let started = Instant::now();
        let agent = self.bench.agent;
        let is_clean = || {
            home::changes(&self.place.home, &self.home_before).is_ok_and(|changes| {
                changes
                    .iter()
                    .all(|change| agent.may_change_in_home(change))
            })
        };
        while !is_clean() && started.elapsed() < SETTLE_LIMIT {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The launched processes by id, and any other whose command names this scenario's folder.
    fn alive(&self, launches: &[Launch]) -> Vec<(String, String)> {
        let root = self.bench.root.join(&self.name).display().to_string();
        let Ok(output) = Command::new("ps").args(["-axo", "pid=,command="]).output() else {
            return vec![(String::new(), "ps did not run".into())];
        };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.trim_start().split_once(' '))
            .filter(|(pid, command)| {
                names(command, &root) || launches.iter().any(|launch| launch.pid == *pid)
            })
            .filter(|(_, command)| !command.contains("/log/output."))
            .map(|(pid, command)| {
                let command = command
                    .replace(&root, "<scenario>")
                    .replace(&self.bench.binary.display().to_string(), "<the CLI>");
                (pid.to_string(), command.chars().take(90).collect())
            })
            .collect()
    }
}
