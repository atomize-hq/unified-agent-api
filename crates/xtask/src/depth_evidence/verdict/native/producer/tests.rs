use super::*;
#[test]
fn retention_reserves_attempt_and_never_overwrites_or_escapes() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = "cli_manifests/codex/reports/0.156.1/evidence/native-v1";
    std::fs::create_dir_all(tmp.path().join(prefix)).unwrap();
    let mut files = Retained::reserve(tmp.path(), &format!("{prefix}/attempt-1")).unwrap();
    let file = files.put("intent.json", b"finite intent").unwrap();
    assert_eq!(
        std::fs::read(tmp.path().join(file.path)).unwrap(),
        b"finite intent"
    );
    assert!(files.put("intent.json", b"replacement").is_err());
    assert!(Retained::reserve(tmp.path(), &format!("{prefix}/attempt-1")).is_err());
    assert!(files.put("../escape", b"outside").is_err());
    assert!(files.put("bundle.json", b"cycle").is_err());
    assert!(files.put("too-large", &vec![0; 1_048_577]).is_err());
}
#[cfg(unix)]
#[test]
fn retention_rejects_symlink_ancestors_and_changed_attempt_directory() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), tmp.path().join("alias")).unwrap();
    assert!(Retained::reserve(tmp.path(), "alias/attempt").is_err());
    let mut files = Retained::reserve(tmp.path(), "attempt").unwrap();
    std::fs::rename(tmp.path().join("attempt"), tmp.path().join("prior")).unwrap();
    symlink(outside.path(), tmp.path().join("attempt")).unwrap();
    assert!(files.put("data.json", b"must not escape").is_err());
    assert!(!outside.path().join("data.json").exists());
}
#[test]
fn interrupted_child_keeps_completed_failure_and_full_requested_population() {
    use crate::depth_evidence::{
        native::{NativeFailure, NativeObservation, NativeStep},
        CaseOutcome,
    };
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("execution")).unwrap();
    let requested = form::cases::requested(&"a".repeat(64));
    let step = NativeStep {
        case: requested[0].clone(),
        observation: NativeObservation::default(),
        outcome: CaseOutcome::Failed,
        elapsed_ms: 3,
        failure: Some(NativeFailure::RequestRefused),
    };
    std::fs::write(
        tmp.path().join("execution/case-0.json"),
        canonical(&step).unwrap(),
    )
    .unwrap();
    let cases = execution::journal(tmp.path(), "execution", &requested).unwrap();
    assert_eq!(cases.requested, requested);
    assert_eq!(cases.executed.len(), 1);
    assert_eq!(cases.executed[0].outcome, CaseOutcome::Failed);
    std::fs::write(
        tmp.path().join("execution/case-1.json"),
        br#"{"secret":"sk-must-not-be-retained"}"#,
    )
    .unwrap();
    assert!(execution::journal(tmp.path(), "execution", &requested).is_err());
}
#[test]
fn uninstalled_profile_refuses_before_any_native_or_host_io() {
    let attempts = |root: &Path| {
        [
            form::collect(
                root,
                form::CollectArgs {
                    live: true,
                    register: true,
                    binary: "/never-probed".into(),
                    working_dir: "/never-read".into(),
                    codex_home: None,
                    attempt: "attempt".into(),
                },
            )
            .unwrap_err(),
            form::prepare_finish(
                root,
                form::PrepareFinishArgs {
                    attempt: "attempt".into(),
                    evidence_commit: "a".repeat(40),
                },
            )
            .unwrap_err(),
        ]
    };
    let root = tempfile::tempdir().unwrap();
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(root.path())
        .status()
        .unwrap()
        .success());
    for reason in attempts(root.path()) {
        assert!(reason.contains("profile is not installed"), "{reason}");
    }
    // Part of the reviewed data is a broken installation, never an absent one.
    let path = root.path().join(MAPPINGS);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "[]").unwrap();
    assert!(std::process::Command::new("git")
        .arg("-C")
        .arg(root.path())
        .args(["add", "."])
        .status()
        .unwrap()
        .success());
    for reason in attempts(root.path()) {
        assert!(reason.contains("only partly installed"), "{reason}");
    }
}
/// Everything one attempt retains for all 53 obligations, with this checkout's own files and
/// reviewed cases. A limit that it does not fit would only show after the live run.
#[test]
fn a_whole_attempt_fits_what_is_retained() {
    use crate::depth_evidence::{native::cases, Build, CaseOutcome};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut view = GitInputs::new(&root.canonicalize().unwrap()).unwrap();
    let sha = "e".repeat(64);
    let population = cases::synthetic_population(&sha);
    let mut due = BTreeSet::new();
    for row in cases::rows() {
        for operation in ["run-initial", "run-resume", "run-fork"] {
            for id in row.proves.iter().filter(|id| row.supports(operation, id)) {
                let id = (*id != "M").then(|| serde_json::from_value(id.as_str().into()));
                due.insert(ObligationRef {
                    operation: operation.into(),
                    capability: id.is_none().then(|| "agent_api.run".into()),
                    id: id.map(Result::unwrap),
                    target: "x86_64-unknown-linux-musl".into(),
                });
            }
        }
    }
    assert_eq!(due.len(), 53);
    // Every workspace package; the build covers most of them.
    let mut inputs = Vec::new();
    for path in view.files_under("crates").unwrap() {
        view.required(&path).unwrap();
        inputs.push(view.reference(&path).unwrap());
    }
    let file = inputs[0].clone();
    let executor = "github:an-executor:1234567";
    let mappings =
        super::super::propose::mappings(&mut view, due, &population, "a reviewer", executor)
            .unwrap();
    assert!(canonical(&mappings).unwrap().len() < MAPPINGS_BYTES);
    let plan = form::Plan {
        schema_version: 1,
        scope: execution::process_tests::scope(),
        packet_head: "c".repeat(40),
        build: Build {
            source_commit: "a".repeat(40),
            source_tree: "b".repeat(40),
            host_target: crate::depth_ci::TARGET.into(),
            toolchain: file.clone(),
            features: vec![],
            environment: file.clone(),
            dependency_graph: file.clone(),
            covered_inputs: inputs.clone(),
            absent_inputs: vec![],
        },
        native: form::Runtime {
            version: "0.156.1".into(),
            target: "x86_64-unknown-linux-musl".into(),
            executable_sha256: sha,
            acquisition: file.clone(),
        },
        context: file.clone(),
        collector: file,
        requested: population.clone(),
    };
    let tmp = tempfile::tempdir().unwrap();
    let mut retained = Retained::reserve(tmp.path(), "attempt").unwrap();
    let mut put = |name: &str, bytes: &[u8]| {
        let size = bytes.len();
        let kept = retained.put(name, bytes);
        kept.unwrap_or_else(|e| panic!("{name} ({size} bytes): {e}"))
    };
    // The graph repeats the inputs and adds the packages. A rehearsal keeps 65 KiB of contexts
    // and 55 KiB of observations, and the reviewed intent has 130 KiB.
    put("graph.json", &canonical(&(&inputs, &inputs)).unwrap());
    put("intent.json", &[b' '; 262_144]);
    let context = put("observed-context.json", &[b' '; 262_144]);
    let raw = put("observations.json", &[b' '; 262_144]);
    let plan_ref = put("plan.json", &canonical(&plan).unwrap());
    let executed: Vec<_> = (population.iter().cloned())
        .map(|case| CaseResult {
            case,
            outcome: CaseOutcome::Passed,
        })
        .collect();
    let mut claims = Vec::new();
    for (i, mapping) in mappings.into_iter().enumerate() {
        let claim = claim(&plan, &executed, &raw, mapping);
        let bytes = canonical(&claim).unwrap();
        form::Claim::parse(text(&bytes).unwrap()).unwrap();
        claims.push(put(&format!("claim-{i}.json"), &bytes));
    }
    retained.index(plan_ref, context, claims).unwrap();
}
