//! Enforces `release-constraint.json`, shared with `scripts/release_constraint.py`.
//!
//! A version passes when it equals the published version or its `MAJOR.MINOR.PATCH` core is
//! at least the minimum next version. Without the file there is no constraint; a malformed
//! file (unknown, missing or duplicate keys, invalid semver) refuses every version.
use std::{fs, path::Path};

use semver::Version;
use serde::Deserialize;

pub const FILE: &str = "release-constraint.json";
const SCHEMA: &str = "release-constraint-v1";

// Derived struct deserialization rejects duplicate and missing fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Constraint {
    schema: String,
    published_version: String,
    minimum_next_version: String,
    reason: String,
}

fn core(version: &Version) -> (u64, u64, u64) {
    (version.major, version.minor, version.patch)
}

fn parse(text: &str, key: &str) -> Result<Version, String> {
    Version::parse(text).map_err(|err| format!("{FILE} {key} `{text}` is not semver: {err}"))
}

/// Returns an error describing why `version` may not be released under the root's constraint.
pub fn check(root: &Path, version: &Version) -> Result<(), String> {
    let path = root.join(FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(format!("read {}: {err}", path.display())),
    };
    // Derived structs also accept positional arrays; the file must be an object.
    if !text.trim_start().starts_with('{') {
        return Err(format!("{FILE} must be a JSON object"));
    }
    let constraint: Constraint =
        serde_json::from_str(&text).map_err(|err| format!("parse {}: {err}", path.display()))?;
    if constraint.schema != SCHEMA {
        return Err(format!("{FILE} schema must be {SCHEMA}"));
    }
    if constraint.reason.trim().is_empty() {
        return Err(format!("{FILE} reason must be nonempty"));
    }
    let published = parse(&constraint.published_version, "published_version")?;
    let minimum = parse(&constraint.minimum_next_version, "minimum_next_version")?;
    if core(&published) >= core(&minimum) {
        return Err(format!(
            "{FILE} minimum_next_version must exceed published_version"
        ));
    }
    if *version == published || core(version) >= core(&minimum) {
        return Ok(());
    }
    Err(format!(
        "release version {version} is not allowed by {FILE}: the next publication after \
         {published} must be at least {minimum} ({})",
        constraint.reason
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONSTRAINT: &str = r#"{"schema": "release-constraint-v1", "published_version": "0.3.7",
        "minimum_next_version": "0.4.0", "reason": "breaking changes"}"#;

    fn root(contents: &str) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join(FILE), contents).unwrap();
        root
    }

    fn allowed(root: &Path, version: &str) -> bool {
        check(root, &Version::parse(version).unwrap()).is_ok()
    }

    #[test]
    fn published_and_minimum_versions_pass_and_others_are_refused() {
        let root = root(CONSTRAINT);
        for version in ["0.3.7", "0.4.0", "0.4.0-rc.1", "0.4.1", "1.0.0"] {
            assert!(allowed(root.path(), version), "{version}");
        }
        for version in ["0.3.8", "0.3.6", "0.2.0", "0.3.7-rc.1", "0.3.7+build"] {
            assert!(!allowed(root.path(), version), "{version}");
        }
        assert!(allowed(tempfile::tempdir().unwrap().path(), "0.3.8"));
    }

    #[test]
    fn malformed_and_duplicate_keyed_constraints_refuse_every_version() {
        // Last-wins parsing would accept this duplicate; only duplicate detection refuses it.
        let duplicate = r#"{"schema": "release-constraint-v1", "published_version": "0.3.6",
            "published_version": "0.3.7", "minimum_next_version": "0.4.0", "reason": "x"}"#;
        let error = check(root(duplicate).path(), &Version::parse("0.3.7").unwrap()).unwrap_err();
        assert!(error.contains("duplicate field"), "{error}");
        for contents in [
            r#"["release-constraint-v1", "0.3.7", "0.4.0", "x"]"#,
            r#"{"schema": "release-constraint-v1", "published_version": "0.3.7",
                "minimum_next_version": "0.4.0-01", "reason": "x"}"#,
            r#"{"schema": "release-constraint-v1", "published_version": "0.3.7",
                "minimum_next_version": "0.4.0+build.", "reason": "x"}"#,
        ] {
            assert!(!allowed(root(contents).path(), "1.0.0"), "{contents}");
        }
    }
}
