//! The one page a person reads, which is also the commit's text, and the facts for Codex.

use std::time::Duration;

use super::{version::Version, Work, ATTEMPTS};

/// One page. The rest is in the logs and in the commit.
const MOST: usize = 25;
const MOST_LINES: usize = 12;

impl Work<'_> {
    /// About the version and this run.
    pub(super) fn facts(&self, version: &Version) -> String {
        let mut lines = vec![format!(
            "## This run\n\n- Agent: {}\n- Version: {}. The one before: {}\n- Program: {}\n- Logs, outside the \
             repo: {}",
            self.args.agent,
            self.args.version,
            version.last,
            version.program.display(),
            self.place.logs.display()
        )];
        lines.extend(self.differences(usize::MAX));
        lines.join("\n")
    }

    fn differences(&self, most: usize) -> Vec<String> {
        [
            ("New commands and flags", &self.commands.0),
            ("Gone commands and flags", &self.commands.1),
            ("New settings", &self.settings.0),
            ("Gone settings", &self.settings.1),
        ]
        .into_iter()
        .map(|(what, names)| match names.len() {
            0 => format!("- {what}: none"),
            count => format!("- {what} ({count}): {}", some(names, most, ", ")),
        })
        .collect()
    }

    pub(super) fn summary(&self, version: &Version, passed: bool) -> Result<String, String> {
        let (agent, wanted) = (&self.args.agent, &self.args.version);
        let mut page = Vec::new();
        page.push(match (passed, self.attempts.len()) {
            (true, 0) => format!("# {agent} {wanted} passes\n\nNo AI was started."),
            (true, count) => {
                format!("# {agent} {wanted} passes, after {count} of {ATTEMPTS} attempts by Codex")
            }
            (false, _) => format!(
                "# {agent} {wanted} FAILED and is not marked as supported\n\nThe version in use stays {}.",
                version.last
            ),
        });

        let now = self.repo.tree()?;
        let weakened = self.repo.weakened(&self.start, &now, &self.generated)?;
        let sorted = self.repo.newly_sorted(agent, &self.start, &now);
        let put_back: Vec<_> = self.put_back.iter().cloned().collect();
        let first = [
            (
                "Existing tests or checks that Codex changed or removed",
                weakened,
            ),
            ("Settings that Codex sorted into allowed or refused", sorted),
            (
                "Codex changed these too, which it may not. They were put back",
                put_back,
            ),
        ];
        let first = first.iter().filter(|(_, list)| !list.is_empty());
        let first: Vec<_> = first
            .map(|(what, list)| format!("{what}:\n- {}", some(list, MOST, "\n- ")))
            .collect();
        if !first.is_empty() {
            page.push(format!("## Look here first\n\n{}", first.join("\n\n")));
        }
        if let Some(why) = &self.gave_up {
            page.push(format!("## Why it stopped\n\n{}", some_lines(why)));
        }

        if version.is_new() {
            let differences = self.differences(MOST).join("\n");
            page.push(format!("## Against {}\n\n{differences}", version.last));
        }
        if !self.attempts.is_empty() {
            let mut lines = vec![format!("## Codex's work\n\n{}", self.worker)];
            for (at, attempt) in self.attempts.iter().enumerate() {
                let limit = if attempt.at_the_limit {
                    " It was stopped at the time limit."
                } else {
                    ""
                };
                lines.push(format!(
                    "Attempt {}, to repair: {}.{limit} {} What it says itself:\n\n{}",
                    at + 1,
                    attempt.repaired.join(", "),
                    cost(attempt.took, attempt.tokens),
                    quote(&attempt.said)
                ));
            }
            page.push(lines.join("\n\n"));
        }

        let mut checks = vec!["## Checks\n".to_string()];
        for (what, names) in [
            (
                "Failed",
                self.failures
                    .iter()
                    .map(|failure| failure.name.clone())
                    .collect(),
            ),
            ("Passed", self.passed.clone()),
            ("Not checked on this computer", version.others()),
        ] {
            if !names.is_empty() {
                checks.push(format!("- {what}: {}", names.join(", ")));
            }
        }
        checks.push(format!("- Logs: {}", self.place.logs.display()));
        page.push(checks.join("\n"));
        Ok(page.join("\n\n") + "\n")
    }
}

fn cost(took: Duration, tokens: Option<u64>) -> String {
    let seconds = took.as_secs();
    let took = format!("It took {} min {} s", seconds / 60, seconds % 60);
    match tokens {
        Some(tokens) => format!("{took} and {tokens} tokens, not counting cached input."),
        None => format!("{took}. Codex did not say how many tokens it used."),
    }
}

fn some(names: &[String], most: usize, between: &str) -> String {
    let mut shown = names.iter().take(most).cloned().collect::<Vec<_>>();
    if names.len() > most {
        shown.push(format!("and {} more", names.len() - most));
    }
    shown.join(between)
}

fn some_lines(text: &str) -> String {
    let lines: Vec<_> = text.trim().lines().map(str::to_string).collect();
    some(&lines, MOST_LINES, "\n")
}

fn quote(text: &str) -> String {
    let text = some_lines(text);
    if text.is_empty() {
        return "> (nothing)".into();
    }
    let lines = text.lines().map(|line| format!("> {line}"));
    lines.collect::<Vec<_>>().join("\n")
}
