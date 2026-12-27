//! What one round of checks found, what an attempt changed about it, and whether going on makes sense.

use std::collections::BTreeSet;

use super::checks::Failure;

/// The name of a check, and what failed in it. The second is empty when the check itself broke, as after a compile
/// error or at a time limit.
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
            let whole = (!failure.complete).then(String::new);
            let found = failure.found.iter().cloned().chain(whole);
            items.extend(found.map(|what| (failure.name.clone(), what)));
        }
        items
    }

    /// Whether this check looked at everything, so that what it does not name is in order.
    fn is_full(&self, check: &str) -> bool {
        let failed = |failure: &Failure| failure.name == check && failure.complete;
        self.passed.iter().any(|name| name == check) || self.failures.iter().any(failed)
    }
}

/// What the checks say after an attempt, against all that was known before it.
pub struct Change {
    pub fixed: Vec<Item>,
    pub still: Vec<Item>,
    /// It was in order when its check last looked.
    pub broken: Vec<Item>,
    /// Its check had never looked at everything, so nobody knows since when it fails.
    pub first_seen: Vec<Item>,
    /// Failed before, and its check did not look at everything since.
    pub unknown: Vec<Item>,
}

/// What is known from all rounds of a run.
///
/// A round brings something new when it repairs, for the first time, what was broken before Codex came. What an
/// attempt broke itself does not count, or breaking and repairing could go on until the time is over.
#[derive(Default)]
pub struct Progress {
    /// Failed when its check last looked.
    open: BTreeSet<Item>,
    /// Those of them that were there before Codex, and that no round has repaired yet.
    old: BTreeSet<Item>,
    /// Checks that have looked at everything once. What fails in them later was broken on the way.
    known: BTreeSet<String>,
    begun: bool,
    /// How many rounds in a row brought nothing new.
    pub stalled: usize,
}

impl Progress {
    pub fn see(&mut self, results: &Results) -> Change {
        let now = results.items();
        let gone = self.open.difference(&now).cloned();
        let (fixed, unknown): (Vec<_>, Vec<_>) = gone.partition(|item| results.is_full(&item.0));
        let more = now.difference(&self.open).cloned();
        let (broken, first_seen): (Vec<_>, Vec<_>) =
            more.partition(|item| self.known.contains(&item.0));
        let still = self.open.intersection(&now).cloned().collect();

        let before = self.old.len();
        self.old.retain(|item| !fixed.contains(item));
        let is_new = !self.begun || self.old.len() < before;
        self.stalled = if is_new { 0 } else { self.stalled + 1 };
        self.begun = true;
        self.old.extend(first_seen.iter().cloned());

        self.open.retain(|item| !fixed.contains(item));
        self.open.extend(now);
        let failed = results.failures.iter().map(|failure| &failure.name);
        let full = failed
            .chain(&results.passed)
            .filter(|check| results.is_full(check));
        self.known.extend(full.cloned());
        Change {
            fixed,
            still,
            broken,
            first_seen,
            unknown,
        }
    }

    pub fn open(&self) -> &BTreeSet<Item> {
        &self.open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A check that failed without a name did not look at everything.
    fn results(passed: &[&str], failed: &[(&str, &[&str])]) -> Results {
        let failure = |(name, found): &(&str, &[&str])| Failure {
            name: name.to_string(),
            found: found.iter().map(ToString::to_string).collect(),
            complete: !found.is_empty(),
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
    fn an_attempt_fixes_leaves_and_breaks() {
        let mut progress = Progress::default();
        let first = progress.see(&results(&[], &[("cli", &["a", "b"])]));
        assert_eq!(names(&first.first_seen), ["a", "b"]);
        let change = progress.see(&results(&[], &[("cli", &["b", "c"])]));
        assert_eq!(names(&change.fixed), ["a"]);
        assert_eq!(names(&change.still), ["b"]);
        assert_eq!(names(&change.broken), ["c"]);
        assert!(change.first_seen.is_empty() && change.unknown.is_empty());
    }

    #[test]
    fn what_a_check_could_not_look_at_is_neither_fixed_nor_broken_later() {
        let mut progress = Progress::default();
        progress.see(&results(&["cli"], &[("tests", &["t"])]));
        // The tests do not run, as another check broke.
        let change = progress.see(&results(&[], &[("cli", &["a"])]));
        assert_eq!(names(&change.unknown), ["t"]);
        assert_eq!(names(&change.broken), ["a"]);
        // Two rounds later it is still the same failure.
        let change = progress.see(&results(&["cli"], &[("tests", &["t"])]));
        assert_eq!(names(&change.still), ["t"]);
        assert!(change.broken.is_empty() && change.first_seen.is_empty());
        // The tests are stopped after they named another one.
        let mut stopped = results(&["cli"], &[("tests", &["early"])]);
        stopped.failures[0].complete = false;
        let change = progress.see(&stopped);
        assert_eq!(names(&change.unknown), ["t"]);
        assert_eq!(names(&change.broken), ["", "early"]);
        assert!(change.fixed.is_empty());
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
        let change = progress.see(&results(&["format"], &[("cli", &["a", "b"])]));
        assert_eq!(names(&change.fixed), [""]);
        assert_eq!(names(&change.first_seen), ["a", "b"]);
        assert_eq!(progress.stalled, 0);
        progress.see(&results(&["format"], &[("cli", &["b"])]));
        assert_eq!(progress.stalled, 0);
        // The slow tests run for the first time.
        let change = progress.see(&results(&["format", "cli"], &[("tests", &["t"])]));
        assert_eq!(names(&change.first_seen), ["t"]);
        assert_eq!(progress.stalled, 0);
        progress.see(&results(&["format"], &[("cli", &[])]));
        assert_eq!(progress.stalled, 1);
        progress.see(&results(&["format", "cli", "tests"], &[]));
        assert_eq!(progress.stalled, 0);
        assert!(progress.open().is_empty());
    }
}
