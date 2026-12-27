//! Settings in an agent's own format for one run: what holds for every agent. What is refused, and why,
//! each agent says itself.
use serde_json::{Map, Value};

use crate::{AgentWrapperError, AgentWrapperRunRequest};

/// All of it goes on the agent's command line.
pub(super) const MAX_BYTES: usize = 32 * 1024;

/// The option's name. Every error starts with it, and none repeats what a caller wrote.
#[derive(Clone, Copy)]
pub(super) struct CustomSettings(pub(super) &'static str);

impl CustomSettings {
    pub(super) fn requested(
        self,
        request: &AgentWrapperRunRequest,
    ) -> Result<Option<&Map<String, Value>>, AgentWrapperError> {
        let Some(value) = request.extensions.get(self.0) else {
            return Ok(None);
        };
        let settings = value
            .as_object()
            .ok_or_else(|| self.invalid("must be an object"))?;
        if value.to_string().len() > MAX_BYTES {
            return Err(self.invalid("must not be larger than 32 KiB"));
        }
        Ok(Some(settings))
    }

    pub(super) fn invalid(self, what: &str) -> AgentWrapperError {
        AgentWrapperError::InvalidRequest {
            message: format!("{} {what}", self.0),
        }
    }

    /// `name` comes from an agent's own list, never from the caller.
    pub(super) fn refused(self, name: &str) -> AgentWrapperError {
        self.invalid(&format!("must not set {name}"))
    }
}

pub(super) fn keys(value: &Value) -> impl Iterator<Item = &str> {
    let keys = value.as_object().into_iter().flat_map(Map::keys);
    keys.map(String::as_str)
}

/// Reads a name more widely than any agent does: case, spaces and `-` or `_` change nothing.
pub(super) fn same(refused: &str, name: &str) -> bool {
    let plain = |name: &str| -> Vec<u8> {
        let bytes = name.bytes().filter(u8::is_ascii_alphanumeric);
        bytes.map(|byte| byte.to_ascii_lowercase()).collect()
    };
    plain(refused) == plain(name)
}
