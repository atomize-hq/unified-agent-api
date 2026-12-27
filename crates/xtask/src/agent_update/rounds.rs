//! What one round of checks found, what an attempt changed about it, and whether going on makes sense.

use std::collections::BTreeSet;

use super::checks::Failure;

/// The name of a check, and what failed in it. The second is empty when the check as a whole broke, as after a
/// compile error.
pub type Item = (String, String);

#[derive(Default)]
pub struct Results {
    pub failures: Vec<Failure>,
    pub passed: Vec<String>,
    pub not_run: Vec<String>,
}

impl Results {
    pub fn items(&self) -> BTreeSet<Item> {
        let mut items = BTreeSet::new();
        for failure in &self.failures {
            let whole = failure.found.is_empty().then(String::new);
            let found = failure.found.iter().cloned().chain(whole);
            items.extend(found.map(|what| (failure.name.clone(), what)));
        }
        items
    }

    /// Whether this check looked at everything, so that what it does not name is in order.
    fn is_full(&self, check: &str) -> bool {
        let failed = |failure: &Failure| failure.name == check && !failure.found.is_empty();
        self.passed.iter().any(|name| name == check) || self.failures.iter().any(failed)
    }
}

/// What an attempt did to the results.
pub struct Change {
    pub fixed: Vec<Item>,
    pub still: Vec<Item>,
    pub new: Vec<Item>,
    /// Failed before, and its check did not run to its end since.
    pub unknown: Vec<Item>,
}

pub fn compare(before: &Results, after: &Results) -> Change {
    let (old, now) = (before.items(), after.items());
    let gone = old.difference(&now).cloned();
    let (fixed, unknown) = gone.partition(|item| after.is_full(&item.0));
    Change {
        fixed,
        unknown,
        still: old.intersection(&now).cloned().collect(),
        new: now.difference(&old).cloned().collect(),
    }
}

/// Something new is a repair of what was broken before Codex came, and each of these counts once. What an attempt
/// broke itself does not count, or breaking and repairing could go on until the time is over.
#[derive(Default)]
pub struct Progress {
    open: BTreeSet<Item>,
    /// Checks that have looked at everything once. What fails in them later was broken on the way.
    known: BTreeSet<String>,
    begun: bool,
    /// How many rounds in a row brought nothing new.
    pub stalled: usize,
}

impl Progress {
    pub fn see(&mut self, results: &Results) {
        let items = results.items();
        let before = self.open.len();
        self.open
            .retain(|item| items.contains(item) || !results.is_full(&item.0));
        let is_new = !self.begun || self.open.len() < before;
        self.stalled = if is_new { 0 } else { self.stalled + 1 };
        self.begun = true;
        let first = items
            .into_iter()
            .filter(|item| !self.known.contains(&item.0));
        self.open.extend(first);
        let failed = results.failures.iter().map(|failure| &failure.name);
        let full = failed
            .chain(&results.passed)
            .filter(|check| results.is_full(check));
        self.known.extend(full.cloned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn results(passed: &[&str], failed: &[(&str, &[&str])]) -> Results {
        let failure = |(name, found): &(&str, &[&str])| Failure {
            name: name.to_string(),
            found: found.iter().map(ToString::to_string).collect(),
            why: String::new(),
        };
        Results {
            failures: failed.iter().map(failure).collect(),
            passed: passed.iter().map(ToString::to_string).collect(),
            not_run: Vec::new(),
        }
    }

    fn names(items: &[Item]) -> Vec<&str> {
        items.iter().map(|item| item.1.as_str()).collect()
    }

    #[test]
    fn an_attempt_fixes_leaves_and_breaks_and_a_check_that_broke_says_nothing() {
        let before = results(&["lint"], &[("cli", &["a", "b"]), ("tests", &["t"])]);
        let change = compare(&before, &results(&["lint"], &[("cli", &["b", "c"])]));
        assert_eq!(names(&change.fixed), ["a"]);
        assert_eq!(names(&change.still), ["b"]);
        assert_eq!(names(&change.new), ["c"]);
        assert_eq!(names(&change.unknown), ["t"]);
        let change = compare(&before, &results(&[], &[("cli", &[])]));
        assert!(change.fixed.is_empty());
        assert_eq!(names(&change.unknown), ["a", "b", "t"]);
    }

    #[test]
    fn only_the_first_repair_of_what_was_broken_before_is_something_new() {
        let mut progress = Progress::default();
        let mut stalled = |found: &[&str]| {
            progress.see(&results(&["lint"], &[("cli", found)]));
            progress.stalled
        };
        assert_eq!(stalled(&["a", "b"]), 0);
        assert_eq!(stalled(&["b"]), 0);
        // It breaks something else and repairs that again.
        assert_eq!(stalled(&["b", "c"]), 1);
        assert_eq!(stalled(&["b"]), 2);
        // `a` was repaired once.
        assert_eq!(stalled(&["a", "b"]), 3);
        assert_eq!(stalled(&["b"]), 4);
        assert_eq!(stalled(&["a"]), 0);
    }

    #[test]
    fn a_repaired_compile_error_is_something_new_and_so_is_what_shows_only_then() {
        let mut progress = Progress::default();
        progress.see(&results(&["format"], &[("cli", &[])]));
        progress.see(&results(&["format"], &[("cli", &["a", "b"])]));
        assert_eq!(progress.stalled, 0);
        progress.see(&results(&["format"], &[("cli", &["b"])]));
        assert_eq!(progress.stalled, 0);
        // The slow tests run for the first time.
        progress.see(&results(&["format", "cli"], &[("tests", &["t"])]));
        assert_eq!(progress.stalled, 0);
        progress.see(&results(&["format"], &[("cli", &[])]));
        assert_eq!(progress.stalled, 1);
        progress.see(&results(&["format", "cli", "tests"], &[]));
        assert_eq!(progress.stalled, 0);
    }
}
