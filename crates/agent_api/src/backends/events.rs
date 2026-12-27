//! Events that every agent reports in the same way.
use serde_json::Value;

use crate::{AgentWrapperEvent, AgentWrapperEventKind, AgentWrapperKind};

/// The longest type name that is passed on. The agents' own are shorter.
const LONGEST_TYPE_NAME: usize = 64;

/// Whether a name looks like an agent's own, such as `item.completed` or `item/agentMessage/delta`. Keys
/// and tokens hold digits, dashes or capitals in a row, so they do not.
fn is_plain_type_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let plain = |byte: &u8| byte.is_ascii_alphabetic() || b"_./".contains(byte);
    let capitals = |pair: &[u8]| pair.iter().all(u8::is_ascii_uppercase);
    bytes.len() <= LONGEST_TYPE_NAME
        && bytes.first().is_some_and(u8::is_ascii_lowercase)
        && bytes.iter().all(plain)
        && !bytes.windows(2).any(capitals)
}

fn event(
    agent: &str,
    kind: AgentWrapperEventKind,
    channel: Option<&str>,
    message: Option<String>,
) -> AgentWrapperEvent {
    AgentWrapperEvent {
        agent_kind: AgentWrapperKind(agent.to_string()),
        kind,
        channel: channel.map(str::to_string),
        text: None,
        message,
        data: None,
    }
}

/// Keeps an event nobody here knows. Its content can be private, so only the name of its type is
/// passed on, and only when it is a plain one.
pub(super) fn unknown(agent: &str, type_name: &str, known: bool) -> AgentWrapperEvent {
    let name = if is_plain_type_name(type_name) {
        type_name
    } else {
        "(unusual name)"
    };
    let message = if known {
        format!("{agent} event with an unexpected shape: {name}")
    } else {
        format!("unknown {agent} event: {name}")
    };
    event(agent, AgentWrapperEventKind::Unknown, None, Some(message))
}

/// The agent's answer, or its reasoning.
pub(super) fn text(
    agent: &str,
    kind: AgentWrapperEventKind,
    text: &str,
    data: Option<Value>,
) -> AgentWrapperEvent {
    AgentWrapperEvent {
        text: Some(text.to_string()),
        data,
        ..event(agent, kind, Some("assistant"), None)
    }
}

pub(super) fn status(agent: &str, message: Option<String>) -> AgentWrapperEvent {
    event(
        agent,
        AgentWrapperEventKind::Status,
        Some("status"),
        message,
    )
}

pub(super) fn error(agent: &str, message: String) -> AgentWrapperEvent {
    event(
        agent,
        AgentWrapperEventKind::Error,
        Some("error"),
        Some(message),
    )
}
