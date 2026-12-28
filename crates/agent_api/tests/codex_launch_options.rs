#![cfg(feature = "codex")]
//! What a caller may set for one run, as the started program receives it: for every way a run begins, and
//! for the program that only looks up the last session.
use agent_api::{
    backends::codex::{projects_setting, CodexBackend, CodexBackendConfig},
    AgentWrapperBackend, AgentWrapperRunRequest,
};
use serde_json::{json, Value};
use std::path::Path;

const CUSTOM: &str = "backend.codex.config.v1";
const EFFORT: &str = "agent_api.config.effort.v1";
const PROJECT: &str = "agent_api.exec.project_settings.v1";
const SAFETY: &str = "agent_api.exec.safety_level.v1";
const RESUME: &str = "agent_api.session.resume.v1";
const FORK: &str = "agent_api.session.fork.v1";

/// The session a run begins with.
type Way = Option<(&'static str, Value)>;
fn ways() -> [Way; 5] {
    let last = || json!({"selector": "last"});
    let id = || json!({"selector": "id", "id": "0199bbbb-0000-7000-8000-000000000050"});
    [
        None,
        Some((RESUME, last())),
        Some((RESUME, id())),
        Some((FORK, last())),
        Some((FORK, id())),
    ]
}

struct Ran {
    /// The arguments of each started program.
    programs: Vec<Vec<String>>,
    refusal: Option<String>,
}
impl Ran {
    fn settings(program: &[String]) -> Vec<&str> {
        let pairs = program.windows(2).filter(|pair| pair[0] == "--config");
        pairs.map(|pair| pair[1].as_str()).collect()
    }
}

async fn run(dir: &Path, session: &Way, options: &[(&str, Value)]) -> Ran {
    let log = dir.join("log");
    let _ = std::fs::remove_file(&log);
    let mut extensions: std::collections::BTreeMap<String, Value> = options
        .iter()
        .map(|(key, value)| (key.to_string(), value.clone()))
        .collect();
    if let Some((key, selector)) = session {
        extensions.insert(key.to_string(), selector.clone());
    }
    let env = [
        ("FAKE_CODEX_SCENARIO".into(), "ok".into()),
        ("FAKE_CODEX_PROGRAM_LOG".into(), log.display().to_string()),
    ];
    let backend = CodexBackend::new(CodexBackendConfig {
        binary: Some(env!("CARGO_BIN_EXE_fake_codex_stream_exec_scenarios_agent_api").into()),
        env: env.into(),
        ..Default::default()
    });
    let started = backend
        .run(AgentWrapperRunRequest {
            prompt: "hello".into(),
            working_dir: Some(dir.into()),
            timeout: Some(std::time::Duration::from_secs(10)),
            extensions,
            ..Default::default()
        })
        .await;
    let refusal = match started {
        Ok(run) => {
            drop(run.events);
            let _ = run.completion.await;
            None
        }
        Err(error) => Some(error.to_string()),
    };
    let logged = std::fs::read_to_string(&log).unwrap_or_default();
    let programs = logged
        .lines()
        .map(|line| {
            let line: Value = serde_json::from_str(line).unwrap();
            serde_json::from_value(line["args"].clone()).unwrap()
        })
        .collect();
    Ran { programs, refusal }
}

/// Programs that only say what the installed Codex can do get no settings.
fn is_question(program: &[String]) -> bool {
    matches!(
        program[0].as_str(),
        "--version" | "--help" | "features" | "sandbox"
    )
}

#[tokio::test]
async fn every_program_of_a_run_gets_the_same_settings() {
    let dir = tempfile::tempdir().unwrap();
    let custom = json!({"model_verbosity": "high", "mcp_servers": {"own": {"command": "tool"}}});
    for way in ways() {
        let options = [(CUSTOM, custom.clone()), (EFFORT, json!("high"))];
        let ran = run(dir.path(), &way, &options).await;
        assert_eq!(ran.refusal, None, "{way:?}");
        let programs: Vec<_> = ran.programs.iter().filter(|p| !is_question(p)).collect();
        assert!(!programs.is_empty(), "{way:?}");
        for program in programs {
            let settings = Ran::settings(program);
            let has = |setting: &str| settings.contains(&setting);
            assert!(has(r#"model_verbosity="high""#), "{way:?}: {program:?}");
            let mcp = settings.iter().find(|s| s.starts_with("mcp_servers="));
            assert!(mcp.is_some_and(|s| s.contains(r#""tool""#)), "{program:?}");
            // Off unless asked for.
            let projects = settings.iter().find(|s| s.starts_with("projects="));
            let projects = projects.unwrap_or_else(|| panic!("{way:?}: {program:?}"));
            assert!(projects.contains("untrusted"), "{way:?}: {projects}");
            let folder = dir.path().display().to_string();
            assert!(projects.contains(&folder), "{way:?}: {projects}");
            if program.iter().any(|arg| arg == "exec") {
                assert!(has(r#"model_reasoning_effort="high""#), "{program:?}");
            }
        }
    }
}

#[tokio::test]
async fn the_project_is_trusted_only_when_the_caller_says_so() {
    let dir = tempfile::tempdir().unwrap();
    for way in ways() {
        for (options, trusted) in [
            (vec![], false),
            (vec![(PROJECT, json!(false))], false),
            (vec![(PROJECT, json!(true))], true),
        ] {
            let ran = run(dir.path(), &way, &options).await;
            assert!(!ran.programs.is_empty(), "{way:?}: {:?}", ran.refusal);
            for program in ran.programs.iter().filter(|p| !is_question(p)) {
                let settings = Ran::settings(program);
                let projects = settings.iter().find(|s| s.starts_with("projects="));
                let projects = projects.unwrap_or_else(|| panic!("{way:?}: {program:?}"));
                assert_eq!(projects.contains(r#""trusted""#), trusted, "{projects}");
                assert_eq!(projects.contains(r#""untrusted""#), !trusted, "{projects}");
                // A launcher can know it before the run.
                assert_eq!(**projects, projects_setting(dir.path(), trusted));
            }
        }
    }
}

/// Nothing starts, not even the program that says what Codex can do, and no refusal repeats a value.
#[tokio::test]
async fn refused_options_start_nothing() {
    const SECRET: &str = "sk-rejected-value";
    let dir = tempfile::tempdir().unwrap();
    let hook = json!([{"hooks": [{"type": "command", "command": SECRET}]}]);
    let trusted = |event: &str| {
        let key = format!("/home/{SECRET}/config.toml:{event}:0:0");
        json!({"hooks": {"state": {key: {"trusted_hash": SECRET}}}})
    };
    let refused = [
        (
            CUSTOM,
            json!({"hooks": {"PermissionRequest": hook.clone()}}),
        ),
        (CUSTOM, json!({"hooks.PermissionRequest": hook.clone()})),
        (
            CUSTOM,
            json!({"\"hooks\"": {"PermissionRequest": hook.clone()}}),
        ),
        (CUSTOM, json!({"hooks": {"\"PermissionRequest\"": hook}})),
        (CUSTOM, trusted("permission_request")),
        (CUSTOM, trusted("unheard_of")),
        (CUSTOM, json!({"features": {"hooks": true}})),
        (CUSTOM, json!({"approval_policy": "never"})),
        (CUSTOM, json!({"sandbox_mode": "danger-full-access"})),
        (
            CUSTOM,
            json!({"projects": {SECRET: {"trust_level": "trusted"}}}),
        ),
        (CUSTOM, json!(SECRET)),
        (EFFORT, json!(format!("{SECRET} and more"))),
        (SAFETY, json!(SECRET)),
        (SAFETY, json!("full_access")),
        (PROJECT, json!(SECRET)),
    ];
    for way in ways() {
        for (key, value) in &refused {
            let ran = run(dir.path(), &way, &[(*key, value.clone())]).await;
            let refusal = ran.refusal.unwrap_or_else(|| panic!("{way:?}: {value}"));
            assert!(!refusal.contains(SECRET), "{refusal}");
            assert!(refusal.contains(key), "{refusal}");
            assert!(
                ran.programs.is_empty(),
                "{way:?}: {value} started a program"
            );
        }
    }
}
