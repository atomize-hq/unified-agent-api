use agent_api::AgentWrapperBackend;
use serde_json::json;

use super::support::{
    assert_completion_success, base_env, build_backend, drain_to_none, handle_facet_index,
    run_request, STREAM_TIMEOUT,
};

#[tokio::test]
async fn resume_last_resumes_the_listed_session_by_id_with_stdin_prompt() {
    let prompt = "hello world";
    let mut env = base_env();
    env.insert(
        "FAKE_CODEX_SCENARIO".to_string(),
        "resume_last_assert".to_string(),
    );
    env.insert("FAKE_CODEX_EXPECT_PROMPT".to_string(), prompt.to_string());

    let backend = build_backend(env, None, false);
    let handle = backend
        .run(run_request(
            prompt,
            [(
                "agent_api.session.resume.v1".to_string(),
                json!({"selector": "last"}),
            )],
        ))
        .await
        .unwrap();

    let mut events = handle.events;
    let seen = drain_to_none(events.as_mut(), STREAM_TIMEOUT).await;
    // Both places a caller reads the identity from name the session the lookup selected.
    let event = &seen[handle_facet_index(&seen).expect("a session handle event")];
    assert_eq!(
        event.data.as_ref().unwrap()["session"]["id"],
        "0199bbbb-0000-7000-8000-000000001a57"
    );
    let completion = assert_completion_success(handle.completion).await;
    assert_eq!(
        completion.data.unwrap()["session"]["id"],
        "0199bbbb-0000-7000-8000-000000001a57"
    );
}

#[tokio::test]
async fn resume_id_maps_to_exec_json_resume_id_dash_and_stdin_prompt() {
    let prompt = "hello world";
    let resume_id = "0199bbbb-0000-7000-8000-000000000123";

    let mut env = base_env();
    env.insert(
        "FAKE_CODEX_SCENARIO".to_string(),
        "resume_id_assert".to_string(),
    );
    env.insert("FAKE_CODEX_EXPECT_PROMPT".to_string(), prompt.to_string());
    env.insert(
        "FAKE_CODEX_EXPECT_RESUME_ID".to_string(),
        resume_id.to_string(),
    );

    let backend = build_backend(env, None, false);
    let handle = backend
        .run(run_request(
            prompt,
            [(
                "agent_api.session.resume.v1".to_string(),
                json!({"selector": "id", "id": resume_id}),
            )],
        ))
        .await
        .unwrap();

    let mut events = handle.events;
    let seen = drain_to_none(events.as_mut(), STREAM_TIMEOUT).await;
    let event = &seen[handle_facet_index(&seen).expect("a session handle event")];
    assert_eq!(event.data.as_ref().unwrap()["session"]["id"], resume_id);
    let completion = assert_completion_success(handle.completion).await;
    assert_eq!(completion.data.unwrap()["session"]["id"], resume_id);
}
