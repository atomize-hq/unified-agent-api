#![cfg(all(unix, feature = "codex", feature = "claude_code"))]
//! An agent created by its name takes every shared option, without a word of its own types.
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    time::{Duration, Instant},
};

use agent_api::{
    AgentWrapperBackendOptions, AgentWrapperCapabilities, AgentWrapperError,
    AgentWrapperErrorReason, AgentWrapperGateway, AgentWrapperKind, AgentWrapperRunRequest,
};

use serde_json::json;

#[path = "support/fake_sandbox.rs"]
mod fake_sandbox;

/// The name of each agent, and the variable that tells its program where its home is.
const AGENTS: [(&str, &str); 2] = [
    ("codex", "CODEX_HOME"),
    ("claude_code", "CLAUDE_CONFIG_DIR"),
];

fn kind(name: &str) -> AgentWrapperKind {
    AgentWrapperKind::new(name).unwrap()
}

fn capabilities(name: &str, options: AgentWrapperBackendOptions) -> AgentWrapperCapabilities {
    let mut gateway = AgentWrapperGateway::new();
    gateway.register_by_name(&kind(name), options).unwrap();
    gateway.backend(&kind(name)).unwrap().capabilities()
}

/// Writes down where it runs and what it was given, then waits.
fn program(folder: &Path, home: &str) -> std::path::PathBuf {
    let program = folder.join("agent");
    let seen = folder.join("seen");
    let script = format!(
        "#!/bin/sh\n[ \"$1\" = sandbox ] && exit 0\nprintf '%s\\n' \"$PWD\" \"${home}\" \"$MARK\" >'{0}.new'\nmv '{0}.new' '{0}'\nexec sleep 60\n",
        seen.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn program_home_folder_environment_and_time_limit_reach_the_run() {
    for (name, home_variable) in AGENTS {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let (home, work) = (root.join("home"), root.join("work"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let options = AgentWrapperBackendOptions {
            binary: Some(program(&root, home_variable)),
            home: Some(home.clone()),
            default_working_dir: Some(work.clone()),
            default_timeout: Some(Duration::from_secs(2)),
            env: [
                ("MARK".to_string(), "marked".to_string()),
                ("PATH".to_string(), fake_sandbox::path()),
            ]
            .into(),
            ..Default::default()
        };
        let mut gateway = AgentWrapperGateway::new();
        gateway.register_by_name(&kind(name), options).unwrap();
        let request = AgentWrapperRunRequest {
            prompt: "hi".into(),
            ..Default::default()
        };
        let started = Instant::now();
        let run = gateway.run(&kind(name), request).await.unwrap();
        drop(run.events);
        let ended = tokio::time::timeout(Duration::from_secs(20), run.completion).await;
        let error = ended.expect("the time limit applies").unwrap_err();
        let timeout = AgentWrapperErrorReason::TimedOut;
        assert!(
            matches!(error, AgentWrapperError::Backend { reason, .. } if reason == timeout),
            "{name}: {error}"
        );
        assert!(started.elapsed() >= Duration::from_secs(2), "{name}");
        let seen = std::fs::read_to_string(root.join("seen")).unwrap();
        let wanted = format!("{}\n{}\nmarked\n", work.display(), home.display());
        assert_eq!(seen, wanted, "{name}");
    }
}

#[test]
fn what_is_dangerous_or_writes_is_off_until_asked_for() {
    const SANDBOX: &str = "agent_api.exec.external_sandbox.v1";
    const ADD: &str = "agent_api.tools.mcp.add.v1";
    for (name, _) in AGENTS {
        let plain = capabilities(name, AgentWrapperBackendOptions::default());
        assert!(!plain.contains(SANDBOX) && !plain.contains(ADD), "{name}");
        let options = AgentWrapperBackendOptions {
            allow_external_sandbox_exec: true,
            ..Default::default()
        };
        let open = capabilities(name, options);
        assert!(open.contains(SANDBOX) && !open.contains(ADD), "{name}");
        let options = AgentWrapperBackendOptions {
            allow_mcp_write: true,
            ..Default::default()
        };
        let writer = capabilities(name, options);
        assert!(!writer.contains(SANDBOX), "{name}");
        // The systems that the recorded help of each program covers.
        let known = cfg!(any(
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64")
        ));
        assert_eq!(writer.contains(ADD), known, "{name}");
    }
}

/// A setting of its own, because such a hook permits less than full access does. It opens nothing else.
#[tokio::test]
async fn the_host_permits_approval_hooks_alone_or_with_full_access() {
    const EXTERNAL: &str = "agent_api.exec.external_sandbox.v1";
    const HOOKS: &str = "agent_api.exec.approval_hooks.v1";
    const LEVEL: &str = "agent_api.exec.safety_level.v1";
    const UNAVAILABLE: &str = "agent_api.exec.sandbox_unavailable.v1";
    let place = tempfile::tempdir().unwrap();
    // Nothing of a refused request starts, and an accepted one gets no further than this.
    let nothing = place.path().join("no-program");
    for (name, _) in AGENTS {
        for (hooks, full_access) in [(false, false), (true, false), (false, true), (true, true)] {
            let options = AgentWrapperBackendOptions {
                binary: Some(nothing.clone()),
                home: Some(place.path().into()),
                default_working_dir: Some(place.path().into()),
                allow_approval_hooks: hooks,
                allow_external_sandbox_exec: full_access,
                ..Default::default()
            };
            let case = format!("{name}, hooks: {hooks}, full access: {full_access}");
            let ids = capabilities(name, options.clone());
            assert_eq!(ids.contains(HOOKS), hooks || full_access, "{case}");
            assert_eq!(ids.contains(EXTERNAL), full_access, "{case}");
            let mut gateway = AgentWrapperGateway::new();
            gateway.register_by_name(&kind(name), options).unwrap();
            for (key, value, permitted) in [
                (HOOKS, json!(true), hooks || full_access),
                // It asks for nothing.
                (HOOKS, json!(false), true),
                (LEVEL, json!("full_access"), full_access),
                (UNAVAILABLE, json!("run_without_sandbox"), full_access),
                (EXTERNAL, json!(true), full_access),
            ] {
                let request = AgentWrapperRunRequest {
                    prompt: "hi".into(),
                    extensions: [(key.to_string(), value.clone())].into(),
                    ..Default::default()
                };
                let case = format!("{case}: {key}={value}");
                let refused = match gateway.run(&kind(name), request).await {
                    Err(AgentWrapperError::InvalidRequest { message }) => Some(message),
                    Err(AgentWrapperError::UnsupportedCapability { capability, .. }) => {
                        assert_eq!(capability, EXTERNAL, "{case}");
                        Some(capability)
                    }
                    _ => None,
                };
                assert_eq!(refused.is_none(), permitted, "{case}: {refused:?}");
                if let Some(message) = refused.filter(|_| key == HOOKS) {
                    for setting in ["allow_approval_hooks", "allow_external_sandbox_exec"] {
                        assert!(message.contains(setting), "{message}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_name_nobody_has_and_a_name_that_is_taken_are_errors() {
    let mut gateway = AgentWrapperGateway::new();
    let error = gateway.register_by_name(&kind("nobody"), Default::default());
    assert!(
        matches!(&error, Err(AgentWrapperError::UnknownBackend { agent_kind }) if agent_kind == "nobody"),
        "{error:?}"
    );
    assert!(gateway.backend(&kind("nobody")).is_none());
    for (name, _) in AGENTS {
        let mut add = || gateway.register_by_name(&kind(name), Default::default());
        add().unwrap();
        let again = add();
        let taken = matches!(again, Err(AgentWrapperError::InvalidRequest { .. }));
        assert!(taken, "{name}: {again:?}");
    }
}
