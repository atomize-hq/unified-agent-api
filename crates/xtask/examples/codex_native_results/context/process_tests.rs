//! Foreground fake-native children exercise the real adapter and process-global subscriber.
use super::*;
use agent_api::{
    backends::codex::{CodexBackend, CodexBackendConfig},
    AgentWrapperBackend, AgentWrapperRunRequest,
};
use futures_util::StreamExt;
use serde_json::json;
use std::{
    fs,
    process::{Command, Stdio},
    time::Duration,
};
#[test]
fn context_process_fixture() {
    let Some(root) = std::env::var_os("UAA_CONTEXT_TEST_ROOT").map(PathBuf::from) else {
        return;
    };
    let mode = std::env::var("UAA_CONTEXT_TEST_MODE").unwrap();
    // Fixture routing is not part of the native environment.
    std::env::remove_var("UAA_CONTEXT_TEST_ROOT");
    std::env::remove_var("UAA_CONTEXT_TEST_MODE");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        if let Some(refused) = mode.strip_prefix("refuse-") {
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .canonicalize()
                .unwrap();
            let parent = workspace.join("target/native-guard-proof");
            fs::create_dir_all(&parent).unwrap();
            let leaf = format!("target/native-guard-proof/{}", std::process::id());
            let args = super::super::Args {
                workspace: None,
                live: true,
                context_guard: true,
                binary: root.join("fake"),
                working_dir: root.join("work"),
                codex_home: Some(root.join("home")),
                model: None,
                expected_version: None,
                variant: None,
                output_dir: leaf,
            };
            let result = super::super::collect(&workspace, args).await;
            assert_eq!(
                result.unwrap_err(),
                format!("native context refused: {refused}")
            );
            return;
        }
        let capture = Capture::install().unwrap();
        let backend = CodexBackend::new(CodexBackendConfig {
            binary: Some(root.join("fake")),
            codex_home: Some(root.join("home")),
            default_working_dir: Some(root.join("work")),
            ..Default::default()
        });
        let mut reports = vec![];
        for (step, interactive) in if mode != "observe" {
            vec![
                ("initial", true),
                ("resume-last", true),
                ("resume-id", true),
                ("fork-last", false),
                ("fork-id", false),
            ]
        } else {
            vec![("initial", false), ("resume-id", false), ("initial", true)]
        } {
            let case = CaseIdentity {
                name: format!("test/{interactive}/{step}"),
                executable_sha256: "a".repeat(64),
            };
            capture.begin(
                case,
                xtask::depth_evidence::native::context::expected::route(
                    if interactive {
                        "interactive"
                    } else {
                        "unattended"
                    },
                    step,
                ),
                true,
            );
            let mut request = AgentWrapperRunRequest {
                prompt: "synthetic".into(),
                timeout: Some(Duration::from_secs(3)),
                ..Default::default()
            };
            if interactive {
                request
                    .extensions
                    .insert("agent_api.exec.non_interactive".into(), json!(false));
            }
            if step.starts_with("resume") || step.starts_with("fork") {
                request.extensions.insert(
                    if step.starts_with("resume") {
                        "agent_api.session.resume.v1"
                    } else {
                        "agent_api.session.fork.v1"
                    }
                    .into(),
                    if step.ends_with("-last") {
                        json!({"selector":"last"})
                    } else {
                        json!({"selector":"id","id":"source"})
                    },
                );
            }
            let run = backend.run(request).await.expect("valid fixture request");
            let (_, _) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
            reports.push(capture.finish(true));
        }
        fs::write(
            root.join("observed.json"),
            serde_json::to_vec(&reports).unwrap(),
        )
        .unwrap();
    });
}
#[cfg(unix)]
fn fixture(mode: &str) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("home")).unwrap();
    fs::create_dir(tmp.path().join("work")).unwrap();
    fs::write(
        tmp.path().join("home/auth.json"),
        "sk-synthetic-auth-never-read",
    )
    .unwrap();
    if mode == "refuse-binary" {
        let config = context::expected::HOME_CONFIG;
        fs::write(tmp.path().join("home/config.toml"), config).unwrap();
    }
    fs::write(tmp.path().join("mode"), mode).unwrap();
    let script = r##"#!/usr/bin/python3
import sys,json,pathlib
p=pathlib.Path(__file__).parent
(p/'invoked').touch()
if 'app-server' not in sys.argv:
 print(json.dumps({'type':'thread.started','thread_id':'aaaaaaaa-1111-4111-8111-111111111111'}))
 print(json.dumps({'type':'turn.completed','usage':{'input_tokens':1,'cached_input_tokens':0,'output_tokens':1}}))
