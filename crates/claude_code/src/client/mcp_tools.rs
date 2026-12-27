//! Which MCP tools of a run only read, as their servers say.
//!
//! Only the servers know, so this starts all servers of the run, asks, and ends them again. The run starts
//! them once more.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    sync::oneshot,
    time,
};

use super::{
    before_run::{with, QUESTION_LIMIT},
    ClaudeClient,
};
use crate::{
    commands::print::{ClaudeInputFormat, ClaudeOutputFormat, ClaudePrintRequest},
    process_custody::{drive_child, StderrMode},
    until_exit::UntilExit,
    ClaudeCodeError, ClaudeProcessCustody,
};

/// A server that has not answered by then is late, and none of its tools is in the answer.
const SERVERS_LIMIT: Duration = Duration::from_secs(10);
const PAUSE: Duration = Duration::from_millis(50);

impl ClaudeClient {
    /// The names of the MCP tools of a run with `request` whose server says that they only read, and does
    /// not call them destructive. They are the exact names, as a permission rule has them.
    ///
    /// It starts the servers of the run, with its settings, folder and environment, and ends them. Without a
    /// server nothing is started. No model and no hook runs. The tools of a server that fails or is late are
    /// left out.
    pub async fn read_only_mcp_tools_with_custody(
        &self,
        request: &ClaudePrintRequest,
        custody: &ClaudeProcessCustody,
    ) -> Result<Vec<String>, ClaudeCodeError> {
        if !self.may_have_mcp_servers(request) {
            return Ok(Vec::new());
        }
        custody.ensure_open()?;
        self.ensure_home_prepared()?;
        let mut question = request
            .clone()
            .no_prompt()
            .input_format(ClaudeInputFormat::StreamJson)
            .output_format(ClaudeOutputFormat::StreamJson)
            .no_session_persistence(true)
            .managed_settings(with(
                request.managed_settings.as_deref(),
                "allowManagedHooksOnly",
            )?)
            .settings(with(request.settings.as_deref(), "disableAllHooks")?);
        question.stdin = None;

        let mut command = self.command(question.argv());
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let program = PathBuf::from(command.as_std().get_program());
        let (mut child, mut owner) = custody.spawn_admitted(&mut command, &program).await?;
        owner.nothing_stays();
        let stdin = child.stdin.take();
        let own_limit = self.timeout.filter(|limit| *limit <= QUESTION_LIMIT);
        let (ready, _) = oneshot::channel();
        let task = tokio::spawn(drive_child(
            child,
            owner,
            None,
            true,
            Some(own_limit.unwrap_or(QUESTION_LIMIT)),
            StderrMode::Capture { mirror: false },
            ready,
            move |stdout| async move { Ok(ask(stdin, stdout).await) },
        ));
        let mut dropped = custody.cancel_on_drop();
        let outcome = task
            .await
            .map_err(|error| ClaudeCodeError::Join(error.to_string()))?;
        dropped.disarm();
        custody.ensure_open()?;
        if let Some(timeout) = own_limit.filter(|_| outcome.timed_out) {
            return Err(ClaudeCodeError::Timeout { timeout });
        }
        let servers = outcome.stdout.ok().flatten().unwrap_or_default();
        Ok(names_that_only_read(&servers))
    }

    /// Whether the run could have an MCP server, from files only. In doubt, yes.
    fn may_have_mcp_servers(&self, request: &ClaudePrintRequest) -> bool {
        if request.mcp_config.is_some() || !request.plugin_dirs.is_empty() {
            return true;
        }
        if request.strict_mcp_config {
            return false;
        }
        let Some(config) = self.config_dir() else {
            return true;
        };
        let sources = request.setting_sources.as_deref();
        let counts = |source| sources.map_or(true, |all| all.split(',').any(|one| one == source));

        let plugins = config.join("plugins/installed_plugins.json");
        let mut files = vec![(plugins, &["/plugins"][..])];
        // The first one is where older versions had it, and it still counts.
        let mut state = vec![config.join(".config.json"), config.join(".claude.json")];
        if self.variable(crate::home::CONFIG_DIR_ENV).is_none() {
            state.extend(self.home_dir().map(|home| home.join(".claude.json")));
        }
        for file in state {
            if counts("local") && any_project_has(&file) {
                return true;
            }
            files.push((file, &["/mcpServers", "/claudeAiMcpEverConnected"][..]));
        }
        if counts("project") {
            let folder = self.absolute_working_dir().unwrap_or_default();
            let folders = folder.ancestors().map(|folder| folder.join(".mcp.json"));
            files.extend(folders.map(|file| (file, &["/mcpServers"][..])));
        }
        administrators_folder().exists() || files.iter().any(|(file, parts)| has(file, parts))
    }
}

