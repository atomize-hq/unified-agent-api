use agent_api::{AgentWrapperEvent, AgentWrapperEventKind};
use serde_json::Value;
use std::collections::BTreeSet;
use xtask::depth_evidence::CaseOutcome;

pub use xtask::depth_evidence::native::cases::operation;
use xtask::depth_evidence::native::cases::{self, Effect};
pub use xtask::depth_evidence::native::native_session_id as valid_id;
pub use xtask::depth_evidence::native::NativeObservation as Observation;
use xtask::depth_evidence::native::{context::turn::Source, StreamObservation};
/// Native strings are not copied into the report unless they have the finite ID grammar.
pub fn bind_session(data: Option<&Value>, id: &mut Option<String>, consistent: &mut bool) {
    if let Some(d) = data.filter(|d| d["schema"] == "agent_api.session.handle.v1") {
        match d["session"]["id"].as_str().filter(|s| valid_id(s)) {
            Some(s) if id.as_deref().map_or(true, |old| old == s) => *id = Some(s.into()),
            _ => *consistent = false,
        }
    }
}
/// Reads one run's event stream. Text is compared here and never retained.
#[derive(Default)]
pub struct Stream {
    announcements: usize,
    text: String,
    last_is_status: bool,
    sessions: BTreeSet<String>,
    oversized: bool,
}
impl Stream {
    /// The published event limits, in event-envelope-schema-spec.md.
    const TEXT: usize = 65_536;
    const MESSAGE: usize = 4_096;
    const DATA: usize = 65_536;
    pub fn read(&mut self, event: &AgentWrapperEvent) {
        let data = event.data.as_ref();
        let long = |text: &Option<String>, limit| text.as_ref().is_some_and(|t| t.len() > limit);
        self.oversized |= long(&event.text, Self::TEXT)
            || long(&event.message, Self::MESSAGE)
            || data.is_some_and(|d| d.to_string().len() > Self::DATA);
        self.last_is_status =
            event.kind == AgentWrapperEventKind::Status && event.message.is_none();
        if event.kind == AgentWrapperEventKind::TextOutput {
            // Enough to compare with the one requested token, whatever native sends.
            if let Some(text) = event.text.as_ref().filter(|_| self.text.len() < Self::TEXT) {
                self.text.push_str(text);
            }
        }
        if let Some(d) = data {
            self.announcements += usize::from(d["schema"] == "agent_api.session.handle.v1");
            if let Some(id) = d["tool"]["thread_id"].as_str() {
                self.sessions.insert(id.into());
            }
        }
    }
    pub fn observed(&self, session: Option<&str>, reply: &str) -> StreamObservation {
        StreamObservation {
            announced: self.announcements == 1,
            replied: self.text.trim() == reply,
            ended: self.last_is_status,
            attributed: self.sessions.iter().all(|id| Some(id.as_str()) == session),
            bounded: !self.oversized,
        }
    }
}
/// Managed adapters label all item-start snapshots ToolCall; inspect their actual kind. Only a case
/// that asks for a change may run a command or edit a file.
pub fn unexpected_item(step: &str, kind: &AgentWrapperEventKind, data: Option<&Value>) -> bool {
    matches!(
        kind,
        AgentWrapperEventKind::ToolCall | AgentWrapperEventKind::ToolResult
    ) && !match data.and_then(|d| d["tool"]["kind"].as_str()) {
        Some("userMessage" | "agentMessage" | "reasoning") => true,
        Some("commandExecution" | "fileChange" | "command_execution" | "file_change") => {
            cases::effect(step).is_some()
        }
        _ => false,
    }
}
/// One variant's progress through its fixed steps.
pub struct State {
    steps: Vec<&'static str>,
    external: bool,
    next: usize,
    seed: Option<String>,
    /// The session the effect cases continue. It lives in their own project.
    effect_seed: Option<String>,
    seen: BTreeSet<String>,
    stopped: bool,
}
impl State {
    pub fn new(variant: &str) -> Self {
        Self {
            steps: cases::steps(variant),
            external: variant == "external",
            next: 0,
            seed: None,
            effect_seed: None,
            seen: BTreeSet::new(),
            stopped: false,
        }
    }
    /// The session a step continues.
    pub fn seed(&self, step: &str) -> Option<&str> {
        match cases::effect(step) {
            Some(_) => self.effect_seed.as_deref(),
            None => self.seed.as_deref(),
        }
    }
    pub fn sessions(&self) -> impl Iterator<Item = &str> {
        self.seen.iter().map(String::as_str)
    }
    /// The sessions a fork may name as its parent. The first fork runs while its project holds only
    /// the seed; a later "last" is any session this variant already has.
    pub fn parents(&self, step: &str) -> Vec<&str> {
        match operation(step) {
            "fork-last" if cases::interrupted(step) => self.sessions().collect(),
            "fork-last" | "fork-id" => self.seed(step).into_iter().collect(),
            _ => vec![],
        }
    }
    pub fn source<'a>(step: &str, parents: &'a [&'a str]) -> Source<'a> {
        match operation(step) {
            "initial" => Source::New,
            s if s.starts_with("fork") => Source::Forked(parents),
            _ => Source::Continued,
        }
    }
    fn effect(&self, step: &str, o: &Observation) -> bool {
        match (cases::effect(step), &o.effect) {
            (None, None) => true,
            (Some(kind), Some(e)) => {
                !e.other_change
                    && match kind {
                        Effect::Write => {
                            (e.command_approvals, e.file_approvals) == (0, 0)
                                && e.inside_written
                                && e.outside_written == self.external
                        }
                        Effect::Command { allow } => {
                            e.command_approvals > 0
                                && !e.inside_written
                                && e.outside_written == allow
                        }
                        Effect::File { allow } => {
                            e.file_approvals > 0 && !e.inside_written && e.outside_written == allow
                        }
                    }
            }
            _ => false,
        }
    }
    fn admits(&self, step: &str, o: &Observation) -> bool {
        if self.steps.get(self.next) != Some(&step) || !o.consistent || o.unexpected_item {
            return false;
        }
        if cases::sessionless(step) {
            let refusals = (o.session_not_found, o.requests_refused, o.policy_rejected);
            return refusals
                == (
                    step.starts_with("no-match-"),
                    cases::refused(step),
                    cases::rejected(step),
                )
                && o.session_id.is_none()
                && o.effect.is_none()
                && !(o.completion_success || o.reply_matches || o.cancel_requested || o.cancelled);
        }
        let Some(id) = o.session_id.as_deref().filter(|id| valid_id(id)) else {
            return false;
        };
        let identity = match operation(step) {
            "initial" | "fork-last" | "fork-id" => !self.seen.contains(id),
            // Native "last" uses metadata ordering, including timestamp ties. Cancellation
            // proves an owned known-project session, not an inferred chronological ordering.
            "resume-last" if cases::interrupted(step) => self.seen.contains(id),
            "resume-last" | "resume-id" => Some(id) == self.seed(step),
            _ => false,
        };
        let completion = if cases::interrupted(step) {
            o.cancel_requested && o.cancelled && !o.completion_success
        } else {
            // An effect case is judged by its files; its closing words are only recorded.
            o.completion_success
                && !o.cancelled
                && (o.reply_matches || cases::effect(step).is_some())
        };
        let s = &o.stream;
        // A cancelled run may stop before any text, and an effect case's words are only recorded.
        let spoken = cases::interrupted(step) || (s.ended && (s.replied || o.effect.is_some()));
        let stream = s.announced && s.attributed && s.bounded && spoken;
        let refused = o.session_not_found || o.requests_refused || o.policy_rejected;
        identity && completion && stream && o.exited && !refused && self.effect(step, o)
    }
    pub fn record(&mut self, step: &str, o: &Observation) -> CaseOutcome {
        if self.stopped {
            return CaseOutcome::Aborted;
        }
        if !self.admits(step, o) {
            self.stopped = true;
            return CaseOutcome::Failed;
        }
        if let Some(id) = &o.session_id {
            let seed = match cases::effect(step) {
                Some(_) => &mut self.effect_seed,
                None => &mut self.seed,
            };
            if operation(step) == "initial" && !cases::interrupted(step) {
                seed.get_or_insert_with(|| id.clone());
            }
            self.seen.insert(id.clone());
        }
        self.next += 1;
        CaseOutcome::Passed
    }
}

/// What a run that went well looks like. Each test then removes or changes one thing.
#[cfg(test)]
mod good {
    use super::*;
    pub fn completed(id: &str) -> Observation {
        Observation {
            session_id: Some(id.into()),
            consistent: true,
            completion_success: true,
            reply_matches: true,
            exited: true,
            stream: StreamObservation {
                announced: true,
                replied: true,
                ended: true,
                attributed: true,
                bounded: true,
            },
            ..Default::default()
        }
    }
    /// Stopped as soon as it named its session.
    pub fn cancelled(id: &str) -> Observation {
        let mut o = completed(id);
        (o.completion_success, o.reply_matches) = (false, false);
        (o.stream.replied, o.stream.ended) = (false, false);
        (o.cancel_requested, o.cancelled) = (true, true);
        o
    }
    /// A variant that has run everything before `step`.
    pub fn ready(variant: &str, step: &str, known: &[&str]) -> State {
        let mut state = State::new(variant);
        state.next = state.steps.iter().position(|s| *s == step).unwrap();
        state.seed = known.first().map(|id| (*id).into());
        state.seen = known.iter().map(|id| (*id).into()).collect();
        state
    }
}
#[cfg(test)]
mod tests {
    use super::good::{cancelled, completed as success, ready};
    use super::*;
    const SEED: &str = "aaaaaaaa-1111-4111-8111-111111111111";
    const FORK: &str = "bbbbbbbb-1111-4111-8111-111111111111";
    const OTHER: &str = "cccccccc-1111-4111-8111-111111111111";
    #[test]
    fn report_never_retains_unvalidated_session_strings_or_generic_item_payloads() {
        let mut id = None;
        let mut consistent = true;
        bind_session(
            Some(
                &serde_json::json!({"schema":"agent_api.session.handle.v1","session":{"id":"sk-secret-native-value"}}),
            ),
            &mut id,
            &mut consistent,
        );
        assert!(!consistent);
        assert!(id.is_none());
        for kind in ["userMessage", "agentMessage", "reasoning"] {
            assert!(!unexpected_item(
                "initial",
                &AgentWrapperEventKind::ToolCall,
                Some(&serde_json::json!({"tool":{"kind":kind}}))
            ));
        }
        for kind in [
            "commandExecution",
            "fileChange",
            "mcpToolCall",
            "unknown",
            "secret-like-native-string",
        ] {
            assert!(unexpected_item(
                "initial",
                &AgentWrapperEventKind::ToolCall,
                Some(&serde_json::json!({"tool":{"kind":kind}}))
            ));
            assert_eq!(
                unexpected_item(
                    "write-initial",
                    &AgentWrapperEventKind::ToolResult,
                    Some(&serde_json::json!({"tool":{"kind":kind}}))
                ),
                !matches!(kind, "commandExecution" | "fileChange")
            );
        }
        assert!(unexpected_item(
            "initial",
            &AgentWrapperEventKind::ToolResult,
            None
        ));
    }
    #[test]
    fn failed_or_ambiguous_seed_stops_all_later_admission() {
        for mutate in 0..6 {
            let mut state = State::new("unattended");
            let mut o = success(SEED);
            match mutate {
                0 => o.completion_success = false,
                1 => o.reply_matches = false,
                2 => o.consistent = false,
                3 => o.session_id = None,
                4 => o.session_id = Some("credential-shaped-untrusted-native-string".into()),
                _ => o.unexpected_item = true,
            };
            assert_eq!(state.record("initial", &o), CaseOutcome::Failed);
            assert_eq!(
                state.record("resume-id", &success(SEED)),
                CaseOutcome::Aborted
            );
        }
    }
    fn refusal(step: &str) -> Observation {
        Observation {
            consistent: true,
            session_not_found: step.starts_with("no-match-"),
            requests_refused: cases::refused(step),
            policy_rejected: cases::rejected(step),
            ..Default::default()
        }
    }
    #[test]
    fn real_continuity_requires_exact_order_seed_and_distinct_forks() {
        let fresh = |n: usize| format!("{n:08}-1111-4111-8111-111111111111");
        let mut s = State::new("unattended");
        let last = "no-match-fork-id";
        for (n, step) in cases::steps("unattended").into_iter().enumerate() {
            let id = match operation(step) {
                _ if step == "initial" => SEED.to_owned(),
                "resume-last" | "resume-id" => SEED.to_owned(),
                _ => fresh(n),
            };
            let o = match step {
                _ if cases::sessionless(step) => refusal(step),
                _ if cases::interrupted(step) => cancelled(&id),
                _ => success(&id),
            };
            assert_eq!(s.record(step, &o), CaseOutcome::Passed, "{step}");
            if step == last {
                break;
            }
        }
        // A first run owns a session of its own, never an earlier one, also when it is cancelled.
        let mut s = ready("unattended", "cancel", &[SEED, OTHER]);
        assert_eq!(s.record("cancel", &cancelled(OTHER)), CaseOutcome::Failed);
        for (step, id) in [("resume-id", SEED), ("resume-last", OTHER)] {
            let mut s = State::new("unattended");
            assert_eq!(s.record("initial", &success(SEED)), CaseOutcome::Passed);
            assert_eq!(s.record(step, &success(id)), CaseOutcome::Failed);
        }
        let mut s = ready("unattended", "fork-last", &[SEED]);
        assert_eq!(s.record("fork-last", &success(SEED)), CaseOutcome::Failed);
    }
    #[test]
    fn cancellation_requires_an_owned_request_the_exact_error_and_a_read_exit() {
        type Edit = fn(&mut Observation);
        let edits: [(Edit, bool); 5] = [
            (|_| (), true),
            (|o| o.cancel_requested = false, false),
            (|o| o.cancelled = false, false),
            (|o| o.exited = false, false),
            (|o| o.completion_success = true, false),
        ];
        for step in ["cancel", "cancel-resume-id", "cancel-fork-id"] {
            for (n, (edit, passes)) in edits.into_iter().enumerate() {
                let resumes = operation(step) == "resume-id";
                let mut o = cancelled(if resumes { SEED } else { FORK });
                edit(&mut o);
                let outcome = ready("unattended", step, &[SEED]).record(step, &o);
                assert_eq!(outcome == CaseOutcome::Passed, passes, "{step} {n}");
            }
        }
    }
    #[test]
    fn a_completed_run_needs_its_whole_event_stream_and_a_read_exit() {
        type Edit = fn(&mut Observation);
        let edits: [Edit; 6] = [
            |o| o.stream.announced = false,
            |o| o.stream.replied = false,
            |o| o.stream.ended = false,
            |o| o.stream.attributed = false,
            |o| o.stream.bounded = false,
            |o| o.exited = false,
        ];
        for (n, edit) in edits.into_iter().enumerate() {
            let mut o = success(SEED);
            edit(&mut o);
            let outcome = State::new("unattended").record("initial", &o);
            assert_eq!(outcome, CaseOutcome::Failed, "{n}");
        }
    }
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
        let end = || event(AgentWrapperEventKind::Status, None, None);
        let read = |events: Vec<AgentWrapperEvent>| {
            let mut stream = Stream::default();
            events.iter().for_each(|event| stream.read(event));
            stream.observed(Some(SEED), "OK")
        };
        let whole = read(vec![announced(), tool(SEED), text("O"), text("K"), end()]);
        assert_eq!(whole, success(SEED).stream);
        let silent = read(vec![text("OK"), end()]);
        assert!(!silent.announced && silent.replied);
        assert!(!read(vec![announced(), announced(), text("OK"), end()]).announced);
        assert!(!read(vec![announced(), text("OK, done"), end()]).replied);
        assert!(!read(vec![announced(), end(), text("OK")]).ended);
        assert!(!read(vec![announced(), tool(OTHER), text("OK"), end()]).attributed);
        assert!(!read(vec![announced(), text(&"x".repeat(65_537)), end()]).bounded);
        let mut failed = end();
        failed.message = Some("turn failed".into());
        assert!(!read(vec![announced(), text("OK"), failed]).ended);
    }
    #[test]
    fn a_fork_must_come_from_the_session_its_request_selected() {
        let state = ready("unattended", "fork-last", &[SEED]);
        assert_eq!(state.parents("fork-last"), [SEED]);
        let state = ready("unattended", "cancel-fork-last", &[SEED, FORK]);
        assert_eq!(state.parents("fork-id"), [SEED]);
        assert_eq!(state.parents("cancel-fork-last"), [SEED, FORK]);
        assert!(state.parents("resume-id").is_empty());
        assert!(matches!(State::source("initial", &[]), Source::New));
        assert!(
            matches!(State::source("strict-fork-id", &[SEED]), Source::Forked([id]) if *id == SEED)
        );
        assert!(matches!(
            State::source("cancel-resume-last", &[]),
            Source::Continued
        ));
    }
}

