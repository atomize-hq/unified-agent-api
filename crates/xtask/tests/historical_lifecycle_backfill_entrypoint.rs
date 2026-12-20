use std::{
    fs,
    path::{Path, PathBuf},
};

use clap::{Parser, Subcommand};
use serde_json::Value;
use sha2::{Digest, Sha256};
use xtask::{
    agent_lifecycle::{
        load_lifecycle_state, reconstruct_publication_ready_state_from_closed_baseline,
        LifecycleStage, PublicationReadyPacket,
    },
    approval_artifact::{load_approval_artifact, ApprovalMaintenanceMode},
    prepare_publication::validate_runtime_evidence_run_for_approval,
    proving_run_closeout,
};

#[allow(dead_code)]
#[path = "../src/historical_lifecycle_backfill.rs"]
mod historical_lifecycle_backfill;
#[path = "support/lifecycle_depth.rs"]
mod lifecycle_depth;

#[path = "support/onboard_agent_harness.rs"]
mod harness;

use harness::{fixture_root, seed_hazel_approval_artifact, sha256_hex, HarnessOutput};

#[derive(Debug, Parser)]
#[command(name = "xtask")]
#[command(about = "Project automation tasks")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    HistoricalLifecycleBackfill(historical_lifecycle_backfill::Args),
}

fn run_cli<I, S>(argv: I, workspace_root: &Path) -> HarnessOutput
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args = argv
        .into_iter()
        .map(|arg| arg.as_ref().to_string())
        .collect::<Vec<_>>();

    match Cli::try_parse_from(args) {
        Ok(cli) => {
            let mut stdout = Vec::new();
            let mut stderr = String::new();
            let exit_code = match cli.command {
                Command::HistoricalLifecycleBackfill(args) => {
                    match historical_lifecycle_backfill::run_in_workspace(
                        workspace_root,
                        args,
                        &mut stdout,
                    ) {
                        Ok(()) => 0,
                        Err(err) => {
                            stderr = format!("{err}\n");
                            err.exit_code()
                        }
                    }
                }
            };
            HarnessOutput {
                exit_code,
                stdout: String::from_utf8(stdout).expect("stdout must be utf-8"),
                stderr,
            }
        }
        Err(err) => HarnessOutput {
            exit_code: err.exit_code(),
            stdout: String::new(),
            stderr: err.to_string(),
        },
    }
}

