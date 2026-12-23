//! The thirteen rows of `docs/specs/agent-support-checklist.md` and what the checks found.

use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Row {
    Requests = 1,
    Events,
    Tools,
    Text,
    Result,
    Errors,
    Usage,
    Sessions,
    SafetyLevel,
    Process,
    SideEffects,
    Mcp,
    SharedApiOnly,
}

impl Row {
    pub const ALL: [Self; 13] = [
        Self::Requests,
        Self::Events,
        Self::Tools,
        Self::Text,
        Self::Result,
        Self::Errors,
        Self::Usage,
        Self::Sessions,
        Self::SafetyLevel,
        Self::Process,
        Self::SideEffects,
        Self::Mcp,
        Self::SharedApiOnly,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Requests => "Requests",
            Self::Events => "Events",
            Self::Tools => "Tools",
            Self::Text => "Text",
            Self::Result => "Result",
            Self::Errors => "Errors",
            Self::Usage => "Usage",
            Self::Sessions => "Sessions",
            Self::SafetyLevel => "Safety level",
            Self::Process => "Process",
            Self::SideEffects => "Side effects",
            Self::Mcp => "MCP",
            Self::SharedApiOnly => "Shared API only",
        }
    }
}

struct Check {
    row: Row,
    route: String,
    what: String,
    found: Result<(), String>,
}

#[derive(Default)]
pub struct Report {
    checks: Vec<Check>,
}

impl Report {
    /// Records one result. An `Err` says what the caller saw instead.
    pub fn check(&mut self, row: Row, route: &str, what: &str, found: Result<(), String>) {
        self.checks.push(Check {
            row,
            route: route.into(),
            what: what.into(),
            found,
        });
    }

    pub fn add(&mut self, other: Self) {
        self.checks.extend(other.checks);
    }

    fn verdict(&self, row: Row) -> &'static str {
        let mut checks = self
            .checks
            .iter()
            .filter(|check| check.row == row)
            .peekable();
        if checks.peek().is_none() {
            "NOT CHECKED"
        } else if checks.all(|check| check.found.is_ok()) {
            "pass"
        } else {
            "FAIL"
        }
    }

    /// Every row has to be checked and to pass.
    pub fn passed(&self) -> bool {
        Row::ALL.iter().all(|row| self.verdict(*row) == "pass")
    }

    pub fn render(&self) -> String {
        let mut out = String::from("\n| # | Area | Result | Checks passed |\n|---|---|---|---|\n");
        for row in Row::ALL {
            let checks = self.checks.iter().filter(|check| check.row == row);
            let (total, good) = checks.fold((0, 0), |(total, good), check| {
                (total + 1, good + usize::from(check.found.is_ok()))
            });
            let _ = writeln!(
                out,
                "| {} | {} | {} | {good} of {total} |",
                row as usize,
                row.title(),
                self.verdict(row)
            );
        }
        for (title, failed) in [("Failed", true), ("Passed", false)] {
            let _ = writeln!(out, "\n{title}:");
            for row in Row::ALL {
                for check in self.checks.iter().filter(|check| check.row == row) {
                    let label = format!("{} [{}] {}", row as usize, check.route, check.what);
                    match &check.found {
                        Err(why) if failed => drop(writeln!(out, "  {label}\n      {why}")),
                        Ok(()) if !failed => drop(writeln!(out, "  {label}")),
                        _ => {}
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_failure_fails_its_row_and_an_unchecked_row_is_no_pass() {
        let mut report = Report::default();
        for row in Row::ALL.into_iter().skip(1) {
            report.check(row, "run", "a", Ok(()));
        }
        assert_eq!(report.verdict(Row::Requests), "NOT CHECKED");
        assert!(!report.passed());
        report.check(Row::Requests, "run", "a", Ok(()));
        assert!(report.passed());
        report.check(Row::Requests, "run", "b", Err("no".into()));
        assert_eq!(report.verdict(Row::Requests), "FAIL");
        assert!(!report.passed());
    }

    #[test]
    fn the_rows_are_the_ones_in_the_checklist() {
        let spec = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/specs/agent-support-checklist.md"
        );
        let spec = std::fs::read_to_string(spec).unwrap();
        for row in Row::ALL {
            let line = format!("| {} | {} |", row as usize, row.title());
            assert!(spec.contains(&line), "missing row: {line}");
        }
    }
}
