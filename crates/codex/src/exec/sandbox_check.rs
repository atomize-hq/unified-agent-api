//! Whether Codex's sandbox can start on this computer. Without one, every command of the model fails, and
//! `codex exec` still ends as a success.
use std::{collections::BTreeMap, ffi::OsStr, path::Path, process::Stdio, time::Duration};

use tokio::{io::AsyncReadExt, process::Command, sync::oneshot};

use crate::{process_custody::drive_child, CodexClient, CodexError, ExecProcessCustody};

/// It runs no model. The client's own limit is for the run and can be none at all.
const LIMIT: Duration = Duration::from_secs(30);

fn unavailable<T>(reason: impl Into<String>) -> Result<T, CodexError> {
    Err(CodexError::SandboxUnavailable {
        reason: reason.into(),
    })
}

impl CodexClient {
    /// Starts Codex's sandbox once, with `codex --version` in it, or on macOS `/usr/bin/true`:
    /// `codex sandbox --config sandbox_mode="workspace-write" -- <codex> --version`.
    ///
    /// Fails with [`CodexError::SandboxUnavailable`] when it does not start. Only for Linux and macOS:
    /// elsewhere this was never tested, so nothing is started and the answer is yes.
    pub async fn check_sandbox_with_custody(
        &self,
        env: &BTreeMap<String, String>,
        dir: &Path,
        custody: &ExecProcessCustody,
    ) -> Result<(), CodexError> {
        if !cfg!(any(target_os = "linux", target_os = "macos")) {
            return Ok(());
        }
        let binary = self.command_env.binary_path();
        // A caller's `codex` can be a script that writes something, which the sandbox refuses. Every Mac has this
        // program. Linux has none in a fixed place.
        let inside = match cfg!(target_os = "macos") {
            true => vec![OsStr::new("/usr/bin/true")],
            false => vec![binary.as_os_str(), OsStr::new("--version")],
        };
        let mut command = Command::new(binary);
        command
            .args([
                "sandbox",
                "--config",
                "sandbox_mode=\"workspace-write\"",
                "--",
            ])
            .args(inside)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .current_dir(dir);
        self.command_env.apply(&mut command)?;
        command.envs(env);

        let (child, owner) = custody.spawn_admitted(&mut command, binary).await?;
        let own_limit = Some(self.timeout).filter(|limit| !limit.is_zero() && *limit <= LIMIT);
        let (ready, _) = oneshot::channel();
        let task = tokio::spawn(drive_child(
            child,
            owner,
            None,
            false,
            Some(own_limit.unwrap_or(LIMIT)),
            true,
            false,
            ready,
            |mut stdout| async move { stdout.read_to_end(&mut Vec::new()).await.map(drop) },
        ));
        let mut dropped = custody.cancel_on_drop();
        let outcome = task.await.map_err(CodexError::Join)?;
        dropped.disarm();
        if outcome.timed_out {
            return match own_limit {
                Some(timeout) => Err(CodexError::Timeout { timeout }),
                None => unavailable("it did not start in time"),
            };
        }
        let status = outcome.status;
        let status = status.map_err(|source| CodexError::Wait { source })?;
        custody.ensure_open()?;
        if status.success() {
            return Ok(());
        }
        // Codex can also complain about a setting here, with its value. Only the words of `bwrap` are safe.
        let words = outcome.stderr.ok().flatten().unwrap_or_default();
        let words = String::from_utf8_lossy(&words);
        if words.contains("bubblewrap is unavailable") {
            return unavailable(
                "bwrap is not installed (package bubblewrap), and Codex's sandbox needs it",
            );
        }
        if words.contains("sandbox_apply: ") {
            return unavailable(
                "macOS refused to start it, as it does when the caller itself runs in a sandbox",
            );
        }
        let words = words.lines().find(|line| line.starts_with("bwrap: "));
        unavailable(match words {
            Some(words) => words.chars().take(200).collect(),
            None => "Codex's own test of it failed (details redacted)".to_string(),
        })
    }
}