fn prepare_fixture(prefix: &str) -> (PathBuf, String) {
    let fixture = fixture_root(prefix);
    let approval_path = seed_hazel_approval_artifact(
        &fixture,
        "docs/agents/lifecycle/claude-code-cli-onboarding/governance/approved-agent.toml",
        "claude-code-cli-onboarding",
    );
    // Only the historical agents can be backfilled, so the approval becomes one of theirs.
    let approval = fs::read_to_string(fixture.join(&approval_path)).expect("read approval");
    let deferred = approval.find("[descriptor.maintenance]").expect("deferral");
    let approval = approval[..deferred]
        .replace("hazel_cli", "claude_code")
        .replace("hazel-cli", "claude-code")
        .replace("Hazel CLI", "Claude Code");
    let watched = concat!(
        "[descriptor.maintenance]\n",
        "mode = \"release_watch_enrolled\"\n",
        "[descriptor.maintenance.release_watch]\n",
        "enabled = true\n",
        "version_policy = \"upstream_stable_pointer\"\n",
        "dispatch_kind = \"packet_pr\"\n",
        "[descriptor.maintenance.release_watch.upstream]\n",
        "source_kind = \"npm_dist_tag\"\n",
        "package = \"@anthropic-ai/claude-code\"\n",
        "dist_tag = \"stable\"\n",
    );
    fs::write(fixture.join(&approval_path), approval + watched).expect("write approval");
    let approval_sha = sha256_hex(&fixture.join(&approval_path));

    write_json(
        &fixture.join(
            "docs/agents/lifecycle/claude-code-cli-onboarding/governance/lifecycle-state.json",
        ),
        &serde_json::json!({
            "schema_version": "1",
            "agent_id": "claude_code",
            "onboarding_pack_prefix": "claude-code-cli-onboarding",
            "approval_artifact_path": approval_path,
            "approval_artifact_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "lifecycle_stage": "closed_baseline",
            "support_tier": "publication_backed",
            "side_states": [],
            "current_owner_command": "historical-lifecycle-backfill",
            "expected_next_command": "none",
            "last_transition_at": "2026-04-21T11:23:09Z",
            "last_transition_by": "historical-lifecycle-backfill-entrypoint-test",
            "required_evidence": [
                "registry_entry",
                "docs_pack",
                "manifest_root_skeleton",
                "runtime_write_complete",
                "implementation_summary_present",
                "publication_packet_written",
                "proving_run_closeout_written"
            ],
            "satisfied_evidence": [
                "registry_entry",
                "docs_pack",
                "manifest_root_skeleton",
                "runtime_write_complete",
                "implementation_summary_present",
                "publication_packet_written",
                "proving_run_closeout_written"
            ],
            "blocking_issues": [],
            "retryable_failures": [],
            "active_runtime_evidence_run_id": Value::Null,
            "implementation_summary": {
                "requested_runtime_profile": "default",
                "achieved_runtime_profile": "default",
                "primary_template": "claude_code",
                "template_lineage": ["claude_code"],
                "landed_surfaces": [
                    "wrapper_runtime",
                    "backend_harness",
                    "runtime_manifest_evidence"
                ],
                "deferred_surfaces": [],
                "minimal_profile_justification": Value::Null
            },
            "publication_packet_path": "docs/agents/lifecycle/claude-code-cli-onboarding/governance/publication-ready.json",
            "publication_packet_sha256": "deadbeef",
            "closeout_baseline_path": "docs/agents/lifecycle/claude-code-cli-onboarding/governance/proving-run-closeout.json"
        }),
    );
    write_json(
        &fixture.join(
            "docs/agents/lifecycle/claude-code-cli-onboarding/governance/proving-run-closeout.json",
        ),
        &serde_json::json!({
            "state": "closed",
            "approval_ref": approval_path,
            "approval_sha256": approval_sha,
            "approval_source": "historical-m3-backfill",
            "maintenance_settlement": Value::Null,
            "manual_control_plane_edits": 0,
            "partial_write_incidents": 0,
            "ambiguous_ownership_incidents": 0,
            "duration_seconds": Value::Null,
            "duration_missing_reason": "Exact duration not recoverable from committed evidence.",
            "residual_friction": Value::Null,
            "explicit_none_reason": "No residual friction remained in the committed proving-run evidence.",
            "preflight_passed": true,
            "recorded_at": "2026-04-21T11:23:09Z",
            "commit": "6b7d5f6e9cf2bf54933659f5700bb59d1f8a95e8"
        }),
    );

    write_text(
        &fixture.join("crates/claude_code/src/lib.rs"),
        "#![forbid(unsafe_code)]\n",
    );
    write_text(
        &fixture.join("crates/agent_api/src/backends/claude_code/backend.rs"),
        "#![forbid(unsafe_code)]\n",
    );
    write_text(
        &fixture.join("crates/agent_api/src/backends/claude_code/mod.rs"),
        "#![forbid(unsafe_code)]\n",
    );
    write_text(
        &fixture.join("crates/agent_api/src/backends/claude_code/harness.rs"),
        "#![forbid(unsafe_code)]\n",
    );
    write_text(
        &fixture.join("crates/agent_api/src/backends/claude_code/mapping.rs"),
        "#![forbid(unsafe_code)]\n",
    );
    write_text(
        &fixture.join("crates/agent_api/src/backends/claude_code/util.rs"),
        "#![forbid(unsafe_code)]\n",
    );
    write_text(
        &fixture.join("crates/agent_api/src/backends/claude_code/internal/ignored.rs"),
        "#![forbid(unsafe_code)]\n",
    );
    write_text(
        &fixture.join("crates/claude_code/src/wrapper_coverage_manifest.rs"),
        "#![forbid(unsafe_code)]\n",
    );
    write_text(
        &fixture.join("cli_manifests/claude_code/snapshots/default.json"),
        "{}\n",
    );
    write_text(
        &fixture.join("cli_manifests/claude_code/snapshots/union.json"),
        "{}\n",
    );
    write_text(
        &fixture.join("cli_manifests/claude_code/supplement/notes.md"),
        "# Notes\n",
    );
    write_text(
        &fixture.join("cli_manifests/claude_code/supplement/commands.md"),
        "# Commands\n",
    );

    (fixture, approval_path)
}

