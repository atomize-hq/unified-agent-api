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
    /// Why it does not have to pass.
    not_claimed: Option<&'static str>,
}

impl Check {
    fn good(&self) -> bool {
        self.found.is_ok() || self.not_claimed.is_some()
    }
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
            not_claimed: None,
        });
    }

    /// The failed checks among these, by name, count as agreed gaps. They are still shown as such.
    pub fn leave_out(&mut self, gaps: &[(&str, &'static str)]) {
        for check in self.checks.iter_mut().filter(|check| check.found.is_err()) {
            let gap = gaps.iter().find(|(what, _)| *what == check.what);
            check.not_claimed = gap.map(|(_, why)| *why);
        }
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
        } else if checks.clone().all(|check| check.found.is_ok()) {
            "pass"
        } else if checks.all(Check::good) {
            "pass, with an exception"
        } else {
            "FAIL"
        }
    }

    /// Every row has to be checked and to pass, but for what is not claimed.
    pub fn passed(&self) -> bool {
        Row::ALL
            .iter()
            .all(|row| self.verdict(*row).starts_with("pass"))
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
        // The last lines are what a person sees first, and what `agent update` hands on.
        for title in ["Passed", "Not claimed", "Failed"] {
            let _ = writeln!(out, "\n{title}:");
            for row in Row::ALL {
                for check in self.checks.iter().filter(|check| check.row == row) {
                    let (part, why) = match (&check.found, check.not_claimed) {
                        (Ok(()), _) => ("Passed", None),
                        (Err(_), Some(agreed)) => ("Not claimed", Some(agreed)),
                        (Err(why), None) => ("Failed", Some(why.as_str())),
                    };
                    if part == title {
                        let label = format!("{} [{}] {}", row as usize, check.route, check.what);
                        let _ = writeln!(out, "  {label}");
                        let _ = why.map(|why| writeln!(out, "      {why}"));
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

    /// An agreed gap does not fail its row, but it is never counted or listed as passed.
    #[test]
    fn a_gap_that_is_not_claimed_shows_and_hides_no_other_failure() {
        let mut report = Report::default();
        for row in Row::ALL {
            report.check(row, "run", "a", Ok(()));
        }
        report.check(Row::Process, "run", "gap", Err("left".into()));
        assert!(!report.passed());
        report.leave_out(&[("gap", "agreed"), ("a", "passes anyway")]);
        assert!(report.passed());
        let shown = report.render();
        assert!(
            shown.contains("| 10 | Process | pass, with an exception | 1 of 2 |"),
            "{shown}"
        );
        assert!(
            shown.contains("Not claimed:\n  10 [run] gap\n      agreed\n"),
            "{shown}"
        );
        assert!(!shown.contains("passes anyway"), "{shown}");
        report.check(Row::Process, "run", "another", Err("no".into()));
        report.leave_out(&[("gap", "agreed")]);
        assert!(!report.passed());
        assert_eq!(report.verdict(Row::Process), "FAIL");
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