else:
 for line in sys.stdin:
  req=json.loads(line)
  if 'id' not in req: continue
  method=req['method']
  if method=='initialize': result={'userAgent':'fixture'}
  elif method=='config/read': result={'origins':{},'config':{'model':'sk-sentinel-model','model_provider':'sk-sentinel-provider','approval_policy':'sk-sentinel-policy','sandbox_mode':'sk-sentinel-sandbox','private_secret':'sk-sentinel-layer'}}
  elif method=='thread/list': result={'data':[{'id':'source','cwd':req['params']['cwd'],'createdAt':1,'updatedAt':2}],'nextCursor':None}
  elif method in ['thread/start','thread/resume','thread/fork']:
   # Native resumes the session it was asked for, and gives a new or forked one its own id.
   own=req['params']['threadId'] if method=='thread/resume' else 'aaaaaaaa-1111-4111-8111-111111111111'
   result={'thread':{'id':own},'model':'gpt-6-sol','modelProvider':'openai','serviceTier':None,'approvalPolicy':'on-request','approvalsReviewer':'user','sandbox':{'type':'workspaceWrite'},'cwd':req['params']['cwd'],'runtimeWorkspaceRoots':req['params'].get('runtimeWorkspaceRoots',[]),'instructionSources':[]}
   if (p/'mode').read_text()=='foreign': result.update({'model':'sk-native-model','modelProvider':'sk-native-provider','serviceTier':'sk-native-tier','approvalPolicy':'sk-native-policy','approvalsReviewer':'sk-native-reviewer','sandbox':{'type':'sk-native-sandbox'},'cwd':'/sk-native-cwd','runtimeWorkspaceRoots':['/sk-native-root'],'instructionSources':['/sk-native-instruction']})
   if (p/'mode').read_text()=='missing': result={'thread':result['thread']}
   if (p/'mode').read_text().startswith('switches-'):
    # Each run has another switch: the only one that is on, or the only one left out.
    turn=len(list(p.glob('switch-*'))); (p/f'switch-{turn}').touch()
    names=['sandbox_approval','rules','mcp_elicitations','request_permissions','skill_approval']
    switches={name:index==turn for index,name in enumerate(names)}
    if (p/'mode').read_text() in ['switches-missing','switches-other']: del switches[names[turn]]
    if (p/'mode').read_text() in ['switches-more','switches-other']: switches['sk-native-switch']=True
    result['approvalPolicy']={'granular':switches}
  elif method=='turn/start': result={'turn':{'id':'native-turn','status':'inProgress','items':[]}}
  elif method=='configRequirements/read': result={'requirements':None}
  else:
   print(json.dumps({'id':req['id'],'error':{'code':-1,'message':'sk-sentinel-error'}}),flush=True)
   continue
  print(json.dumps({'id':req['id'],'result':result}),flush=True)
  if method=='turn/start': print(json.dumps({'method':'turn/completed','params':{'threadId':req['params']['threadId'],'turn':{'id':'native-turn','status':'completed','items':[]}}}),flush=True)