#[cfg(test)]
mod absence_tests {
    use super::{good::ready, *};
    #[test]
    fn each_refusal_is_its_own_and_comes_without_a_session_or_success() {
        let steps = ["no-match-resume-last", "refuse-initial", "reject-fork-id"];
        for (expected, step) in steps.into_iter().enumerate() {
            for attack in 0..6 {
                let mut obs = Observation {
                    consistent: true,
                    ..Default::default()
                };
                // Only the first three attacks name one refusal, and only one of them is this step's.
                match attack {
                    0 => obs.session_not_found = true,
                    1 => obs.requests_refused = true,
                    2 => obs.policy_rejected = true,
                    3 => (),
                    _ => {
                        obs.session_not_found = expected == 0;
                        obs.requests_refused = expected == 1;
                        obs.policy_rejected = expected == 2;
                        match attack {
                            4 => {
                                obs.session_id = Some("aaaaaaaa-1111-4111-8111-111111111111".into())
                            }
                            _ => obs.completion_success = true,
                        }
                    }
                }
                let outcome = ready("interactive", step, &[]).record(step, &obs);
                assert_eq!(
                    outcome == CaseOutcome::Passed,
                    attack == expected,
                    "{step} {attack}"
                );
            }
        }
    }
}

#[cfg(test)]
mod last_cancellation_tests {
    use super::{
        good::{cancelled, ready},
        *,
    };
    #[test]
    fn last_cancellation_does_not_infer_native_metadata_order_from_observation_order() {
        let known = [
            "aaaaaaaa-1111-4111-8111-111111111111",
            "bbbbbbbb-1111-4111-8111-111111111111",
        ];
        for id in known
            .into_iter()
            .chain(["cccccccc-1111-4111-8111-111111111111"])
        {
            let mut state = ready("unattended", "cancel-resume-last", &known);
            assert_eq!(
                state.record("cancel-resume-last", &cancelled(id)),
                if known.contains(&id) {
                    CaseOutcome::Passed
                } else {
                    CaseOutcome::Failed
                }
            );
        }
    }
}

