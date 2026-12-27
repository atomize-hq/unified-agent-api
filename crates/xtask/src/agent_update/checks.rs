//! All that has to pass, before Codex is started and after each of its attempts.

use std::{fs, path::Path, process::Command, time::Duration};

use super::{
    process::{self, Ended},
    text::{has_crashed_tests, what_failed},
};

const LIMIT: Duration = Duration::from_secs(90 * 60);

pub struct Failure {
    pub name: String,
    /// The rows or tests that failed.
    pub found: Vec<String>,
    /// Whether the check looked at everything and named all that failed.
    pub complete: bool,
    /// What a person needs to know to repair it.
    pub why: String,
}

pub struct Check {
    pub name: &'static str,
    /// Takes minutes at most. The others run only when all of these pass.
    pub quick: bool,
    command: Vec<String>,
}

pub fn all(agent: &str, manifests: &str, record: bool) -> Vec<Check> {
    let check = |name, command: &str| Check {
        name,
        quick: true,
        command: command.split(' ').map(str::to_string).collect(),
    };
    let record = if record { " --record" } else { "" };
    let xtask = "cargo run --quiet -p xtask --";
    vec![
        check("format", "make fmt-check"),
        check("lint", "make clippy"),
        // Before the tests, which read what it records.
        check("real CLI", &format!("{xtask} agent check {agent}{record}")),
        check(
            "script tests",
            "python3 -m unittest discover -s scripts -p test_*.py",
        ),
        check(
            "version files",
            &format!("{xtask} manifest-validate --root {manifests}"),
        ),
        check("support table", "make support-matrix-check"),
        check("capability table", "make capability-matrix-guard"),
        check("publish rules", "make publish-guards"),
        check("file sizes", "make loc-check"),
        check("repo hygiene", "make hygiene"),
        Check {
            quick: false,
            ..check(
                "tests",
                "cargo test --workspace --all-targets --all-features --no-fail-fast",
            )
        },
    ]
}

impl Check {
    pub fn run(&self, copy: &Path, scratch: &Path, logs: &Path) -> Result<Option<Failure>, String> {
        let log = logs.join(format!("{}.log", self.name.replace(' ', "-")));
        let mut command = Command::new(&self.command[0]);
        process::clean(&mut command, scratch);
        command.args(&self.command[1..]).current_dir(copy);
        let ended = process::run(&mut command, None, &log, LIMIT)?;
        if ended.well() {
            return Ok(None);
        }
        let how = match ended {
            Ended::AtTheLimit => "was stopped at its time limit",
            Ended::Itself(_) => "failed",
        };
        let size = fs::metadata(&log)
            .map(|file| file.len())
            .unwrap_or_default();
        let (found, said) = what_failed(&log);
        let complete =
            matches!(ended, Ended::Itself(_)) && !found.is_empty() && !has_crashed_tests(&log);
        Ok(Some(Failure {
            name: self.name.into(),
            found,
            complete,
            why: format!(
                "`{}` {how}. From {} ({size} bytes):\n{}",
                self.command.join(" "),
                log.display(),
                said
            ),
        }))
    }
}