fn administrators_folder() -> &'static Path {
    Path::new(match std::env::consts::OS {
        "macos" => "/Library/Application Support/ClaudeCode",
        "windows" => r"C:\Program Files\ClaudeCode",
        _ => "/etc/claude-code",
    })
}

/// `Null` for a file that is not there, and nothing for one that cannot be read.
fn read(file: &Path) -> Option<Value> {
    match std::fs::read(file) {
        Ok(text) => serde_json::from_slice(&text).ok(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(Value::Null),
        Err(_) => None,
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(list) => list.is_empty(),
        Value::Object(entries) => entries.is_empty(),
        _ => false,
    }
}

fn has(file: &Path, parts: &[&str]) -> bool {
    let Some(content) = read(file) else {
        return true;
    };
    let mut found = parts.iter().filter_map(|part| content.pointer(part));
    found.any(|part| !is_empty(part))
}

fn any_project_has(file: &Path) -> bool {
    let Some(content) = read(file) else {
        return true;
    };
    let projects = content["projects"].as_object().into_iter().flatten();
    projects
        .into_iter()
        .any(|(_, project)| !is_empty(&project["mcpServers"]))
}

/// The last answer in time, with every server that has one.
async fn ask(stdin: Option<ChildStdin>, stdout: UntilExit<ChildStdout>) -> Vec<Value> {
    let mut servers = Vec::new();
    let mut lines = BufReader::new(stdout).lines();
    if let Some(mut stdin) = stdin {
        let asked = async {
            loop {
                let question = json!({"type": "control_request", "request_id": "servers",
                    "request": {"subtype": "mcp_status"}});
                stdin.write_all(format!("{question}\n").as_bytes()).await?;
                stdin.flush().await?;
                loop {
                    let Some(line) = lines.next_line().await? else {
                        return Ok::<_, std::io::Error>(());
                    };
                    let mut answer: Value = serde_json::from_str(&line).unwrap_or_default();
                    if answer["type"] != "control_response" {
                        continue;
                    }
                    let Value::Array(now) = answer["response"]["response"]["mcpServers"].take()
                    else {
                        return Ok(());
                    };
                    servers = now;
                    break;
                }
                if servers.iter().all(|server| server["status"] != "pending") {
                    return Ok(());
                }
                time::sleep(PAUSE).await;
            }
        };
        let _ = time::timeout(SERVERS_LIMIT, asked).await;
        // The program ends when its input does.
    }
    let _ = lines.into_inner().read_to_end(&mut Vec::new()).await;
    servers
}

fn names_that_only_read(servers: &[Value]) -> Vec<String> {
    let mut found: BTreeMap<String, bool> = BTreeMap::new();
    let mut unknown = Vec::new();
    for server in servers {
        let name = server["name"].as_str().unwrap_or_default();
        let start = format!("mcp__{}__", in_a_rule(name));
        if server["status"] != "connected" {
            unknown.push(start);
            continue;
        }
        for tool in server["tools"].as_array().into_iter().flatten() {
            let Some(name) = tool["name"].as_str() else {
                continue;
            };
            let says = |hint: &str| tool["annotations"][hint] == true;
            let only_reads = says("readOnly") && !says("destructive");
            // Two tools can have one name in a rule. It counts for both.
            let name = format!("{start}{}", in_a_rule(name));
            *found.entry(name).or_insert(true) &= only_reads;
        }
    }
    found.retain(|name, only_reads| {
        *only_reads && !unknown.iter().any(|start| name.starts_with(start))
    });
    found.into_keys().collect()
}

/// How Claude Code writes the name of a server or a tool.
fn in_a_rule(name: &str) -> String {
    // JavaScript counts a letter outside the basic plane as two.
    let units = name.encode_utf16().map(|unit| {
        let letter = char::from_u32(u32::from(unit));
        letter.filter(|letter| letter.is_ascii_alphanumeric() || matches!(letter, '-' | '_'))
    });
    let written: String = units.map(|letter| letter.unwrap_or('_')).collect();
    if !name.starts_with("claude.ai ") {
        return written;
    }
    let parts: Vec<_> = written.split('_').filter(|part| !part.is_empty()).collect();
    parts.join("_")
}

#[cfg(test)]
#[path = "tests/mcp_tools.rs"]
mod tests;
