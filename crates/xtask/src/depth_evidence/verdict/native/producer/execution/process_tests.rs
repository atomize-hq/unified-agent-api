use super::*;
pub(in crate::depth_evidence::verdict::native) fn scope() -> Scope {
    let mut record = crate::depth_ci::profile::Profile::Core
        .record(include_str!(
            "../../../../../../tests/fixtures/depth-core/record.json"
        ))
        .unwrap();
    let obligation = crate::depth_record::due(&record)
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    Scope {
        agent_id: "codex".into(),
        version: "0.156.1".into(),
        event: record.event.clone(),
        enrollment_origin: EnrollmentOrigin::Isolated,
        obligation,
        policy_identity: record.policy.identity.clone(),
        obligations_identity: record.obligations.take().unwrap().identity,
        rules_revision: "1".into(),
        trust_revision: "maintainer-native-v1".into(),
        review_revision: "maintainer-mapping-v1".into(),
    }
}
#[test]
fn fake_collector_uses_foreground_child_and_retains_only_finite_journal_fields() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let prefix = "cli_manifests/codex/reports/0.156.1/evidence/native-v1/attempt";
    fs::create_dir_all(root.join(prefix)).unwrap();
    let project = tempfile::tempdir().unwrap();
    // Its own home, so that the result does not depend on whether this machine has one.
    let home = tempfile::tempdir().unwrap();
    let executable = root.join("fake-closed-collector");
    // This fake only produces a finite failed case. Neither it nor the test invokes Codex.
    let sha = "b".repeat(64);
    let step = form::NativeStep {
        case: form::cases::requested(&sha)[0].clone(),
        observation: form::NativeObservation::default(),
        outcome: CaseOutcome::Failed,
        elapsed_ms: 1,
        failure: Some(form::NativeFailure::RequestRefused),
    };
    // Harness identity is checked before spawn; self-reference is avoided by substituting the
    // actual measured identity into the journal at runtime using the sha256sum system utility.
    let step_json = String::from_utf8(canonical(&step).unwrap()).unwrap();
    let script=format!("#!/bin/sh\nwhile [ $# -gt 0 ]; do\n case \"$1\" in --workspace) shift; workspace=$1;; --output-dir) shift; output=$1;; esac\n shift\ndone\nmkdir \"$workspace/$output\"\ndigest=$(/usr/bin/sha256sum \"$0\"); digest=${{digest%% *}}\ncat <<'FINITE' | /usr/bin/sed \"s/{sha}/$digest/g\" > \"$workspace/$output/case-0.json\"\n{step_json}\nFINITE\necho sk-secret-native-stdout\necho sk-secret-native-error >&2\nexit 1\n");
    fs::write(&executable, script).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let digest = fingerprint(&executable).unwrap();
    let binary = root.join("native-not-executed");
    fs::write(&binary, b"native bytes only").unwrap();
    let file = crate::depth_ci::reference("source", b"source");
    let build = Build {
        source_commit: "a".repeat(40),
        source_tree: "b".repeat(40),
        host_target: crate::depth_ci::TARGET.into(),
        toolchain: file.clone(),
        features: vec![],
        environment: file.clone(),
        dependency_graph: file.clone(),
        covered_inputs: vec![file.clone()],
        absent_inputs: vec![],
    };
    let plan = form::Plan {
        schema_version: 1,
        scope: scope(),
        packet_head: "c".repeat(40),
        build: build.clone(),
        native: form::Runtime {
            version: "0.156.1".into(),
            target: "x86_64-unknown-linux-musl".into(),
            executable_sha256: fingerprint(&binary).unwrap(),
            acquisition: file.clone(),
        },
        context: crate::depth_ci::reference(format!("{prefix}/intent.json"), b"intent"),
        collector: file,
        requested: form::cases::synthetic_population(&digest),
    };
    let built = crate::depth_ci::native::Built::fixture(executable, digest, build, vec![]);
    let args = |working_dir: &Path| CollectArgs {
        live: true,
        register: true,
        binary: binary.clone(),
        working_dir: working_dir.into(),
        codex_home: Some(home.path().into()),
        attempt: "attempt".into(),
    };
    let alias = root.join("project-alias");
    std::os::unix::fs::symlink(project.path(), &alias).unwrap();
    let aliased = [args(&alias), args(&project.path().join("."))];
    let args = args(project.path());
    let expected = form::context::Expectations { cases: vec![] };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let native = |args| Native {
        root,
        args,
        binary: &binary,
        built: &built,
        plan: &plan,
        expected: &expected,
        approved: &[],
        cancel: &cancel,
    };
    let attempt = |args, executed| native(args).after(executed);
    let tests: Vec<_> = plan
        .requested
        .iter()
        .filter(|case| form::cases::live(case).is_none())
        .map(|case| CaseResult {
            case: case.clone(),
            outcome: CaseOutcome::Passed,
        })
        .collect();
    // One missing or failed test keeps the collector, and the caller's usage, untouched.
    let mut failed = tests.clone();
    failed[0].outcome = CaseOutcome::Failed;
    for incomplete in [tests[1..].to_vec(), failed] {
        let result = attempt(&args, incomplete.clone()).unwrap();
        assert!(!result.complete);
        assert_eq!(result.cases.executed, incomplete);
        assert!(!root.join(prefix).join("execution").exists());
    }
    let result = attempt(&args, tests.clone()).unwrap();
    assert!(!result.complete);
    assert!(!result.context.complete);
    assert_eq!(result.cases.requested.len(), form::cases::rows().len());
    assert_eq!(result.cases.executed.len(), tests.len() + 1);
    assert_eq!(
        result.cases.executed.last().unwrap().outcome,
        CaseOutcome::Failed
    );
    assert!(!root.join(prefix).join("external").exists());
    let retained = serde_json::to_string(&result.observations).unwrap();
    assert!(!retained.contains("sk-secret"));
    for args in &aliased {
        // Refused before any reviewed test runs.
        let error = native(args).run().err().expect("an aliased project");
        assert_eq!(error, "native working directory role refused");
        // Aliased only once the tests had passed: no collector starts, and their outcomes stay.
        let result = attempt(args, tests.clone()).unwrap();
        assert!(!result.complete);
        assert_eq!(result.cases.executed, tests);
        assert_eq!(result.observations.tests, tests);
        assert!(result.observations.runs.is_empty());
    }
}
