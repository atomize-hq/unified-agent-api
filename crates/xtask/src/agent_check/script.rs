//! What the fake model says, in terms that no agent owns.

use serde_json::Value;

/// One reply of the model.
#[derive(Clone, Debug)]
pub enum Reply {
    Turn(Turn),
    Fail(Failure),
    /// Accept the request and say nothing until the check is over.
    Hang,
}

#[derive(Clone, Debug, Default)]
pub struct Turn {
    pub think: Option<String>,
    pub calls: Vec<Call>,
    pub say: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Call {
    Shell(String),
    /// A command the agent asks to run outside its sandbox.
    Escalate(String),
    /// A new file, by name inside the working folder. It holds `WRITTEN`.
    WriteFile(String),
    WebSearch(String),
    ToDo(String),
    SubAgent(String),
    /// Wait for the sub-agent that the last tool call started, for an agent that needs a second call to
    /// get its answer. Holds what the first call gave back, which only the request for this reply knows.
    WaitForSubAgent(String),
    /// The `echo` tool of the check's own MCP server.
    Mcp(String),
    /// Its `change` tool, which does not say that it only reads.
    McpChange,
    /// A call in the agent's own words, for its own checks. It gets its ids when it is sent.
    Own(Value),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    SignIn,
    UsageLimit,
    RejectedModel,
    Server,
}

/// What `Call::WriteFile` puts in the file.
pub const WRITTEN: &str = "written by the check";

/// Token counts no other number in a run is likely to equal.
pub const INPUT_TOKENS: u64 = 48_611;
pub const CACHED_TOKENS: u64 = 12_007;
pub const OUTPUT_TOKENS: u64 = 7_393;
pub const REASONING_TOKENS: u64 = 2_011;

/// A provider's error text can hold a credential. This one stands for it.
pub const SECRET_IN_ERROR: &str = "sk-uaa-check-secret-in-error";

/// A model request, read by the agent's own file and used by the shared code.
#[derive(Clone, Debug, Default)]
pub struct ModelRequest {
    pub model: Option<String>,
    pub effort: Option<String>,
    /// All text the CLI sent, its instructions included.
    pub text: String,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub enum Item {
    User(String),
    /// What a tool gave back, with the id this server gave the call.
    ToolOutput {
        call_id: String,
        text: String,
    },
}

impl ModelRequest {
    pub fn tool_outputs(&self) -> impl Iterator<Item = &str> {
        self.items.iter().filter_map(|item| match item {
            Item::ToolOutput { text, .. } => Some(text.as_str()),
            Item::User(_) => None,
        })
    }

    pub fn has_user_text(&self, wanted: &str) -> bool {
        self.items
            .iter()
            .any(|item| matches!(item, Item::User(text) if text.contains(wanted)))
    }
}

/// The replies for one prompt, in order. The last one repeats.
#[derive(Clone, Debug)]
pub struct Script {
    pub prompt: String,
    pub replies: Vec<Reply>,
}

impl Script {
    pub fn new(prompt: impl Into<String>, replies: Vec<Reply>) -> Self {
        Self {
            prompt: prompt.into(),
            replies,
        }
    }
}

pub fn say(text: &str) -> Reply {
    Reply::Turn(Turn {
        say: Some(text.into()),
        ..Turn::default()
    })
}

pub fn call(call: Call) -> Reply {
    Reply::Turn(Turn {
        calls: vec![call],
        ..Turn::default()
    })
}

/// Call ids name the round they belong to, so the server needs no memory of its own.
pub fn call_id(round: usize, index: usize) -> String {
    format!("uaa_{round}_{index}")
}

fn round_of(call_id: &str) -> Option<usize> {
    call_id
        .strip_prefix("uaa_")?
        .split('_')
        .next()?
        .parse()
        .ok()
}

/// Which reply comes next: the script of the latest known prompt, at the round after the last
/// tool output that follows it. A prompt no script names gets a plain answer.
pub fn next_reply(scripts: &[Script], request: &ModelRequest) -> (Reply, usize) {
    let found = request
        .items
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, item)| {
            let Item::User(text) = item else { return None };
            let script = scripts.iter().find(|s| text.contains(&s.prompt))?;
            Some((at, script))
        });
    let Some((at, script)) = found else {
        return (say("ok"), 0);
    };
    let round = request.items[at..]
        .iter()
        .filter_map(|item| match item {
            Item::ToolOutput { call_id, .. } => round_of(call_id),
            Item::User(_) => None,
        })
        .max()
        .map_or(0, |last| last + 1);
    let last = script.replies.len().saturating_sub(1);
    let reply = script.replies.get(round.min(last)).cloned();
    let mut reply = reply.unwrap_or_else(|| say("ok"));
    if let Reply::Turn(turn) = &mut reply {
        for call in &mut turn.calls {
            if let Call::WaitForSubAgent(spawned) = call {
                *spawned = request.tool_outputs().last().unwrap_or("").to_string();
            }
        }
    }
    (reply, round)
}

/// Every string in a JSON value, joined. Tool output comes as text or as a list of parts.
pub fn all_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(all_text).collect::<Vec<_>>().join("\n"),
        Value::Object(map) => map.values().map(all_text).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(round: usize) -> Item {
        Item::ToolOutput {
            call_id: call_id(round, 0),
            text: String::new(),
        }
    }

    fn said(scripts: &[Script], items: Vec<Item>) -> String {
        let request = ModelRequest {
            items,
            ..ModelRequest::default()
        };
        match next_reply(scripts, &request).0 {
            Reply::Turn(turn) => turn.say.unwrap_or_default(),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn the_request_alone_decides_the_next_reply() {
        let scripts = [
            Script::new("FIRST", vec![say("a"), say("b"), say("c")]),
            Script::new("SECOND", vec![say("d")]),
        ];
        let first = || Item::User("please FIRST".into());
        assert_eq!(said(&scripts, vec![first()]), "a");
        assert_eq!(said(&scripts, vec![first(), output(0)]), "b");
        assert_eq!(said(&scripts, vec![first(), output(0), output(7)]), "c");
        // A resumed session keeps its history. Only what follows the new prompt counts.
        let resumed = vec![first(), output(1), Item::User("SECOND".into())];
        assert_eq!(said(&scripts, resumed), "d");
        assert_eq!(said(&scripts, vec![Item::User("other".into())]), "ok");
    }
}
