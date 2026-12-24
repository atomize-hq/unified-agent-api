//! Requests the wrapper must refuse by itself. Each is one change to a request native would accept,
//! so only that change can be the reason. The case's context shows that no program was started.
use agent_api::{
    backends::codex::CodexBackend, AgentWrapperBackend, AgentWrapperError, AgentWrapperRunRequest,
};
use serde_json::{json, Value};

pub const APPROVAL: &str = "backend.codex.exec.approval_policy";
pub const SANDBOX: &str = "backend.codex.exec.sandbox_mode";
pub const RESUME: &str = "agent_api.session.resume.v1";
pub const FORK: &str = "agent_api.session.fork.v1";
/// What a caller reads when native itself refuses an approval policy.
pub const POLICY: &str = "codex native approval policy unsupported (details redacted)";
/// No setting takes this value, and no refusal may repeat it.
const UNKNOWN: &str = "sk-rejected-value";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    Invalid,
    Unsupported,
    Backend(&'static str),
}
type Change = (&'static str, Value);
fn changes(request: &AgentWrapperRunRequest) -> Vec<(Vec<Change>, Refusal)> {
    use Refusal::*;
    let last = json!({"selector":"last"});
    let mut changes = vec![
        (vec![(APPROVAL, json!(UNKNOWN))], Invalid),
        (
            vec![(APPROVAL, json!({"granular":{"rules":true}}))],
            Invalid,
        ),
        (vec![(SANDBOX, json!(UNKNOWN))], Invalid),
        (vec![(SANDBOX, json!(false))], Invalid),
        // Nobody can answer an unattended run, so it may not ask to be asked.
        (
            vec![
                ("agent_api.exec.non_interactive", json!(true)),
                (APPROVAL, json!("on-request")),
            ],
            Invalid,
        ),
        (vec![(RESUME, last.clone()), (FORK, last)], Invalid),
        // This backend was not opened for runs without native's own sandbox.
        (
            vec![("agent_api.exec.external_sandbox.v1", json!(true))],
            Unsupported,
        ),
        (
            vec![("agent_api.exec.unknown.v1", json!(true))],
            Unsupported,
        ),
    ];
    let fork = request.extensions.contains_key(FORK);
    let selector = if fork { FORK } else { RESUME };
    changes.push((vec![(selector, json!({"selector":"id"}))], Invalid));
    if fork {
        changes.push((
            vec![(
                "agent_api.config.model.v1",
                json!(xtask::depth_evidence::native::context::REVIEWED_MODEL),
            )],
            Backend("model override unsupported for codex fork"),
        ));
        changes.push((
            vec![(
                "agent_api.exec.add_dirs.v1",
                json!({"dirs":[request.working_dir]}),
            )],
            Backend("add_dirs unsupported for codex fork"),
        ));
    }
    changes
}
/// Whether every change is refused, each in the way its own rule promises and without its value.
pub async fn all(backend: &CodexBackend, request: &AgentWrapperRunRequest) -> bool {
    for (change, expected) in changes(request) {
        let mut request = request.clone();
        for (key, value) in change {
            request.extensions.insert(key.into(), value);
        }
        let refusal = match backend.run_control(request).await {
            Ok(control) => {
                control.cancel.cancel();
                let _ = control.handle.completion.await;
                return false;
            }
            Err(error) if error.to_string().contains(UNKNOWN) => return false,
            Err(AgentWrapperError::InvalidRequest { .. }) => Refusal::Invalid,
            Err(AgentWrapperError::UnsupportedCapability { .. }) => Refusal::Unsupported,
            Err(AgentWrapperError::Backend { message, .. }) => match expected {
                Refusal::Backend(known) if message == known => expected,
                _ => return false,
            },
            Err(_) => return false,
        };
        if refusal != expected {
            return false;
        }
    }
    true
}
