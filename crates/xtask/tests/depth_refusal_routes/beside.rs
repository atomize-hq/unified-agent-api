//! Support depth belongs to one agent and the versions it has records for. Every command that works
//! on something else does exactly what it does in the same workspace without depth.
use super::support::{
    changed_outside_git, ordinary_registry, published_about_others, snapshot, synthetic_record,
    without_git, write, Workspace, MATRIX, REGISTRY,
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use xtask::support_matrix::MARKDOWN_OUTPUT_PATH;

const CODEX: &str = "cli_manifests/codex";
const CLAUDE: &str = "cli_manifests/claude_code";
const ENROLLED: &str = "0.156.1";
const OWN_RECORD: &str = "cli_manifests/codex/reports/0.156.1/depth-record.json";
const RECORD: &str = "cli_manifests/codex/reports/0.1.0/depth-record.json";

/// Run `args` beside Codex's enabled depth and in the same workspace without it. Both must end
/// alike: the same status and message, the same files with the same bytes. Returns what changed.
fn same_as_without_depth(prepare: impl Fn(&Path), args: &[&str], succeeds: bool) -> Vec<PathBuf> {
    same_after(|ws| prepare(ws.root()), args, succeeds)
}
fn same_after(prepare: impl Fn(&Workspace), args: &[&str], succeeds: bool) -> Vec<PathBuf> {
    let run = |ws: Workspace, enrolled: bool| {
        prepare(&ws);
        let before = snapshot(ws.root());
        let out = ws.xtask(args);
        let stderr = String::from_utf8_lossy(&out.stderr)
            .replace(&ws.root().display().to_string(), "<root>");
        assert_eq!(
            out.status.success(),
            succeeds,
            "{args:?} enrolled={enrolled}: {stderr}"
        );
        assert!(!stderr.contains("unsupported depth"), "{args:?}: {stderr}");
        let registry = fs::read_to_string(ws.root().join(REGISTRY)).unwrap();
        assert_eq!(registry.contains("[agents.support_depth]"), enrolled);
        // Only the enrolled copy may be a repository (it is when its record keeps results). The
        // command may not write to it; the two copies are then compared without it.
        let after = snapshot(ws.root());
        let changed = changed_outside_git(&before, &after, &format!("{args:?}"));
        let mut after = without_git(after);
        // Both registries differ by the declaration alone, before and after, and the support matrix
        // by what it says about the declared version.
        for path in [REGISTRY, MATRIX, MARKDOWN_OUTPUT_PATH] {
            assert!(after.remove(Path::new(path)).is_some());
        }
        // This checkout can already hold the declared version's record. Nobody else changes that.
        let record = Path::new(OWN_RECORD);
        assert!(!changed.iter().any(|path| path == record));
        after.remove(record);
        (stderr, changed, (after, published_about_others(ws.root())))
    };
    let (message, paths, files) = run(Workspace::enrolled(), true);
    let (expected_message, expected_paths, expected_files) = run(Workspace::plain(), false);
    assert_eq!(paths, expected_paths, "{args:?}");
    assert_eq!(files, expected_files, "{args:?}");
    assert_eq!(message, expected_message, "{args:?}");
    paths
}
fn paths(expected: &[&str]) -> Vec<PathBuf> {
    expected.iter().map(PathBuf::from).collect()
}

#[test]
fn another_agents_manifest_is_repaired_and_pruned_as_before() {
    let pointer = format!("{CLAUDE}/min_supported.txt");
    let version = fs::read_to_string(super::support::repo().join(&pointer)).unwrap();
    let fix = ["manifest-validate", "--root", CLAUDE, "--mode", "fix"];
    let untidy = |root: &Path| write(root, &pointer, format!("{}\r\nextra\n", version.trim()));
    assert_eq!(
        same_as_without_depth(untidy, &fix, true),
        paths(&[&pointer])
    );

    // With a broken pointer of the enrolled agent, the fix is still made. The report on the whole
    // repository then says so, with or without depth.
    let broken = |root: &Path| {
        untidy(root);
        let pointer = format!("{CODEX}/pointers/latest_validated/x86_64-unknown-linux-musl.txt");
        write(root, &pointer, "not a version\nat all\n");
    };
    assert_eq!(
        same_as_without_depth(broken, &fix, false),
        paths(&[&pointer])
    );

    let old = |root: &Path| {
        for dir in ["snapshots", "reports"] {
            write(root, &format!("{CLAUDE}/{dir}/0.0.1/old.json"), "{}\n");
        }
    };
    let pruned =
        same_as_without_depth(old, &["manifest-retain", "--root", CLAUDE, "--apply"], true);
    for dir in ["snapshots", "reports"] {
        let gone = PathBuf::from(format!("{CLAUDE}/{dir}/0.0.1/old.json"));
        assert!(pruned.contains(&gone), "{pruned:?}");
    }
    assert!(pruned.iter().all(|p| p.starts_with(CLAUDE)), "{pruned:?}");
}

#[test]
fn a_file_the_caller_names_is_written_as_before() {
    let args = ["capability-matrix", "--out", "elsewhere/matrix.md"];
    assert_eq!(
        same_as_without_depth(|_| {}, &args, true),
        paths(&["elsewhere", "elsewhere/matrix.md"])
    );
}

#[test]
fn another_agents_surface_is_still_captured_into_its_manifest() {
    let stub = |root: &Path| {
        write(
            root,
            "stub-claude",
            "#!/bin/sh\ncase \"$*\" in *--version*) echo '2.1.274 (Claude Code)';; \
             *) echo 'Usage: claude [options]';; esac\n",
        );
        fs::set_permissions(root.join("stub-claude"), fs::Permissions::from_mode(0o755)).unwrap();
    };
    let captured = same_as_without_depth(
        stub,
        &[
            "claude-snapshot",
            "--claude-binary",
            "./stub-claude",
            "--out-dir",
            CLAUDE,
            "--collected-at",
            "2026-12-19T00:00:00Z",
        ],
        true,
    );
    assert_eq!(captured, paths(&[&format!("{CLAUDE}/current.json")]));
}

const FERN: [(&str, &str); 15] = [
    ("--agent-id", "fern"),
    ("--display-name", "Fern CLI"),
    ("--crate-path", "crates/fern"),
    ("--backend-module", "crates/agent_api/src/backends/fern"),
    ("--manifest-root", "cli_manifests/fern"),
    ("--package-name", "unified-agent-api-fern"),
    ("--canonical-target", "linux-x64"),
    (
        "--wrapper-coverage-binding-kind",
        "generated_from_wrapper_crate",
    ),
    ("--wrapper-coverage-source-path", "crates/fern"),
    ("--always-on-capability", "agent_api.run"),
    ("--support-matrix-enabled", "true"),
    ("--capability-matrix-enabled", "true"),
    ("--capability-matrix-target", "linux-x64"),
    ("--docs-release-track", "crates-io"),
    ("--onboarding-pack-prefix", "fern-cli-onboarding"),
];

/// A frozen record names shared sources too: a real one names the workspace manifest and all of the
/// adapter crate, which onboarding and every other agent's work change.
#[test]
fn shared_sources_a_record_names_stay_free_for_everyone_else() {
    let record = |ws: &Workspace| {
        use sha2::{Digest, Sha256};
        let mut named = vec![];
        for path in [
            "Cargo.lock",
            "Cargo.toml",
            "cli_manifests/codex/RULES.json",
            "crates/agent_api/Cargo.toml",
            "crates/agent_api/src/lib.rs",
            "crates/agent_api/src/runtime_advertising/data.rs",
            "crates/agent_api/src/runtime_support_data.rs",
        ] {
            let bytes = fs::read(ws.root().join(path)).unwrap();
            let sha256 = hex::encode(Sha256::digest(bytes));
            named.push(serde_json::json!({ "path": path, "sha256": sha256 }));
        }
        let mut record: serde_json::Value = serde_json::from_slice(&synthetic_record()).unwrap();
        let selection = &mut record["policy"]["selection"];
        selection["agent_id"] = "codex".into();
        selection["enrollment"]["version"] = "0.1.0".into();
        for mode in selection["enrollment"]["modes"].as_array_mut().unwrap() {
            mode["command_path"] = "codex exec".into();
        }
        record["obligations"]["acquired_inputs"] = named.into();
        let identity = |part: &serde_json::Value| xtask::depth_record::part_identity(part).unwrap();
        let policy = identity(&record["policy"]);
        record["policy"]["identity"] = policy.clone().into();
        record["obligations"]["policy_identity"] = policy.into();
        record["obligations"]["identity"] = identity(&record["obligations"]).into();
        record["execution"] = serde_json::Value::Null;
        record["acceptance_entries"] = serde_json::json!([]);
        write(ws.root(), RECORD, record.to_string());
    };
    let mut onboard = vec!["onboard-agent", "--write"];
    onboard.extend(FERN.into_iter().flat_map(|(flag, value)| [flag, value]));
    let run = |ws: Workspace| {
        let before = snapshot(ws.root());
        for args in [
            &onboard[..],
            &["scaffold-wrapper-crate", "--agent", "fern", "--write"],
        ] {
            let out = ws.xtask(args);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{args:?}: {stderr}");
        }
        let after = snapshot(ws.root());
        (
            changed_outside_git(&before, &after, "onboarding"),
            without_git(after),
        )
    };
    let enrolled = Workspace::enrolled();
    record(&enrolled);
    let (paths, files) = run(enrolled);
    let (expected, expected_files) = run(Workspace::plain());
    assert_eq!(paths, expected);
    assert!(paths.contains(&"Cargo.toml".into()), "{paths:?}");
    for path in paths.iter().filter(|p| *p != Path::new(REGISTRY)) {
        assert_eq!(files.get(path), expected_files.get(path), "{path:?}");
    }

    // The agent's own files stay protected.
    let ws = Workspace::enrolled();
    record(&ws);
    let beside = xtask::depth_routes::beside(ws.root(), "test")
        .unwrap()
        .unwrap();
    let check = |path: &str| {
        let mut bytes = fs::read(ws.root().join(path)).unwrap();
        bytes.push(b'\n');
        beside.check("test", &[(path.into(), bytes.as_slice())], &[])
    };
    check("crates/agent_api/src/lib.rs").unwrap();
    let error = check("cli_manifests/codex/RULES.json").unwrap_err();
    assert!(error.contains("relies on"), "{error}");
}

/// Registered, and then scaffolded while its backend does not exist yet.
#[test]
fn a_new_agent_is_onboarded_as_before() {
    let mut onboard = vec!["onboard-agent", "--write"];
    onboard.extend(FERN.into_iter().flat_map(|(flag, value)| [flag, value]));
    let written = same_as_without_depth(|_| {}, &onboard, true);
    // Its registry entry is delivered in one batch with everything that follows it.
    assert!(written.contains(&REGISTRY.into()), "{written:?}");
    assert!(written.contains(&"cli_manifests/fern/RULES.json".into()));

    let registered = |ws: &Workspace| {
        let out = ws.xtask(&onboard);
        assert!(out.status.success());
    };
    let scaffold = ["scaffold-wrapper-crate", "--agent", "fern", "--write"];
    let written = same_after(registered, &scaffold, true);
    assert!(written.contains(&"crates/fern/Cargo.toml".into()));

    // What everyone runs meanwhile, whether or not a half-onboarded agent lets it finish.
    for (args, succeeds) in [
        (&["support-matrix"][..], true),
        (&["capability-matrix"], true),
        (&["runtime-advertising-model"], false),
        (
            &[
                "manifest-validate",
                "--root",
                "cli_manifests/fern",
                "--mode",
                "fix",
            ],
            true,
        ),
        (
            &["manifest-validate", "--root", CLAUDE, "--mode", "fix"],
            true,
        ),
        (&["manifest-retain", "--root", CLAUDE, "--apply"], true),
    ] {
        same_after(registered, args, succeeds);
    }
}

/// Both agents were approved before approvals stated a maintenance mode, which these commands need.
fn complete_approval(root: &Path, approval: &str) {
    let stand_in = include_str!("../fixtures/stand-in/orchid/governance/approved-agent.toml");
    let (_, maintenance) = stand_in.split_once("\n[descriptor.maintenance]\n").unwrap();
    let own = fs::read_to_string(root.join(approval)).unwrap();
    write(
        root,
        approval,
        format!("{own}\n[descriptor.maintenance]\n{maintenance}"),
    );
    xtask::approval_artifact::load_approval_artifact(root, approval).unwrap();
}

/// The commands of the onboarding lane get as far as they do without depth, for every other agent.
/// Claude Code's onboarding is closed, so each then stops at its own reason.
#[test]
fn the_onboarding_lane_treats_another_agent_as_before() {
    let pack = "docs/agents/lifecycle/claude-code-cli-onboarding/governance";
    let approval = format!("{pack}/approved-agent.toml");
    let closeout = format!("{pack}/proving-run-closeout.json");
    for args in [
        &["prepare-publication", "--write"][..],
        &["refresh-publication", "--write"],
        &["repair-runtime-evidence", "--write"],
        &["runtime-follow-on", "--write", "--run-id", "beside-depth"],
        &["prepare-proving-run-closeout", "--write"],
        &["close-proving-run", "--closeout", &closeout],
    ] {
        let args = [args, &["--approval", &approval]].concat();
        same_as_without_depth(|root| complete_approval(root, &approval), &args, false);
    }
    let backfill = ["historical-lifecycle-backfill", "--agent", "claude_code"];
    same_as_without_depth(|_| {}, &backfill, false);
}

#[test]
fn the_onboarding_lane_has_no_depth_steps_for_the_agent_that_has_depth() {
    let ws = Workspace::enrolled();
    let pack = "docs/agents/lifecycle/codex-cli-onboarding/governance";
    let approval = format!("{pack}/approved-agent.toml");
    complete_approval(ws.root(), &approval);
    let closeout = format!("{pack}/proving-run-closeout.json");
    for args in [
        &["prepare-publication", "--write"][..],
        &["refresh-publication", "--write"],
        &["repair-runtime-evidence", "--write"],
        &["runtime-follow-on", "--write", "--run-id", "beside-depth"],
        &["prepare-proving-run-closeout", "--write"],
        &["close-proving-run", "--closeout", &closeout],
    ] {
        ws.assert_refuses(
            &[args, &["--approval", &approval]].concat(),
            "unsupported depth write (`codex` has support depth",
        );
    }
}

/// Pruning keeps every version with depth, and says so in the dry run as well.
#[test]
fn pruning_the_enrolled_agent_keeps_its_depth_versions() {
    let ws = Workspace::enrolled();
    for dir in ["snapshots", "reports"] {
        write(ws.root(), &format!("{CODEX}/{dir}/0.0.9/old.json"), "{}\n");
    }
    // Nothing else would keep the declared version: no pointer names it.
    for (name, version) in [
        ("min_supported.txt", "0.61.0"),
        ("latest_validated.txt", "0.155.0"),
    ] {
        write(
            ws.root(),
            &format!("{CODEX}/{name}"),
            format!("{version}\n"),
        );
    }
    let args = ["manifest-retain", "--root", CODEX];
    let plan = String::from_utf8(ws.xtask(&args).stdout).unwrap();
    let applied = ws.xtask(&[&args[..], &["--apply"]].concat());
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    let kept = plan.split("delete_versions:").next().unwrap();
    assert!(kept.contains(ENROLLED), "{plan}");
    for dir in ["snapshots", "reports"] {
        assert!(ws.root().join(format!("{CODEX}/{dir}/{ENROLLED}")).is_dir());
        assert!(!ws.root().join(format!("{CODEX}/{dir}/0.0.9")).exists());
    }
}

/// The check itself, for proposals no command makes today.
#[test]
fn nothing_beside_depth_can_change_what_depth_relies_on() {
    let ws = Workspace::enrolled();
    let snapshots = format!("{CODEX}/snapshots/0.1.0/union.json");
    let mut record: serde_json::Value = serde_json::from_slice(&synthetic_record()).unwrap();
    record["obligations"]["acquired_inputs"] =
        serde_json::json!([{ "path": snapshots, "sha256": "0".repeat(64) }]);
    write(ws.root(), RECORD, record.to_string());
    write(ws.root(), &snapshots, "{}\n");
    let beside = xtask::depth_routes::beside(ws.root(), "test")
        .unwrap()
        .expect("the enrolled agent owns this depth");
    let written = |path: &str, bytes: &str| {
        beside
            .check("test", &[(path.into(), bytes.as_bytes())], &[])
            .unwrap_err()
    };
    let removed = |path: &str| beside.check("test", &[], &[path.into()]).unwrap_err();

    // Both the version with a record and the declared one, which has none yet.
    let versions = beside.versions(&ws.root().canonicalize().unwrap().join(CODEX));
    assert_eq!(versions, ["0.1.0", ENROLLED].map(str::to_owned).into());
    assert!(beside.versions(Path::new(CLAUDE)).is_empty());

    assert!(written(RECORD, "{}").contains("proposed depth record"));
    assert!(written(&snapshots, "{ }\n").contains("relies on"));
    // The file itself, or a folder that holds it and takes output before all of it is known.
    for place in [snapshots.as_str(), &format!("{CODEX}/snapshots/0.1.0")] {
        let place = ws.root().join(place);
        let error = xtask::depth_routes::check_location(&beside, &place, "test").unwrap_err();
        assert!(error.contains("relies on"), "{error}");
    }
    let free = ws.root().join(format!("{CODEX}/raw_help/0.1.0"));
    xtask::depth_routes::check_location(&beside, &free, "test").unwrap();
    // Enrollment is neither withdrawn nor given by a command that does not own it.
    assert!(written(REGISTRY, &ordinary_registry()).contains("declared enrollment"));
    let nested = format!("nested/{REGISTRY}");
    let registry = fs::read_to_string(ws.root().join(REGISTRY)).unwrap();
    assert!(written(&nested, &registry).contains("declared enrollment"));
    assert!(
        written("../outside.txt", "").contains("outside")
            || written("../outside.txt", "").contains("path")
    );

    for path in [
        RECORD,
        &snapshots,
        REGISTRY,
        CODEX,
        &format!("{CODEX}/snapshots/0.1.0"),
        &format!("{CODEX}/reports/{ENROLLED}"),
        &format!("{CODEX}/snapshots/{ENROLLED}"),
    ] {
        assert!(removed(path).contains("support depth relies on"), "{path}");
    }
}
