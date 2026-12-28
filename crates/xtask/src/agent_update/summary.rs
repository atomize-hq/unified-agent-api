//! The one page a person reads, which is also the commit's text, and the facts for Codex.

use std::{collections::BTreeSet, path::Path, time::Duration};

use super::{review::is_kept, rounds::Item, version::Version, Attempt, Work};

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

    /// `has_branch` says whether this run leaves one.
    pub(super) fn summary(
        &self,
        version: &Version,
        passed: bool,
        has_branch: bool,
    ) -> Result<String, String> {
        let (agent, wanted) = (&self.args.agent, &self.args.version);
        let mut page = Vec::new();
        page.push(match (passed, self.attempts.len()) {
            (true, 0) => format!("# {agent} {wanted} passes\n\nNo AI was started."),
            (true, count) => {
                format!("# {agent} {wanted} passes, after {count} attempts by Codex")
            }
            (false, _) => format!(
                "# {agent} {wanted} FAILED and is not marked as supported\n\nThe version in use stays {}.",
                version.last
            ),
        });

        let now = self.repo.tree()?;
        let weakened = self.repo.weakened(&self.start, &now, &self.generated)?;
        let mut by_hand = self.repo.changed(&self.start, &self.base)?;
        by_hand.retain(|path, _| is_kept(path, agent, version.manifests()));
        let sorted = self.repo.newly_sorted(agent, &self.start, &now);
        let put_back: Vec<_> = self.put_back.iter().cloned().collect();
        let first = [
            (
                "Existing tests or checks that Codex changed or removed",
                weakened,
            ),
            (
                "Changed on the branch this goes on from, which Codex may not. Someone else has to have done that",
                by_hand.into_keys().collect(),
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
            page.push(format!(
                "## Why it stopped\n\n{}",
                some_lines(why, MOST_LINES)
            ));
        }

        if version.is_new() {
            let differences = self.differences(MOST).join("\n");
            page.push(format!("## Against {}\n\n{differences}", version.last));
        }
        if !self.attempts.is_empty() {
            let attempts = (1..).zip(&self.attempts);
            let attempts = attempts.map(|(number, attempt)| attempt.told(number, MOST_LINES, MOST));
            page.push(format!(
                "## What was tried\n\n{}\n\n{}",
                self.worker,
                attempts.collect::<Vec<_>>().join("\n\n")
            ));
        }
        page.push(self.checks(version));
        if !passed {
            page.push(self.ways_on(has_branch));
        } else if let Some(from) = &self.place.from {
            page.push(format!(
                "The changes of {from} are part of this. That branch is still there."
            ));
        }
        Ok(page.join("\n\n") + "\n")
    }

    fn checks(&self, version: &Version) -> String {
        let results = &self.results;
        let mut lines = vec!["## Where it stands\n".to_string()];
        let last = self.attempts.last();
        if last.is_some_and(|last| last.change.is_none() && !last.files.is_empty()) {
            lines.push(
                "**The checks did not run on Codex's last changes. This is from before them.**\n"
                    .into(),
            );
        }
        let failing = results.items();
        let open = self.progress.open();
        let changes = self
            .attempts
            .iter()
            .filter_map(|attempt| attempt.change.as_ref());
        let fixed: BTreeSet<_> = changes
            .flat_map(|change| change.fixed.iter().cloned())
            .collect();
        for (what, items) in [
            ("Fixed", fixed.difference(open).cloned().collect::<Vec<_>>()),
            ("Still fails", failing.iter().cloned().collect()),
            (
                "Failed when it was last looked at, which is not on this code",
                open.difference(&failing).cloned().collect(),
            ),
        ] {
            if !items.is_empty() {
                lines.push(format!("- {what}:\n  - {}", named(&items, MOST, "\n  - ")));
            }
        }
        for (what, names) in [
            ("Checks that passed", &results.passed),
            ("Not run on this code", &results.not_run),
            ("Not checked on this computer", &version.others()),
        ] {
            if !names.is_empty() {
                lines.push(format!("- {what}: {}", names.join(", ")));
            }
        }
        lines.push(format!("- Logs: {}", self.place.logs.display()));
        lines.join("\n")
    }

    /// What a person can do after a run that failed, as commands that work as they are.
    fn ways_on(&self, has_branch: bool) -> String {
        let (args, place) = (self.args, &self.place);
        let branch = match (has_branch, &place.from) {
            (true, _) => Some(&place.branch),
            (false, from) => from.as_ref(),
        };
        let mut again = format!(
            "cargo run -p xtask -- agent update {} --version {}",
            args.agent, args.version
        );
        if branch.is_some() {
            again += " --continue";
        }
        let mut with = again.clone();
        for (name, value) in [("model", &self.with.0), ("effort", &self.with.1)] {
            if let Some(value) = value {
                with += &format!(" --{name} {}", quoted(value));
            }
        }
        if let Some(codex) = &args.codex {
            with += &format!(" --codex {}", quoted(&codex.display().to_string()));
        }
        let start = match branch {
            Some(branch) => {
                let get = match self.repo.folder_of(branch) {
                    // The copy of this run is about to go.
                    Some(folder) if Path::new(&folder) != place.copy => {
                        format!("It is checked out in {folder}, so repair and commit there.")
                    }
                    _ => {
                        let folder = branch.rsplit('/').next().unwrap_or(branch);
                        format!(
                            "Get them in a folder of their own, repair and commit there:\n\n    git worktree add \
                             wt/{folder} {branch}"
                        )
                    }
                };
                format!("The changes so far are on the branch {branch}. {get}")
            }
            None => "Nothing was changed yet, so repair the code as it is and commit.".into(),
        };
        format!(
            "## Two ways on\n\nRun the commands in {root}.\n\n1. By hand. {start}\n\n   What failed last is in \
             {logs}/failures.md. Then run all checks on your work, without Codex:\n\n    {again} --no-ai\n\n2. \
             Again with Codex. Put in another model or effort if this one got stuck:\n\n    {with}\n\nA run \
             never changes the branch it goes on from.",
            root = place.root.display(),
            logs = place.logs.display(),
        )
    }
}

