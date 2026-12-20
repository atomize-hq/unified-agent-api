//! Run a complete attempt with the pinned Codex against a local stand-in service. It needs no
//! sign-in, no network and no packet, so every regime can be rehearsed before a live attempt
//! spends anything. A rehearsal is not evidence: the replies are scripted.
use super::*;
use crate::depth_evidence::native::context::{expected, Expectations, Fact};

fn path(root: &Path, key: &str) -> PathBuf {
    let path = std::env::var_os(key).map(PathBuf::from);
    root.join(path.unwrap_or_else(|| panic!("{key} is not set")))
}
#[test]
#[ignore = "needs the pinned Codex binary and a stand-in service; see support-depth-native-evidence-v2.md"]
fn a_whole_attempt_completes_against_a_stand_in_service() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let binary = path(&root, "UAA_REHEARSAL_CODEX");
    let collector = path(&root, "UAA_REHEARSAL_COLLECTOR");
    let args = CollectArgs {
        live: true,
        register: true,
        binary: binary.clone(),
        working_dir: path(&root, "UAA_REHEARSAL_PROJECT"),
        codex_home: Some(path(&root, "UAA_REHEARSAL_HOME")),
        attempt: "rehearsal".into(),
    };
    let attempt = std::env::var("UAA_REHEARSAL_OUTPUT").unwrap();
    preflight().unwrap();
    let mut view = GitInputs::new(&root).unwrap();
    let approved: Vec<_> = Fact::ALL
        .into_iter()
        .map(|fact| {
            view.required(expected::source(fact)).unwrap();
            view.reference(expected::source(fact)).unwrap()
        })
        .collect();
    let digest = fingerprint(&collector).unwrap();
    let file = approved[0].clone();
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
    let expectations = Expectations {
        cases: form::cases::requested(&digest)
            .iter()
            .map(|case| expected::case(case, &approved).unwrap())
            .collect(),
    };
    let plan = form::Plan {
        schema_version: 1,
        scope: super::process_tests::scope(),
        packet_head: "c".repeat(40),
        build: build.clone(),
        native: form::Runtime {
            version: "0.156.1".into(),
            target: "x86_64-unknown-linux-musl".into(),
            executable_sha256: fingerprint(&binary).unwrap(),
            acquisition: file.clone(),
        },
        context: crate::depth_ci::reference(format!("{attempt}/intent.json"), b"intent"),
        collector: file,
        requested: form::cases::synthetic_population(&digest),
    };
    let built = crate::depth_ci::native::Built::fixture(collector, digest, build, vec![]);
    let tests = plan
        .requested
        .iter()
        .filter(|case| form::cases::live(case).is_none())
        .map(|case| CaseResult {
            case: case.clone(),
            outcome: CaseOutcome::Passed,
        })
        .collect();
    let result = Native {
        root: &root,
        args: &args,
        binary: &binary,
        built: &built,
        plan: &plan,
        expected: &expectations,
        approved: &approved,
        cancel: &std::sync::atomic::AtomicBool::new(false),
    }
    .after(tests)
    .unwrap();
    // Every difference is reported together: one rehearsal should show all there is to fix.
    let mut differences: Vec<_> = result
        .cases
        .executed
        .iter()
        .filter(|r| r.outcome != CaseOutcome::Passed)
        .map(|r| format!("{}: {:?}", r.case.name, r.outcome))
        .collect();
    for case in &result.context.cases {
        let reviewed = expectations
            .cases
            .iter()
            .find(|e| e.case == case.case)
            .unwrap();
        let interrupted = form::cases::interrupted(form::cases::live(&case.case).unwrap().1);
        let turn = (interrupted && case.turn.is_none()) || case.turn == reviewed.turn;
        if !case.missing.is_empty()
            || case.config != reviewed.config
            || case.thread_settings != reviewed.thread_settings
            || !turn
        {
            differences.push(format!("{}: {case:?}", case.case.name));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    assert!(
        result.complete,
        "{}",
        serde_json::to_string_pretty(&result.observations).unwrap()
    );
    assert_eq!(result.cases.executed.len(), plan.requested.len());
}
