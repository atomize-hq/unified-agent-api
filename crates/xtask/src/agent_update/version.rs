//! Gets a version of an agent and records what it is: its checksums, commands, reports and support tables.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use serde_json::{json, Value};
use sha2::{Digest, Sha256, Sha512};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

use super::{
    process,
    review::git,
    text::{read, write},
};
use crate::{
    agent_check,
    manifest_acquisition::{plan::PlannedTarget, plan_for_agent, AcquisitionPlan},
};

const LIMIT: Duration = Duration::from_secs(1800);

pub struct Version<'a> {
    /// The copy of the repo. Everything is written there.
    copy: &'a Path,
    scratch: &'a Path,
    log: PathBuf,
    plan: AcquisitionPlan,
    /// This computer, as the agent's files name it.
    host: &'static str,
    /// The version in use before.
    pub last: String,
    pub program: PathBuf,
    /// When it was released, so that a file made again is the same.
    epoch: i64,
}

impl<'a> Version<'a> {
    /// Pins and downloads the version, unless that was done before. `cache` keeps the download.
    pub fn get(
        copy: &'a Path,
        scratch: &'a Path,
        log: PathBuf,
        cache: &Path,
        agent: &str,
        version: &str,
    ) -> Result<Self, String> {
        let plan = plan_for_agent(copy, agent, version).map_err(|error| error.to_string())?;
        let checks = agent_check::agent(agent)?;
        let host = checks.target().ok_or("no release for this computer")?;
        let manifests = copy.join(&plan.manifest_root);
        let last = read(&manifests.join("latest_validated.txt"))?
            .trim()
            .to_string();
        let number = |text: &str| semver::Version::parse(text).map_err(|error| error.to_string());
        if number(version)? < number(&last)? {
            return Err(format!("{version} is older than {last}, which is in use"));
        }
        let recorded = manifests.join(format!("snapshots/{version}/{host}.json"));
        if !recorded.exists() && host != plan.required_target {
            return Err(format!(
                "a new version has to be recorded on {} first, and this computer is {host}",
                plan.required_target
            ));
        }
        let mut epoch = OffsetDateTime::now_utc();
        let files = cache.join("bin").join(agent).join(version);
        fs::create_dir_all(&files).map_err(|error| error.to_string())?;
        let lock = manifests.join("artifacts.lock.json");
        if !is_pinned(&json_file(&lock)?, &plan, host) {
            let (pins, released) = published(&plan, &files)?;
            write(&lock, &with_pins(&read(&lock)?, &pins)?)?;
            epoch = released;
        }
        // It compares the file with the pin before it unpacks anything.
        let program = agent_check::pinned_program(checks, &manifests, version, cache)?;
        // The check in the copy looks for the download there.
        let there = copy
            .join("target/agent-check/bin")
            .join(agent)
            .join(version);
        fs::create_dir_all(&there).map_err(|error| error.to_string())?;
        let target = plan
            .include
            .iter()
            .find(|target| target.target_triple == host);
        let archive = &target.ok_or("no file for this computer")?.asset_name;
        fs::copy(files.join(archive), there.join(archive)).map_err(|error| error.to_string())?;
        Ok(Self {
            copy,
            scratch,
            log,
            plan,
            host,
            last,
            program,
            epoch: epoch.unix_timestamp(),
        })
    }

    pub fn is_new(&self) -> bool {
        self.last != self.plan.version
    }

    pub fn manifests(&self) -> &str {
        &self.plan.manifest_root
    }

    /// The systems this computer cannot check.
    pub fn others(&self) -> Vec<String> {
        let all = self
            .plan
            .include
            .iter()
            .map(|target| target.target_triple.clone());
        all.filter(|target| target != self.host).collect()
    }

