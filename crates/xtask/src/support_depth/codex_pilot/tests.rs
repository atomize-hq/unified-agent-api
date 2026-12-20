//! The production Codex declaration through every consumer of its frozen P/O, in the documented
//! order: an ordinary revalidation, the first depth generation, then reviewed classifications.
#[path = "../../../tests/support/registry_fixture.rs"]
#[allow(clippy::duplicate_mod)]
mod registry_fixture;

use super::*;
use crate::{
    agent_maintenance::prepare::{apply_prepare_plan, build_prepare_plan, Args},
    agent_registry::{AgentRegistry, REGISTRY_RELATIVE_PATH},
    depth_record::DepthRecord,
    git_inputs::GitInputs,
    runtime_advertising::source::Source,
    support_depth::{current_closeout_bindings, current_promotion_bindings, generation},
};
use std::{collections::BTreeSet, fs, process::Command};

const RECORD: &str = "cli_manifests/codex/reports/0.156.1/depth-record.json";
const PROPOSED: &str = "docs/agents/lifecycle/support-depth-current-pilot-classifications.md";

fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
fn commit(root: &Path) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "--allow-empty", "-m", "fixture"]);
}
/// Every tracked file of this checkout, as one commit of an independent repository.
fn workspace() -> tempfile::TempDir {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = tempfile::tempdir().unwrap();
    for path in git(&repo, &["ls-files"]).lines() {
        let source = repo.join(path);
        // A file deleted in the working tree stays listed until it is staged.
        if !source.is_file() {
            continue;
        }
        let destination = root.path().join(path);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::copy(source, destination).unwrap();
    }
    // The retained closeout binds a request only real history holds; bind this history's own.
    let closeout = root.path().join(CLOSEOUT);
    let mut value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&closeout).unwrap()).unwrap();
    // That request predates depth, whatever packet this checkout carries now.
    let mut request: toml_edit::DocumentMut = fs::read_to_string(root.path().join(REQUEST))
        .unwrap()
        .parse()
        .unwrap();
    request.remove("support_depth");
    let request = request.to_string();
    fs::write(root.path().join(REQUEST), &request).unwrap();
    value["request_sha256"] = crate::depth_ci::reference("", request.as_bytes())
        .sha256
        .into();
    fs::write(closeout, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    git(root.path(), &["init", "-q"]);
    commit(root.path());
    root
}
fn registry(root: &Path, edit: impl FnOnce(&mut toml_edit::Table)) {
    let path = root.join(REGISTRY_RELATIVE_PATH);
    let mut doc: toml_edit::DocumentMut = fs::read_to_string(&path).unwrap().parse().unwrap();
    let codex = doc["agents"]
        .as_array_of_tables_mut()
        .unwrap()
        .iter_mut()
        .find(|a| a["agent_id"].as_str() == Some("codex"))
        .unwrap();
    edit(codex);
    fs::write(path, doc.to_string()).unwrap();
    commit(root);
}
fn prepare(root: &Path, minute: u8) -> Vec<(String, String)> {
    prepare_version(root, VERSION, minute)
}
fn prepare_version(root: &Path, version: &str, minute: u8) -> Vec<(String, String)> {
    let args = Args {
        agent: "codex".into(),
        current_version: "0.156.1".into(),
        latest_stable: "0.163.0".into(),
        target_version: version.into(),
        opened_from: ".github/workflows/agent-maintenance-open-pr.yml".into(),
        detected_by: ".github/workflows/agent-maintenance-release-watch.yml".into(),
        dispatch_kind: "packet_pr".into(),
        dispatch_workflow: Some("agent-maintenance-open-pr.yml".into()),
        branch_name: format!("automation/codex-maintenance-{version}"),
        request_recorded_at: format!("2026-12-18T21:{minute:02}:00Z"),
        request_commit: git(root, &["rev-parse", "HEAD"]),
        dry_run: false,
        write: true,
    };
    let plan = build_prepare_plan(root, &args).unwrap();
    apply_prepare_plan(root, &plan).unwrap();
    commit(root);
    plan.classification_bases
}
fn record(root: &Path) -> DepthRecord {
    DepthRecord::parse(
        &fs::read_to_string(root.join(RECORD)).unwrap(),
        "codex",
        VERSION,
    )
    .unwrap()
}
/// Closeout, promotion and the merge check must each re-derive exactly what preparation froze.
fn consumers_agree(root: &Path) -> DepthRecord {
    let record = record(root);
    let frozen = (record.policy.clone(), record.obligations.clone().unwrap());
    assert_eq!(current_closeout_bindings(root, &record).unwrap(), frozen);
    assert_eq!(current_promotion_bindings(root, &record).unwrap(), frozen);
    let none = BTreeSet::new();
    generation::check(&mut GitInputs::new(root).unwrap(), &record, &none).unwrap();
    generation::check(&mut Source::tip(root, "HEAD").unwrap(), &record, &none).unwrap();
    record
}
fn classify(root: &Path, bases: &[(String, String)]) {
    let text = fs::read_to_string(root.join(PROPOSED)).unwrap();
    registry(root, |codex| {
        let operations = codex["support_depth"]["enrollments"][0]["operations"]
            .as_array_of_tables_mut()
            .unwrap();
        for (column, id) in ["run-initial", "run-resume", "run-fork"].iter().enumerate() {
            let mut rows = toml_edit::Array::new();
            for line in text.lines().filter(|line| line.starts_with("| `")) {
                let cells: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
                if cells[3 + column] == "—" {
                    continue;
                }
                let mut surface = toml_edit::InlineTable::new();
                for (key, cell) in ["surface_kind", "command_path", "surface_id"]
                    .iter()
                    .zip(&cells)
                {
                    surface.insert(*key, cell.trim_matches('`').into());
                }
                let mut row = toml_edit::InlineTable::new();
                row.insert("surface", surface.into());
                row.insert(
                    "templates",
                    toml_edit::Array::from_iter(cells[3 + column].split('+')).into(),
                );
                row.insert("rationale", "Fixture only, not an approval.".into());
                rows.push(row);
            }
            let operation = operations
                .iter_mut()
                .find(|o| o["id"].as_str() == Some(*id))
                .unwrap();
            let basis = &bases.iter().find(|(o, _)| o == id).unwrap().1;
            operation["classification_basis"] = toml_edit::value(basis.as_str());
            operation["classifications"] = toml_edit::value(rows);
        }
    });
}