#[test]
fn historical_lifecycle_backfill_rebuilds_multi_file_runtime_evidence_and_downstream_packet() {
    let (fixture, approval_path) = prepare_fixture("historical-lifecycle-backfill-multi-file");
    let output = run_cli(
        [
            "xtask",
            "historical-lifecycle-backfill",
            "--agent",
            "claude_code",
        ],
        &fixture,
    );
    assert_eq!(output.exit_code, 0, "stderr:\n{}", output.stderr);

    let approval =
        load_approval_artifact(&fixture, &approval_path).expect("load approval after backfill");
    let runtime = validate_runtime_evidence_run_for_approval(
        &fixture,
        &approval,
        "historical-claude_code-runtime-follow-on",
    )
    .expect("validate rebuilt runtime evidence");
    assert_eq!(runtime.run_id, "historical-claude_code-runtime-follow-on");

    let run_root = fixture.join(
        "docs/agents/.uaa-temp/runtime-follow-on/runs/historical-claude_code-runtime-follow-on",
    );
    let written_paths: Vec<String> = serde_json::from_slice(
        &fs::read(run_root.join("written-paths.json")).expect("read written paths"),
    )
    .expect("parse written paths");
    assert!(
        written_paths.contains(&"crates/agent_api/src/backends/claude_code/backend.rs".to_string())
    );
    assert!(written_paths.contains(&"crates/agent_api/src/backends/claude_code/mod.rs".to_string()));
    assert!(
        written_paths.contains(&"crates/agent_api/src/backends/claude_code/harness.rs".to_string())
    );
    assert!(
        written_paths.contains(&"crates/agent_api/src/backends/claude_code/mapping.rs".to_string())
    );
    assert!(
        written_paths.contains(&"crates/agent_api/src/backends/claude_code/util.rs".to_string())
    );
    assert!(!written_paths
        .contains(&"crates/agent_api/src/backends/claude_code/internal/ignored.rs".to_string()));
    assert!(written_paths.contains(&"cli_manifests/claude_code/snapshots/default.json".to_string()));
    assert!(written_paths.contains(&"cli_manifests/claude_code/snapshots/union.json".to_string()));
    assert!(written_paths.contains(&"cli_manifests/claude_code/supplement/notes.md".to_string()));
    assert!(written_paths.contains(&"cli_manifests/claude_code/supplement/commands.md".to_string()));

    let lifecycle = load_lifecycle_state(
        &fixture,
        "docs/agents/lifecycle/claude-code-cli-onboarding/governance/lifecycle-state.json",
    )
    .expect("load lifecycle");
    assert_eq!(lifecycle.lifecycle_stage, LifecycleStage::ClosedBaseline);
    assert_eq!(lifecycle.approval_artifact_sha256, approval.sha256);

    let packet_bytes = fs::read(fixture.join(
        "docs/agents/lifecycle/claude-code-cli-onboarding/governance/publication-ready.json",
    ))
    .expect("read publication packet");
    let packet: PublicationReadyPacket =
        serde_json::from_slice(&packet_bytes).expect("parse publication packet");
    packet
        .validate()
        .expect("validate publication packet schema");
    assert_eq!(packet.approval_artifact_sha256, approval.sha256);
    assert_eq!(
        packet.runtime_evidence_paths,
        runtime.runtime_evidence_paths
    );
    let mut reconstructed = lifecycle.clone();
    reconstructed.publication_packet_path = None;
    reconstructed.publication_packet_sha256 = None;
    reconstructed.closeout_baseline_path = None;
    let reconstructed = reconstruct_publication_ready_state_from_closed_baseline(&reconstructed);
    let expected_lifecycle_state_sha256 = sha256_pretty_json(&reconstructed);
    assert_eq!(
        packet.lifecycle_state_sha256,
        expected_lifecycle_state_sha256
    );
    assert_eq!(
        lifecycle.publication_packet_path.as_deref(),
        Some("docs/agents/lifecycle/claude-code-cli-onboarding/governance/publication-ready.json")
    );
    let closeout_rel =
        "docs/agents/lifecycle/claude-code-cli-onboarding/governance/proving-run-closeout.json";
    let closeout_path = fixture.join(closeout_rel);
    let closeout = proving_run_closeout::load_validated_closeout_with_states(
        &fixture,
        Path::new(closeout_rel),
        &closeout_path,
        proving_run_closeout::ProvingRunCloseoutExpected {
            approval_path: Some(Path::new(&approval_path)),
            onboarding_pack_prefix: "claude-code-cli-onboarding",
        },
        proving_run_closeout::ProvingRunCloseoutState::all(),
    )
    .expect("load closeout through shared parser");
    assert_eq!(closeout.state.as_str(), "closed");
    let maintenance = closeout
        .maintenance_settlement
        .as_ref()
        .expect("historical backfill should settle maintenance");
    assert_eq!(maintenance.mode.as_str(), "release_watch_enrolled");
    assert_eq!(
        maintenance.approval_section_sha256,
        approval.maintenance.section_sha256
    );
    match &approval.maintenance.mode {
        ApprovalMaintenanceMode::ReleaseWatchEnrolled {
            release_watch_sha256,
            ..
        } => assert_eq!(
            maintenance.release_watch_sha256.as_deref(),
            Some(release_watch_sha256.as_str())
        ),
        ApprovalMaintenanceMode::ExplicitlyDeferred { .. } => {
            panic!("fixture approval must remain enrolled")
        }
    }
    assert!(maintenance.deferral_sha256.is_none());
    assert_eq!(
        fs::read_to_string(&closeout_path).expect("read closeout"),
        proving_run_closeout::render_closeout_json(&closeout)
            .expect("render closeout through shared serializer")
    );
}

