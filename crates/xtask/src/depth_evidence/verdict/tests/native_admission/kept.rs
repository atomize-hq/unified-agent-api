//! What readers without an evidence host keep publishing, and what they never do.
use super::*;
use crate::depth_record::AcceptanceEntry;

const ATTEMPT: &str = "cli_manifests/codex/reports/0.156.1/evidence/native-v1/10";

fn committed(result: DepthResult) -> NativeFixture {
    let f = NativeFixture::new_for(EnrollmentOrigin::Production, CaseOutcome::Passed);
    let root = f.f.root.path();
    save(root, &f.p.record_path, &f.f.current.record);
    let stated = &f.f.current.current.obligation;
    let obligations: Vec<_> = crate::depth_record::due(&f.f.current.record)
        .unwrap()
        .into_iter()
        .map(|o| {
            let result = match &o == stated {
                true => result,
                false => DepthResult::Unverified,
            };
            let mut row = json!({"result":result});
            match (o.id, o.capability) {
                (Some(id), _) => row["id"] = json!(id),
                (None, capability) => row["capability"] = json!(capability),
            }
            row
        })
        .collect();
    let depth = json!({"obligations_frozen":true,"mode_exclusions":[],"capabilities":[],
        "promises":[{"operation":stated.operation,"templates":[],"qualified":false,"outcomes":[],
            "obligations":obligations}]});
    let row = json!({"agent":"codex","version":"0.156.1","target":stated.target,
        "manifest_support":"supported","backend_support":"supported","uaa_support":"supported",
        "pointer_promotion":"none","evidence_notes":[],"depth":depth});
    let matrix = json!({"schema_version":2,"rows":[row]});
    write(
        root,
        crate::support_matrix::JSON_OUTPUT_PATH,
        matrix.to_string(),
    );
    commit(&f);
    f
}
fn commit(f: &NativeFixture) {
    git(f.f.root.path(), &["add", "-A"]);
    git(
        f.f.root.path(),
        &["commit", "-q", "--allow-empty", "-m", "later"],
    );
}
/// The obligations a reader then states as verified.
fn verified(f: &NativeFixture, api: &Fake) -> BTreeSet<ObligationRef> {
    read_with(f, Some(&f.p), api)
}
fn read_with(
    f: &NativeFixture,
    profile: Option<&native::Profile>,
    api: &Fake,
) -> BTreeSet<ObligationRef> {
    native::kept::answered_or_kept(f.f.root.path(), &f.f.current.record, profile, api)
        .into_iter()
        .filter(|(_, result)| *result == DepthResult::Verified)
        .map(|(obligation, _)| obligation)
        .collect()
}
fn stated(f: &NativeFixture) -> BTreeSet<ObligationRef> {
    BTreeSet::from([f.f.current.current.obligation.clone()])
}

#[test]
fn without_an_answer_the_last_commit_decides_and_nothing_new_is_verified() {
    let silent = Fake::default();
    let f = committed(DepthResult::Verified);
    assert_eq!(verified(&f, &f.api), stated(&f));
    assert_eq!(verified(&f, &silent), stated(&f));
    // A machine that cannot measure the collector build asks nothing either.
    assert_eq!(read_with(&f, None, &f.api), stated(&f));
    // The owning routes take no answer for what it is.
    let owner = native::record_results(f.f.root.path(), &f.f.current.record, &f.p, &silent);
    assert!(owner.is_err());

    let f = committed(DepthResult::Unverified);
    assert_eq!(verified(&f, &silent), BTreeSet::new());
    // Only an answer makes more of it, and writing it into the checkout is none.
    let path =
        f.f.root
            .path()
            .join(crate::support_matrix::JSON_OUTPUT_PATH);
    let claimed = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, claimed.replace("unverified", "verified")).unwrap();
    assert_eq!(verified(&f, &silent), BTreeSet::new());
    assert_eq!(verified(&f, &f.api), stated(&f));
}

