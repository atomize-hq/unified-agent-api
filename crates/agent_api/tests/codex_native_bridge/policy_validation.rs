//! Every request a caller may not make, for every selector, refused before any program starts.
use super::*;
use serde_json::Value;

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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Regime {
    Unattended,
    Interactive,
    External,
}
const REGIMES: [Regime; 3] = [Regime::Unattended, Regime::Interactive, Regime::External];

fn valid(begin: Begin, regime: Regime) -> AgentWrapperRunRequest {
    let mut request = request(begin);
    request.extensions.remove(POLICY);
    request
        .extensions
        .insert(NON_INTERACTIVE.into(), json!(regime != Regime::Interactive));
    if regime == Regime::External {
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
        binary: Some(env!("CARGO_BIN_EXE_fake_codex_native_bridge").into()),
        allow_external_sandbox_exec: opt_in,
        default_working_dir: Some(dir.path().into()),
        env: [("NATIVE_SPAWN_MARKER".into(), marker.display().to_string())].into(),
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
async fn every_selector_refuses_invalid_policy_sandbox_and_fork_overrides_before_spawn() {
    for begin in Begin::ALL {
        for regime in REGIMES {
            let what = |case: &str| format!("{begin:?}/{regime:?}/{case}");
            // The control: the request each refusal below changes is accepted and starts a program.
            let (refusal, spawned) = submit(true, valid(begin, regime)).await;
            assert!(
                refusal.is_none() && spawned,
                "{}: {refusal:?}",
                what("valid")
            );

            let one_of = |key: &str, values: &str| match regime {
                Regime::External => format!("{EXTERNAL}=true must not be combined with"),
                _ => format!("{key} must be one of: {values}"),
            };
            let policies = "untrusted | on-failure | on-request | never";
            let sandboxes = "read-only | workspace-write | danger-full-access";
            let granular = match regime {
                Regime::External => format!("{EXTERNAL}=true must not be combined with"),
                _ => format!("{POLICY} invalid granular policy"),
            };
            let invalid = vec![
                (POLICY, json!(SECRET), one_of(POLICY, policies)),
                (SANDBOX, json!(SECRET), one_of(SANDBOX, sandboxes)),
                (
                    POLICY,
                    json!({"granular":{"sandbox_approval":true,SECRET:true}}),
                    granular,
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
            if begin.is_fork() {
                // Valid values are no longer refused for a fork.
                for (key, value) in [(MODEL, json!("gpt-5")), (DIRS, json!({"dirs":["."]}))] {
                    let mut request = valid(begin, regime);
                    request.extensions.insert(key.into(), value);
                    let (refusal, spawned) = submit(true, request).await;
                    assert!(refusal.is_none() && spawned, "{}: {refusal:?}", what(key));
                }
            }
            for (key, value, expected) in invalid {
                let mut request = valid(begin, regime);
                request.extensions.insert(key.into(), value.clone());
                refuses(&what(&format!("{key}={value}")), true, request, &expected).await;
            }
            let mut empty = valid(begin, regime);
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
    for begin in Begin::ALL {
        let external = |key: &str| format!("{EXTERNAL}=true must not be combined with {key}");
        for (regime, key, value, expected) in [
            (
                Regime::Unattended,
                POLICY,
                json!("on-request"),
                format!("{POLICY} must be \"never\" when {NON_INTERACTIVE} is true"),
            ),
            (
                Regime::External,
                NON_INTERACTIVE,
                json!(false),
                external(&format!("{NON_INTERACTIVE}=false")),
            ),
            (
                Regime::External,
                POLICY,
                json!("never"),
                external("backend.codex.exec.* keys"),
            ),
            (
                Regime::External,
                SANDBOX,
                json!("read-only"),
                external("backend.codex.exec.* keys"),
            ),
        ] {
            let mut request = valid(begin, regime);
            request.extensions.insert(key.into(), value);
            refuses(
                &format!("{begin:?}/{regime:?}/{key}"),
                true,
                request,
                &expected,
            )
            .await;
        }
        // The host must opt in before any caller may turn native's own sandbox off.
        let request = valid(begin, Regime::External);
        let (refusal, spawned) = submit(false, request).await;
        assert!(
            matches!(&refusal, Some(AgentWrapperError::UnsupportedCapability { capability, .. })
                if capability == EXTERNAL),
            "{begin:?}: {refusal:?}"
        );
        assert!(!spawned);
        for regime in REGIMES {
            let mut both = valid(begin, regime);
            for key in [RESUME, FORK] {
                both.extensions
                    .entry(key.into())
                    .or_insert(json!({"selector":"last"}));
            }
            let expected = format!("{RESUME} and {FORK} are mutually exclusive");
            refuses(&format!("{begin:?}/{regime:?}/both"), true, both, &expected).await;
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
        for regime in REGIMES {
            for (value, expected) in &invalid {
                let mut request = valid(Begin::Initial, regime);
                request.extensions.insert(key.into(), value.clone());
                let expected = format!("{key}{expected}");
                refuses(
                    &format!("{key}/{regime:?}/{value}"),
                    true,
                    request,
                    &expected,
                )
                .await;
            }
        }
    }
}