fn write_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    let mut bytes = serde_json::to_vec_pretty(value).expect("serialize json");
    bytes.push(b'\n');
    fs::write(path, bytes).expect("write json");
}

fn write_text(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, contents).expect("write text");
}

fn sha256_pretty_json<T: serde::Serialize>(value: &T) -> String {
    let mut bytes = serde_json::to_vec_pretty(value).expect("serialize json");
    bytes.push(b'\n');
    hex::encode(Sha256::digest(bytes))
}

/// NE7: `historical-lifecycle-backfill` keeps the `support_depth` object byte for byte (OF-P2).
#[test]
fn historical_lifecycle_backfill_preserves_the_lifecycle_depth_object() {
    let (fixture, _) = prepare_fixture("historical-lifecycle-backfill-depth-object");
    let lifecycle_path = fixture
        .join("docs/agents/lifecycle/claude-code-cli-onboarding/governance/lifecycle-state.json");
    let object = lifecycle_depth::inject_noncanonical_depth_object(&lifecycle_path);
    let output = run_cli(
        [
            "xtask",
            "historical-lifecycle-backfill",
            "--agent",
            "claude_code",
        ],
        &fixture,
    );
    assert_eq!(output.exit_code, 0, "stderr:\n{}", output.stderr);
    lifecycle_depth::assert_depth_preserved(&lifecycle_path, &object);
}

