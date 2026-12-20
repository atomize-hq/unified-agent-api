//! Production's own packet, protected source and whole-record evaluation.
use super::*;

fn production(outcome: CaseOutcome) -> NativeFixture {
    NativeFixture::new_for(EnrollmentOrigin::Production, outcome)
}
fn results(f: &NativeFixture) -> Result<BTreeMap<ObligationRef, DepthResult>, String> {
    native::record_results(f.f.root.path(), &f.f.current.record, &f.p, &f.api).map_err(String::from)
}

#[test]
fn a_signed_off_packet_verifies_exactly_the_obligations_it_states() {
    let f = production(CaseOutcome::Passed);
    assert_eq!(f.evaluate().unwrap().result, DepthResult::Verified);
    let due = crate::depth_record::due(&f.f.current.record).unwrap();
    let results = results(&f).unwrap();
    assert_eq!(results.keys().cloned().collect::<BTreeSet<_>>(), due);
    let stated = &f.f.current.current.obligation;
    for (obligation, result) in results {
        let expected = if obligation == *stated {
            DepthResult::Verified
        } else {
            DepthResult::Unverified
        };
        assert_eq!(result, expected, "{obligation:?}");
    }
}

#[test]
fn a_failed_attempt_is_never_reported_as_verified() {
    let f = production(CaseOutcome::Failed);
    let results = results(&f).unwrap();
    assert_eq!(
        results[&f.f.current.current.obligation],
        DepthResult::Failed
    );
    let mut f = production(CaseOutcome::Passed);
    f.install(30, CaseOutcome::Failed);
    f.select(0);
    let results = super::production::results(&f).unwrap();
    assert_eq!(
        results[&f.f.current.current.obligation],
        DepthResult::Unverified
    );
}

#[test]
fn the_packet_is_the_one_pr_that_froze_this_generation() {
    let mut f = production(CaseOutcome::Passed);
    let proof = f.attempts[0].proof.clone();
    let (approved, built) = (f.approved.clone(), f.built.clone());
    // Another PR that froze the same generation makes the packet ambiguous.
    f.packets(&[(5, &built), (8, &proof)]);
    assert!(results(&f).unwrap_err().contains("no unique"));
    // An earlier generation's PR alone is not this packet.
    f.packets(&[(3, &approved)]);
    assert!(results(&f).unwrap_err().contains("no unique"));
}

#[test]
fn isolated_evidence_and_unprotected_source_establish_nothing_for_production() {
    let mut f = production(CaseOutcome::Passed);
    f.p.origin = EnrollmentOrigin::Isolated;
    assert!(results(&f).is_err());

    let mut f = production(CaseOutcome::Passed);
    let repo = f.p.canonical.clone();
    let tip = f.built.clone();
    f.api.put(
        &repo,
        "branches/staging",
        json!({"name":"staging","protected":false,"commit":{"sha":tip}}),
    );
    assert!(results(&f).unwrap_err().contains("not protected"));
}

#[test]
fn source_that_moved_on_staging_invalidates_the_evidence() {
    let mut f = production(CaseOutcome::Passed);
    let root = f.f.root.path().to_path_buf();
    let built = f.built.clone();
    let input = f.p.graph.inputs[0].path.clone();
    git(&root, &["stash", "-q", "--include-untracked"]);
    write(&root, &input, b"changed on staging after the live run");
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "later staging change"]);
    let moved = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["reset", "-q", "--hard", "HEAD~1"]);
    git(&root, &["stash", "pop", "-q"]);
    let repo = f.p.canonical.clone();
    f.api.put(
        &repo,
        "branches/staging",
        json!({"name":"staging","protected":true,"commit":{"sha":moved}}),
    );
    f.api.tree(&root, &repo, &moved);
    let approved = f.approved.clone();
    f.api.ancestor(&repo, &approved, &moved);
    f.api.ancestor(&repo, &built, &moved);
    assert!(results(&f).is_err());
}

