//! Reading, writing and shortening files.

use std::{fs, path::Path};

/// Enough of a log to show what failed. Codex and the reader can open the whole file.
const LINES: usize = 80;
const BYTES: usize = 8000;

pub fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("read {}: {error}", path.display()))
}

pub fn write(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|error| format!("write {}: {error}", path.display()))
}

/// What failed by name, and what was said about it. A log that names nothing gives its end.
pub fn what_failed(log: &Path) -> (Vec<String>, String) {
    let bytes = fs::read(log).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    failed_rows(&text)
        .or_else(|| failed_tests(&text))
        .unwrap_or_else(|| (Vec::new(), end_of(log)))
}

/// Cargo goes on after a test program that a signal ended, and nobody knows what else would have failed in it.
pub fn has_crashed_tests(log: &Path) -> bool {
    let bytes = fs::read(log).unwrap_or_default();
    String::from_utf8_lossy(&bytes).lines().any(|line| {
        line.contains("process didn't exit successfully: ") && line.contains("(signal: ")
    })
}

/// The rows below the last `Failed:` of an `agent check`. What passed is above and says nothing new.
fn failed_rows(log: &str) -> Option<(Vec<String>, String)> {
    let is_row = |line: &&str| {
        let row = line.strip_prefix("  ").unwrap_or_default();
        let after = row.trim_start_matches(|c: char| c.is_ascii_digit());
        after.len() < row.len() && after.starts_with(" [")
    };
    let lines: Vec<_> = log.lines().collect();
    let title = |pair: &[&str]| pair[0] == "Failed:" && is_row(&pair[1]);
    let start = lines.windows(2).rposition(title)? + 1;
    let mut rows: Vec<(String, String)> = Vec::new();
    for line in &lines[start..] {
        match rows.last_mut() {
            Some((_, said)) if !is_row(line) => said.extend([*line, "\n"]),
            _ => rows.push((line.trim().to_string(), String::new())),
        }
    }
    let names = rows.iter().map(|(name, _)| name.clone()).collect();
    // Every name is there, also when there are many.
    let each = (2 * BYTES / rows.len()).max(200);
    let shown = rows
        .iter()
        .map(|(name, said)| format!("  {name}\n{}\n", start_of(said.trim_end(), each)));
    Some((names, shown.collect()))
}

/// At most this many bytes from the start, and a word where something was left out.
pub fn start_of(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.to_string();
    }
    let mut to = most;
    while !text.is_char_boundary(to) {
        to -= 1;
    }
    format!("{} [...]", &text[..to])
}

/// The tests of many programs are in one log, so its end says little.
fn failed_tests(log: &str) -> Option<(Vec<String>, String)> {
    let name = |line: &'_ str| {
        let name = line.strip_prefix("test ")?.strip_suffix(" ... FAILED")?;
        Some(name.to_string())
    };
    let names: Vec<_> = log.lines().filter_map(name).collect();
    if names.is_empty() {
        return None;
    }
    let mut said = String::new();
    let mut inside = false;
    for line in log.lines() {
        inside = (inside || line.starts_with("---- ")) && line != "failures:";
        if inside && said.len() < BYTES {
            said.extend([line, "\n"]);
        }
    }
    let shown = names.iter().take(LINES).cloned().collect::<Vec<_>>();
    let shown = format!(
        "{} tests failed:\n{}\n\n{said}",
        names.len(),
        shown.join("\n")
    );
    Some((names, shown))
}

pub fn end_of(log: &Path) -> String {
    let bytes = fs::read(log).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<_> = text.trim_end().lines().collect();
    let end = lines[lines.len().saturating_sub(LINES)..].join("\n");
    let mut from = end.len().saturating_sub(BYTES);
    while !end.is_char_boundary(from) {
        from += 1;
    }
    end[from..].to_string()
}

/// `codex exec` ends its log with this number and its answer.
pub fn tokens_used(log: &Path, said: &str) -> Option<u64> {
    let bytes = fs::read(log).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_end();
    let text = text.strip_suffix(said.trim()).unwrap_or(text).trim_end();
    let mut lines = text.lines();
    let number = lines.next_back()?.replace(',', "").parse().ok()?;
    (lines.next_back()? == "tokens used").then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_tests_are_found_in_the_middle_of_a_log() {
        let log = "test a::good ... ok\ntest a::bad ... FAILED\n\nfailures:\n\n---- a::bad stdout ----\n\
            left: 1\n\nfailures:\n    a::bad\n\ntest result: FAILED.\nRunning b\ntest b::good ... ok\n";
        let (names, said) = failed_tests(log).unwrap();
        assert_eq!(names, ["a::bad"]);
        assert_eq!(
            said,
            "1 tests failed:\na::bad\n\n---- a::bad stdout ----\nleft: 1\n\n"
        );
        assert_eq!(failed_tests("test a ... ok\nerror: no\n"), None);
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("log");
        let ended = "  process didn't exit successfully: `/x/deps/a` ";
        for (how, crashed) in [
            ("(exit status: 101)", false),
            ("(signal: 6, SIGABRT)", true),
        ] {
            fs::write(&file, format!("{log}{ended}{how}\n")).unwrap();
            assert_eq!(has_crashed_tests(&file), crashed, "{how}");
        }
    }

    #[test]
    fn rows_that_failed_are_told_without_those_that_passed() {
        let log = "Passed:\n  1 [run] good\n\nFailed:\n  9 [run] bad\n      left: Failed:\n  11 [all] worse\n      \
                   it ended\nwith a line of its own\n\nWrote 2 recordings.\n";
        let (names, said) = failed_rows(log).unwrap();
        assert_eq!(names, ["9 [run] bad", "11 [all] worse"]);
        assert!(!said.contains("good"), "{said}");
        assert!(
            said.starts_with("  9 [run] bad\n      left: Failed:\n"),
            "{said}"
        );
        assert!(said.contains("it ended\nwith a line of its own"), "{said}");
        assert_eq!(failed_rows("Failed:\n\nWrote 2 recordings.\n"), None);
        assert_eq!(failed_rows("error: could not compile\n"), None);

        let row = |at| format!("  9 [run] row {at}\n      {}\n", "é".repeat(9000));
        let (names, said) = failed_rows(&format!(
            "Failed:\n{}",
            (0..40).map(row).collect::<String>()
        ))
        .unwrap();
        assert!(said.len() < 3 * BYTES, "{}", said.len());
        assert!(names.iter().all(|name| said.contains(name)));
    }

    #[test]
    fn the_tokens_are_those_at_the_end_and_never_a_guess() {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("codex.log");
        let used = |text: &str, said: &str| {
            fs::write(&log, text).unwrap();
            tokens_used(&log, said)
        };
        let end = "codex\nAll done.\ntokens used\n150,231\n";
        assert_eq!(used(end, ""), Some(150_231));
        assert_eq!(
            used(&format!("{end}All done.\n"), "All done.\n"),
            Some(150_231)
        );
        assert_eq!(
            used(&format!("{end}\n\nDone.\n"), "\n\nDone.\n"),
            Some(150_231)
        );
        // What a file or the answer says is no count.
        assert_eq!(used("tokens used\n5\nstill working\n", ""), None);
        assert_eq!(used("tokens used\nnone\n", ""), None);
        assert_eq!(used("", ""), None);
        assert_eq!(tokens_used(&folder.path().join("none"), ""), None);
    }
}