#[test]
fn production_declaration_keeps_one_interpretation_from_freeze_to_promotion() {
    let root = workspace();
    let root = root.path();
    // Both start without depth here, also when this checkout has it on and its rows classified.
    registry(root, |codex| {
        codex.remove("support_depth");
    });
    let declared = registry_fixture::with_codex_depth(
        &fs::read_to_string(root.join(REGISTRY_RELATIVE_PATH)).unwrap(),
    );
    fs::remove_file(root.join(RECORD)).ok();
    commit(root);
    assert!(prepare(root, 0).is_empty());
    assert!(!root.join(RECORD).exists());
    for doc in [HANDOFF, PROMPT, SUMMARY] {
        let text = fs::read_to_string(root.join(doc)).unwrap();
        assert!(!text.contains("Support depth"), "{doc}");
    }

    // Restore the exact production text: a re-inserted table would keep its old document position.
    fs::write(root.join(REGISTRY_RELATIVE_PATH), declared).unwrap();
    commit(root);
    let served = || {
        crate::agent_maintenance::execute::serves_evidence(root, Path::new(REQUEST))
            .unwrap_or_else(|e| panic!("{e}"))
    };
    // A newer release gets its ordinary packet from the watcher, also while depth is on.
    let before = git(root, &["rev-parse", "HEAD"]);
    let reports = root.join("cli_manifests/codex/reports");
    fs::create_dir(reports.join("0.162.1")).unwrap();
    for report in fs::read_dir(reports.join(VERSION)).unwrap() {
        let name = report.unwrap().file_name();
        if name.to_str().unwrap().starts_with("coverage.") {
            let report = fs::read_to_string(reports.join(VERSION).join(&name)).unwrap();
            let newer = report.replace(VERSION, "0.162.1");
            fs::write(reports.join("0.162.1").join(&name), newer).unwrap();
        }
    }
    commit(root);
    assert!(prepare_version(root, "0.162.1", 5).is_empty());
    assert!(!served());
    git(root, &["reset", "-q", "--hard", &before]);
    let bases = prepare(root, 10);
    assert_eq!(bases.len(), 3);
    assert!(served());
    let first = consumers_agree(root);
    let handoff = fs::read_to_string(root.join(HANDOFF)).unwrap();
    // The maintainer's ordered steps, then the executor's rules inside the rendered prompt.
    assert_eq!(handoff.matches("\n## Support depth\n").count(), 2);
    let steps = [
        "depth-native-profile --executor-login",
        "depth-native-collect --live --register",
        "--codex-home DEDICATED_HOME",
        "depth-native-prepare-finish --attempt",
    ];
    let told = steps.map(|step| handoff.find(step).expect(step));
    assert!(told.windows(2).all(|two| two[0] < two[1]), "{told:?}");
    assert!(handoff.contains(&first.policy.identity));
    assert!(handoff.contains(&first.obligations.as_ref().unwrap().identity));
    let prompt = fs::read_to_string(root.join(PROMPT)).unwrap();
    assert!(prompt.contains("xtask -- depth-evidence-assemble"));
    assert!(fs::read_to_string(root.join(SUMMARY))
        .unwrap()
        .contains("This packet freezes a depth record."));
    let o = first.obligations.as_ref().unwrap();
    // The ordinary revalidation leaves no September uplift to carry into the depth generation.
    assert!(o.acceptance_work.is_empty());
    assert_eq!(o.classification_required.len(), 207);
    assert_eq!(crate::depth_record::due(&first).unwrap().len(), 53);

    classify(root, &bases);
    assert_eq!(prepare(root, 20), bases);
    let classified = consumers_agree(root);
    assert!(classified
        .obligations
        .unwrap()
        .classification_required
        .is_empty());
    accepted_from_evidence(root);
}

