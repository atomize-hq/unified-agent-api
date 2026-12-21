use super::*;
#[cfg(unix)]
fn fake_args(root: &Path) -> (tempfile::TempDir, Args) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(root.join("target")).unwrap();
    let tmp = tempfile::Builder::new()
        .prefix("native-test-")
        .tempdir_in(root.join("target"))
        .unwrap();
    let binary = tmp.path().join("fake-codex");
    fs::write(&binary,"#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'codex-cli 0.162.1'; exit 0; fi\necho sk-sensitive-native-error >&2\nexit 1\n").unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let home = tmp.path().join("empty-native-home");
    fs::create_dir(&home).unwrap();
    let args = Args {
        workspace: None,
        live: true,
        context_guard: false,
        binary,
        working_dir: tmp.path().into(),
        codex_home: Some(home),
        model: None,
        expected_version: None,
        variant: None,
        output_dir: tmp
            .path()
            .join("results")
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    };
    (tmp, args)
}
#[cfg(unix)]
#[tokio::test]
async fn failed_native_run_preserves_population_and_binds_sanitized_existing_case_format() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let (tmp, args) = fake_args(&root);
    let output = root.join(&args.output_dir);
    let (_again, mut second) = fake_args(&root);
    second.working_dir = args.working_dir.clone();
    assert!(!collect(&root, args).await.unwrap());
    // Each variant owns its project: "last" in one must never find a session of the other.
    for project in ["unattended", "interactive"] {
        assert!(tmp.path().join(format!("{project}-continuity")).is_dir());
    }
    let used = collect(&root, second).await.unwrap_err();
    assert!(used.contains("already used"), "{used}");
    let raw = fs::read(output.join("observations.json")).unwrap();
    let cases: Cases =
        serde_json::from_slice(&fs::read(output.join("cases.json")).unwrap()).unwrap();
    assert_eq!(cases.requested.len(), 58);
    assert_eq!(cases.executed.len(), 1);
    assert_eq!(cases.executed[0].outcome, CaseOutcome::Failed);
    assert_eq!(cases.raw_output.sha256, hex::encode(Sha256::digest(&raw)));
    assert_eq!(fs::read(root.join(&cases.raw_output.path)).unwrap(), raw);
    let report: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(report["evidence_status"], "unverified");
    assert_eq!(report["complete"], false);
    assert!(report["packet_binding"].is_null());
    assert!(!String::from_utf8(raw)
        .unwrap()
        .contains("sk-sensitive-native-error"));
}
#[cfg(unix)]
#[tokio::test]
async fn wrong_version_and_existing_destination_refuse_before_native_run() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let (_tmp, mut args) = fake_args(&root);
    let output = root.join(&args.output_dir);
    args.expected_version = Some(semver::Version::new(0, 156, 1));
    let error = collect(&root, args).await.unwrap_err();
    assert!(error.contains("differs"), "unexpected refusal: {error}");
    assert!(!output.exists());
    let (_tmp, mut args) = fake_args(&root);
    let output = root.join(&args.output_dir);
    fs::create_dir(&output).unwrap();
    fs::write(output.join("prior"), "keep this attempt").unwrap();
    args.binary = root.join("not-an-executable");
    assert!(collect(&root, args)
        .await
        .unwrap_err()
        .contains("already exists"));
    assert_eq!(
        fs::read_to_string(output.join("prior")).unwrap(),
        "keep this attempt"
    );
}
#[cfg(unix)]
#[tokio::test]
async fn output_parent_symlink_cannot_alias_git_or_another_location() {
    use std::os::unix::fs::symlink;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let (tmp, mut args) = fake_args(&root);
    let alias = tmp.path().join("alias");
    symlink(root.join(".git"), &alias).unwrap();
    args.output_dir = alias
        .join("results")
        .strip_prefix(&root)
        .unwrap()
        .to_str()
        .unwrap()
        .into();
    args.binary = root.join("not-an-executable");
    assert!(collect(&root, args)
        .await
        .unwrap_err()
        .contains("regular directories"));
}
#[test]
fn live_acknowledgment_is_required_by_parser_before_any_probe() {
    assert!(Args::try_parse_from([
        "native-results",
        "--binary",
        "/not/invoked",
        "--working-dir",
        "/unused",
        "--output-dir",
        "target/results"
    ])
    .is_err());
    assert!(Args::try_parse_from([
        "native-results",
        "--live",
        "--binary",
        "/not/invoked",
        "--working-dir",
        "/unused",
        "--output-dir",
        "target/results"
    ])
    .is_ok());
}
#[cfg(unix)]
#[tokio::test]
async fn missing_session_controls_use_real_backend_refusals_for_all_selectors() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let binary = tmp.path().join("fake");
    fs::write(&binary,r#"#!/usr/bin/python3
import sys,json
if 'app-server' not in sys.argv:
 print('no session found: sk-native-error',file=sys.stderr);sys.exit(1)
for line in sys.stdin:
 req=json.loads(line)
 if 'id' not in req: continue
 method=req['method']
 if method=='initialize': result={'userAgent':'fixture'}
 elif method=='thread/list': result={'data':[],'nextCursor':None}
 elif method=='config/read': result={'config':{},'origins':{}}
 elif method=='configRequirements/read': result={'requirements':None}
 else:
  print(json.dumps({'id':req['id'],'error':{'code':-1,'message':'session not found: sk-native-error'}}),flush=True);continue
 print(json.dumps({'id':req['id'],'result':result}),flush=True)
"#).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let backend = CodexBackend::new(CodexBackendConfig {
        binary: Some(binary),
        default_working_dir: Some(tmp.path().into()),
        ..Default::default()
    });
    for variant in [Variant::Unattended, Variant::Interactive] {
        for step in [
            "no-match-resume-last",
            "no-match-resume-id",
            "no-match-fork-last",
            "no-match-fork-id",
        ] {
            let (obs, _) = observe(
                &backend,
                Ask {
                    variant,
                    step,
                    seed: Some("aaaaaaaa-1111-4111-8111-111111111111"),
                    project: None,
                    extra: None,
                    prompt: "synthetic".into(),
                    native: None,
                },
            )
            .await;
            assert!(obs.session_not_found, "{variant:?}/{step}");
            assert!(!obs.completion_success && obs.session_id.is_none());
            assert!(!serde_json::to_string(&obs).unwrap().contains("sk-native"));
        }
    }
}
