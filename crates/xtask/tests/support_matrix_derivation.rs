#[path = "support/candidate_registry.rs"]
#[allow(clippy::duplicate_mod)]
mod candidate_registry;

#[path = "support/registry_fixture.rs"]
#[allow(clippy::duplicate_mod)]
mod registry_fixture;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use agent_api::RuntimeSupportRecord;
use serde_json::{json, Value};
use xtask::support_matrix::{
    derive_rows, derive_rows_for_test_roots, derive_validated_runtime_support_for_agent_root,
    derive_validated_runtime_support_for_test_roots,
    render_agent_api_runtime_support_data_for_test_roots, validate_publication_consistency,
    BackendSupportState, ManifestSupportState, PointerPromotionState, SupportRow, UaaSupportState,
};

const SEEDED_REGISTRY: &str = registry_fixture::stand_in_registry();
const CODEX_TARGET_TRIPLES: &[&str] = &[
    "aarch64-apple-darwin",
    "aarch64-unknown-linux-musl",
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-musl",
];

fn expected_codex_records_from_latest_validated(
    workspace_root: &Path,
) -> Vec<RuntimeSupportRecord> {
    CODEX_TARGET_TRIPLES
        .iter()
        .map(|target_triple| RuntimeSupportRecord {
            runtime_family: "codex".to_string(),
            target_triple: (*target_triple).to_string(),
            version: fs::read_to_string(
                workspace_root
                    .join("cli_manifests/codex/pointers/latest_validated")
                    .join(format!("{target_triple}.txt")),
            )
            .expect("read committed latest_validated pointer")
            .trim()
            .to_string(),
        })
        .collect()
}

fn make_temp_dir(prefix: &str) -> PathBuf {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time after unix epoch");
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        now.as_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn write_text(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, contents).expect("write file");
}

fn write_json(path: &Path, value: &Value) {
    let text = serde_json::to_string_pretty(value).expect("serialize json");
    write_text(path, &format!("{text}\n"));
}

fn write_seeded_agent_registry(workspace_root: &Path) {
    write_text(
        &workspace_root.join("crates/xtask/data/agent_registry.toml"),
        SEEDED_REGISTRY,
    );
}

#[allow(clippy::too_many_arguments)]
fn materialize_root(
    root: &Path,
    expected_targets: &[&str],
    current_version: &str,
    current_targets: &[&str],
    versions: &[(&str, &[&str])],
    pointers_supported: &[(&str, &str)],
    pointers_validated: &[(&str, &str)],
    reports: &[(&str, &str, Value)],
) {
    let inputs = current_targets
        .iter()
        .map(|target| {
            json!({
                "target_triple": target,
                "binary": { "semantic_version": current_version },
            })
        })
        .collect::<Vec<_>>();

    write_json(
        &root.join("current.json"),
        &json!({
            "expected_targets": expected_targets,
            "inputs": inputs,
        }),
    );

    for (version, supported_targets) in versions {
        write_json(
            &root.join("versions").join(format!("{version}.json")),
            &json!({
                "semantic_version": version,
                "coverage": {
                    "supported_targets": supported_targets,
                },
            }),
        );
    }

    for target in expected_targets {
        let latest_supported = pointers_supported
            .iter()
            .find_map(|(candidate, version)| (*candidate == *target).then_some(*version))
            .unwrap_or("none");
        let latest_validated = pointers_validated
            .iter()
            .find_map(|(candidate, version)| (*candidate == *target).then_some(*version))
            .unwrap_or("none");
        write_text(
            &root
                .join("pointers/latest_supported")
                .join(format!("{target}.txt")),
            &format!("{latest_supported}\n"),
        );
        write_text(
            &root
                .join("pointers/latest_validated")
                .join(format!("{target}.txt")),
            &format!("{latest_validated}\n"),
        );
    }

    for (version, report_name, report) in reports {
        write_json(
            &root.join("reports").join(version).join(report_name),
            report,
        );
    }
}

fn find_row<'a>(
    rows: &'a [SupportRow],
    agent: &str,
    version: &str,
    target: &str,
) -> &'a SupportRow {
    rows.iter()
        .find(|row| row.agent == agent && row.version == version && row.target == target)
        .unwrap_or_else(|| panic!("missing row {agent} {version} {target}"))
}