const REQUEST: &str = "docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml";
const HANDOFF: &str = "docs/agents/lifecycle/codex-maintenance/HANDOFF.md";
const SUMMARY: &str = "docs/agents/lifecycle/codex-maintenance/governance/pr-summary.md";
const PROMPT: &str =
    "docs/agents/lifecycle/codex-maintenance/governance/execute-agent-maintenance-prompt.md";
const CLOSEOUT: &str =
    "docs/agents/lifecycle/codex-maintenance/governance/maintenance-closeout.json";
const MARKER: &str =
    "docs/agents/lifecycle/codex-maintenance/governance/automation-stand-down/0.156.1.toml";

fn integrated(root: &Path) -> String {
    commit(root);
    let head = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", "refs/remotes/origin/staging", &head]);
    head
}
/// The committed matrix is exactly what this checkout derives.
fn published(root: &Path) -> Result<(), String> {
    let derived = crate::support_matrix::generate_publication_artifacts(root)?;
    let stated = fs::read_to_string(root.join(crate::support_matrix::JSON_OUTPUT_PATH)).unwrap();
    (derived.json == stated)
        .then_some(())
        .ok_or_else(|| "support matrix is stale".into())
}
fn qualified(root: &Path) -> Vec<bool> {
    let raw = fs::read_to_string(root.join(crate::support_matrix::JSON_OUTPUT_PATH)).unwrap();
    let artifact: crate::support_matrix::SupportMatrixArtifact =
        serde_json::from_str(&raw).unwrap();
    let rows: Vec<_> = artifact
        .rows
        .into_iter()
        .filter(|r| r.agent == "codex" && r.version == VERSION)
        .filter_map(|r| r.depth)
        .collect();
    assert_eq!(rows.len(), 1, "one enrolled target carries depth facts");
    rows[0].promises.iter().map(|p| p.qualified).collect()
}
/// The rest of the sequence with the evidence host answering: worker E, freeze marker, closeout
/// and promotion, each through its production command.
fn accepted_from_evidence(root: &Path) {
    // What the worker host stages: every due obligation, each row naming its receipt.
    let mut record = record(root);
    let receipt = "cli_manifests/codex/reports/0.156.1/evidence/native-v1/fixture/receipt.json";
    fs::create_dir_all(root.join(receipt).parent().unwrap()).unwrap();
    fs::write(root.join(receipt), "fixture receipt").unwrap();
    let mut results: Vec<_> = crate::depth_record::due(&record)
        .unwrap()
        .into_iter()
        .map(|obligation| crate::depth_record::ObligationResult {
            obligation,
            result: crate::depth_record::DepthResult::Verified,
            rationale: None,
            evidence: vec![crate::depth_ci::reference(receipt, b"fixture receipt")],
        })
        .collect();
    results.sort_by_key(|r| serde_json::to_value(r).unwrap().to_string());
    let o = record.obligations.as_ref().unwrap();
    let mut execution = crate::depth_record::ExecutionPart {
        identity: String::new(),
        policy_identity: record.policy.identity.clone(),
        obligations_identity: o.identity.clone(),
        results,
        reuse_bindings: vec![],
        debt_grants: vec![],
        debt_retired: vec![],
    };
    execution.identity = crate::depth_record::part_identity(&execution).unwrap();
    record.execution = Some(execution);
    fs::write(
        root.join(RECORD),
        format!("{}\n", serde_json::to_string_pretty(&record).unwrap()),
    )
    .unwrap();
    commit(root);
    // Unowned evidence publishes nothing, so an offline worker and its host agree.
    published(root).unwrap();
    crate::depth_evidence::with_proved_production(|| published(root)).unwrap();
    assert_eq!(qualified(root), [false; 3]);

    fs::create_dir_all(root.join(MARKER).parent().unwrap()).unwrap();
    fs::write(
        root.join(MARKER),
        crate::agent_maintenance::stand_down::render_marker_toml(
            "codex",
            VERSION,
            "2026-12-18T21:20:00Z",
        ),
    )
    .unwrap();
    let packet = integrated(root);
    let closeout = || {
        crate::agent_maintenance::prepare_closeout::run_in_workspace_with_fetcher(
            root,
            crate::agent_maintenance::prepare_closeout::Args {
                request: REQUEST.into(),
                commit: packet.clone(),
                recorded_at: "2026-12-18T22:00:00Z".into(),
                write: true,
            },
            &mut Vec::new(),
            |_| {
                Ok(serde_json::json!({"workflow_runs":[{
                    "id":1, "path":".github/workflows/ci.yml", "head_sha":packet,
                    "event":"workflow_dispatch", "head_branch":"packet",
                    "status":"completed", "conclusion":"success"
                }]})
                .to_string())
            },
        )
    };
    let refused = closeout().unwrap_err().to_string();
    assert!(refused.contains("not independently satisfied"), "{refused}");
    crate::depth_evidence::with_proved_production(closeout).unwrap();
    assert_eq!(self::record(root).acceptance_entries.len(), 1);
    assert_eq!(qualified(root), [true; 3]);
    let closed = integrated(root);
    crate::depth_evidence::with_proved_production(|| published(root)).unwrap();
    // Work on another agent has nobody to ask about this evidence, and the commit stands for it. The
    // merge check asks, and takes no answer for a refusal.
    crate::depth_evidence::with_silent_production(|| published(root)).unwrap();
    let merge = || crate::depth_acceptance::check_integration(root, &packet);
    crate::depth_evidence::with_proved_production(merge).unwrap();
    crate::depth_evidence::with_silent_production(merge).unwrap_err();
    // That also holds for a later change that touches nothing of this.
    let later = || crate::depth_acceptance::check_integration(root, &closed);
    crate::depth_evidence::with_proved_production(later).unwrap();
    let refused = crate::depth_evidence::with_silent_production(later).unwrap_err();
    assert!(refused.contains("not independently satisfied"), "{refused}");
    // Withdrawing the result takes an answer against it, and nobody answering is none.
    let files = [
        crate::support_matrix::JSON_OUTPUT_PATH,
        crate::support_matrix::MARKDOWN_OUTPUT_PATH,
    ];
    let withdrawn = crate::depth_evidence::with_refuted_production(|| {
        crate::support_matrix::generate_publication_artifacts(root).unwrap()
    });
    fs::write(root.join(files[0]), withdrawn.json).unwrap();
    fs::write(root.join(files[1]), withdrawn.markdown).unwrap();
    commit(root);
    assert_eq!(qualified(root), [false; 3]);
    crate::depth_evidence::with_refuted_production(later).unwrap();
    let refused = crate::depth_evidence::with_silent_production(later).unwrap_err();
    assert!(refused.contains("no answer"), "{refused}");
    git(root, &["reset", "-q", "--hard", &closed]);

    let promote = || {
        let plan = crate::manifest_promotion::build_plan(
            root,
            &crate::manifest_promotion::Args {
                agent: "codex".into(),
                version: VERSION.into(),
                passed_targets: [
                    "aarch64-apple-darwin",
                    "aarch64-unknown-linux-musl",
                    "x86_64-pc-windows-msvc",
                    "x86_64-unknown-linux-musl",
                ]
                .map(str::to_owned)
                .to_vec(),
                validation_commit: closed.clone(),
                write: true,
            },
        )?;
        plan.apply(root)
    };
    crate::depth_evidence::with_proved_production(promote).unwrap();
    commit(root);
    crate::depth_evidence::with_proved_production(|| published(root)).unwrap();
    assert_eq!(qualified(root), [true; 3]);
    assert!(!root.join(MARKER).exists());
    assert_eq!(self::record(root).acceptance_entries.len(), 2);
}

#[test]
fn only_the_complete_declaration_selects_the_codex_route() {
    let raw = registry_fixture::with_codex_depth(include_str!("../../../data/agent_registry.toml"));
    let registry = AgentRegistry::parse(&raw).unwrap();
    let codex = registry.find("codex").unwrap();
    assert!(declared(codex, VERSION));
    assert!(!declared(codex, "0.156.2"));
    let mut partial = codex.clone();
    let enrollment = &mut partial
        .support_depth
        .as_mut()
        .unwrap()
        .enrollments
        .as_mut()
        .unwrap()[0];
    enrollment.modes.pop();
    assert!(!declared(&partial, VERSION));
}