#[test]
fn the_worker_host_assembles_exactly_what_consumers_then_decide() {
    for (outcome, expected) in [
        (CaseOutcome::Passed, DepthResult::Verified),
        (CaseOutcome::Failed, DepthResult::Failed),
    ] {
        let mut f = production(outcome);
        // A packet that states nothing yet, as freezing leaves it.
        f.f.current.record.execution = None;
        let root = f.f.root.path();
        let reporting = native::assemble(root, &f.f.current.record, &f.p, &f.api).unwrap();
        assert!(reporting.original.execution.is_none());
        assert_eq!(reporting.agent_id, "codex");
        let due = crate::depth_record::due(&reporting.original).unwrap();
        let receipts = match expected {
            DepthResult::Verified => due.len(),
            _ => 0,
        };
        assert_eq!(reporting.files.len(), receipts);
        for (file, bytes) in &reporting.files {
            assert!(file.path.contains("/evidence/native-v1/"), "{}", file.path);
            write(root, &file.path, bytes);
        }
        git(root, &["add", "."]);
        let stated: BTreeMap<_, _> = reporting
            .execution
            .results
            .iter()
            .map(|r| (r.obligation.clone(), r.result))
            .collect();
        assert_eq!(stated.keys().cloned().collect::<BTreeSet<_>>(), due);
        assert!(stated.values().all(|r| *r == expected), "{stated:?}");
        let mut record = reporting.original.clone();
        record.execution = Some(reporting.execution);
        // The claim is exactly what an independent full evaluation then decides.
        assert_eq!(
            native::record_results(root, &record, &f.p, &f.api).unwrap(),
            stated
        );
    }
}

#[test]
fn a_row_that_states_failure_is_confirmed_from_the_population_and_never_verifies() {
    for (outcome, expected) in [
        (CaseOutcome::Passed, DepthResult::Unverified),
        (CaseOutcome::Failed, DepthResult::Failed),
    ] {
        let mut f = production(outcome);
        let row = &mut f.f.current.record.execution.as_mut().unwrap().results[0];
        row.result = DepthResult::Failed;
        row.evidence.clear();
        let obligation = row.obligation.clone();
        seal(&mut f.f.current.record);
        assert_eq!(results(&f).unwrap()[&obligation], expected);
    }
}

#[test]
fn an_absent_or_unsigned_attempt_assembles_nothing() {
    let mut f = production(CaseOutcome::Passed);
    f.f.current.record.execution = None;
    let assembled = |f: &NativeFixture| {
        native::assemble(f.f.root.path(), &f.f.current.record, &f.p, &f.api)
            .err()
            .unwrap()
    };
    f.attempts[0].completion["body"] = json!("looks good to me");
    f.comments();
    let reason = assembled(&f);
    assert!(
        reason.contains("missing or duplicate native completion"),
        "{reason}"
    );
    f.attempts.clear();
    f.comments();
    let reason = assembled(&f);
    assert!(reason.contains("no signed-off"), "{reason}");
}

/// What passed in an attempt that stopped early never counts, also when another case it reached
/// failed and so makes the attempt admissible. The failure still counts.
#[test]
fn what_passed_in_an_unfinished_attempt_never_verifies() {
    let mut f = production(CaseOutcome::Passed);
    let passing = f.f.current.current.obligation.clone();
    let failing = f.p.specs.keys().find(|o| **o != passing).unwrap().clone();
    f.attempts.clear();
    f.finished = false;
    f.install(30, CaseOutcome::Passed);
    f.select(0);
    // Nothing failed in it, so it is only incomplete. It can still be signed off as that.
    assert_eq!(f.evaluate().unwrap().result, DepthResult::Unverified);
    f.f.current.record.execution = None;

    let first = f.p.specs[&passing][0].case.clone();
    let second = CaseIdentity {
        name: form::cases::live_name("unattended", "resume-id"),
        ..first.clone()
    };
    f.p.specs.get_mut(&failing).unwrap()[0].case = second.clone();
    f.p.context = form::context::synthetic(&[first, second], &f.p.graph.inputs[0]).1;
    // Nobody can tell under which settings a case failed whose context was never kept.
    for (id, finished, unobserved, expected, failed) in [
        (70, true, false, DepthResult::Verified, DepthResult::Failed),
        (
            50,
            false,
            false,
            DepthResult::Unverified,
            DepthResult::Failed,
        ),
        (
            90,
            false,
            true,
            DepthResult::Unverified,
            DepthResult::Unverified,
        ),
    ] {
        f.attempts.clear();
        (f.finished, f.unobserved) = (finished, unobserved);
        f.install(id, CaseOutcome::Passed);
        let root = f.f.root.path();
        let reporting = native::assemble(root, &f.f.current.record, &f.p, &f.api).unwrap();
        let stated: BTreeMap<_, _> = reporting
            .execution
            .results
            .iter()
            .map(|r| (r.obligation.clone(), r.result))
            .collect();
        assert_eq!(stated[&passing], expected, "finished {finished}");
        assert_eq!(stated[&failing], failed, "unobserved {unobserved}");
    }
}

