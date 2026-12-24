//! A run that names no approval policy. `native_initial_resume_fork_policy_matrix_and_model_precedence`
//! has the ordinary case; these are the ones in which nothing is sent, not even for a new session.
use super::*;
use serde_json::Value;

const POLICY: &str = "backend.codex.exec.approval_policy";
const PROJECT: &str = "agent_api.exec.project_settings.v1";

/// The stand-in compares the policy of the session and of the turn with `expected`.
async fn sends(begin: Begin, expected: Value, on: bool, env: &[(&str, String)]) {
    let dir = tempfile::tempdir().unwrap();
    let mut config = config(begin, "");
    config.default_working_dir = Some(dir.path().into());
    let folder = dir.path().display().to_string();
    for (name, value) in env {
        config
            .env
            .insert(name.to_string(), value.replace("FOLDER", &folder));
    }
    config
        .env
        .insert("NATIVE_POLICY".into(), expected.to_string());
    let mut request = request(begin);
    request.extensions.remove(POLICY);
    request.extensions.insert(PROJECT.into(), json!(on));
    let run = CodexBackend::new(config).run(request).await.unwrap();
    drop(run.events);
    let completion = run.completion.await;
    assert!(completion.is_ok(), "{begin:?} {on} {env:?}: {completion:?}");
}

fn layers(kind: &str, level: &str) -> (&'static str, String) {
    let projects = json!({"FOLDER": {"trust_level": level}});
    let layers = json!([{"name": {"type": kind}, "config": {"projects": projects}}]);
    ("NATIVE_LAYERS", layers.to_string())
}

#[tokio::test]
async fn only_what_the_project_switch_changes_is_undone() {
    let nothing = || Value::Null;
    let policy = |policy: &str| ("NATIVE_CONFIGURED_POLICY", policy.to_string());
    let allowed = |policies: Value| ("NATIVE_ALLOWED_POLICIES", policies.to_string());
    for begin in Begin::ALL {
        // The caller trusts the project, so this backend hides nothing.
        sends(begin, nothing(), true, &[]).await;
        // A resumed or forked session has its own policy.
        let usual = match begin {
            Begin::Initial => json!("on-request"),
            _ => nothing(),
        };
        sends(begin, usual.clone(), false, &[]).await;
        if begin != Begin::Initial {
            continue;
        }
        for env in [
            policy("never"),
            policy("untrusted"),
            layers("user", "untrusted"),
            layers("system", "untrusted"),
            allowed(json!(["untrusted", "never"])),
        ] {
            sends(begin, nothing(), false, &[env]).await;
        }
        for env in [
            layers("user", "trusted"),
            layers("sessionFlags", "untrusted"),
            allowed(json!(["on-request"])),
        ] {
            sends(begin, usual.clone(), false, &[env]).await;
        }
    }
}
