#![cfg(feature = "codex")]
//! Every request a caller may not make, for every selector, refused before any program starts.
use agent_api::{
    backends::codex::{CodexBackend, CodexBackendConfig},
    AgentWrapperBackend, AgentWrapperError, AgentWrapperRunRequest,
};
use serde_json::{json, Value};

const POLICY: &str = "backend.codex.exec.approval_policy";
const SANDBOX: &str = "backend.codex.exec.sandbox_mode";
const NON_INTERACTIVE: &str = "agent_api.exec.non_interactive";
const EXTERNAL: &str = "agent_api.exec.external_sandbox.v1";
const DIRS: &str = "agent_api.exec.add_dirs.v1";
const MODEL: &str = "agent_api.config.model.v1";
const RESUME: &str = "agent_api.session.resume.v1";
const FORK: &str = "agent_api.session.fork.v1";
/// Stands for something the caller pasted by mistake. No refusal repeats it.
const SECRET: &str = "sk-rejected-value";

/// Each way a run begins.
const BEGINS: [Option<(&str, &str)>; 5] = [
    None,
    Some((RESUME, "last")),
    Some((RESUME, "id")),
    Some((FORK, "last")),
    Some((FORK, "id")),
];
type Begin = Option<(&'static str, &'static str)>;

fn valid(begin: Begin, external: bool) -> AgentWrapperRunRequest {
    let mut request = AgentWrapperRunRequest {
        prompt: "hello".into(),
        timeout: Some(std::time::Duration::from_secs(5)),
        ..Default::default()
    };
    if let Some((key, selector)) = begin {
        let selector = match selector {
            "id" => json!({"selector": "id", "id": "0199bbbb-0000-7000-8000-000000000050"}),
            _ => json!({"selector": "last"}),
        };
        request.extensions.insert(key.into(), selector);
    }
    if external {
        request.extensions.insert(EXTERNAL.into(), json!(true));
    }
    request
}
/// The refusal, or `None` for an accepted request, and whether the program started.
async fn submit(
    opt_in: bool,
    request: AgentWrapperRunRequest,
) -> (Option<AgentWrapperError>, bool) {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("spawned");
    let backend = CodexBackend::new(CodexBackendConfig {
        binary: Some(env!("CARGO_BIN_EXE_fake_codex_stream_exec_scenarios_agent_api").into()),
        allow_external_sandbox_exec: opt_in,
        default_working_dir: Some(dir.path().into()),
        env: [(
            "FAKE_CODEX_PROGRAM_LOG".into(),
            marker.display().to_string(),
        )]
        .into(),
        ..Default::default()
    });
    let refusal = match backend.run(request).await {
        Ok(run) => {
            drop(run.events);
            let _ = run.completion.await;
            None
        }
        Err(error) => Some(error),
    };
    (refusal, marker.exists())
}
async fn refuses(what: &str, opt_in: bool, request: AgentWrapperRunRequest, expected: &str) {
    let (refusal, spawned) = submit(opt_in, request).await;
    let refusal = refusal
        .unwrap_or_else(|| panic!("accepted: {what}"))
        .to_string();
    assert!(!spawned, "a program started: {what}");
    assert!(!refusal.contains(SECRET), "{what}: {refusal}");
    assert!(refusal.contains(expected), "{what}: {refusal}");
}

