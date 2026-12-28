# Unified Agent API

Agent-agnostic facade and backend registry for the `unified-agent-api` workspace.

- crates.io package: `unified-agent-api`
- Rust library crate: `agent_api`

This crate presents one Rust-facing surface across the repo's Codex and Claude
Code backends while keeping backend-specific types out of the public API.

## Feature flags

- `codex`: enable the Codex backend integration.
- `claude_code`: enable the Claude Code backend integration.

## Quickstart

```rust,no_run
use agent_api::{
    AgentWrapperBackendOptions, AgentWrapperError, AgentWrapperGateway, AgentWrapperKind,
    AgentWrapperRunRequest,
};

async fn ask() -> Result<Option<String>, AgentWrapperError> {
    let codex = AgentWrapperKind::new("codex")?;
    let mut gateway = AgentWrapperGateway::new();
    // The program, settings and sign-in of this computer's user, unless the options name others.
    gateway.register_by_name(&codex, AgentWrapperBackendOptions::default())?;
    let request = AgentWrapperRunRequest {
        prompt: "What does this project do?".into(),
        ..Default::default()
    };
    let run = gateway.run(&codex, request).await?;
    // Drop the events to get the answer alone. Without a time limit, a run ends after an hour.
    drop(run.events);
    Ok(run.completion.await?.final_text)
}
```

[`examples/any_agent.rs`](examples/any_agent.rs) shows events, tools, usage, errors, a resumed session and a
cancelled run. It works with every agent: only the name changes.

See the repository contracts under `docs/specs/unified-agent-api/` for the
canonical behavior and compatibility expectations.
