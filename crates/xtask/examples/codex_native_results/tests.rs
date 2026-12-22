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
    if effects::refused_in_this_checkout() {
        return;
    }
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
/// The reply check on a whole run: what a fake native streams, and what its own log says the model
/// wrote first. Without native's log nothing may come first; a log that cannot be read lets no reply
/// count.
#[cfg(unix)]
#[tokio::test]
async fn a_reply_counts_after_exactly_the_commentary_native_recorded_and_only_from_a_readable_log()
{
    use serde_json::Value;
    use std::os::unix::fs::PermissionsExt;
    const SESSION: &str = "aaaaaaaa-1111-4111-8111-111111111111";
    let message = |phase: &str, content: Value| {
        json!({"type":"event_msg","payload":{"type":"item_completed",
            "item":{"type":"AgentMessage","phase":phase,"content":content}}})
    };
    let text = |t: &str| json!([{"type":"Text","text":t}]);
    let said = "I will run it.";
    let answer = || message("final_answer", text(REPLY));
    let first = || message("commentary", text(said));
    let malformed = || message("commentary", json!([{"type":"Text","text":3}]));
    // Name, what native streams, what its log records (`None`: no log), whether the case reads
    // native's log, and whether the reply counts.
    let runs = [
        ("clean", vec![REPLY], Some(vec![answer()]), true, true),
        (
            "matching",
            vec![said, REPLY],
            Some(vec![first(), answer()]),
            true,
            true,
        ),
        (
            "omitted",
            vec![REPLY],
            Some(vec![first(), answer()]),
            true,
            false,
        ),
        (
            "unmarked",
            vec![said, REPLY],
            Some(vec![answer()]),
            true,
            false,
        ),
        (
            "malformed",
            vec![REPLY],
            Some(vec![malformed(), answer()]),
            true,
            false,
        ),
        (
            "empty",
            vec![REPLY],
            Some(vec![message("commentary", json!([]))]),
            true,
            false,
        ),
        (
            "moved before the answer",
            vec![said, "Done.", REPLY],
            Some(vec![
                first(),
                answer(),
                message("commentary", text("Done.")),
            ]),
            true,
            false,
        ),
        (
            "after the answer",
            vec![said, REPLY, "Done."],
            Some(vec![
                first(),
                answer(),
                message("commentary", text("Done.")),
            ]),
            true,
            false,
        ),
        ("no log", vec![REPLY], None, true, true),
        ("no log, text first", vec![said, REPLY], None, true, false),
        (
            "not read, text first",
            vec![said, REPLY],
            Some(vec![first()]),
            false,
            false,
        ),
        (
            "not read, reply only",
            vec![REPLY],
            Some(vec![malformed()]),
            false,
            true,
        ),
    ];
    for (name, streamed, recorded, reads, counts) in runs {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let sessions = home.join("sessions/2026/12/18");
        fs::create_dir_all(&sessions).unwrap();
        if let Some(recorded) = recorded {
            let meta = json!({"type":"session_meta","payload":{"id":SESSION,"cli_version":"0.156.1",
                "model_provider":"openai","base_instructions":{"text":"x"}}});
            let turn = json!({"type":"turn_context","payload":{"turn_id":"cccccccc-1111-7111-8111-111111111111"}});
            let lines: String = [vec![meta, turn], recorded]
                .concat()
                .iter()
                .map(|line| format!("{line}\n"))
                .collect();
            let log = format!("rollout-2026-12-18T00-00-00-{SESSION}.jsonl");
            fs::write(sessions.join(log), lines).unwrap();
        }
        let items: String = (streamed.iter().enumerate())
            .map(|(i, t)| {
                let item = json!({"type":"item.completed","item":{"id":format!("item_{i}"),"type":"agent_message","text":t}});
                format!("{item}\n")
            })
            .collect();
        let binary = tmp.path().join("fake");
        let usage = r#"{"input_tokens":1,"cached_input_tokens":0,"output_tokens":1}"#;
        fs::write(&binary, format!("#!/bin/sh\ncat >/dev/null\ncat <<'JSONL'\n{{\"type\":\"thread.started\",\"thread_id\":\"{SESSION}\"}}\n{{\"type\":\"turn.started\"}}\n{items}{{\"type\":\"turn.completed\",\"usage\":{usage}}}\nJSONL\n")).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let backend = CodexBackend::new(CodexBackendConfig {
            binary: Some(binary),
            default_working_dir: Some(tmp.path().into()),
            ..Default::default()
        });
        let mark = turn::Mark::default();
        let (obs, _) = observe(
            &backend,
            Ask {
                variant: Variant::Unattended,
                step: "initial",
                seed: None,
                project: Some(tmp.path()),
                extra: None,
                prompt: "synthetic".into(),
                native: reads.then_some((home.as_path(), &mark)),
            },
        )
        .await;
        assert_eq!(obs.session_id.as_deref(), Some(SESSION), "{name}");
        assert!(obs.completion_success && obs.stream.announced, "{name}");
        assert_eq!(obs.stream.replied, counts, "{name}");
    }
}
