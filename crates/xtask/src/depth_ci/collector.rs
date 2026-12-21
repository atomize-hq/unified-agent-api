use super::*;
use crate::{
    depth_evidence::{payload::Variable, CaseIdentity, CaseOutcome, CaseResult, ProvenanceKind},
    git_inputs::GitInputs,
    runtime_advertising::source::Source,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::PathBuf,
    process::Stdio,
};

mod run;
mod toolchain;
pub(super) use run::{execute, required};
pub(super) use toolchain::{identity, toolchain};

pub(super) struct BuildEnv {
    profile: profile::Profile,
    rustc: PathBuf,
    pub(super) cargo: PathBuf,
    sysroot: PathBuf,
    cargo_home: PathBuf,
    home: tempfile::TempDir,
    pub(super) target: tempfile::TempDir,
    root: PathBuf,
}
impl BuildEnv {
    pub(super) fn new(root: &Path, profile: profile::Profile) -> Result<Self, String> {
        let target = tempfile::tempdir().map_err(|e| e.to_string())?;
        Self::with_target(root, profile, target)
    }
    /// A fresh target at one fixed path. Integration tests embed the absolute path of the programs
    /// they drive, so a random path would give every build a different executable identity.
    pub(super) fn fixed(root: &Path, profile: profile::Profile) -> Result<Self, String> {
        let parent = root.join("target");
        fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
        let target = tempfile::Builder::new()
            .prefix("depth-native-build")
            .rand_bytes(0)
            .tempdir_in(&parent)
            .map_err(|_| {
                "target/depth-native-build already exists; another native build is running, or an interrupted one left it to delete"
            })?;
        Self::with_target(root, profile, target)
    }
    fn with_target(
        root: &Path,
        profile: profile::Profile,
        target: tempfile::TempDir,
    ) -> Result<Self, String> {
        let which = |binary: &str| -> Result<PathBuf, String> {
            let bytes =
                output(Command::new("rustup").args(["which", "--toolchain", TOOLCHAIN, binary]))?;
            fs::canonicalize(
                std::str::from_utf8(&bytes)
                    .map_err(|e| e.to_string())?
                    .trim(),
            )
            .map_err(|e| e.to_string())
        };
        let cargo_home = std::env::var_os("CARGO_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cargo")
            });
        for path in [cargo_home.join("config"), cargo_home.join("config.toml")] {
            if fs::symlink_metadata(path).is_ok() {
                return Err("unsupported Cargo-home configuration".into());
            }
        }
        let rustc = which("rustc")?;
        let cargo = which("cargo")?;
        let sysroot = sysroot(&rustc)?;
        Ok(Self {
            profile,
            rustc,
            cargo,
            sysroot,
            cargo_home: fs::canonicalize(cargo_home).map_err(|e| e.to_string())?,
            home: tempfile::tempdir().map_err(|e| e.to_string())?,
            target,
            root: root.into(),
        })
    }
    pub(super) fn command(&self, program: &Path) -> Command {
        self.command_within(program, 180)
    }
    pub(super) fn command_within(&self, program: &Path, seconds: u32) -> Command {
        let mut c = Command::new("/usr/bin/timeout");
        c.arg("--kill-after=5")
            .arg(seconds.to_string())
            .arg(program)
            .current_dir(&self.root)
            .env_clear()
            .env("HOME", self.home.path())
            .env("CARGO_HOME", &self.cargo_home)
            .env("CARGO_TARGET_DIR", self.target.path())
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.sysroot.join("bin").display()),
            )
            .env("RUSTC", &self.rustc)
            .env("RUSTUP_TOOLCHAIN", TOOLCHAIN)
            .env(
                "CARGO_ENCODED_RUSTFLAGS",
                format!(
                    "--remap-path-prefix={}=/depth-input\u{1f}--remap-path-prefix={}=/depth-target\u{1f}--remap-path-prefix={}=/depth-cargo\u{1f}-Cdebuginfo=0",
                    self.root.display(), self.target.path().display(), self.cargo_home.display()
                ),
            )
            .env("CARGO_NET_OFFLINE", "true")
            .env("CARGO_INCREMENTAL", "0")
            .env("SOURCE_DATE_EPOCH", "0")
            .env("LANG", "C")
            .env("LC_ALL", "C")
            .env("TZ", "UTC");
        if self.profile == profile::Profile::Core {
            c.env("CARGO_BUILD_JOBS", "2");
        }
        if self.profile.synthetic() {
            // The fixture CLI reports the enrolled upstream version it is built as (A1).
            c.env("DEPTH_FIXTURE_UPSTREAM_VERSION", self.profile.version());
        }
        c
    }
}
fn witness(root: &Path, profile: profile::Profile) -> Result<Witness, String> {
    let (run_id, run_attempt, workflow_commit) = host_header()?;
    let mut view = GitInputs::new(root)?;
    use super::profile::GenerationResolver;
    let commit = String::from_utf8(output(
        Command::new("git")
            .arg("--no-replace-objects")
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "HEAD"]),
    )?)
    .map_err(|e| e.to_string())?
    .trim()
    .to_owned();
    let source = Source::tip(root, &commit)?;
    let original = profile.committed_generation(&source)?.record;
    if original.execution.is_some() || !original.acceptance_entries.is_empty() {
        return Err("source fixture must contain only frozen P/O".into());
    }
    super::onboarding::check(&source, profile, &original)?;
    let mut absent = [
        ".cargo/config",
        ".cargo/config.toml",
        "rust-toolchain",
        "rust-toolchain.toml",
    ]
    .map(str::to_owned)
    .to_vec();
    if profile == profile::Profile::Channel {
        absent.push("crates/wrapper_events/build.rs".into());
    } else if profile.synthetic() {
        absent.push("crates/depth_fixture/build.rs".into());
    } else {
        absent.extend(
            [
                "crates/agent_api/build.rs",
                "crates/codex/build.rs",
                "crates/wrapper_events/build.rs",
                "crates/claude_code/build.rs",
            ]
            .map(str::to_owned),
        );
    }
    for path in &absent {
        if view.optional(path)?.is_some() || source.optional_bytes(path)?.is_some() {
            return Err("initial producer does not support additional build configuration".into());
        }
    }
    // Ancestor Cargo config can alter an otherwise clean checkout.
    for parent in root.ancestors().skip(1) {
        for name in [".cargo/config", ".cargo/config.toml"] {
            if fs::symlink_metadata(parent.join(name)).is_ok() {
                return Err("unsupported ancestor Cargo configuration".into());
            }
        }
    }
    let env = BuildEnv::new(root, profile)?;
    let mut metadata: Value = serde_json::from_str(&required(
        env.command(&env.cargo)
            .args([
                "metadata",
                "--format-version",
                "1",
                "--locked",
                "--offline",
                "--no-default-features",
                "--filter-platform",
                TARGET,
            ])
            .args(if profile == profile::Profile::Core {
                vec!["--all-features"]
            } else {
                vec![]
            }),
        16777216,
    )?)
    .map_err(|e| e.to_string())?;
    if profile == profile::Profile::Core {
        let tree = required(
            env.command(&env.cargo).args([
                "tree",
                "--locked",
                "--offline",
                "--no-default-features",
                "--all-features",
                "-p",
                profile.package(),
                "--target",
                TARGET,
                "--prefix",
                "none",
                "--format",
                "{p}",
                "--edges",
                "normal,build,dev",
            ]),
            16777216,
        )?;
        metadata = super::graph::selected(metadata, &tree)?;
    }
    // Check locked source contents/inventories before allowing their build-time code to run.
    super::graph::resolve(
        root,
        &mut view,
        &source,
        &metadata,
        &super::graph::expected(&metadata, profile)?,
        profile,
    )?;
    let built = required(
        env.command(&env.cargo)
            .args([
                "test",
                "--locked",
                "--offline",
                "-p",
                profile.package(),
                "--no-default-features",
                "--target",
                TARGET,
                "--test",
                profile.test(),
                "--no-run",
                "--message-format=json",
            ])
            .args(if profile == profile::Profile::Core {
                vec!["--all-features"]
            } else {
                vec![]
            }),
        16777216,
    )?;
    let mut compiled = BTreeSet::new();
    let mut features = BTreeMap::new();
    let mut executable = None;
    let mut scripts = vec![];
    for line in built.lines() {
        let m: Value = serde_json::from_str(line).map_err(|_| "unrecognized Cargo output")?;
        if m["reason"] == "compiler-artifact" {
            let id = super::graph::normalize(m["package_id"].as_str().ok_or("missing package id")?);
            let current = m["features"].clone();
            if features
                .insert(id, current.clone())
                .is_some_and(|old| old != current)
            {
                return Err("unsupported multiple feature units".into());
            }
            compiled.insert(
                m["package_id"]
                    .as_str()
                    .ok_or("missing built package identity")?
                    .to_owned(),
            );
            if m["target"]["name"] == profile.test() {
                executable = Some(PathBuf::from(
                    m["executable"].as_str().ok_or("missing executable")?,
                ));
            }
        }
        if m["reason"] == "build-script-executed" {
            scripts.push(m);
        }
    }
    let executable = executable.ok_or("no selected test executable")?;
    let build_profile: Value = serde_json::from_slice(&view.required(&profile.build_profile())?)
        .map_err(|e| e.to_string())?;
    let mut script_ids: Vec<_> = scripts.iter().map(|s| s["package_id"].clone()).collect();
    script_ids.sort_by_key(Value::to_string);
    if serde_json::to_value(&features).map_err(|e| e.to_string())? != build_profile["features"]
        || json!(script_ids) != build_profile["build_scripts"]
    {
        let actual = serde_json::to_value(&features).map_err(|e| e.to_string())?;
        let expected = build_profile["features"]
            .as_object()
            .ok_or("missing reviewed features")?;
        for (id, wanted) in expected {
            if actual[id] != *wanted {
                eprintln!(
                    "profile feature mismatch {id}: wanted {wanted}, observed {}",
                    actual[id]
                );
            }
        }
        eprintln!(
            "profile scripts wanted {}, observed {}",
            build_profile["build_scripts"],
            json!(script_ids)
        );
        return Err("compiled features/build scripts are outside the reviewed profile".into());
    }
    let graph = super::graph::resolve(root, &mut view, &source, &metadata, &compiled, profile)?;
    for file in &graph.inputs {
        if source.optional_bytes(&file.path)?.as_deref()
            != Some(view.required(&file.path)?.as_slice())
            || source.executable(&file.path)? != view.executable(&file.path)?
        {
            return Err("build inputs differ from source commit".into());
        }
    }
    let report = toolchain(&env, &[&executable], &scripts)?;
    let core_cases = view.optional(&format!("{}/cases.json", profile.directory()))?;
    let names = profile.case_names(
        core_cases
            .as_deref()
            .map(|b| std::str::from_utf8(b))
            .transpose()
            .map_err(|e| e.to_string())?,
    )?;
    let (mut cases, raw, recognized) = execute(
        &env,
        &executable,
        &names,
        profile == profile::Profile::Channel,
        || false,
    )?;
    if !recognized {
        return Err("unrecognized harness output".into());
    }
    let prefix = format!("{}/{run_id}-{run_attempt}", profile.evidence());
    cases.raw_output = reference(format!("{prefix}/raw.txt"), raw.as_bytes());
    let environment = environment(profile);
    Environment::parse(&serde_json::to_string(&environment).map_err(|e| e.to_string())?)?;
    view.required(COLLECTOR)?;
    let build = Build {
        source_commit: commit,
        source_tree: source.tree()?,
        host_target: TARGET.into(),
        toolchain: reference(
            format!(
                "{}/toolchains/{}.json",
                profile.evidence(),
                reference("", report.as_bytes()).sha256
            ),
            report.as_bytes(),
        ),
        features: profile.features(),
        environment: reference(
            format!("{prefix}/environment.json"),
            serde_json::to_string(&environment).unwrap().as_bytes(),
        ),
        dependency_graph: reference(
            format!("{prefix}/graph.json"),
            serde_json::to_string(&graph).unwrap().as_bytes(),
        ),
        covered_inputs: graph.inputs.clone(),
        absent_inputs: absent,
    };
    view.verify()?;
    Ok(Witness {
        schema_version: 1,
        run_id,
        run_attempt,
        workflow_commit,
        build,
        graph,
        environment,
        provenance: if profile == profile::Profile::Channel {
            vec![Provenance {
                kind: ProvenanceKind::Source,
                origin: "isolated channel-validation source contract 0.0.0; not a CLI release"
                    .into(),
                file: original.obligations.unwrap().acquired_inputs[0].clone(),
            }]
        } else {
            original
                .obligations
                .unwrap()
                .acquired_inputs
                .into_iter()
                .map(|file| Provenance {
                    kind: ProvenanceKind::Fixture,
                    origin: format!(
                        "isolated {} fixture provenance; not live upstream execution",
                        profile.version()
                    ),
                    file,
                })
                .collect()
        },
        cases,
        toolchain_report: report,
        raw_output: raw,
    })
}
pub(super) fn environment(profile: profile::Profile) -> Environment {
    let mut environment = Environment {
        schema_version: 1,
        target: TARGET.into(),
        features: profile.features(),
        variables: [
            (
                "CARGO_CONFIG_POLICY",
                "no repository/ancestor/home configuration",
            ),
            ("CARGO_HOME", "verified locked registry cache"),
            ("HOME", "fresh empty directory"),
            ("PATH", "pinned Rust toolchain bin:/usr/bin:/bin"),
            ("RUSTUP_TOOLCHAIN", TOOLCHAIN),
            ("RUSTC", "pinned rustc executable"),
            (
                "CARGO_ENCODED_RUSTFLAGS",
                "remap WORKSPACE=/depth-input,TARGET=/depth-target,CARGO_HOME=/depth-cargo;debuginfo=0",
            ),
            ("CARGO_NET_OFFLINE", "true"),
            ("CARGO_INCREMENTAL", "0"),
            ("SOURCE_DATE_EPOCH", "0"),
            ("LANG", "C"),
            ("LC_ALL", "C"),
            ("TZ", "UTC"),
        ]
        .into_iter()
        .map(|(name, value)| Variable {
            name: name.into(),
            value: value.into(),
        })
        .collect(),
    };
    if profile == profile::Profile::Core {
        environment.variables.push(Variable {
            name: "CARGO_BUILD_JOBS".into(),
            value: "2".into(),
        });
    }
    if profile.synthetic() {
        environment.variables.push(Variable {
            name: "DEPTH_FIXTURE_UPSTREAM_VERSION".into(),
            value: profile.version().into(),
        });
    }
    environment
}
pub(super) fn collect(workspace: &Path) -> Result<(), String> {
    let root = fs::canonicalize(workspace).map_err(|e| e.to_string())?;
    collect_profile(&root, profile::Profile::Channel)
}
pub(super) fn collect_profile(root: &Path, profile: profile::Profile) -> Result<(), String> {
    if super::reporting::dispatch_installed(root, profile)? {
        return Ok(());
    }
    let result = witness(root, profile);
    let value = match &result {
        Ok(w) => serde_json::to_value(w).map_err(|e| e.to_string())?,
        Err(reason) => json!({"schema_version":1,"unavailable":reason}),
    };
    let bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    if bytes.len() > 1048576 {
        return Err("witness bounds exceeded".into());
    }
    let destination = root.join(match profile {
        profile::Profile::Channel => "target/depth-ci",
        profile::Profile::Core => "target/depth-core",
        profile::Profile::Synthetic | profile::Profile::SyntheticOnboarding => {
            "target/depth-synthetic"
        }
    });
    fs::create_dir_all(&destination).map_err(|e| e.to_string())?;
    fs::write(destination.join("witness.json"), bytes).map_err(|e| e.to_string())?;
    if let Err(reason) = result {
        eprintln!("isolated depth witness unavailable: {reason}");
    }
    Ok(())
}