#[tokio::test]
async fn every_selector_refuses_invalid_settings_before_spawn() {
    for begin in BEGINS {
        for external in [false, true] {
            let what = |case: &str| format!("{begin:?}/{external}/{case}");
            // The control: the request each refusal below changes is accepted and starts a program.
            let (refusal, spawned) = submit(true, valid(begin, external)).await;
            assert!(
                refusal.is_none() && spawned,
                "{}: {refusal:?}",
                what("valid")
            );

            let or_combined = |expected: String| match external {
                true => format!("{EXTERNAL}=true must not be combined with"),
                false => expected,
            };
            let never = || or_combined(format!("{POLICY} must be \"never\""));
            let sandboxes = "read-only | workspace-write | danger-full-access";
            let invalid = vec![
                (POLICY, json!(SECRET), never()),
                (POLICY, json!("on-request"), never()),
                (POLICY, json!({"granular": {SECRET: true}}), never()),
                (
                    SANDBOX,
                    json!(SECRET),
                    or_combined(format!("{SANDBOX} must be one of: {sandboxes}")),
                ),
                // `codex exec` has nobody to ask.
                (
                    NON_INTERACTIVE,
                    json!(false),
                    format!("{NON_INTERACTIVE} must be true"),
                ),
                (
                    NON_INTERACTIVE,
                    json!(SECRET),
                    format!("{NON_INTERACTIVE} must be a boolean"),
                ),
                (
                    EXTERNAL,
                    json!(SECRET),
                    format!("{EXTERNAL} must be a boolean"),
                ),
                (MODEL, json!("  "), format!("invalid {MODEL}")),
                (MODEL, json!("m".repeat(129)), format!("invalid {MODEL}")),
                (DIRS, json!({"dirs":[]}), format!("invalid {DIRS}")),
                (
                    DIRS,
                    json!({"dirs":vec!["."; 17]}),
                    format!("invalid {DIRS}"),
                ),
                (
                    DIRS,
                    // It names an existing folder, so only its length is wrong.
                    json!({"dirs":[".", "./".repeat(513)]}),
                    format!("invalid {DIRS}.dirs[1]"),
                ),
                (DIRS, json!([SECRET]), format!("invalid {DIRS}")),
                (DIRS, json!({"dirs":SECRET}), format!("invalid {DIRS}.dirs")),
                (
                    DIRS,
                    // It exists and is no folder.
                    json!({"dirs":[std::env::current_exe().unwrap()]}),
                    format!("invalid {DIRS}.dirs[0]"),
                ),
                (
                    DIRS,
                    json!({"dirs":[SECRET]}),
                    format!("invalid {DIRS}.dirs[0]"),
                ),
                (
                    "backend.codex.unknown",
                    json!(SECRET),
                    "backend.codex.unknown".into(),
                ),
            ];
            for (key, value) in [(MODEL, json!("gpt-5")), (DIRS, json!({"dirs":["."]}))] {
                let mut request = valid(begin, external);
                request.extensions.insert(key.into(), value);
                let (refusal, spawned) = submit(true, request).await;
                assert!(refusal.is_none() && spawned, "{}: {refusal:?}", what(key));
            }
            for (key, value, expected) in invalid {
                let mut request = valid(begin, external);
                request.extensions.insert(key.into(), value.clone());
                refuses(&what(&format!("{key}={value}")), true, request, &expected).await;
            }
            let mut empty = valid(begin, external);
            empty.prompt = " ".into();
            refuses(
                &what("empty prompt"),
                true,
                empty,
                "prompt must not be empty",
            )
            .await;
        }
    }
}

/// Each value below is valid alone. Together they ask for two different runs.
#[tokio::test]
async fn every_selector_refuses_conflicting_settings_before_spawn() {
    for begin in BEGINS {
        for (key, value) in [(POLICY, "never"), (SANDBOX, "read-only")] {
            let mut request = valid(begin, true);
            request.extensions.insert(key.into(), json!(value));
            let expected =
                format!("{EXTERNAL}=true must not be combined with backend.codex.exec.*");
            refuses(&format!("{begin:?}/{key}"), true, request, &expected).await;
        }
        // The host must opt in before any caller may turn native's own sandbox off.
        let request = valid(begin, true);
        let (refusal, spawned) = submit(false, request).await;
        assert!(
            matches!(&refusal, Some(AgentWrapperError::UnsupportedCapability { capability, .. })
                if capability == EXTERNAL),
            "{begin:?}: {refusal:?}"
        );
        assert!(!spawned);
        for external in [false, true] {
            let mut both = valid(begin, external);
            for key in [RESUME, FORK] {
                both.extensions
                    .entry(key.into())
                    .or_insert(json!({"selector":"last"}));
            }
            let expected = format!("{RESUME} and {FORK} are mutually exclusive");
            refuses(&format!("{begin:?}/{external}/both"), true, both, &expected).await;
        }
    }
}

/// A selector names exactly one way to find a session, or nothing starts.
#[tokio::test]
async fn malformed_session_selectors_are_refused_before_spawn() {
    let invalid: [(Value, &str); 9] = [
        (json!(SECRET), " must be an object"),
        (json!({}), ".selector is required"),
        (json!({"selector":1}), ".selector must be a string"),
        (
            json!({"selector":SECRET}),
            ".selector must be one of: last | id",
        ),
        (json!({"selector":"last","id":SECRET}), ".id must be absent"),
        (json!({"selector":"id"}), ".id is required"),
        (json!({"selector":"id","id":1}), ".id must be a string"),
        (json!({"selector":"id","id":" "}), ".id must be non-empty"),
        (
            json!({"selector":"last","extra":SECRET}),
            " has unknown key: extra",
        ),
    ];
    for key in [RESUME, FORK] {
        for external in [false, true] {
            for (value, expected) in &invalid {
                let mut request = valid(None, external);
                request.extensions.insert(key.into(), value.clone());
                let expected = format!("{key}{expected}");
                refuses(
                    &format!("{key}/{external}/{value}"),
                    true,
                    request,
                    &expected,
                )
                .await;
            }
        }
    }
}