    /// Makes all files about this version again. A new version is marked as supported, so that the checks
    /// judge what will be committed. After a failure the command takes that back.
    pub fn record(&self) -> Result<(), String> {
        let root = self.plan.manifest_root.as_str();
        let version = self.plan.version.as_str();
        if self.is_new() {
            // First, as the real CLI check goes by it also when something below fails.
            write(
                &self.copy.join(root).join("latest_validated.txt"),
                &format!("{version}\n"),
            )?;
            let program = self.program.display().to_string();
            let snapshot = format!("{root}/snapshots/{version}/{}.json", self.host);
            let more = format!("{root}/supplement/commands.json");
            let command = &self.plan.snapshot;
            let mut arguments = vec![
                &*command.command,
                &*command.binary_arg,
                &*program,
                "--out-file",
                &*snapshot,
            ];
            if self.copy.join(&more).exists() {
                arguments.extend(["--supplement", &more]);
            }
            arguments.extend(command.extra_args.iter().map(String::as_str));
            self.xtask(&arguments)?;
            self.xtask(&[
                &self.plan.union_command,
                "--root",
                root,
                "--version",
                version,
            ])?;
        }
        if let Some(command) = &self.plan.wrapper_coverage_command {
            let out = format!("{root}/wrapper_coverage.json");
            self.xtask(&[command, "--out", &out])?;
        }
        self.xtask(&["manifest-report", "--root", root, "--version", version])?;
        let mut metadata = vec![
            "manifest-version-metadata",
            "--root",
            root,
            "--version",
            version,
        ];
        metadata.extend(["--status", "validated"]);
        if self.is_new() {
            metadata.extend(["--passed-target", self.host]);
        }
        self.xtask(&metadata)
            .map_err(|error| format!("{}{error}", self.not_covered()))?;
        if self.is_new() {
            self.mark()?;
        }
        self.xtask(&["support-matrix", "--marks-version"])?;
        self.xtask(&["capability-matrix"])?;
        self.keep_dates()
    }

    /// What the CLI has and our wrapper neither supports nor leaves out on purpose.
    fn not_covered(&self) -> String {
        let folder = self.copy.join(&self.plan.manifest_root).join("reports");
        let report = folder.join(&self.plan.version).join("coverage.any.json");
        let deltas = json_file(&report).unwrap_or_default()["deltas"].take();
        let missing = ["missing_commands", "missing_flags", "missing_args"];
        let missing = missing
            .iter()
            .flat_map(|list| deltas[list].as_array().into_iter().flatten());
        let names = missing.map(|unit| {
            let path = unit["path"].as_array().into_iter().flatten();
            let own = unit["key"].as_str().or(unit["name"].as_str());
            let words: Vec<_> = path.filter_map(Value::as_str).chain(own).collect();
            format!("  {}\n", words.join(" "))
        });
        let names: String = names.collect();
        if names.is_empty() {
            return names;
        }
        format!("Neither supported by the wrapper nor left out on purpose:\n{names}\n")
    }

    /// A file made again with nothing new but its date stays as it was.
    fn keep_dates(&self) -> Result<(), String> {
        let undated = |text: &str| {
            let dated = ["\"generated_at\":", "\"updated_at\":"];
            let lines = text.lines();
            let lines = lines.filter(|line| !dated.iter().any(|name| line.contains(name)));
            lines.map(str::to_string).collect::<Vec<_>>()
        };
        let root = &self.plan.manifest_root;
        let changed = git(
            self.copy,
            // Not against the index: from the second round on, new files are in it and not in `HEAD`.
            &["diff", "HEAD", "--name-only", "--diff-filter=M", "--", root],
            &[],
        )?;
        for path in changed.lines() {
            let before = git(self.copy, &["show", &format!("HEAD:{path}")], &[])?;
            if undated(&before) == undated(&read(&self.copy.join(path))?) {
                write(&self.copy.join(path), &before)?;
            }
        }
        Ok(())
    }

    fn mark(&self) -> Result<(), String> {
        let root = self.copy.join(&self.plan.manifest_root);
        let version = &self.plan.version;
        let line = format!("{version}\n");
        let union = read(&root.join(format!("snapshots/{version}/union.json")))?;
        write(&root.join("current.json"), &union)?;
        let pointer = format!("{}.txt", self.host);
        write(
            &root.join("pointers/latest_validated").join(&pointer),
            &line,
        )?;
        let metadata = json_file(&root.join(format!("versions/{version}.json")))?;
        let supported = metadata["coverage"]["supported_targets"].as_array();
        if supported.is_some_and(|targets| targets.iter().any(|target| target == self.host)) {
            write(
                &root.join("pointers/latest_supported").join(&pointer),
                &line,
            )?;
        }
        Ok(())
    }

    /// Commands and flags of this version against those of the last one, on this system.
    pub fn compare_commands(&self) -> Result<(Vec<String>, Vec<String>), String> {
        let root = self.copy.join(&self.plan.manifest_root);
        let words = |version: &str| {
            let folder = root.join("snapshots").join(version);
            let own = json_file(&folder.join(format!("{}.json", self.host)));
            Ok::<_, String>(commands(
                &own.or_else(|_| json_file(&folder.join("union.json")))?,
            ))
        };
        let (old, new) = (words(&self.last)?, words(&self.plan.version)?);
        let only = |a: &BTreeSet<String>, b: &BTreeSet<String>| a.difference(b).cloned().collect();
        Ok((only(&new, &old), only(&old, &new)))
    }

