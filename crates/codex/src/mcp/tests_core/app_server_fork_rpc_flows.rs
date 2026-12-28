use super::super::test_support::{prelude::*, *};
use super::super::*;

async fn read_rpc_log(path: &PathBuf) -> Vec<Value> {
    let Ok(contents) = fs::read_to_string(path) else {
        return Vec::new();
    };

    contents
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

fn requests_by_method<'a>(messages: &'a [Value], method: &str) -> Vec<&'a Value> {
    messages
        .iter()
        .filter(|message| message.get("method").and_then(Value::as_str) == Some(method))
        .collect()
}

async fn wait_for_method_count(path: &PathBuf, method: &str, expected: usize) -> Vec<Value> {
    for _ in 0..100 {
        let messages = read_rpc_log(path).await;
        if requests_by_method(&messages, method).len() >= expected {
            return messages;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    read_rpc_log(path).await
}

#[tokio::test]
async fn fork_v1_initialize_sets_experimental_api_capability() {
    let (_dir, server, rpc_log) = start_fake_app_server_fork_v1().await;

    let messages = wait_for_method_count(&rpc_log, "initialize", 1).await;
    let init = requests_by_method(&messages, "initialize")
        .first()
        .copied()
        .expect("initialize request should be logged");

    assert_eq!(
        init.get("params")
            .and_then(|params| params.get("capabilities"))
            .and_then(|caps| caps.get("experimentalApi"))
            .and_then(Value::as_bool),
        Some(true)
    );

    let _ = server.shutdown().await;
}

#[tokio::test]
async fn thread_list_sends_its_filters_and_reads_every_page() {
    let (_dir, server, rpc_log) = start_fake_app_server_fork_v1().await;
    let params = |cursor: Option<String>| ThreadListParams {
        cwd: Some(PathBuf::from("/tmp/codex-wrapper-test-cwd")),
        cursor,
        limit: Some(100),
        sort_key: Some(ThreadListSortKey::UpdatedAt),
        archived: Some(false),
        model_providers: Some(Vec::new()),
        source_kinds: Some(vec!["exec".into(), "appServer".into()]),
    };

    let first = server.thread_list(params(None)).await.expect("first page");
    let ids: Vec<_> = first.data.iter().map(|thread| &thread.id).collect();
    assert_eq!(ids, ["t-a", "t-b"]);
    assert_eq!(
        (first.data[0].updated_at, first.data[0].created_at),
        (200, 100)
    );
    assert_eq!(first.next_cursor.as_deref(), Some("cursor-1"));
    let last = server
        .thread_list(params(first.next_cursor))
        .await
        .expect("last page");
    let ids: Vec<_> = last.data.iter().map(|thread| &thread.id).collect();
    assert_eq!(ids, ["t-c", "t-x"]);
    assert_eq!(last.next_cursor, None);

    let messages = wait_for_method_count(&rpc_log, METHOD_THREAD_LIST, 2).await;
    let calls = requests_by_method(&messages, METHOD_THREAD_LIST);
    assert_eq!(calls.len(), 2);
    for (call, cursor) in calls.iter().zip([Value::Null, "cursor-1".into()]) {
        assert_eq!(
            call["params"],
            serde_json::json!({
                "cwd": "/tmp/codex-wrapper-test-cwd",
                "cursor": cursor,
                "limit": 100,
                "sortKey": "updated_at",
                "archived": false,
                "modelProviders": [],
                "sourceKinds": ["exec", "appServer"]
            })
        );
    }

    let _ = server.shutdown().await;
}

#[tokio::test]
async fn cancel_sends_cancel_request_and_maps_cancelled_error() {
    let (_dir, server, rpc_log) = start_fake_app_server_fork_v1().await;

    let handle = server
        .turn_start(TurnStartParams {
            thread_id: "t-c".to_string(),
            input: vec![TurnInput {
                kind: "text".to_string(),
                text: Some("cancel me".to_string()),
            }],
            model: None,
            config: BTreeMap::new(),
        })
        .await
        .expect("turn/start");

    server.cancel(handle.request_id).expect("send cancel");

    let response = time::timeout(Duration::from_secs(2), handle.response)
        .await
        .expect("turn/start response timeout")
        .expect("turn/start response recv");
    assert!(matches!(response, Err(McpError::Cancelled)));

    let messages = wait_for_method_count(&rpc_log, METHOD_CANCEL, 1).await;
    let cancel_calls = requests_by_method(&messages, METHOD_CANCEL);
    assert!(
        cancel_calls.iter().any(|call| {
            call.get("params")
                .and_then(|params| params.get("id"))
                .and_then(Value::as_u64)
                == Some(handle.request_id)
        }),
        "$/cancelRequest must include params.id == request_id"
    );

    let _ = server.shutdown().await;
}
