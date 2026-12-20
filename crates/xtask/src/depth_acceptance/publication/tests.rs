use super::*;

#[test]
fn publication_promoted_re_admission_keeps_uncovered_ordinary_target_without_depth() {
    let root = tempfile::tempdir().unwrap();
    let record = crate::depth_record::DepthRecord::parse(
        include_str!("../../../tests/fixtures/depth-synthetic/record.json"),
        "depth_fixture",
        "0.2.0",
    )
    .unwrap();
    let rows = ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"]
        .into_iter()
        .map(|target| {
            let depth =
                support_matrix::depth::derive_depth_facts(Some(&record), false, target, &|_| None)
                    .unwrap();
            support_matrix::SupportRow {
                agent: "depth_fixture".into(),
                version: "0.2.0".into(),
                target: target.into(),
                manifest_support: support_matrix::ManifestSupportState::Supported,
                backend_support: support_matrix::BackendSupportState::Supported,
                uaa_support: support_matrix::UaaSupportState::Supported,
                pointer_promotion: support_matrix::PointerPromotionState::LatestValidated,
                evidence_notes: vec![],
                depth,
            }
        })
        .collect::<Vec<_>>();
    assert!(rows[0].depth.is_some());
    assert!(rows[1].depth.is_none());
    let artifact = SupportMatrixArtifact {
        schema_version: 2,
        rows,
    };
    let path = root.path().join(support_matrix::JSON_OUTPUT_PATH);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_vec(&artifact).unwrap()).unwrap();
    validate_promoted(
        root.path(),
        &crate::runtime_advertising::source::Source::workspace(root.path()).unwrap(),
        &[record],
        &super::super::manual::Production,
    )
    .unwrap();
}

/// Only closeout and promotion publish a result as verified for the first time. Any other
/// writer may repeat what is published, and may take it back.
#[test]
fn a_neutral_writer_is_never_the_first_to_publish_a_verified_result() {
    use crate::depth_record::DepthResult;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(support_matrix::JSON_OUTPUT_PATH);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let matrix = |result| {
        let depth = support_matrix::depth::DepthFacts {
            obligations_frozen: true,
            promises: vec![support_matrix::depth::PromiseFacts {
                operation: "run".into(),
                templates: vec![],
                qualified: false,
                outcomes: vec![],
                obligations: vec![support_matrix::depth::PublishedObligation {
                    id: Some(crate::agent_registry::support_depth::ObligationId::R1),
                    capability: None,
                    result,
                }],
            }],
            mode_exclusions: vec![],
            capabilities: vec![],
        };
        let artifact = SupportMatrixArtifact {
            schema_version: 2,
            rows: vec![support_matrix::SupportRow {
                agent: "codex".into(),
                version: "0.156.1".into(),
                target: "x86_64-unknown-linux-musl".into(),
                manifest_support: support_matrix::ManifestSupportState::Supported,
                backend_support: support_matrix::BackendSupportState::Supported,
                uaa_support: support_matrix::UaaSupportState::Supported,
                pointer_promotion: support_matrix::PointerPromotionState::None,
                evidence_notes: vec![],
                depth: Some(depth),
            }],
        };
        serde_json::to_string(&artifact).unwrap()
    };
    let registry = crate::agent_registry::AgentRegistry { agents: vec![] };
    let deliver = |published: Option<DepthResult>, proposed, current| {
        match published {
            Some(result) => std::fs::write(&path, matrix(result)).unwrap(),
            None => drop(std::fs::remove_file(&path)),
        }
        let proposed = [(support_matrix::JSON_OUTPUT_PATH.into(), matrix(proposed))];
        super::super::check_neutral_reporting(root.path(), &registry, proposed.into(), || {
            Ok(matrix(current))
        })
    };
    use DepthResult::{Unverified, Verified};
    for published in [None, Some(Unverified)] {
        let error = deliver(published, Verified, Verified).unwrap_err();
        assert!(error.contains("as verified"), "{published:?}: {error}");
    }
    deliver(Some(Verified), Verified, Verified).unwrap();
    deliver(Some(Verified), Unverified, Verified).unwrap();
    // A bundle prepared while the evidence held may not be published after it stopped holding.
    let error = deliver(Some(Verified), Verified, Unverified).unwrap_err();
    assert!(error.contains("no longer shows"), "{error}");

    // A broken or missing file may be replaced, but that state decides nothing: the last commit in
    // which it can be read does, and without one nothing counts as published.
    let replace = |broken: Option<&str>, proposed| {
        match broken {
            Some(text) => std::fs::write(&path, text).unwrap(),
            None => drop(std::fs::remove_file(&path)),
        }
        let proposed = [(support_matrix::JSON_OUTPUT_PATH.into(), matrix(proposed))];
        super::super::check_neutral_reporting(root.path(), &registry, proposed.into(), || {
            Ok(matrix(Verified))
        })
    };
    let lost = [Some("{ not what it was"), None];
    let git = |args: &[&str]| {
        let mut command = std::process::Command::new("git");
        command.arg("-C").arg(root.path());
        for setting in ["user.name=Fixture", "user.email=fixture@example.invalid"] {
            command.args(["-c", setting]);
        }
        assert!(command.args(args).status().unwrap().success(), "{args:?}");
    };
    for lost in lost {
        replace(lost, Unverified).unwrap();
        let error = replace(lost, Verified).unwrap_err();
        assert!(error.contains("as verified"), "{lost:?}: {error}");
    }
    git(&["init", "-q"]);
    for (committed, may_repeat) in [
        (Some("also broken".into()), false),
        (Some(matrix(Unverified)), false),
        (Some(matrix(Verified)), true),
        (Some("also broken".into()), true),
        (None, true),
    ] {
        match &committed {
            Some(text) => std::fs::write(&path, text).unwrap(),
            None => drop(std::fs::remove_file(&path)),
        }
        git(&["add", "-A"]);
        git(&["commit", "-qm", "published"]);
        for lost in lost {
            replace(lost, Unverified).unwrap();
            let repeated = replace(lost, Verified);
            assert_eq!(repeated.is_ok(), may_repeat, "{committed:?}, then {lost:?}");
        }
    }
}