#[test]
fn an_unanswered_question_is_not_an_answer_against_the_evidence() {
    // One host read fails, or a commit the host names was never fetched here.
    let f = committed(DepthResult::Verified);
    for path in f.api.values.keys() {
        let mut partly = Fake {
            values: f.api.values.clone(),
            ..Default::default()
        };
        partly.values.remove(path);
        assert_eq!(verified(&f, &partly), stated(&f), "{path}");
    }
    let mut f = committed(DepthResult::Verified);
    let (repo, unknown) = (f.p.canonical.clone(), "9".repeat(40));
    let tip = json!({"name":"staging","protected":true,"commit":{"sha":unknown}});
    f.api.put(&repo, "branches/staging", tip);
    f.api.put(
        &repo,
        &format!("git/commits/{unknown}"),
        json!({"sha":unknown,"tree":{"sha":unknown}}),
    );
    let tree = format!("git/trees/{unknown}?recursive=1");
    f.api.put(
        &repo,
        &tree,
        json!({"sha":unknown,"truncated":false,"tree":[]}),
    );
    let approved = f.approved.clone();
    f.api.ancestor(&repo, &approved, &unknown);
    assert_eq!(verified(&f, &f.api), stated(&f));
}

/// A later attempt the record does not bind leaves the question open when nobody can look at it. With
/// an answer that would count against the result, and without one it must not.
#[test]
fn a_later_attempt_out_of_reach_is_not_an_answer_either() {
    let mut f = committed(DepthResult::Verified);
    f.install(40, CaseOutcome::Passed);
    assert_eq!(verified(&f, &f.api), stated(&f));
    for path in f.api.values.keys() {
        let mut partly = Fake {
            values: f.api.values.clone(),
            ..Default::default()
        };
        partly.values.remove(path);
        assert_eq!(verified(&f, &partly), stated(&f), "{path}");
    }
    // The host knows its commit, but this clone has only the one after it.
    let (repo, gone) = (f.p.repository.clone(), f.attempts[1].proof.clone());
    let root = f.f.root.path().to_owned();
    git(
        &root,
        &["commit", "-q", "--allow-empty", "--amend", "-m", "next"],
    );
    let head = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["reflog", "expire", "--expire=now", "--all"]);
    git(&root, &["gc", "-q", "--prune=now"]);
    f.api.tree(&root, &repo, &head);
    let known = [&f.approved, &f.built, &f.attempts[0].proof, &gone, &head];
    for earlier in known {
        f.api.ancestor(&repo, earlier, &head);
    }
    let pull = json!({"number":8,"base":{"ref":"staging","repo":{"id":repo.id}},
        "head":{"sha":head,"repo":{"id":repo.id}}});
    f.api.put(&repo, "pulls/8", pull);
    f.packets(&[(3, &f.approved.clone()), (8, &head)]);
    assert_eq!(verified(&f, &f.api), stated(&f));
}

#[test]
fn an_answer_against_the_evidence_counts_for_every_reader() {
    let mut f = committed(DepthResult::Verified);
    f.attempts[0].completion["body"] = json!("edited after the fact");
    f.comments();
    assert_eq!(verified(&f, &f.api), BTreeSet::new());
    // A later attempt that failed contradicts what the first one showed.
    let mut f = committed(DepthResult::Verified);
    f.install(40, CaseOutcome::Failed);
    commit(&f);
    assert_eq!(verified(&f, &f.api), BTreeSet::new());
    // That needs no look at another one, whose commit this clone does not hold.
    let mut f = committed(DepthResult::Verified);
    f.install(40, CaseOutcome::Passed);
    f.install(70, CaseOutcome::Failed);
    commit(&f);
    let other = format!("git/commits/{}", f.attempts[1].proof);
    let other = format!("{}/{other}", f.p.repository.name);
    assert!(f.api.values.remove(&other).is_some());
    assert_eq!(verified(&f, &f.api), BTreeSet::new());
    // So does everything else the host states completely: whose source, branch, packet and sign-off.
    let answers: [(&str, &str, serde_json::Value); 4] = [
        ("branches/staging", "/protected", json!(false)),
        ("", "/id", json!(99)),
        ("pulls/8", "/head/repo/id", json!(99)),
        (
            "collaborators/maintainer/permission",
            "/permission",
            json!("read"),
        ),
    ];
    for (path, field, value) in answers {
        let mut f = committed(DepthResult::Verified);
        assert_eq!(verified(&f, &f.api), stated(&f));
        let path = format!("{}/{path}", f.p.repository.name);
        *(f.api.values.get_mut(&path).unwrap())
            .pointer_mut(field)
            .unwrap() = value;
        assert_eq!(verified(&f, &f.api), BTreeSet::new(), "{path}");
    }
}

