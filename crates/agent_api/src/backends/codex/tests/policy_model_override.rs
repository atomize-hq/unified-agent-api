use super::support::*;
use serde_json::json;

const MODEL_ID_KEY: &str = crate::EXT_AGENT_API_CONFIG_MODEL_V1;

#[test]
fn codex_policy_fork_accepts_a_model() {
    let adapter = test_adapter();

    let request = AgentWrapperRunRequest {
        prompt: "hello".to_string(),
        extensions: [
            (
                EXT_SESSION_FORK_V1.to_string(),
                json!({
                    "selector": "last",
                }),
            ),
            (MODEL_ID_KEY.to_string(), json!("gpt-5-codex")),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    };

    let policy = adapter
        .validate_and_extract_policy(&request)
        .expect("a fork may name a model");
    assert!(policy.fork.is_some());
}

#[test]
fn codex_policy_fork_invalid_model_override_is_invalid_request() {
    let adapter = test_adapter();

    let request = AgentWrapperRunRequest {
        prompt: "hello".to_string(),
        extensions: [
            (
                EXT_SESSION_FORK_V1.to_string(),
                json!({
                    "selector": "last",
                }),
            ),
            (MODEL_ID_KEY.to_string(), json!("   ")),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    };

    // No backend sees a model name before this has checked it.
    let defaults = crate::backend_harness::BackendDefaults::default();
    let err = crate::backend_harness::normalize_request(&adapter, &defaults, request)
        .err()
        .expect("the request should be refused");
    match err {
        AgentWrapperError::InvalidRequest { message } => {
            assert_eq!(message, "invalid agent_api.config.model.v1");
        }
        other => panic!("expected InvalidRequest, got: {other:?}"),
    }
}