    fn xtask(&self, arguments: &[&str]) -> Result<(), String> {
        let mut command = Command::new("cargo");
        process::clean(&mut command, self.scratch);
        let set = self
            .plan
            .snapshot
            .env
            .iter()
            .map(|set| (&set.name, &set.value));
        command
            .args(["run", "--quiet", "-p", "xtask", "--"])
            .args(arguments)
            .envs(set)
            .env("SOURCE_DATE_EPOCH", self.epoch.to_string())
            .current_dir(self.copy);
        if process::run(&mut command, None, &self.log, LIMIT)?.well() {
            return Ok(());
        }
        Err(format!(
            "`xtask {}` failed. The end of {}:\n{}",
            arguments.join(" "),
            self.log.display(),
            super::text::end_of(&self.log)
        ))
    }
}

fn commands(snapshot: &Value) -> BTreeSet<String> {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let mut words = BTreeSet::new();
    for command in list(&snapshot["commands"]) {
        let path = list(&command["path"]);
        let path: Vec<_> = path.iter().filter_map(Value::as_str).collect();
        let path = path.join(" ");
        for flag in list(&command["flags"]) {
            let name = flag["long"].as_str().or(flag["short"].as_str());
            words.extend(name.map(|name| format!("{path} {name}").trim().to_string()));
        }
        words.insert(path);
    }
    words.remove("");
    words
}

fn is_pinned(lock: &Value, plan: &AcquisitionPlan, target: &str) -> bool {
    let pins = lock["artifacts"].as_array().into_iter().flatten();
    let mut pins = pins.filter(|pin| pin[&plan.lockfile_version_key] == *plan.version);
    pins.any(|pin| pin["target_triple"] == target)
}

/// The pins of all systems by the checksums that the publisher names, and the date of the release.
fn published(
    plan: &AcquisitionPlan,
    files: &Path,
) -> Result<(Vec<String>, OffsetDateTime), String> {
    let about = files.join("release.json");
    agent_check::download(&plan.release_metadata_url, &about)?;
    let release = json_file(&about)?;
    let from_npm = plan.source_kind == "npm";
    if release["draft"] == true || release["prerelease"] == true {
        return Err(format!("{} is not a finished release", plan.version));
    }
    let released = date(if from_npm {
        &release["time"][&plan.version]
    } else {
        &release["published_at"]
    })?;
    let pin = |target| {
        if from_npm {
            npm_pin(plan, target, files)
        } else {
            github_pin(plan, target, &release)
        }
    };
    let pins: Result<_, String> = plan.include.iter().map(pin).collect();
    Ok((pins?, released))
}

fn github_pin(
    plan: &AcquisitionPlan,
    target: &PlannedTarget,
    release: &Value,
) -> Result<String, String> {
    let name = &target.asset_name;
    let mut assets = release["assets"].as_array().into_iter().flatten();
    let asset = assets
        .find(|asset| asset["name"] == **name)
        .ok_or_else(|| format!("the release has no {name}"))?;
    let digest = asset["digest"].as_str().unwrap_or_default();
    let sha256 = digest
        .strip_prefix("sha256:")
        .ok_or_else(|| format!("the release names no SHA-256 for {name}"))?;
    let size = asset["size"].as_u64().ok_or("an asset has no size")?;
    Ok(pin(plan, target, sha256, size))
}

/// npm names a SHA-512, and the lock file needs a SHA-256, so every file has to be downloaded.
fn npm_pin(plan: &AcquisitionPlan, target: &PlannedTarget, files: &Path) -> Result<String, String> {
    let package = target.platform_package.as_deref().ok_or("no npm package")?;
    let about = files.join(format!("{}.json", target.target_triple));
    let url = format!("https://registry.npmjs.org/{package}/{}", plan.version);
    agent_check::download(&url, &about)?;
    let expected = json_file(&about)?["dist"]["integrity"].take();
    let file = files.join(&target.asset_name);
    agent_check::download(&target.download_url, &file)?;
    let bytes = fs::read(&file).map_err(|error| error.to_string())?;
    if expected != format!("sha512-{}", base64(&Sha512::digest(&bytes))) {
        fs::remove_file(&file).map_err(|error| error.to_string())?;
        return Err(format!(
            "{package} is not what npm says it is, so it was deleted"
        ));
    }
    let sha256 = hex::encode(Sha256::digest(&bytes));
    Ok(pin(plan, target, &sha256, bytes.len() as u64))
}

