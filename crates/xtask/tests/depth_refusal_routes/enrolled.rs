//! Production's own enrollment: the writers every agent's automation shares still deliver
//! reporting output, and still cannot accept anything or write beside depth nobody enabled.
use super::support::{
    changed, registry_with_subject, snapshot, synthetic_record, write, Workspace, RECORD, REGISTRY,
};
use serde_json::Value;
use std::{fs, path::PathBuf};

const CODEX: &str = "cli_manifests/codex";
const VERSION: &str = "0.156.1";

fn assert_delivers(ws: &Workspace, args: &[&str], expected: &[&str]) {
    let before = snapshot(ws.root());
    let out = ws.xtask(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let expected: Vec<_> = expected.iter().map(PathBuf::from).collect();
    assert_eq!(changed(&before, &snapshot(ws.root())), expected, "{args:?}");
}
fn metadata(ws: &Workspace) -> (String, Value) {
    let path = format!("{CODEX}/versions/{VERSION}.json");
    let value = serde_json::from_str(&fs::read_to_string(ws.root().join(&path)).unwrap()).unwrap();
    (path, value)
}

#[test]
fn acquisition_metadata_for_any_agent_is_still_delivered() {
    let ws = Workspace::enrolled();
    let reported = |root: &'static str, version: &'static str| {
        [
            "manifest-version-metadata",
            "--root",
            root,
            "--version",
            version,
            "--status",
            "reported",
        ]
    };
    // What `parity-acquire.yml` runs for every watched agent: first one that has no depth.
    let claude = "cli_manifests/claude_code";
    let version = "2.1.274";
    let path = format!("{claude}/versions/{version}.json");
    fs::remove_file(ws.root().join(&path)).unwrap();
    assert_delivers(&ws, &reported(claude, version), &[&path]);

    // Then a release after the enrolled one, acquired before anything declares its depth.
    const NEXT: &str = "0.157.0";
    for dir in ["snapshots", "reports"] {
        let from = ws.root().join(format!("{CODEX}/{dir}/{VERSION}"));
        for entry in fs::read_dir(from).unwrap().map(Result::unwrap) {
            let name = entry.file_name().into_string().unwrap();
            if name.ends_with(".json") && name != "depth-record.json" {
                let text = fs::read_to_string(entry.path()).unwrap();
                write(
                    ws.root(),
                    &format!("{CODEX}/{dir}/{NEXT}/{name}"),
                    text.replace(VERSION, NEXT),
                );
            }
        }
    }
    assert_delivers(
        &ws,
        &reported(CODEX, NEXT),
        &["cli_manifests/codex/versions/0.157.0.json"],
    );
}

#[test]
fn shared_publication_writers_regenerate_their_own_files() {
    let ws = Workspace::enrolled();
    for (command, path) in [
        (
            "support-matrix",
            "cli_manifests/support_matrix/current.json",
        ),
        (
            "capability-matrix",
            "docs/specs/unified-agent-api/capability-matrix.md",
        ),
    ] {
        let current = fs::read_to_string(ws.root().join(path)).unwrap();
        assert_delivers(&ws, &[command], &[]);
        write(ws.root(), path, format!("{current}\n"));
        assert_delivers(&ws, &[command], &[path]);
        assert_eq!(fs::read_to_string(ws.root().join(path)).unwrap(), current);
    }
    // This generator's output is formatted after it is written.
    assert_delivers(
        &ws,
        &["runtime-advertising-model"],
        &["crates/agent_api/src/runtime_advertising/data.rs"],
    );
}

#[test]
fn a_shared_writer_cannot_accept_the_enrolled_version() {
    let ws = Workspace::enrolled();
    let (path, mut value) = metadata(&ws);
    value["status"] = "reported".into();
    write(ws.root(), &path, serde_json::to_vec_pretty(&value).unwrap());
    ws.assert_refuses(
        &[
            "manifest-version-metadata",
            "--root",
            CODEX,
            "--version",
            VERSION,
            "--status",
            "validated",
        ],
        "would create acceptance effects",
    );
}

#[test]
fn depth_nobody_enabled_still_refuses_beside_the_enrolled_agent() {
    let metadata = [
        "manifest-version-metadata",
        "--root",
        CODEX,
        "--version",
        VERSION,
        "--status",
        "reported",
    ];
    let retained = Workspace::enrolled();
    write(retained.root(), RECORD, synthetic_record());
    retained.assert_refuses(&metadata, "unsupported depth write");

    let declared = Workspace::enrolled();
    let production = fs::read_to_string(declared.root().join(REGISTRY)).unwrap();
    let subject = registry_with_subject(true);
    let entry = &subject[subject.rfind("[[agents]]").unwrap()..];
    write(declared.root(), REGISTRY, format!("{production}\n{entry}"));
    declared.assert_refuses(&metadata, "unsupported depth write");

    // Codex's retained record outlives its declaration: no enabled owner remains.
    let withdrawn = Workspace::enrolled();
    write(
        withdrawn.root(),
        &format!("{CODEX}/reports/{VERSION}/depth-record.json"),
        synthetic_record(),
    );
    write(
        withdrawn.root(),
        REGISTRY,
        super::support::ordinary_registry(),
    );
    withdrawn.assert_refuses(&metadata, "unsupported depth write (retained record)");
}

#[test]
fn caller_selected_files_and_unshared_writers_keep_the_refusal() {
    let ws = Workspace::enrolled();
    let refusal = "unsupported depth write (declared enrollment)";
    for args in [
        &["capability-matrix", "--out", "elsewhere/matrix.md"][..],
        &["manifest-validate", "--root", CODEX, "--mode", "fix"],
        &["manifest-retain", "--root", CODEX, "--apply"],
    ] {
        let before = snapshot(ws.root());
        let out = ws.xtask(args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}");
        assert!(
            stderr.contains(refusal)
                || stderr.contains("unsupported depth write (retained record)"),
            "{args:?}: {stderr}"
        );
        ws.assert_unchanged(&before, &format!("{args:?}"));
    }
}

/// Between the decision and the write another command may freeze a record or change the registry,
/// and either could turn the same bytes into an acceptance.
#[test]
fn a_shared_writer_stops_when_depth_changes_after_its_decision() {
    let record = format!("{CODEX}/reports/{VERSION}/depth-record.json");
    for changed in [REGISTRY, record.as_str()] {
        let ws = Workspace::enrolled();
        let reporting = xtask::depth_routes::reporting(ws.root(), "shared-writer")
            .unwrap()
            .expect("the enrolled workspace delivers reporting output");
        let path = ws.root().join(changed);
        let later = match fs::read_to_string(&path) {
            Ok(text) => format!("{text}\n"),
            Err(_) => String::from_utf8(synthetic_record()).unwrap(),
        };
        let deliver = |name: &str| reporting.deliver(vec![(name.into(), b"output\n".to_vec())]);
        deliver("first.txt").unwrap();
        write(ws.root(), changed, later);
        let error = deliver("second.txt").unwrap_err();
        assert!(
            error.contains("unsupported depth write"),
            "{changed}: {error}"
        );
        if changed == REGISTRY {
            assert!(error.contains("changed during delivery"), "{error}");
        }
        assert!(!ws.root().join("second.txt").exists(), "{changed}");
    }
}