impl Attempt {
    /// What it did, by itself and by the checks after it.
    pub(super) fn told(&self, number: usize, lines: usize, names: usize) -> String {
        let mut parts = vec![format!(
            "### Attempt {number}\n\n{}",
            cost(self.took, self.tokens)
        )];
        if self.at_the_limit {
            parts.push("It was stopped at its time limit.".into());
        }
        parts.push(format!("It says:\n\n{}", quote(&self.said, lines)));
        parts.push(match self.files.is_empty() {
            true => "It changed no file.".into(),
            false => format!("It changed: {}", some(&self.files, names, ", ")),
        });
        match &self.change {
            None => parts.push("The checks did not run after it.".into()),
            Some(change) => {
                let results = [
                    ("Fixed", &change.fixed),
                    ("Still failing after it", &change.still),
                    ("In order before it, and failing after it", &change.broken),
                    (
                        "Failing after it, and never looked at before",
                        &change.first_seen,
                    ),
                    (
                        "Failed before it, and could not be looked at after it",
                        &change.unknown,
                    ),
                ];
                let results = results.iter().filter(|(_, items)| !items.is_empty());
                let results = results.map(|(what, items)| {
                    format!("- {what}:\n  - {}", named(items, names, "\n  - "))
                });
                parts.push(results.collect::<Vec<_>>().join("\n"));
            }
        }
        parts.join("\n\n")
    }
}

fn named(items: &[Item], most: usize, between: &str) -> String {
    let names = items.iter().map(|(check, what)| match what.is_empty() {
        true => format!("{check}: did not get to its end"),
        false => format!("{check}: {what}"),
    });
    some(&names.collect::<Vec<_>>(), most, between)
}

/// As one word of a shell.
fn quoted(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+:@".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn cost(took: Duration, tokens: Option<u64>) -> String {
    let seconds = took.as_secs();
    let took = format!("It took {} min {} s", seconds / 60, seconds % 60);
    match tokens {
        Some(tokens) => format!("{took} and {tokens} tokens, not counting cached input."),
        None => format!("{took}. Codex gave no number of tokens."),
    }
}

fn some(names: &[String], most: usize, between: &str) -> String {
    let mut shown = names.iter().take(most).cloned().collect::<Vec<_>>();
    if names.len() > most {
        shown.push(format!("and {} more", names.len() - most));
    }
    shown.join(between)
}

fn some_lines(text: &str, most: usize) -> String {
    let lines: Vec<_> = text.trim().lines().map(str::to_string).collect();
    some(&lines, most, "\n")
}

fn quote(text: &str, lines: usize) -> String {
    let text = some_lines(text, lines);
    if text.is_empty() {
        return "> (nothing)".into();
    }
    let lines = text.lines().map(|line| format!("> {line}"));
    lines.collect::<Vec<_>>().join("\n")
}
