//! Enforces `release-constraint.json`, shared with `scripts/release_constraint.py`.
//!
//! A version passes when it equals the published version or its `MAJOR.MINOR.PATCH` core is
//! at least the minimum next version. Without the file there is no constraint.
use std::{fs, path::Path};

use semver::Version;
use serde_json::Value;

pub const FILE: &str = "release-constraint.json";
const SCHEMA: &str = "release-constraint-v1";
const KEYS: [&str; 4] = [
    "minimum_next_version",
    "published_version",
    "reason",
    "schema",
];

fn core(version: &Version) -> (u64, u64, u64) {
    (version.major, version.minor, version.patch)
}

fn field<'a>(object: &'a serde_json::Map<String, Value>, key: &str) -> Result<&'a str, String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{FILE} {key} must be a string"))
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
    let value: Value =
        serde_json::from_str(&text).map_err(|err| format!("parse {}: {err}", path.display()))?;
    let object = value
        .as_object()
        .filter(|object| {
            object.len() == KEYS.len() && KEYS.iter().all(|key| object.contains_key(*key))
        })
        .ok_or_else(|| format!("{FILE} must be an object with exactly {KEYS:?}"))?;
    if field(object, "schema")? != SCHEMA {
        return Err(format!("{FILE} schema must be {SCHEMA}"));
    }
    if field(object, "reason")?.trim().is_empty() {
        return Err(format!("{FILE} reason must be nonempty"));
    }
    let published = parse(field(object, "published_version")?, "published_version")?;
    let minimum = parse(
        field(object, "minimum_next_version")?,
        "minimum_next_version",
    )?;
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
        field(object, "reason")?
    ))
}