fn materialize_hazel_root(workspace: &Path) {
    materialize_root(
        &workspace.join("cli_manifests/hazel_cli"),
        &["darwin-arm64"],
        "0.38.2",
        &["darwin-arm64"],
        &[("0.38.2", &[])],
        &[],
        &[],
        &[],
    );
}

fn materialize_acorn_root(workspace: &Path) {
    materialize_root(
        &workspace.join("cli_manifests/acorn"),
        &["darwin-arm64"],
        "0.0.0",
        &["darwin-arm64"],
        &[("0.0.0", &["darwin-arm64"])],
        &[("darwin-arm64", "0.0.0")],
        &[("darwin-arm64", "0.0.0")],
        &[],
    );
}

#[test]
fn derives_current_codex_validated_runtime_support_from_committed_truth() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask crate dir parent")
        .parent()
        .expect("workspace root")
        .to_path_buf();

    let records = derive_validated_runtime_support_for_agent_root(
        &workspace_root,
        "codex",
        "cli_manifests/codex",
    )
    .expect("derive codex runtime support");

    assert_eq!(
        records,
        expected_codex_records_from_latest_validated(&workspace_root)
    );
}

#[test]
fn checked_in_agent_api_runtime_support_data_matches_committed_truth() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask crate dir parent")
        .parent()
        .expect("workspace root")
        .to_path_buf();

    let rendered = candidate_registry::runtime_support_data(&workspace_root);
    let checked_in =
        fs::read_to_string(workspace_root.join("crates/agent_api/src/runtime_support_data.rs"))
            .expect("read checked-in runtime support data");

    assert_eq!(rendered, checked_in);
}

#[test]
fn derives_validated_runtime_support_from_latest_validated_tuples_only() {
    let workspace = make_temp_dir("runtime-support-derivation");

    materialize_root(
        &workspace.join("cli_manifests/codex"),
        &["linux-x64", "win32-x64"],
        "1.0.0",
        &["linux-x64"],
        &[("0.9.0", &["linux-x64"]), ("1.0.0", &["linux-x64"])],
        &[("linux-x64", "0.9.0")],
        &[("linux-x64", "1.0.0"), ("win32-x64", "none")],
        &[],
    );

    let records = derive_validated_runtime_support_for_test_roots(
        &workspace,
        &[("codex", "cli_manifests/codex")],
    )
    .expect("derive validated runtime support");

    assert_eq!(
        records,
        vec![RuntimeSupportRecord {
            runtime_family: "codex".to_string(),
            target_triple: "linux-x64".to_string(),
            version: "1.0.0".to_string(),
        }]
    );

    let rendered = render_agent_api_runtime_support_data_for_test_roots(
        &workspace,
        &[("codex", "cli_manifests/codex")],
    )
    .expect("render agent_api runtime support data");
    assert_eq!(
        rendered,
        concat!(
            "// This file is derived from committed repo truth.\n",
            "// Validate it with `cargo test -p xtask --all-targets`.\n\n",
            "const CODEX_RUNTIME_SUPPORT: &[EmbeddedRuntimeSupportRecord] = &[\n",
            "    EmbeddedRuntimeSupportRecord {\n",
            "        target_triple: \"linux-x64\",\n",
            "        latest_validated: Some(\"1.0.0\"),\n",
            "    },\n",
            "    EmbeddedRuntimeSupportRecord {\n",
            "        target_triple: \"win32-x64\",\n",
            "        latest_validated: None,\n",
            "    },\n",
            "];\n\n",
            "const RUNTIME_SUPPORT: &[(&str, &[EmbeddedRuntimeSupportRecord])] = &[\n",
            "    (\"codex\", CODEX_RUNTIME_SUPPORT),\n",
            "];\n"
        )
    );
}

