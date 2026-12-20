use super::{backends::codex::CodexBackendConfig, json, AgentWrapperRunRequest, CodexBackend};
use std::time::Duration;

/// Each way a managed run begins. The stand-in server accepts only the one request that belongs to
/// it: a resumed session keeps its identity (`owned`), a fork takes a new one from `source`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Begin {
    Initial,
    ResumeLast,
    ResumeId,
    ForkLast,
    ForkId,
}
impl Begin {
    pub(super) const ALL: [Self; 5] = [
        Self::Initial,
        Self::ResumeLast,
        Self::ResumeId,
        Self::ForkLast,
        Self::ForkId,
    ];
    pub(super) const EACH_OPERATION: [Self; 3] = [Self::Initial, Self::ResumeId, Self::ForkId];

    pub(super) fn is_fork(self) -> bool {
        matches!(self, Self::ForkLast | Self::ForkId)
    }
    pub(super) fn method(self) -> &'static str {
        match self {
            Self::Initial => "thread/start",
            Self::ResumeLast | Self::ResumeId => "thread/resume",
            Self::ForkLast | Self::ForkId => "thread/fork",
        }
    }
    /// Everything a run asks for, in order, up to the start of its turn.
    pub(super) fn steps(self) -> Vec<&'static str> {
        let mut steps = vec!["initialize"];
        if matches!(self, Self::ResumeLast | Self::ForkLast) {
            steps.push("thread/list");
        }
        if !self.is_fork() {
            steps.extend(["config/read", "configRequirements/read"]);
        }
        steps.extend([self.method(), "turn/start"]);
        steps
    }
    pub(super) fn source(self) -> &'static str {
        if self.is_fork() {
            "source"
        } else {
            "owned"
        }
    }
    pub(super) fn select(self, request: &mut AgentWrapperRunRequest) {
        let key = match self {
            Self::Initial => return,
            Self::ResumeLast | Self::ResumeId => "agent_api.session.resume.v1",
            Self::ForkLast | Self::ForkId => "agent_api.session.fork.v1",
        };
        let selector = match self {
            Self::ResumeLast | Self::ForkLast => json!({"selector":"last"}),
            _ => json!({"selector":"id","id":self.source()}),
        };
        request.extensions.insert(key.into(), selector);
    }
}

pub(super) fn config(begin: Begin, scenario: &str) -> CodexBackendConfig {
    CodexBackendConfig {
        binary: Some(env!("CARGO_BIN_EXE_fake_codex_native_bridge").into()),
        env: [
            ("NATIVE_SCENARIO".into(), scenario.into()),
            ("NATIVE_BEGIN".into(), begin.method().into()),
            ("NATIVE_SOURCE".into(), begin.source().into()),
        ]
        .into(),
        ..Default::default()
    }
}
pub(super) fn backend(begin: Begin, scenario: &str) -> CodexBackend {
    CodexBackend::new(config(begin, scenario))
}
pub(super) fn request(begin: Begin) -> AgentWrapperRunRequest {
    let mut request = AgentWrapperRunRequest {
        prompt: "hello".into(),
        timeout: Some(Duration::from_secs(5)),
        extensions: [
            ("agent_api.exec.non_interactive".into(), json!(false)),
            (
                "backend.codex.exec.approval_policy".into(),
                json!("on-request"),
            ),
        ]
        .into(),
        ..Default::default()
    };
    begin.select(&mut request);
    request
}

/// Wakes a stand-in program that waits at its gate, so a failed test cannot strand it.
#[cfg(unix)]
pub(super) struct WakeGate(pub(super) std::path::PathBuf);
#[cfg(unix)]
impl Drop for WakeGate {
    fn drop(&mut self) {
        if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&self.0) {
            let _ = std::io::Write::write_all(&mut stream, b"abort");
        }
    }
}
