//! What one run's own events show. Text is compared here and never retained.
use agent_api::{AgentWrapperCompletion, AgentWrapperEvent, AgentWrapperEventKind};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use xtask::depth_evidence::native::StreamObservation;

/// Reads one run's event stream.
#[derive(Default)]
pub struct Stream {
    announcements: usize,
    /// Something followed the announcement. Alone it comes before the turn and says nothing about it.
    pub under_way: bool,
    text: String,
    /// Text came after `text` was full, so it was not compared.
    clipped: bool,
    last_is_status: bool,
    sessions: BTreeSet<String>,
    unnamed: bool,
    oversized: bool,
    /// The kind of each item that was started and has not ended, by its name and turn.
    open: BTreeMap<(String, String), String>,
    turns: BTreeSet<String>,
    answered: bool,
    /// Some text came while no message item was open, so no item accounts for it.
    loose: bool,
    disordered: bool,
}
impl Stream {
    /// The published event limits, in event-envelope-schema-spec.md.
    const CHANNEL: usize = 128;
    const TEXT: usize = 65_536;
    const MESSAGE: usize = 4_096;
    const DATA: usize = 65_536;
    pub fn read(&mut self, event: &AgentWrapperEvent) {
        let data = event.data.as_ref();
        let long = |text: &Option<String>, limit| text.as_ref().is_some_and(|t| t.len() > limit);
        let announces = data.is_some_and(|d| d["schema"] == "agent_api.session.handle.v1");
        self.oversized |= long(&event.channel, Self::CHANNEL)
            || long(&event.text, Self::TEXT)
            || long(&event.message, Self::MESSAGE)
            || data.is_some_and(|d| d.to_string().len() > Self::DATA);
        // An announcement is a status too, and never the one that closes a run.
        self.last_is_status =
            event.kind == AgentWrapperEventKind::Status && event.message.is_none() && !announces;
        if event.kind == AgentWrapperEventKind::TextOutput {
            self.loose |= !self.open.values().any(|kind| kind == "agentMessage");
            // Enough to compare with what was asked for, whatever native sends. Text past that is
            // not compared, so then nothing counts as the reply.
            match event.text.as_deref() {
                Some(text) if self.text.len() < Self::TEXT => self.text.push_str(text),
                Some(text) => self.clipped |= !text.is_empty(),
                None => {}
            }
        }
        self.under_way |= self.announcements > 0 && !announces;
        self.announcements += usize::from(announces);
        if let Some(tool) = data.and_then(|d| d.get("tool")) {
            match tool["thread_id"].as_str() {
                Some(id) => drop(self.sessions.insert(id.into())),
                None => self.unnamed = true,
            }
            self.item(tool);
        }
    }
    fn item(&mut self, tool: &Value) {
        let field = |name: &str| tool[name].as_str().unwrap_or_default().to_owned();
        let (id, turn) = (field("backend_item_id"), field("turn_id"));
        self.disordered |= id.trim().is_empty() || turn.trim().is_empty();
        self.turns.insert(turn.clone());
        let kind = field("kind");
        match tool["phase"].as_str() {
            Some("start") => self.disordered |= self.open.insert((id, turn), kind).is_some(),
            Some("complete") if self.open.remove(&(id, turn)).as_ref() == Some(&kind) => {
                self.answered |= kind == "agentMessage";
            }
            _ => self.disordered = true,
        }
    }
    /// The limits that the completion shares with the events.
    pub fn complete(&mut self, completion: &AgentWrapperCompletion) {
        let data = completion.data.as_ref();
        self.oversized |= (completion.final_text.as_ref()).is_some_and(|t| t.len() > Self::TEXT)
            || data.is_some_and(|d| d.to_string().len() > Self::DATA);
    }
    /// `commentary` is what native recorded the model writing before its answer, in order, or `None`
    /// when native's log could not be read; then no reply counts.
    pub fn observed(
        &self,
        session: Option<&str>,
        reply: &str,
        commentary: Option<&[String]>,
    ) -> StreamObservation {
        StreamObservation {
            announced: self.announcements == 1,
            replied: !self.clipped && commentary.is_some_and(|said| says(&self.text, said, reply)),
            ended: self.last_is_status,
            attributed: !self.unnamed
                && self.sessions.iter().all(|id| Some(id.as_str()) == session),
            itemized: self.answered
                && !self.loose
                && !self.disordered
                && self.open.is_empty()
                && self.turns.len() == 1,
            bounded: !self.oversized,
        }
    }
}
/// Whether `text` is native's commentary, each message in order, and then exactly the reply. A model
/// may write before its answer, and native marks what it wrote so; any other text refuses, and so does
/// commentary the stream left out.
fn says(text: &str, commentary: &[String], reply: &str) -> bool {
    let mut rest = text;
    for said in commentary {
        match rest.trim_start().strip_prefix(said.trim()) {
            Some(after) => rest = after,
            None => return false,
        }
    }
    rest.trim() == reply
}
#[cfg(test)]
mod tests {
    use super::*;
    const SEED: &str = "aaaaaaaa-1111-4111-8111-111111111111";
    const OTHER: &str = "cccccccc-1111-4111-8111-111111111111";
    #[test]
    fn a_stream_is_read_from_its_events() {
        use agent_api::AgentWrapperKind;
        let event = |kind, text: Option<&str>, data: Option<Value>| AgentWrapperEvent {
            agent_kind: AgentWrapperKind::new("codex").unwrap(),
            kind,
            channel: None,
            text: text.map(Into::into),
            message: None,
            data,
        };
        let announced = || {
            let data =
                serde_json::json!({"schema":"agent_api.session.handle.v1","session":{"id":SEED}});
            event(AgentWrapperEventKind::Status, None, Some(data))
        };
        let text = |t: &str| event(AgentWrapperEventKind::TextOutput, Some(t), None);
        let tool = |id: &str| {
            let data = serde_json::json!({"tool":{"kind":"commandExecution","thread_id":id}});
            event(AgentWrapperEventKind::ToolCall, None, Some(data))
        };
        let nameless = || {
            let data = serde_json::json!({"tool":{"kind":"commandExecution","thread_id":null}});
            event(AgentWrapperEventKind::ToolCall, None, Some(data))
        };
        let end = || event(AgentWrapperEventKind::Status, None, None);
        let read = |events: Vec<AgentWrapperEvent>| {
            let mut stream = Stream::default();
            events.iter().for_each(|event| stream.read(event));
            stream.observed(Some(SEED), "OK", Some(&[]))
        };
        let mut started = Stream::default();
        for (event, under_way) in [(end(), false), (announced(), false), (end(), true)] {
            started.read(&event);
            assert_eq!(started.under_way, under_way, "{event:?}");
        }
        let whole = read(vec![announced(), tool(SEED), text("O"), text("K"), end()]);
        let expected = StreamObservation {
            announced: true,
            replied: true,
            ended: true,
            attributed: true,
            itemized: false,
            bounded: true,
        };
        assert_eq!(whole, expected);
        let silent = read(vec![text("OK"), end()]);
        assert!(!silent.announced && silent.replied);
        assert!(!read(vec![announced(), announced(), text("OK"), end()]).announced);
        assert!(!read(vec![announced(), text("OK, done"), end()]).replied);
        assert!(!read(vec![announced(), end(), text("OK")]).ended);
        assert!(!read(vec![text("OK"), announced()]).ended);
        assert!(!read(vec![announced(), tool(OTHER), text("OK"), end()]).attributed);
        assert!(!read(vec![announced(), nameless(), text("OK"), end()]).attributed);
        assert!(!read(vec![announced(), text(&"x".repeat(65_537)), end()]).bounded);
        let mut routed = text("OK");
        routed.channel = Some("x".repeat(129));
        assert!(!read(vec![announced(), routed, end()]).bounded);
        for (final_text, data, bounded) in [
            (Some("OK".to_owned()), None, true),
            (Some("x".repeat(65_537)), None, false),
            (None, Some(Value::String("x".repeat(65_536))), false),
        ] {
            let mut stream = Stream::default();
            stream.complete(&AgentWrapperCompletion {
                status: std::process::ExitStatus::default(),
                final_text,
                data,
            });
            assert_eq!(stream.observed(None, "OK", Some(&[])).bounded, bounded);
        }
        let mut failed = end();
        failed.message = Some("turn failed".into());
        assert!(!read(vec![announced(), text("OK"), failed]).ended);
    }
    #[test]
    fn only_what_native_marked_as_commentary_may_come_before_the_reply() {
        let said = |commentary: &[&str], text: &str| {
            let commentary: Vec<String> = commentary.iter().map(|c| (*c).to_owned()).collect();
            says(text, &commentary, "OK")
        };
        for (commentary, text) in [
            (vec![], "OK"),
            (vec![], " OK\n"),
            (vec!["I will run it."], "I will run it.OK"),
            (vec!["I will run it."], "I will run it.\n\nOK"),
            (vec![" I will run it. "], "I will run it. OK"),
            (vec!["First.", "Then."], "First.Then.OK"),
            (vec!["First.", "Then."], "\n First.\n\nThen. \nOK"),
        ] {
            assert!(said(&commentary, text), "{commentary:?} {text:?}");
        }
        for (commentary, text) in [
            (vec![], "I will run it.OK"),
            (vec![], "OK OK"),
            (vec!["I will run it."], "OK"),
            (vec!["I will run it."], "OKI will run it."),
            (vec!["I will run it."], "I will run it. Also OK"),
            (vec!["I will run it."], "I will run it.OK."),
            (vec!["I will"], "I will run it.OK"),
            (vec!["First.", "Then."], "Then.First.OK"),
            (vec!["First.", "Then."], "First.OK"),
            (vec!["First."], "First.Then.OK"),
            (vec!["I will run it."], "I will run it."),
            (vec!["I will run it."], ""),
            (vec!["a b"], "a  bOK"),
            (vec!["a  b"], "a bOK"),
            (vec!["A.", "A."], "A.OK"),
        ] {
            assert!(!said(&commentary, text), "{commentary:?} {text:?}");
        }
        // Each message counts, also one said twice, and the reply is the one asked for.
        let twice = ["A.".to_owned(), "A.".to_owned()];
        assert!(says("A.A.OK", &twice, "OK"));
        let hello = ["Hi.".to_owned()];
        assert!(says("Hi.TOKEN_7", &hello, "TOKEN_7"));
        assert!(!says("Hi.OK", &hello, "TOKEN_7"));
        assert!(!says("TOKEN_7", &[], "OK"));
        // The same rule on a whole stream.
        use agent_api::AgentWrapperKind;
        let event = |kind, text: Option<&str>| AgentWrapperEvent {
            agent_kind: AgentWrapperKind::new("codex").unwrap(),
            kind,
            channel: None,
            text: text.map(Into::into),
            message: None,
            data: None,
        };
        let mut stream = Stream::default();
        for text in ["I will ", "run it.", "OK"] {
            stream.read(&event(AgentWrapperEventKind::TextOutput, Some(text)));
        }
        stream.read(&event(AgentWrapperEventKind::Status, None));
        let commentary = ["I will run it.".to_owned()];
        assert!(stream.observed(None, "OK", Some(&commentary)).replied);
        assert!(!stream.observed(None, "OK", Some(&[])).replied);
        // Native's log could not be read: nothing shows what came first, so no reply counts.
        let mut plain = Stream::default();
        plain.read(&event(AgentWrapperEventKind::TextOutput, Some("OK")));
        assert!(plain.observed(None, "OK", Some(&[])).replied);
        assert!(!plain.observed(None, "OK", None).replied);
        // Text past the compared length is never taken for the reply, nor dropped unseen.
        let long = "x".repeat(Stream::TEXT - 2);
        for (texts, replied) in [
            (vec![long.as_str(), "OK"], true),
            (vec![long.as_str(), "OK", "and more"], false),
            (vec![long.as_str(), "O", "K"], true),
            (vec![long.as_str(), "OK", " "], false),
            (vec![long.as_str(), "OK", ""], true),
        ] {
            let mut stream = Stream::default();
            for text in &texts {
                stream.read(&event(AgentWrapperEventKind::TextOutput, Some(text)));
            }
            let commentary = [long.clone()];
            let seen = stream.observed(None, "OK", Some(&commentary)).replied;
            assert_eq!(seen, replied, "{:?}", &texts[1..]);
        }
        let mut full = Stream::default();
        let whole = "x".repeat(Stream::TEXT);
        for text in [whole.as_str(), "OK"] {
            full.read(&event(AgentWrapperEventKind::TextOutput, Some(text)));
        }
        assert!(
            !full
                .observed(None, "OK", Some(std::slice::from_ref(&whole)))
                .replied
        );
    }
    #[test]
    fn a_managed_reply_is_an_item_that_starts_and_ends_in_one_turn() {
        use agent_api::AgentWrapperKind;
        // One event: an item's start or end, or, without an item, a piece of the reply.
        let item = |id: &str, turn: &str, kind: &str, phase: &str| {
            let data = serde_json::json!({"tool":{"kind":kind,"phase":phase,"thread_id":SEED,
                "turn_id":turn,"backend_item_id":id}});
            let text = kind == "text";
            AgentWrapperEvent {
                agent_kind: AgentWrapperKind::new("codex").unwrap(),
                kind: match text {
                    true => AgentWrapperEventKind::TextOutput,
                    false => AgentWrapperEventKind::ToolCall,
                },
                channel: None,
                text: text.then(|| phase.into()),
                message: None,
                data: (!text).then_some(data),
            }
        };
        let read = |items: &[(&str, &str, &str, &str)]| {
            let mut stream = Stream::default();
            for (id, turn, kind, phase) in items {
                stream.read(&item(id, turn, kind, phase));
            }
            let seen = stream.observed(Some(SEED), "OK", Some(&[]));
            (seen.replied, seen.itemized)
        };
        let command = [
            ("c", "t", "commandExecution", "start"),
            ("c", "t", "commandExecution", "complete"),
        ];
        let start = ("a", "t", "agentMessage", "start");
        let end = ("a", "t", "agentMessage", "complete");
        let (first, last) = (("", "", "text", "O"), ("", "", "text", "K"));
        let whole = [start, first, last, end];
        assert_eq!(read(&whole), (true, true));
        let between = [command[0], start, first, command[1], last, end];
        assert_eq!(read(&between), (true, true));
        // The whole reply arrives each time, but not all of it inside the message it should be.
        for outside in [
            &[start, end, first, last][..],
            &[first, last, start, end],
            &[start, first, end, last],
            &[first, start, last, end],
            &[command[0], first, last, command[1], start, end],
        ] {
            assert_eq!(read(outside), (true, false), "{outside:?}");
        }
        for lacking in [
            &[][..],
            &[start],
            &[end],
            &[end, start],
            &command,
            &[start, end, command[0]],
            &[start, end, end],
            &[
                ("c", "u", "commandExecution", "start"),
                ("c", "u", "commandExecution", "complete"),
                start,
                end,
            ],
            &[start, ("b", "t", "agentMessage", "complete")],
            &[start, ("a", "u", "agentMessage", "complete")],
            // One item ends as another kind than it started, and then also the other way round.
            &[("a", "t", "commandExecution", "start"), end],
            &[start, end, command[0], ("c", "t", "fileChange", "complete")],
            &[
                ("a", " ", "agentMessage", "start"),
                ("a", " ", "agentMessage", "complete"),
            ],
            &[
                ("", "t", "agentMessage", "start"),
                ("", "t", "agentMessage", "complete"),
            ],
        ] {
            assert!(!read(lacking).1, "{lacking:?}");
        }
    }
}