#[test]
fn derives_target_scoped_rows_with_sparse_caveats_and_pointer_state() {
    let workspace = make_temp_dir("support-matrix-derivation");
    write_seeded_agent_registry(&workspace);

    materialize_root(
        &workspace.join("cli_manifests/codex"),
        &["linux-x64", "win32-x64"],
        "1.0.0",
        &["linux-x64"],
        &[("0.9.0", &["linux-x64"]), ("1.0.0", &["linux-x64"])],
        &[("linux-x64", "0.9.0")],
        &[("linux-x64", "1.0.0")],
        &[
            (
                "0.9.0",
                "coverage.linux-x64.json",
                json!({
                    "deltas": {
                        "missing_commands": [],
                        "missing_flags": [],
                        "missing_args": [],
                        "intentionally_unsupported": [],
                        "wrapper_only_commands": [],
                        "wrapper_only_flags": [],
                        "wrapper_only_args": [],
                    }
                }),
            ),
            (
                "1.0.0",
                "coverage.linux-x64.json",
                json!({
                    "deltas": {
                        "missing_commands": [],
                        "missing_flags": [],
                        "missing_args": [],
                        "intentionally_unsupported": [],
                        "wrapper_only_commands": [
                            { "path": ["backend-only"] }
                        ],
                        "wrapper_only_flags": [],
                        "wrapper_only_args": [],
                    }
                }),
            ),
            (
                "1.0.0",
                "coverage.win32-x64.json",
                json!({
                    "deltas": {
                        "missing_commands": [],
                        "missing_flags": [],
                        "missing_args": [],
                        "intentionally_unsupported": [],
                        "wrapper_only_commands": [
                            { "path": ["backend-only"] }
                        ],
                        "wrapper_only_flags": [],
                        "wrapper_only_args": [],
                    }
                }),
            ),
        ],
    );

    materialize_root(
        &workspace.join("cli_manifests/claude_code"),
        &["linux-x64"],
        "2.0.0",
        &["linux-x64"],
        &[("2.0.0", &["linux-x64"])],
        &[("linux-x64", "2.0.0")],
        &[("linux-x64", "2.0.0")],
        &[(
            "2.0.0",
            "coverage.linux-x64.json",
            json!({
                "deltas": {
                    "missing_commands": [],
                    "missing_flags": [],
                    "missing_args": [],
                    "intentionally_unsupported": [],
                    "wrapper_only_commands": [],
                    "wrapper_only_flags": [],
                    "wrapper_only_args": [],
                }
            }),
        )],
    );

    materialize_root(
        &workspace.join("cli_manifests/orchid"),
        &["linux-x64"],
        "3.0.0",
        &["linux-x64"],
        &[("3.0.0", &["linux-x64"])],
        &[],
        &[],
        &[],
    );

    materialize_hazel_root(&workspace);
    materialize_acorn_root(&workspace);

    let rows = derive_rows(&workspace).expect("derive rows");
    validate_publication_consistency(&workspace, &rows)
        .expect("derived rows should satisfy the shared consistency helper");
    assert_eq!(
        rows.len(),
        8,
        "expected acorn + two codex versions x two targets + one claude row + one orchid row + one hazel row"
    );

    let acorn_row = find_row(&rows, "acorn", "0.0.0", "darwin-arm64");
    assert_eq!(acorn_row.manifest_support, ManifestSupportState::Supported);
    assert_eq!(acorn_row.backend_support, BackendSupportState::Unsupported);
    assert_eq!(acorn_row.uaa_support, UaaSupportState::Unsupported);
    assert_eq!(
        acorn_row.pointer_promotion,
        PointerPromotionState::LatestSupportedAndValidated
    );
    assert!(acorn_row.evidence_notes.is_empty());

    let claude_row = find_row(&rows, "claude_code", "2.0.0", "linux-x64");
    assert_eq!(claude_row.manifest_support, ManifestSupportState::Supported);
    assert_eq!(claude_row.backend_support, BackendSupportState::Supported);
    assert_eq!(claude_row.uaa_support, UaaSupportState::Supported);
    assert_eq!(
        claude_row.pointer_promotion,
        PointerPromotionState::LatestSupportedAndValidated
    );
    assert!(claude_row.evidence_notes.is_empty());

    let codex_historical = find_row(&rows, "codex", "0.9.0", "linux-x64");
    assert_eq!(
        codex_historical.manifest_support,
        ManifestSupportState::Supported
    );
    assert_eq!(
        codex_historical.backend_support,
        BackendSupportState::Supported
    );
    assert_eq!(codex_historical.uaa_support, UaaSupportState::Supported);
    assert_eq!(
        codex_historical.pointer_promotion,
        PointerPromotionState::LatestSupported
    );
    assert!(
        codex_historical.evidence_notes.is_empty(),
        "historical rows should still derive even when current.json points at a newer version"
    );

    let codex_current = find_row(&rows, "codex", "1.0.0", "linux-x64");
    assert_eq!(
        codex_current.manifest_support,
        ManifestSupportState::Supported
    );
    assert_eq!(codex_current.backend_support, BackendSupportState::Partial);
    assert_eq!(codex_current.uaa_support, UaaSupportState::Partial);
    assert_eq!(
        codex_current.pointer_promotion,
        PointerPromotionState::LatestValidated
    );
    assert_eq!(
        codex_current.evidence_notes,
        vec!["backend report includes backend-only surface outside unified support".to_string()]
    );

    let codex_missing_target = find_row(&rows, "codex", "1.0.0", "win32-x64");
    assert_eq!(
        codex_missing_target.manifest_support,
        ManifestSupportState::Unsupported
    );
    assert_eq!(
        codex_missing_target.backend_support,
        BackendSupportState::Partial
    );
    assert_eq!(
        codex_missing_target.uaa_support,
        UaaSupportState::Unsupported
    );
    assert_eq!(
        codex_missing_target.pointer_promotion,
        PointerPromotionState::None
    );
    assert_eq!(
        codex_missing_target.evidence_notes,
        vec![
            "backend report includes backend-only surface outside unified support".to_string(),
            "current root snapshot omits this target".to_string()
        ]
    );

    let orchid_row = find_row(&rows, "orchid", "3.0.0", "linux-x64");
    assert_eq!(orchid_row.manifest_support, ManifestSupportState::Supported);
    assert_eq!(orchid_row.backend_support, BackendSupportState::Unsupported);
    assert_eq!(orchid_row.uaa_support, UaaSupportState::Unsupported);
    assert_eq!(orchid_row.pointer_promotion, PointerPromotionState::None);
    assert!(orchid_row.evidence_notes.is_empty());

    let hazel_row = find_row(&rows, "hazel_cli", "0.38.2", "darwin-arm64");
    assert_eq!(
        hazel_row.manifest_support,
        ManifestSupportState::Unsupported
    );
    assert_eq!(hazel_row.backend_support, BackendSupportState::Unsupported);
    assert_eq!(hazel_row.uaa_support, UaaSupportState::Unsupported);
    assert_eq!(hazel_row.pointer_promotion, PointerPromotionState::None);
    assert!(hazel_row.evidence_notes.is_empty());

    assert_eq!(rows[0].agent, "acorn");
    assert_eq!(rows[1].agent, "claude_code");
    assert_eq!(rows[2].agent, "codex");
    assert_eq!(rows[2].target, "linux-x64");
    assert_eq!(rows[2].version, "1.0.0");
    assert_eq!(rows[3].version, "0.9.0");
    assert_eq!(rows[6].agent, "hazel_cli");
    assert_eq!(rows[7].agent, "orchid");
}