/// Replacing a packet's results may not drop the attempt its current results came from.
#[test]
fn new_results_still_answer_for_the_attempt_the_packet_already_stated() {
    let mut f = production(CaseOutcome::Passed);
    f.install(30, CaseOutcome::Passed);
    f.select(0);
    let assemble = |f: &NativeFixture| {
        native::assemble(f.f.root.path(), &f.f.current.record, &f.p, &f.api)
            .map(|reporting| reporting.files.len())
    };
    // Both the attempt the packet states and the newer one are bound for every obligation.
    let due = crate::depth_record::due(&f.f.current.record).unwrap().len();
    assert_eq!(assemble(&f).unwrap(), 2 * due);
    // A row that is no longer verified can bind nothing, so it may not replace what is bound.
    let passed = f.attempts.clone();
    f.install(50, CaseOutcome::Failed);
    f.select(0);
    let error = assemble(&f).unwrap_err();
    assert!(error.contains("would drop native host records"), "{error}");
    f.attempts = passed;
    f.comments();
    // Delete the first attempt, and state a population that never mentions it.
    f.attempts.remove(0);
    let body = f.attempts[0].completion["body"].as_str().unwrap();
    f.attempts[0].completion["body"] = json!(body.replace("[10,30]", "[30]"));
    f.comments();
    let error = assemble(&f).unwrap_err();
    assert!(error.contains("native"), "{error}");
    f.f.current.record.execution = None;
    assert!(
        assemble(&f).unwrap() > 0,
        "only the earlier results bind it"
    );
}

/// The approved mapping names who reviewed it and who runs it. Nobody else can fill either part,
/// however consistent their own packet is.
#[test]
fn only_the_approved_reviewer_and_executor_count() {
    let mut f = production(CaseOutcome::Passed);
    f.attempts.clear();
    f.install_with(30, CaseOutcome::Passed, |_, claims| {
        for claim in claims {
            claim.mapping.reviewer_identity = "another-review".into();
        }
    });
    f.attempts[0].receipt.adequacy.mapping.reviewer_identity = "another-review".into();
    f.select(0);
    let refused = |f: &NativeFixture| {
        native::assemble(f.f.root.path(), &f.f.current.record, &f.p, &f.api)
            .err()
            .expect("refused")
    };
    f.f.current.record.execution = None;
    assert!(refused(&f).contains("no signed-off"));

    let mut f = production(CaseOutcome::Passed);
    for (_, executor) in f.p.people.values_mut() {
        *executor = "github:another:9".into();
    }
    assert_eq!(
        f.evaluate().unwrap_err(),
        "native mapping names another reviewer or executor"
    );

    // A second maintainer may comment, but did not run what the first one registered.
    let mut f = production(CaseOutcome::Passed);
    f.api.put(
        &f.p.canonical.clone(),
        "collaborators/second/permission",
        json!({"permission":"write","user":{"id":9,"login":"second"}}),
    );
    f.attempts[0].registration["user"] = json!({"id":9,"login":"second"});
    f.comments();
    assert_eq!(
        f.evaluate().unwrap_err(),
        "native executor is not the account that registered the attempt"
    );
}

#[test]
fn an_obligation_definition_outside_protected_source_is_refused() {
    let mut f = production(CaseOutcome::Passed);
    let changed = "c".repeat(64);
    f.p.definition_sha256 = changed.clone();
    f.f.current.definition_sha256 = changed;
    assert_eq!(
        f.evaluate().unwrap_err(),
        "native obligation definition lacks source coverage"
    );
}