fn host_header() -> Result<(u64, u64, String), String> {
    let positive = |name| {
        std::env::var(name)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|v| *v > 0)
            .ok_or_else(|| format!("missing positive {name}"))
    };
    let workflow = std::env::var("DEPTH_WORKFLOW_SHA").map_err(|_| "missing workflow SHA")?;
    if workflow.len() != 40
        || !workflow
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid workflow implementation SHA".into());
    }
    Ok((
        positive("GITHUB_RUN_ID")?,
        positive("GITHUB_RUN_ATTEMPT")?,
        workflow,
    ))
}

/// Reuse the canonical synthetic collect/upload/bind steps for either compiled Event binding.
pub(super) fn collect_synthetic(root: &Path) -> Result<(), String> {
    let source = Source::tip(root, "HEAD")?;
    let profile = profile::Profile::synthetic_in(&source)?;
    collect_profile(root, profile)
}

/// The pinned compiler's own sysroot. The caller's environment can make it load another toolchain's
/// libraries (`cargo run` puts its own on `LD_LIBRARY_PATH`) and report that toolchain instead.
fn sysroot(rustc: &Path) -> Result<PathBuf, String> {
    let raw = output(Command::new(rustc).env_clear().args(["--print", "sysroot"]))?;
    Ok(PathBuf::from(
        std::str::from_utf8(&raw).map_err(|e| e.to_string())?.trim(),
    ))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A sysroot asked for under `cargo run` once named another toolchain with the same release.
    #[test]
    fn the_sysroot_is_asked_for_without_the_callers_environment() {
        let dir = tempfile::tempdir().unwrap();
        let rustc = dir.path().join("rustc");
        fs::write(
            &rustc,
            "#!/bin/sh\nprintf '/probe%s' \"${CARGO_MANIFEST_DIR:+-inherited}\"\n",
        )
        .unwrap();
        fs::set_permissions(&rustc, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(sysroot(&rustc).unwrap(), PathBuf::from("/probe"));
    }

    /// A harness with the tests a, b and c that logs each start. `odd` runs instead of passing b.
    fn harness(root: &Path, odd: &str) -> (BuildEnv, PathBuf, PathBuf) {
        let program = root.join("program");
        let log = root.join("started");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nif [ \"$1\" = --list ]; then printf 'a: test\\nb: test\\nc: test\\n'; exit; fi\n\
                 echo \"$2\" >> {}\nif [ \"$2\" = b ]; then {odd}; fi\necho \"test $2 ... ok\"\n\
                 echo 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out'\n",
                log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let env = BuildEnv {
            profile: profile::Profile::Core,
            rustc: "/never-run".into(),
            cargo: "/never-run".into(),
            sysroot: "/never-run".into(),
            cargo_home: "/never-run".into(),
            home: tempfile::tempdir().unwrap(),
            target: tempfile::tempdir().unwrap(),
            root: root.into(),
        };
        (env, program, log)
    }
    fn reached(cases: &Cases) -> Vec<(&str, CaseOutcome)> {
        cases
            .executed
            .iter()
            .map(|r| (r.case.name.as_str(), r.outcome.clone()))
            .collect()
    }
    /// A test that is cut off before its summary loses only its own outcome.
    #[test]
    fn a_test_that_is_cut_off_keeps_the_outcomes_around_it() {
        for odd in [
            "echo 'test b ... ok'; exit 124",
            "kill -9 $$",
            "head -c 1048577 /dev/zero; exit 0",
        ] {
            let root = tempfile::tempdir().unwrap();
            let (env, program, _) = harness(root.path(), odd);
            let names = ["a", "b", "c"].map(str::to_owned);
            let (cases, _, recognized) = execute(&env, &program, &names, true, || false).unwrap();
            assert!(!recognized, "{odd}");
            assert_eq!(
                reached(&cases),
                [
                    ("a", CaseOutcome::Passed),
                    ("b", CaseOutcome::Aborted),
                    ("c", CaseOutcome::Passed)
                ],
                "{odd}"
            );
        }
    }
    /// An interruption between two tests keeps what already ran and starts nothing more.
    #[test]
    fn a_stopped_test_run_keeps_the_outcomes_it_reached() {
        let root = tempfile::tempdir().unwrap();
        let (env, program, log) = harness(root.path(), ":");
        let names = ["a", "b", "c"].map(str::to_owned);
        let checks = std::cell::Cell::new(0);
        let stopped = || checks.replace(checks.get() + 1) == 2;
        let (cases, _, recognized) = execute(&env, &program, &names, true, stopped).unwrap();
        assert!(recognized);
        assert_eq!(
            reached(&cases),
            [("a", CaseOutcome::Passed), ("b", CaseOutcome::Passed)]
        );
        assert_eq!(cases.requested.len(), 3);
        assert_eq!(fs::read_to_string(log).unwrap(), "a\nb\n");
    }
}