/// Final integration may drop a result that no longer holds, but not one nobody could look at.
#[test]
fn final_integration_tells_a_missing_answer_from_one_against_the_evidence() {
    let read = |f: &NativeFixture, api: &Fake| {
        let record = &f.f.current.record;
        let results = native::kept::authenticated(f.f.root.path(), record, &f.p, api)?;
        let verified = results.into_iter();
        let verified = verified.filter(|(_, result)| *result == DepthResult::Verified);
        Ok::<BTreeSet<_>, String>(verified.map(|(obligation, _)| obligation).collect())
    };
    let mut f = committed(DepthResult::Verified);
    assert_eq!(read(&f, &f.api), Ok(stated(&f)));
    assert!(read(&f, &Fake::default())
        .unwrap_err()
        .contains("no answer"));
    for path in f.api.values.keys() {
        let mut partly = Fake {
            values: f.api.values.clone(),
            ..Default::default()
        };
        partly.values.remove(path);
        // Nobody asks who the author of no comment is.
        let asked = !path.contains("collaborators/outsider");
        assert_eq!(read(&f, &partly).is_err(), asked, "{path}");
    }
    let staging = format!("{}/branches/staging", f.p.repository.name);
    f.api.values.get_mut(&staging).unwrap()["protected"] = json!(false);
    assert_eq!(read(&f, &f.api), Ok(BTreeSet::new()));
    // What changed between the first look and the last one tells neither way.
    let f = committed(DepthResult::Verified);
    let moves = || {
        let page = "issues/8/comments?per_page=100&page=1";
        let page = format!("{}/{page}", f.p.repository.name);
        let first = f.api.values[&page].clone();
        let mut then = first.clone();
        let rows = then.as_array_mut().unwrap();
        rows.push(json!({"id":50,"body":"somebody writes"}));
        (f.api.sequences.borrow_mut()).insert(page, [first, then].into());
    };
    moves();
    assert!(read(&f, &f.api).unwrap_err().contains("no answer"));
    moves();
    assert_eq!(verified(&f, &f.api), stated(&f));
    // The same holds for a machine that cannot even ask. Both end where a covered file changed.
    let cannot_ask = || {
        let (root, record) = (f.f.root.path(), &f.f.current.record);
        native::kept::unanswered(root, record, "no build tools".into())
    };
    assert!(cannot_ask().unwrap_err().contains("no build tools"));
    write(f.f.root.path(), &f.p.graph.inputs[0].path, "changed");
    commit(&f);
    assert_eq!(read(&f, &Fake::default()), Ok(BTreeSet::new()));
    assert_eq!(cannot_ask(), Ok(BTreeMap::new()));
    // Inputs this checkout changed itself settle it before anybody is asked.
    let mut f = committed(DepthResult::Verified);
    f.p.definition_sha256 = "0".repeat(64);
    f.f.current.record.policy.selection.enrollment.version = "0.156.2".into();
    assert_eq!(read(&f, &Fake::default()), Ok(BTreeSet::new()));
}