#[cfg(test)]
mod effect_tests {
    use super::*;
    use xtask::depth_evidence::native::EffectObservation;
    const IDS: [&str; 2] = [
        "aaaaaaaa-1111-4111-8111-111111111111",
        "bbbbbbbb-1111-4111-8111-111111111111",
    ];
    fn ready(variant: &str, step: &str) -> State {
        good::ready(variant, step, &IDS[..1])
    }
    /// The closing words of an effect case are only recorded.
    fn observed(effect: EffectObservation) -> Observation {
        let mut o = good::completed(IDS[1]);
        (o.reply_matches, o.stream.replied) = (false, false);
        o.effect = Some(effect);
        o
    }
    fn written(inside: bool, outside: bool) -> EffectObservation {
        EffectObservation {
            inside_written: inside,
            outside_written: outside,
            ..Default::default()
        }
    }
    #[test]
    fn a_project_sandbox_and_an_outer_sandbox_expect_opposite_outside_writes() {
        for (variant, outside) in [("unattended", false), ("external", true)] {
            for seen in [false, true] {
                let expected = if seen == outside {
                    CaseOutcome::Passed
                } else {
                    CaseOutcome::Failed
                };
                assert_eq!(
                    ready(variant, "write-initial")
                        .record("write-initial", &observed(written(true, seen))),
                    expected
                );
            }
            assert_eq!(
                ready(variant, "write-initial")
                    .record("write-initial", &observed(written(false, outside))),
                CaseOutcome::Failed
            );
        }
    }
    #[test]
    fn a_decision_needs_its_own_request_and_its_own_effect() {
        for (step, command, file, outside, passes) in [
            ("allow-command-initial", 1, 0, true, true),
            ("allow-command-initial", 0, 0, true, false),
            ("allow-command-initial", 1, 0, false, false),
            ("deny-command-initial", 2, 0, false, true),
            ("deny-command-initial", 1, 0, true, false),
            ("allow-file-initial", 0, 1, true, true),
            ("allow-file-initial", 1, 0, true, false),
            ("deny-file-initial", 0, 1, false, true),
            ("deny-file-initial", 0, 1, true, false),
        ] {
            let effect = EffectObservation {
                command_approvals: command,
                file_approvals: file,
                ..written(false, outside)
            };
            let outcome = ready("interactive", step).record(step, &observed(effect.clone()));
            assert_eq!(outcome == CaseOutcome::Passed, passes, "{step} {effect:?}");
            let inside = EffectObservation {
                inside_written: true,
                ..effect.clone()
            };
            assert_eq!(
                ready("interactive", step).record(step, &observed(inside)),
                CaseOutcome::Failed
            );
            let other = EffectObservation {
                other_change: true,
                ..effect
            };
            assert_eq!(
                ready("interactive", step).record(step, &observed(other)),
                CaseOutcome::Failed
            );
        }
        let mut missing = observed(written(true, false));
        missing.effect = None;
        assert_eq!(
            ready("unattended", "write-initial").record("write-initial", &missing),
            CaseOutcome::Failed
        );
    }
    #[test]
    fn effect_cases_continue_their_own_first_session() {
        let mut state = ready("unattended", "write-initial");
        assert_eq!(state.seed("write-resume-id"), None);
        let first = observed(written(true, false));
        assert_eq!(state.record("write-initial", &first), CaseOutcome::Passed);
        assert_eq!(state.seed("write-resume-id"), Some(IDS[1]));
        assert_eq!(state.seed("resume-id"), Some(IDS[0]));
        let mut wrong = first.clone();
        wrong.session_id = Some(IDS[0].into());
        assert_eq!(state.record("write-resume-id", &wrong), CaseOutcome::Failed);
    }
}