/// NE7: a lifecycle state whose depth members cannot be read is refused before backfill writes
/// anything, so no runtime evidence, packet or closeout is left half written.
#[test]
fn historical_lifecycle_backfill_refuses_an_unreadable_depth_object_before_writing() {
    let (fixture, _) = prepare_fixture("historical-lifecycle-backfill-depth-refused");
    let lifecycle_path = fixture
        .join("docs/agents/lifecycle/claude-code-cli-onboarding/governance/lifecycle-state.json");
    let object = lifecycle_depth::inject_noncanonical_depth_object(&lifecycle_path);
    let text = fs::read_to_string(&lifecycle_path).expect("read lifecycle state");
    let repeated = text.replacen(
        "\"support_depth\":",
        &format!("\"support_depth\": {object},\n  \"support\\u005fdepth\":"),
        1,
    );
    fs::write(&lifecycle_path, repeated).expect("write lifecycle state");
    let before = lifecycle_depth::snapshot(&fixture);
    let output = run_cli(
        [
            "xtask",
            "historical-lifecycle-backfill",
            "--agent",
            "claude_code",
        ],
        &fixture,
    );
    assert_ne!(output.exit_code, 0, "stdout:\n{}", output.stdout);
    assert!(
        output.stderr.contains("duplicate field"),
        "{}",
        output.stderr
    );
    assert_eq!(lifecycle_depth::snapshot(&fixture), before);
}

/// NE7: a depth object that reads but does not validate, such as one whose P identity is not a
/// digest, is refused while backfill is still preparing, before it writes runtime evidence, a
/// packet, a closeout or any directory.
#[test]
fn historical_lifecycle_backfill_refuses_an_invalid_depth_digest_before_writing() {
    let (fixture, _) = prepare_fixture("historical-lifecycle-backfill-depth-invalid");
    let lifecycle_path = fixture
        .join("docs/agents/lifecycle/claude-code-cli-onboarding/governance/lifecycle-state.json");
    lifecycle_depth::inject_depth_object(&lifecycle_path);
    let text = fs::read_to_string(&lifecycle_path).expect("read lifecycle state");
    let invalid = text.replacen(
        &format!("\"policy_identity\": \"{}\"", "a".repeat(64)),
        "\"policy_identity\": \"invalid\"",
        1,
    );
    assert_ne!(invalid, text);
    fs::write(&lifecycle_path, invalid).expect("write lifecycle state");
    let before = lifecycle_depth::snapshot(&fixture);
    let output = run_cli(
        [
            "xtask",
            "historical-lifecycle-backfill",
            "--agent",
            "claude_code",
        ],
        &fixture,
    );
    assert_ne!(output.exit_code, 0, "stdout:\n{}", output.stdout);
    assert!(
        output.stderr.contains("support_depth.policy_identity"),
        "{}",
        output.stderr
    );
    assert_eq!(lifecycle_depth::snapshot(&fixture), before);
}

/// NE7: every selected agent is prepared before any is written, so an agent that cannot be
/// backfilled leaves an earlier, valid agent unwritten too.
#[test]
fn historical_lifecycle_backfill_writes_no_agent_until_every_agent_is_prepared() {
    let (fixture, _) = prepare_fixture("historical-lifecycle-backfill-all-or-nothing");
    // A directory of the caller's at the name an earlier scratch check used, with this process's
    // id, is not backfill's to create, change or remove.
    let foreign = fixture.join(format!(
        "docs/agents/.uaa-temp/runtime-follow-on/runs/.check-historical-claude_code-runtime-follow-on-{}",
        std::process::id()
    ));
    fs::create_dir_all(&foreign).expect("create caller directory");
    fs::write(foreign.join("keep.txt"), "the caller's\n").expect("write caller file");
    let before = lifecycle_depth::snapshot(&fixture);
    let output = run_cli(
        [
            "xtask",
            "historical-lifecycle-backfill",
            "--agent",
            "claude_code",
            "--agent",
            "codex",
        ],
        &fixture,
    );
    assert_ne!(output.exit_code, 0, "stdout:\n{}", output.stdout);
    assert!(!output.stdout.contains("claude_code"), "{}", output.stdout);
    assert_eq!(lifecycle_depth::snapshot(&fixture), before);

    // Alone, the valid agent backfills, and the caller's directory is still untouched.
    let output = run_cli(
        [
            "xtask",
            "historical-lifecycle-backfill",
            "--agent",
            "claude_code",
        ],
        &fixture,
    );
    assert_eq!(output.exit_code, 0, "stderr:\n{}", output.stderr);
    assert_eq!(
        fs::read_to_string(foreign.join("keep.txt")).expect("caller file"),
        "the caller's\n"
    );
}