#[test]
fn derives_rows_for_codex_claude_and_synthetic_future_agent_roots() {
    let workspace = make_temp_dir("support-matrix-derivation-future-agent");

    materialize_root(
        &workspace.join("cli_manifests/codex"),
        &["linux-x64"],
        "1.0.0",
        &["linux-x64"],
        &[("1.0.0", &["linux-x64"])],
        &[("linux-x64", "1.0.0")],
        &[("linux-x64", "1.0.0")],
        &[(
            "1.0.0",
            "coverage.linux-x64.json",
            json!({
                "deltas": {
                    "missing_commands": [],
                    "missing_flags": [],
                    "missing_args": [],
                    "intentionally_unsupported": [],
                    "wrapper_only_commands": [],
                    "wrapper_only_flags": [],
                    "wrapper_only_args": [],
                }
            }),
        )],
    );

    materialize_root(
        &workspace.join("cli_manifests/claude_code"),
        &["linux-x64"],
        "2.0.0",
        &["linux-x64"],
        &[("2.0.0", &["linux-x64"])],
        &[("linux-x64", "2.0.0")],
        &[("linux-x64", "2.0.0")],
        &[(
            "2.0.0",
            "coverage.linux-x64.json",
            json!({
                "deltas": {
                    "missing_commands": [],
                    "missing_flags": [],
                    "missing_args": [],
                    "intentionally_unsupported": [],
                    "wrapper_only_commands": [],
                    "wrapper_only_flags": [],
                    "wrapper_only_args": [],
                }
            }),
        )],
    );

    materialize_root(
        &workspace.join("cli_manifests/future_agent"),
        &["linux-x64"],
        "3.0.0",
        &["linux-x64"],
        &[("3.0.0", &["linux-x64"])],
        &[("linux-x64", "3.0.0")],
        &[("linux-x64", "3.0.0")],
        &[(
            "3.0.0",
            "coverage.linux-x64.json",
            json!({
                "deltas": {
                    "missing_commands": [],
                    "missing_flags": [],
                    "missing_args": [],
                    "intentionally_unsupported": [
                        { "path": ["future-only"] }
                    ],
                    "wrapper_only_commands": [],
                    "wrapper_only_flags": [],
                    "wrapper_only_args": [],
                }
            }),
        )],
    );

    let rows = derive_rows_for_test_roots(
        &workspace,
        &[
            ("codex", "cli_manifests/codex"),
            ("claude_code", "cli_manifests/claude_code"),
            ("future_agent", "cli_manifests/future_agent"),
        ],
    )
    .expect("derive rows for codex, claude, and future-agent-shaped roots");

    assert_eq!(rows.len(), 3, "expected one row per fixture root");

    let codex_row = find_row(&rows, "codex", "1.0.0", "linux-x64");
    assert_eq!(codex_row.manifest_support, ManifestSupportState::Supported);
    assert_eq!(codex_row.backend_support, BackendSupportState::Supported);
    assert_eq!(codex_row.uaa_support, UaaSupportState::Supported);

    let claude_row = find_row(&rows, "claude_code", "2.0.0", "linux-x64");
    assert_eq!(claude_row.manifest_support, ManifestSupportState::Supported);
    assert_eq!(claude_row.backend_support, BackendSupportState::Supported);
    assert_eq!(claude_row.uaa_support, UaaSupportState::Supported);

    let future_row = find_row(&rows, "future_agent", "3.0.0", "linux-x64");
    assert_eq!(future_row.manifest_support, ManifestSupportState::Supported);
    assert_eq!(future_row.backend_support, BackendSupportState::Partial);
    assert_eq!(future_row.uaa_support, UaaSupportState::Partial);
    assert_eq!(
        future_row.pointer_promotion,
        PointerPromotionState::LatestSupportedAndValidated
    );
    assert_eq!(
        future_row.evidence_notes,
        vec![
            "backend report includes intentionally unsupported surface outside unified support"
                .to_string()
        ]
    );
}

#[test]
fn missing_version_coverage_defaults_to_manifest_unsupported() {
    let workspace = make_temp_dir("support-matrix-derivation-missing-coverage");

    materialize_root(
        &workspace.join("cli_manifests/orchid"),
        &["linux-x64"],
        "1.4.9",
        &["linux-x64"],
        &[("1.4.9", &["linux-x64"])],
        &[],
        &[],
        &[],
    );
    write_json(
        &workspace.join("cli_manifests/orchid/versions/1.4.9.json"),
        &json!({
            "semantic_version": "1.4.9",
            "status": "snapshotted",
        }),
    );

    let rows = derive_rows_for_test_roots(&workspace, &[("orchid", "cli_manifests/orchid")])
        .expect("derive rows for orchid root without coverage block");
    let row = find_row(&rows, "orchid", "1.4.9", "linux-x64");

    assert_eq!(row.manifest_support, ManifestSupportState::Unsupported);
    assert_eq!(row.backend_support, BackendSupportState::Unsupported);
    assert_eq!(row.uaa_support, UaaSupportState::Unsupported);
    assert_eq!(row.pointer_promotion, PointerPromotionState::None);
    assert!(row.evidence_notes.is_empty());
}