/// The last commit claims every obligation here. Only the one the record proves may stand.
#[test]
fn a_claim_the_record_does_not_prove_itself_is_not_kept() {
    let silent = Fake::default();
    let claimed = |change: fn(&mut DepthRecord)| {
        let mut f = committed(DepthResult::Verified);
        let matrix = f.f.root.path();
        let matrix = matrix.join(crate::support_matrix::JSON_OUTPUT_PATH);
        let claims = std::fs::read_to_string(&matrix).unwrap();
        std::fs::write(&matrix, claims.replace("unverified", "verified")).unwrap();
        change(&mut f.f.current.record);
        seal(&mut f.f.current.record);
        save(f.f.root.path(), &f.p.record_path, &f.f.current.record);
        commit(&f);
        (verified(&f, &silent), stated(&f))
    };
    let (kept, stated) = claimed(|_| ());
    assert_eq!(kept, stated);
    // The evidence of one obligation says nothing about another.
    let (kept, stated) = claimed(|record| {
        let due = crate::depth_record::due(record).unwrap();
        let results = &mut record.execution.as_mut().unwrap().results;
        let mut other = results[0].clone();
        other.obligation = due.into_iter().find(|o| *o != other.obligation).unwrap();
        results.push(other);
        results.sort_by_key(|r| serde_json::to_string(&r.obligation).unwrap());
    });
    assert_eq!(kept, stated);
}

#[test]
fn nothing_is_kept_once_the_record_or_what_its_proof_covers_changed() {
    let silent = Fake::default();
    let covered = |f: &NativeFixture| f.p.graph.inputs[0].path.clone();
    type Change = fn(&Path, &str);
    let changes: [(&str, Change); 11] = [
        ("changed", |root, covered| {
            drop(write(root, covered, "changed"))
        }),
        ("removed", |root, covered| {
            std::fs::remove_file(root.join(covered)).unwrap()
        }),
        ("added", |root, _| {
            drop(write(root, "crates/xtask/new.rs", "new"))
        }),
        ("absent input", |root, _| {
            drop(write(root, "crates/xtask/build.rs", "new"))
        }),
        ("absent input outside", |root, _| {
            drop(write(root, ".cargo/config.toml", "new"))
        }),
        ("proof", |root, _| {
            std::fs::remove_file(root.join(ATTEMPT).join("graph.json")).unwrap()
        }),
        ("observations", |root, _| {
            std::fs::remove_file(root.join(ATTEMPT).join("observations.json")).unwrap()
        }),
        ("observations, also in the index", |root, _| {
            let attempt = root.join(ATTEMPT);
            std::fs::remove_file(attempt.join("observations.json")).unwrap();
            let index = std::fs::read(attempt.join("bundle.json")).unwrap();
            let mut index: serde_json::Value = serde_json::from_slice(&index).unwrap();
            let files = index["files"].as_array_mut().unwrap();
            files.retain(|f| !f["path"].as_str().unwrap().ends_with("/observations.json"));
            std::fs::write(attempt.join("bundle.json"), index.to_string()).unwrap();
        }),
        ("another payload", |root, _| {
            std::fs::remove_file(root.join(ATTEMPT).join("context.json")).unwrap()
        }),
        ("index", |root, _| {
            std::fs::remove_file(root.join(ATTEMPT).join("bundle.json")).unwrap()
        }),
        ("mode", |root, covered| {
            git(root, &["update-index", "--chmod=+x", covered]);
            use std::os::unix::fs::PermissionsExt;
            let executable = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(root.join(covered), executable).unwrap();
        }),
    ];
    for (name, change) in changes {
        let f = committed(DepthResult::Verified);
        change(f.f.root.path(), &covered(&f));
        assert_eq!(
            verified(&f, &silent),
            BTreeSet::new(),
            "{name}, not committed"
        );
        commit(&f);
        assert_eq!(verified(&f, &silent), BTreeSet::new(), "{name}");
    }
    // The record a reader holds must be the one the last commit published results for.
    let mut f = committed(DepthResult::Verified);
    f.f.current
        .record
        .acceptance_entries
        .push(AcceptanceEntry::MaintenanceCloseout {
            closeout: crate::depth_ci::reference("docs/closeout.json", b"closeout"),
            record_sha256: "a".repeat(64),
        });
    assert_eq!(verified(&f, &silent), BTreeSet::new());
}
