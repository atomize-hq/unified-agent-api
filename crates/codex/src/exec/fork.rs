//! `codex exec fork`: a new session that begins with everything said in another one.
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

use super::{streaming, ExecStream, ExecStreamControl, ExecStreamError};
use crate::{CliOverridesPatch, CodexClient, ConfigOverride, ExecProcessCustody};

/// Options configuring a streaming fork invocation.
#[derive(Clone, Debug)]
pub struct ForkRequest {
    /// The session to begin with, by its id or by the name a user gave it. It stays as it is. An unknown
    /// id or name fails.
    ///
    /// It becomes an argument of its own. Check one that comes from elsewhere: Codex reads one that starts
    /// with a dash as an option.
    pub session_id: String,
    pub prompt: Option<String>,
    pub ephemeral: bool,
    pub ignore_rules: bool,
    pub ignore_user_config: bool,
    pub idle_timeout: Option<Duration>,
    pub output_last_message: Option<PathBuf>,
    pub output_schema: Option<PathBuf>,
    pub json_event_log: Option<PathBuf>,
    pub overrides: CliOverridesPatch,
}

impl ForkRequest {
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            prompt: None,
            ephemeral: false,
            ignore_rules: false,
            ignore_user_config: false,
            idle_timeout: None,
            output_last_message: None,
            output_schema: None,
            json_event_log: None,
            overrides: CliOverridesPatch::default(),
        }
    }

    pub fn prompt(mut self, prompt: impl Into<String>) -> Self {
        self.prompt = Some(prompt.into());
        self
    }

    pub fn idle_timeout(mut self, idle_timeout: Duration) -> Self {
        self.idle_timeout = Some(idle_timeout);
        self
    }

    pub fn config_override(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        let config = ConfigOverride::new(key, value);
        self.overrides.config_overrides.push(config);
        self
    }
}

impl CodexClient {
    /// Streams structured events from `codex exec --json fork <id>`. The first one names the new session.
    pub async fn stream_fork(&self, request: ForkRequest) -> Result<ExecStream, ExecStreamError> {
        let control = self
            .stream_fork_with_env_overrides_control(request, &BTreeMap::new())
            .await?;
        Ok(ExecStream {
            events: control.events,
            completion: control.completion,
        })
    }

    /// The same with a termination handle. `env` is set for this process only.
    pub async fn stream_fork_with_env_overrides_control(
        &self,
        request: ForkRequest,
        env: &BTreeMap<String, String>,
    ) -> Result<ExecStreamControl, ExecStreamError> {
        let custody = ExecProcessCustody::new();
        self.stream_fork_with_env_overrides_custody(request, env, &custody)
            .await
    }

    /// Starts a fork under the same checked custody contract as exec and resume.
    pub async fn stream_fork_with_env_overrides_custody(
        &self,
        request: ForkRequest,
        env: &BTreeMap<String, String>,
        custody: &ExecProcessCustody,
    ) -> Result<ExecStreamControl, ExecStreamError> {
        let env: Vec<_> = env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        streaming::stream_fork(self, request, &env, custody).await
    }
}
