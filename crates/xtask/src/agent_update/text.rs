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

/// The failed tests and what they printed, or the end of a log without any.
pub fn what_failed(log: &Path) -> String {
    let bytes = fs::read(log).unwrap_or_default();
    failed_tests(&String::from_utf8_lossy(&bytes)).unwrap_or_else(|| end_of(log))
}

/// The tests of many programs are in one log, so its end says little.
fn failed_tests(log: &str) -> Option<String> {
    let name = |line: &'_ str| {
        let name = line.strip_prefix("test ")?.strip_suffix(" ... FAILED")?;
        Some(format!("{name}\n"))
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
    let shown: String = names.iter().take(LINES).cloned().collect();
    Some(format!("{} tests failed:\n{shown}\n{said}", names.len()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_tests_are_found_in_the_middle_of_a_log() {
        let log = "test a::good ... ok\ntest a::bad ... FAILED\n\nfailures:\n\n---- a::bad stdout ----\n\
            left: 1\n\nfailures:\n    a::bad\n\ntest result: FAILED.\nRunning b\ntest b::good ... ok\n";
        let found = failed_tests(log).unwrap();
        assert_eq!(
            found,
            "1 tests failed:\na::bad\n\n---- a::bad stdout ----\nleft: 1\n\n"
        );
        assert_eq!(failed_tests("test a ... ok\nerror: no\n"), None);
    }
}