/// One entry of `artifacts.lock.json`, laid out like those that are there.
fn pin(plan: &AcquisitionPlan, target: &PlannedTarget, sha256: &str, size: u64) -> String {
    let mut fields = vec![
        (plan.lockfile_version_key.as_str(), json!(plan.version)),
        ("target_triple", json!(target.target_triple)),
    ];
    if let Some(package) = &target.platform_package {
        fields.push(("package_name", json!(package)));
        fields.push(("package_version", json!(plan.version)));
    }
    fields.push(("asset_name", json!(target.asset_name)));
    fields.push(("download_url", json!(target.download_url)));
    fields.push(("sha256", json!(sha256)));
    fields.push(("size_bytes", json!(size)));
    let fields = fields.into_iter();
    let fields = fields.map(|(name, value)| format!("      \"{name}\": {value}"));
    format!("    {{\n{}\n    }}", fields.collect::<Vec<_>>().join(",\n"))
}

fn with_pins(lock: &str, pins: &[String]) -> Result<String, String> {
    const END: &str = "\n    }\n  ]\n}\n";
    let start = lock
        .strip_suffix(END)
        .ok_or("artifacts.lock.json does not end with its list of files")?;
    let lock = format!("{start}\n    }},\n{}\n  ]\n}}\n", pins.join(",\n"));
    serde_json::from_str::<Value>(&lock).map_err(|error| error.to_string())?;
    Ok(lock)
}

fn json_file(path: &Path) -> Result<Value, String> {
    serde_json::from_str(&read(path)?).map_err(|error| format!("{}: {error}", path.display()))
}

fn date(value: &Value) -> Result<OffsetDateTime, String> {
    let text = value.as_str().ok_or("a release or recording has no date")?;
    OffsetDateTime::parse(text, &Rfc3339).map_err(|error| format!("{text}: {error}"))
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for three in bytes.chunks(3) {
        let byte = |at: usize| u32::from(three.get(at).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for at in 0..4 {
            let letter = LETTERS[(bits >> (18 - 6 * at) & 63) as usize];
            text.push(if at <= three.len() {
                letter as char
            } else {
                '='
            });
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(agent: &str) -> AcquisitionPlan {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        plan_for_agent(&repo, agent, "9.9.9").unwrap()
    }

    fn lock(agent: &str) -> String {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        read(
            &repo
                .join("cli_manifests")
                .join(agent)
                .join("artifacts.lock.json"),
        )
        .unwrap()
    }

    /// The other entries stay as they are, byte for byte.
    #[test]
    fn new_pins_come_after_the_old_ones_in_the_same_form() {
        let plan = plan("codex");
        let assets = plan.include.iter().map(|target| {
            json!({"name": target.asset_name, "size": 7, "digest": format!("sha256:{}", "ab".repeat(32))})
        });
        let release = json!({"assets": assets.collect::<Vec<_>>()});
        let pins = plan
            .include
            .iter()
            .map(|target| github_pin(&plan, target, &release).unwrap());
        let old = lock("codex");
        let new = with_pins(&old, &pins.collect::<Vec<_>>()).unwrap();
        assert!(new.starts_with(old.strip_suffix("\n    }\n  ]\n}\n").unwrap()));
        let read: Value = serde_json::from_str(&new).unwrap();
        for target in &plan.include {
            assert!(is_pinned(&read, &plan, &target.target_triple));
            assert!(!is_pinned(
                &serde_json::from_str(&old).unwrap(),
                &plan,
                &target.target_triple
            ));
        }
        // The last old entry has the same fields in the same order.
        let names = |entry: &str| {
            let lines = entry
                .lines()
                .filter_map(|line| line.trim().split_once("\": "));
            lines.map(|(name, _)| name.to_string()).collect::<Vec<_>>()
        };
        let mut entries: Vec<_> = new.split("    {\n").collect();
        let last = entries.pop().unwrap();
        let before = entries[entries.len() - plan.include.len()];
        assert_eq!(names(last), names(before));
    }

    #[test]
    fn a_release_without_a_checksum_is_refused() {
        let plan = plan("codex");
        let target = &plan.include[0];
        let release = json!({"assets": [{"name": target.asset_name, "size": 7}]});
        let error = github_pin(&plan, target, &release).unwrap_err();
        assert!(error.contains("SHA-256"), "{error}");
    }

    #[test]
    fn base64_is_what_npm_uses() {
        for (bytes, text) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
        ] {
            assert_eq!(base64(bytes.as_bytes()), text);
        }
    }

    #[test]
    fn commands_and_flags_are_compared_by_name() {
        let snapshot = json!({"commands": [
            {"path": [], "flags": [{"long": "--config", "short": "-c"}]},
            {"path": ["exec", "resume"], "flags": [{"short": "-m"}]},
        ]});
        let expected = ["--config", "exec resume", "exec resume -m"];
        assert_eq!(commands(&snapshot), expected.map(str::to_string).into());
    }
}
