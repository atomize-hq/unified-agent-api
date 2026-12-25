use super::*;

/// Every tool event names the call, the turn and the session it belongs to.
fn tool_events(seen: &[AgentWrapperEvent]) -> Vec<&AgentWrapperEvent> {
    let tools: Vec<_> = seen
        .iter()
        .filter(|ev| {
            matches!(
                ev.kind,
                AgentWrapperEventKind::ToolCall | AgentWrapperEventKind::ToolResult
            )
        })
        .collect();
    for ev in &tools {
        assert_eq!(tool_schema(ev), Some("agent_api.tools.structured.v1"));
        for (field, expected) in [
            ("backend_item_id", "item-tool-1"),
            ("thread_id", "0199bbbb-0000-7000-8000-000000000001"),
            ("turn_id", "turn-1"),
            ("kind", "command_execution"),
        ] {
            assert_eq!(
                tool_field(ev, field).and_then(Value::as_str),
                Some(expected),
                "{field}: {ev:?}"
            );
        }
    }
    tools
}

#[tokio::test]
async fn tool_lifecycle_ok() {
    for session in SESSIONS {
        let (seen, completion) = run(config("tool_lifecycle_ok", session), request(session)).await;
        let phases: Vec<_> = tool_events(&seen)
            .iter()
            .map(|ev| {
                (
                    ev.kind.clone(),
                    tool_field(ev, "phase").and_then(Value::as_str).unwrap(),
                )
            })
            .collect();
        assert_eq!(
            phases,
            [
                (AgentWrapperEventKind::ToolCall, "start"),
                (AgentWrapperEventKind::ToolCall, "delta"),
                (AgentWrapperEventKind::ToolResult, "complete"),
            ]
        );
        for sentinel in ["STDOUT-SENTINEL-DO-NOT-LEAK", "STDERR-SENTINEL-DO-NOT-LEAK"] {
            assert!(
                !any_event_contains(&seen, sentinel),
                "expected tool output sentinel to not appear in text/message/data"
            );
        }
        assert!(completion.status.success());
    }
}

#[tokio::test]
async fn tool_lifecycle_fail_unknown_type() {
    for session in SESSIONS {
        let (seen, completion) = run(
            config("tool_lifecycle_fail_unknown_type", session),
            request(session),
        )
        .await;
        assert!(
            find_first_kind(&seen, AgentWrapperEventKind::Error).is_some(),
            "expected an Error event when item.failed has no deterministically-attributable item_type"
        );
        assert!(
            tool_events(&seen).is_empty(),
            "a failure of an unknown kind must not be presented as a tool event"
        );
        assert!(completion.status.success());
    }
}

#[tokio::test]
async fn tool_lifecycle_fail_known_type() {
    for session in SESSIONS {
        let (seen, completion) = run(
            config("tool_lifecycle_fail_known_type", session),
            request(session),
        )
        .await;
        let tools = tool_events(&seen);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].kind, AgentWrapperEventKind::ToolResult);
        for (field, expected) in [("phase", "fail"), ("status", "failed")] {
            assert_eq!(
                tool_field(tools[0], field).and_then(Value::as_str),
                Some(expected)
            );
        }
        assert!(completion.status.success());
    }
}