"##;
    fs::write(tmp.path().join("fake"), script).unwrap();
    fs::set_permissions(tmp.path().join("fake"), fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    // This module has another place in each program that holds it.
    let (_, module) = module_path!().split_once("::").unwrap();
    let child = format!("{module}::context_process_fixture");
    command
        .args(["--exact", &child, "--nocapture"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", tmp.path())
        .env("OPENAI_API_KEY", "sk-synthetic-environment-secret")
        .env("UAA_CONTEXT_TEST_ROOT", tmp.path())
        .env("UAA_CONTEXT_TEST_MODE", mode)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if mode == "refuse-binary" {
        // The reviewed home signs in from its file alone.
        command.env_remove("OPENAI_API_KEY");
    }
    if mode == "refuse-environment" {
        command.env("UNREVIEWED_NATIVE_OVERRIDE", "sk-sentinel-unknown-channel");
    }
    assert!(
        command.status().unwrap().success(),
        "foreground context fixture failed"
    );
    tmp
}
#[cfg(unix)]
#[test]
fn actual_exec_resume_and_managed_children_emit_only_finite_observations() {
    let tmp = fixture("observe");
    let raw = fs::read_to_string(tmp.path().join("observed.json")).unwrap();
    assert!(
        !raw.contains("sentinel")
            && !raw.contains("synthetic-auth")
            && !raw.contains("environment-secret")
    );
    let reports: Vec<CaseContext> = serde_json::from_str(&raw).unwrap();
    assert_eq!(reports.len(), 3);
    for (c, expected) in
        reports
            .iter()
            .zip([Route::InitialExec, Route::ResumeExec, Route::AppServer])
    {
        assert_eq!(c.route, expected);
        assert!(c.diagnostics_valid);
        assert_eq!(c.launches.len(), 2);
        assert!(!c.launches[0].spawned && c.launches[1].spawned);
        assert!(c.bindings.is_empty());
        assert_eq!(c.missing.len(), context::Fact::ALL.len());
    }
    assert!(reports[0].config.is_none() && reports[1].config.is_none());
    let managed = reports[2].config.as_ref().unwrap();
    assert!(
        !managed.model_reviewed
            && !managed.provider_openai
            && managed.approval.is_none()
            && managed.sandbox.is_none()
    );
    assert!(!managed.layers_complete && managed.requirements_empty);
    assert_eq!(
        fs::read_to_string(tmp.path().join("home/auth.json")).unwrap(),
        "sk-synthetic-auth-never-read"
    );
}
#[cfg(unix)]
#[test]
fn producer_guard_refuses_unknown_ambient_channel_before_version_probe() {
    let tmp = fixture("refuse-environment");
    assert!(!tmp.path().join("invoked").exists());
}
/// Everything around the program is as reviewed here, so only its own content can refuse it.
#[cfg(unix)]
#[test]
fn producer_guard_refuses_another_program_before_it_starts() {
    let tmp = fixture("refuse-binary");
    assert!(!tmp.path().join("invoked").exists());
}

#[cfg(unix)]
#[test]
fn actual_managed_and_fork_replies_are_partial_observations_not_complete_context() {
    let tmp = fixture("full");
    let raw = fs::read(tmp.path().join("observed.json")).unwrap();
    let reports: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    let operations: Vec<_> = (reports.as_array().unwrap().iter())
        .map(|c| c["thread_settings"]["operation"].as_str().unwrap())
        .collect();
    assert_eq!(operations, ["start", "resume", "resume", "fork", "fork"]);
    for c in reports.as_array().unwrap() {
        assert_eq!(c["thread_settings"]["model_reviewed"], true);
        assert_eq!(c["thread_settings"]["provider_openai"], true);
        assert_eq!(c["thread_settings"]["instructions_empty"], true);
        assert_eq!(c["thread_settings"]["cwd_matches"], true);
        assert_eq!(c["turn_accepted"], true);
        assert_eq!(c["missing"].as_array().unwrap().len(), 6);
        assert!(c["bindings"].as_array().unwrap().is_empty());
    }
    assert!(!String::from_utf8(raw).unwrap().contains("sk-sentinel"));
}

/// Each of the five runs has another switch on, so one read from its neighbour, or always as the
/// expected value, differs in at least one of them.
#[cfg(unix)]
#[test]
fn every_switch_of_a_granular_policy_is_read_from_the_reply_and_none_may_be_missing() {
    const SWITCHES: [&str; 5] = [
        "sandbox_approval",
        "rules",
        "mcp_elicitations",
        "request_permissions",
        "skill_approval",
    ];
    for mode in [
        "switches-all",
        "switches-missing",
        "switches-more",
        "switches-other",
    ] {
        let tmp = fixture(mode);
        let raw = fs::read_to_string(tmp.path().join("observed.json")).unwrap();
        let reports: Vec<serde_json::Value> = serde_json::from_str(&raw).unwrap();
        assert_eq!(reports.len(), SWITCHES.len());
        for (run, report) in reports.iter().enumerate() {
            let mut expected = json!({"mode": "granular"});
            for (index, switch) in SWITCHES.iter().enumerate() {
                expected[*switch] = json!(index == run);
            }
            if mode != "switches-all" {
                expected = serde_json::Value::Null;
            }
            let seen = &report["thread_settings"]["approval"];
            assert_eq!(*seen, expected, "{mode} run {run}");
        }
        assert!(!raw.contains("sk-"));
    }
}

#[cfg(unix)]
#[test]
fn unknown_or_missing_native_settings_never_become_empty_defaults_or_leak() {
    for mode in ["foreign", "missing"] {
        let tmp = fixture(mode);
        let bytes = fs::read(tmp.path().join("observed.json")).unwrap();
        let reports: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let reports = reports.as_array().unwrap();
        assert_eq!(reports.len(), 5);
        for report in reports {
            let thread = &report["thread_settings"];
            assert_eq!(thread["model_reviewed"], false);
            assert_eq!(thread["provider_openai"], false);
            assert_eq!(thread["service_tier_default"], false);
            assert!(thread["approval"].is_null() && thread["sandbox_mode"].is_null());
            assert_eq!(thread["reviewer_user"], false);
            assert_eq!(thread["cwd_matches"], false);
            assert_eq!(thread["runtime_roots_match"], false);
            assert_eq!(thread["instructions_empty"], false);
            assert_eq!(report["missing"].as_array().unwrap().len(), 6);
        }
        assert!(!String::from_utf8(bytes).unwrap().contains("sk-"));
    }
}