fn backfill_args() -> historical_lifecycle_backfill::Args {
    historical_lifecycle_backfill::Args::try_parse_from(["backfill", "--agent", "claude_code"])
        .expect("args")
}

/// NE7: backfill prepares in a scratch directory outside the workspace. A temporary directory
/// inside the workspace (as a TMPDIR there would give) is refused before anything is written.
#[test]
fn historical_lifecycle_backfill_refuses_a_scratch_parent_inside_the_workspace() {
    let (fixture, _) = prepare_fixture("historical-lifecycle-backfill-scratch-inside");
    let inside = fixture.join("docs/agents/.uaa-temp/tmp");
    fs::create_dir_all(&inside).expect("create temp parent");
    let before = lifecycle_depth::snapshot(&fixture);
    let mut stdout = Vec::new();
    let err = historical_lifecycle_backfill::run_in_workspace_with_scratch(
        &fixture,
        backfill_args(),
        &mut stdout,
        &inside,
    )
    .expect_err("a scratch parent inside the workspace is refused");
    assert!(err.to_string().contains("inside the workspace"), "{err}");
    assert_eq!(lifecycle_depth::snapshot(&fixture), before);

    // A parent outside the workspace is used, and nothing is left in it.
    let outside = tempfile::tempdir().expect("outside parent");
    historical_lifecycle_backfill::run_in_workspace_with_scratch(
        &fixture,
        backfill_args(),
        &mut stdout,
        outside.path(),
    )
    .expect("backfill with an outside scratch parent");
    assert_eq!(fs::read_dir(outside.path()).expect("read").count(), 0);
}

/// NE7: the runtime evidence written is exactly the bundle validated while preparing. An input
/// that changes between preparing and writing does not change what is written.
#[test]
fn historical_lifecycle_backfill_writes_the_bundle_it_prepared() {
    let (fixture, _) = prepare_fixture("historical-lifecycle-backfill-retained");
    let scratch = tempfile::tempdir().expect("scratch parent");
    let prepared =
        historical_lifecycle_backfill::prepare_backfill(&fixture, &backfill_args(), scratch.path())
            .expect("prepare");

    // A runtime-owned output appears after preparing; deriving the bundle now would list it.
    let late = "crates/agent_api/src/backends/claude_code/late.rs";
    fs::write(fixture.join(late), "// late\n").expect("write late output");
    let mut stdout = Vec::new();
    historical_lifecycle_backfill::write_prepared(&fixture, prepared, &mut stdout).expect("write");
    let written_paths = fixture.join(
        "docs/agents/.uaa-temp/runtime-follow-on/runs/historical-claude_code-runtime-follow-on/written-paths.json",
    );
    let written = fs::read_to_string(&written_paths).expect("read written paths");
    assert!(!written.contains("late.rs"), "{written}");

    // Preparing again does list it, so the input mattered.
    let output = run_cli(
        [
            "xtask",
            "historical-lifecycle-backfill",
            "--agent",
            "claude_code",
        ],
        &fixture,
    );
    assert_eq!(output.exit_code, 0, "stderr:\n{}", output.stderr);
    let rewritten = fs::read_to_string(&written_paths).expect("read written paths");
    assert!(rewritten.contains("late.rs"), "{rewritten}");
}

/// An agent onboarded later has real records, which a backfill would replace.
#[test]
fn historical_lifecycle_backfill_refuses_a_later_agent() {
    let (fixture, _) = prepare_fixture("historical-lifecycle-backfill-later-agent");
    let before = lifecycle_depth::snapshot(&fixture);
    let args = [
        "xtask",
        "historical-lifecycle-backfill",
        "--agent",
        "hazel_cli",
    ];
    let output = run_cli(args, &fixture);
    assert_ne!(output.exit_code, 0, "stdout:\n{}", output.stdout);
    assert!(output.stderr.contains("only supports: codex, claude_code"));
    assert_eq!(lifecycle_depth::snapshot(&fixture), before);
}
