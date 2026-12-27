//! One program for every agent. Only the name changes:
//!
//! ```bash
//! cargo run -p unified-agent-api --all-features --example any_agent -- codex
//! cargo run -p unified-agent-api --all-features --example any_agent -- claude_code
//! ```
//!
//! It uses the agent's program, settings and sign-in of this computer's user, asks a real model four short
//! questions, and lets the agent run one harmless command in the current folder. A second argument names
//! another program than the one in `PATH`.
//!
//! `agent check` runs it with each real program and a fake model.
use std::{error::Error, time::Duration};

use agent_api::{
    AgentWrapperBackendOptions, AgentWrapperCompletion, AgentWrapperError, AgentWrapperErrorReason,
    AgentWrapperEvent, AgentWrapperEventKind, AgentWrapperGateway, AgentWrapperKind,
    AgentWrapperRunRequest,
};
use futures_util::StreamExt;
use serde_json::{json, Value};

type Outcome = Result<AgentWrapperCompletion, AgentWrapperError>;

struct Agent {
    name: AgentWrapperKind,
    gateway: AgentWrapperGateway,
}

/// What a run gave besides its outcome.
#[derive(Default)]
struct Shown {
    session: Option<String>,
    tools: usize,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args().skip(1);
    let name = arguments.next().ok_or("name an agent, such as codex")?;
    let options = AgentWrapperBackendOptions {
        binary: arguments.next().map(Into::into),
        default_timeout: Some(Duration::from_secs(300)),
        ..Default::default()
    };
    let name = AgentWrapperKind::new(name)?;
    let mut gateway = AgentWrapperGateway::new();
    gateway.register_by_name(&name, options)?;
    let agent = Agent { name, gateway };

    println!("== A question that needs a tool");
    let options = [
        ("agent_api.exec.safety_level.v1", json!("read_only")),
        ("agent_api.tools.contents.v1", json!(true)),
    ];
    let question = "Run the command `echo kiwi` and tell me what it printed.";
    let (shown, outcome) = agent.ask(question, options, false).await?;
    let done = outcome?;
    print_usage(&done);
    if shown.tools == 0 {
        return Err("the agent did not show its tool".into());
    }

    println!("== The same session goes on");
    let session = shown.session.ok_or("the agent did not name its session")?;
    let resume = json!({"selector": "id", "id": session});
    let options = [("agent_api.session.resume.v1", resume)];
    let question = "Which fruit was that? Answer with one word.";
    let (_, outcome) = agent.ask(question, options, false).await?;
    print_usage(&outcome?);

    println!("== A model that nobody has");
    let options = [("agent_api.config.model.v1", json!("no-such-model"))];
    let (_, outcome) = agent.ask("Say hello.", options, false).await?;
    expect(outcome, AgentWrapperErrorReason::RejectedModel)?;

    println!("== A run that is cancelled");
    let question = "Count slowly from one to one thousand.";
    let (_, outcome) = agent.ask(question, [], true).await?;
    expect(outcome, AgentWrapperErrorReason::Cancelled)?;
    Ok(())
}

impl Agent {
    /// One run. It shows the events as they come and gives back how the run ended. `cancel` ends it as soon as
    /// the agent has a session.
    async fn ask<const N: usize>(
        &self,
        prompt: &str,
        options: [(&str, Value); N],
        cancel: bool,
    ) -> Result<(Shown, Outcome), AgentWrapperError> {
        println!("> {prompt}");
        let options = options.map(|(name, value)| (name.to_string(), value));
        let request = AgentWrapperRunRequest {
            prompt: prompt.into(),
            extensions: options.into(),
            ..Default::default()
        };
        let mut run = self.gateway.run_control(&self.name, request).await?;
        let mut shown = Shown::default();
        // Read the events to their end first. The outcome comes after the last of them.
        while let Some(event) = run.handle.events.next().await {
            show(&event, &mut shown);
            if cancel && shown.session.is_some() {
                run.cancel.cancel();
            }
        }
        println!();
        Ok((shown, run.handle.completion.await))
    }
}

fn show(event: &AgentWrapperEvent, shown: &mut Shown) {
    let data = event.data.as_ref().unwrap_or(&Value::Null);
    if let Some(id) = data["session"]["id"].as_str() {
        shown.session = Some(id.to_string());
    }
    match event.kind {
        // An answer can come in pieces.
        AgentWrapperEventKind::TextOutput => print!("{}", event.text.as_deref().unwrap_or("")),
        AgentWrapperEventKind::ToolCall | AgentWrapperEventKind::ToolResult => {
            let tool = &data["tool"];
            let contents = tool.get("output").or(tool.get("input"));
            let contents = contents.and_then(|it| it["text"].as_str());
            let contents = contents.map_or(String::new(), |text| format!(": {}", text.trim()));
            println!(
                "[{} {}{contents}]",
                word(&tool["kind"]),
                word(&tool["status"])
            );
            shown.tools += 1;
        }
        AgentWrapperEventKind::Error => {
            println!("[error: {}]", event.message.as_deref().unwrap_or(""));
        }
        // Thinking, statuses and what this program does not know.
        _ => {}
    }
}

fn word(value: &Value) -> &str {
    value.as_str().unwrap_or("unknown")
}

fn print_usage(done: &AgentWrapperCompletion) {
    match &done.usage {
        Some(usage) => println!(
            "[{} tokens in, {} out, for the whole {:?}]",
            usage.input_tokens, usage.output_tokens, usage.covers
        ),
        None => println!("[the agent did not count its tokens]"),
    }
}

/// The reason is what a program can act on. It has the same meaning for every agent.
fn expect(outcome: Outcome, wanted: AgentWrapperErrorReason) -> Result<(), Box<dyn Error>> {
    match outcome {
        Err(AgentWrapperError::Backend { reason, .. }) if reason == wanted => {
            println!("[ended as {reason:?}]");
            Ok(())
        }
        Err(error) => Err(error.into()),
        Ok(_) => Err(format!("the run should have ended as {wanted:?}").into()),
    }
}
