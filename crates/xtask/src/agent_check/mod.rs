//! `agent check <agent>`: runs the real CLI against a fake model server on this computer, and
//! reports each row of `docs/specs/agent-support-checklist.md`.
//!
//! Only `codex.rs`, `claude_code.rs` and their folders know an agent. A new agent is one more such file.

mod bench;
mod checks;
mod claude_code;
mod codex;
mod example;
mod home;
mod names;
mod outcomes;
mod parallel;
mod protection;
mod recordings;
mod report;
mod script;
mod server;
mod settings;
mod sub_agents;

use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use agent_api::AgentWrapperBackend;
use clap::{Args as ClapArgs, Subcommand};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{agent_registry::AgentRegistry, agent_update};
use bench::{Bench, Place, Unknown};
pub(crate) use names::compare as compare_setting_names;
use protection::Approval;
use report::Report;
use script::{Call, ModelRequest, Reply};
use server::HttpReply;

const KEY_ENV: &str = "UAA_CHECK_KEY";
const SECRET_KEY: &str = "sk-uaa-check-dummy-key";

#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    /// Run the real CLI against a fake model server and report the thirteen checklist rows.
    Check(CheckArgs),
    /// Bring an agent to a version: get it, check it, and have Codex repair what fails. Pushes nothing.
    Update(agent_update::UpdateArgs),
}

#[derive(Debug, ClapArgs)]
pub struct CheckArgs {
    /// The agent's id in the registry, such as `codex`.
    agent: String,
    /// Also replace the recordings of this version with what the CLI printed in this run.
    #[arg(long)]
    record: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BackendOptions {
    allow_mcp_write: bool,
    allow_external_sandbox: bool,
    allow_approval_hooks: bool,
}

/// What differs between agents.
/// The check of `Agent::may_change_in_home`.
pub(crate) const HOME_ADDITIONS: &str = "nothing is added to the user's home";

pub(crate) trait Agent: Sync {
    fn id(&self) -> &'static str;
    /// This computer, as the agent's `artifacts.lock.json` names it.
    fn target(&self) -> Option<&'static str>;
    /// Where the program is inside the downloaded archive.
    fn program(&self, target: &str) -> String;
    /// Two model names the CLI knows. The first is the one in the settings.
    fn models(&self) -> [&'static str; 2];
    fn write_settings(&self, place: &Place) -> io::Result<()>;
    /// What a settings file with these says. The values are plain ones.
    fn settings_text(&self, settings: &Value) -> String;
    /// The file with a project's instructions to the agent.
    fn instructions_file(&self) -> &'static str;
    /// The option for settings in the agent's own format, a harmless setting, and how a line starts
    /// that the model's server then gets and does not get otherwise.
    fn custom_settings(&self) -> (&'static str, Value, &'static str);
    /// The names of all settings this program knows, from the program itself. A name below a table has a
    /// dot. `home` is an empty folder, and `known` are names it probably has.
    fn setting_names(
        &self,
        program: &Path,
        home: &Path,
        known: &BTreeSet<&str>,
    ) -> Result<BTreeSet<String>, String>;
    /// The agent's `setting_names.txt`.
    fn sorted_setting_names(&self) -> &'static str;
    /// The settings file below a home or project folder.
    fn settings_file_in(&self, folder: &Path) -> PathBuf;
    /// What makes the bare CLI use the scenario's settings folder.
    fn settings_env(&self, place: &Place) -> (&'static str, PathBuf);
    fn backend(&self, place: &Place, options: BackendOptions) -> Arc<dyn AgentWrapperBackend>;
    /// Whether a launch with these arguments is a run, not a version or feature question.
    fn is_run(&self, arguments: &str) -> bool;
    fn mcp_list_arguments(&self) -> &'static [&'static str];
    /// `None` for anything but a model request.
    fn read_model_request(&self, target: &str, body: &Value) -> Option<ModelRequest>;
    fn write_model_reply(&self, reply: &Reply, round: usize) -> HttpReply;
    /// What the model says to use one tool and then give its answer, reply by reply.
    fn replies_with(&self, call: Call, answer: &str) -> Vec<Reply> {
        vec![script::call(call), script::say(answer)]
    }
    /// Saves hooks in the user's settings, trusted where the agent asks for that: event and command. The two
    /// events of the check have the same name on every agent.
    fn save_hooks(&self, world: &bench::World, hooks: &[(&str, String)]) -> Result<(), String>;
    /// Saves in the user's settings that the tools of the check's MCP server need no question.
    fn allow_mcp_tools(&self, world: &bench::World) -> Result<(), String>;
    /// Something that is refused at `level` unless a hook answers for the caller.
    fn needs_approval(&self, level: &str) -> Approval;
    /// One line of a made-up type for each place where the CLI's output has types.
    fn unknown_events(&self) -> &'static [Unknown];
    /// A line that is no valid JSON, on a route that goes on reading after one.
    fn broken_line(&self) -> Option<&'static Unknown>;
    /// The checks that need not pass on this computer, and why. A maintainer agreed to each one.
    fn not_claimed(&self) -> &'static [(&'static str, &'static str)];
    /// Whether this is one of the changes that `HOME_ADDITIONS` in `not_claimed` tells about.
    fn may_change_in_home(&self, _change: &home::Change) -> bool {
        false
    }
    /// Checks of features only this agent's wrapper has.
    fn own_checks(&self, bench: &Bench, report: &mut Report) -> Result<(), String>;
}

static AGENTS: [&dyn Agent; 2] = [&claude_code::ClaudeCode, &codex::Codex];

/// Exit code 0 when every row passed, 1 when one did not, 2 when the check could not run.
pub fn run(command: AgentCommand) -> i32 {
    let args = match command {
        AgentCommand::Check(args) => args,
        AgentCommand::Update(args) => return agent_update::run(&args),
    };
    match check(&args) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(error) => {
            eprintln!("agent check could not run: {error}");
            2
        }
    }
}

pub(crate) fn agent(id: &str) -> Result<&'static dyn Agent, String> {
    let mut agents = AGENTS.into_iter();
    agents.find(|agent| agent.id() == id).ok_or_else(|| {
        let known: Vec<_> = AGENTS.iter().map(|agent| agent.id()).collect();
        format!("no checks for `{id}` yet. Known: {}", known.join(", "))
    })
}

fn check(args: &CheckArgs) -> Result<bool, String> {
    let agent = agent(&args.agent)?;
    let repo = std::env::current_dir().map_err(|error| error.to_string())?;
    let real = repo.canonicalize().map_err(|error| error.to_string())?;
    if [
        "/tmp",
        "/private/tmp",
        "/var/folders",
        "/private/var/folders",
    ]
    .iter()
    .any(|temporary| real.starts_with(temporary))
    {
        // CLIs let commands write there by default, which would look like a missing protection.
        return Err("this checkout is in the temporary folder. Use one outside it".into());
    }
    let registry = AgentRegistry::load(&repo).map_err(|error| error.to_string())?;
    let entry = registry
        .find(agent.id())
        .ok_or("the agent is not in the registry")?;
    let manifests = repo.join(&entry.manifest_root);
    let version = read(&manifests.join("latest_validated.txt"))?;
    let version = version.trim();
    let folder = repo.join("target/agent-check");
    let program = pinned_program(agent, &manifests, version, &folder)?;
    // Before the environment goes, which cargo needs.
    let example = example::build(&repo)?;

    let root = tempfile::Builder::new()
        .prefix("run-")
        .tempdir_in(&folder)
        .map_err(|error| format!("create a run folder: {error}"))?;
    let temp = tempfile::Builder::new().prefix("uaa-").tempdir();
    let temp = temp.map_err(|error| format!("create a temporary folder: {error}"))?;
    let private = recordings::private_words(&repo, root.path(), temp.path());
    forget_environment(root.path());

    let bench = Bench::new(
        agent,
        program,
        root.path().to_path_buf(),
        temp.path().to_path_buf(),
    )?;
    let mut report = Report::default();
    checks::run(&bench, &mut report)?;
    example::run(&bench, &example, &mut report)?;
    checks::afterwards(&bench, &mut report);
    report.leave_out(agent.not_claimed());

    println!(
        "{} {version} on {} {}{}",
        entry.display_name,
        std::env::consts::OS,
        std::env::consts::ARCH,
        report.render()
    );
    let outside = bench.outside();
    if !outside.is_empty() {
        println!("\nRefused connections to: {}", outside.join(", "));
    }
    if args.record {
        let target = repo
            .join("crates/xtask/tests/recordings")
            .join(agent.id())
            .join(version);
        let count = recordings::write(&target, &bench.recorded(), &private)
            .map_err(|error| format!("write recordings: {error}"))?;
        println!("\nWrote {count} recordings.");
    }
    Ok(report.passed())
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("read {}: {error}", path.display()))
}

/// Credentials, proxies and settings of the person running this must not reach the CLI. The wrapper
/// passes its own environment on, so it goes here, before anything else runs.
fn forget_environment(root: &Path) {
    for (name, _) in std::env::vars_os() {
        std::env::remove_var(name);
    }
    std::env::set_var("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
    std::env::set_var("HOME", root);
    std::env::set_var("TMPDIR", root);
}

/// The release pinned in `artifacts.lock.json`, fetched on first use. The archive is compared with
/// the pin on every run, and the program is unpacked from it again.
pub(crate) fn pinned_program(
    agent: &dyn Agent,
    manifests: &Path,
    version: &str,
    folder: &Path,
) -> Result<PathBuf, String> {
    let target = agent.target().ok_or("no release for this computer")?;
    let lock: Value = serde_json::from_str(&read(&manifests.join("artifacts.lock.json"))?)
        .map_err(|error| format!("artifacts.lock.json: {error}"))?;
    let version_key = format!("{}_version", agent.id());
    let pin = lock["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|pin| pin[&version_key] == version && pin["target_triple"] == target)
        .ok_or_else(|| format!("no pinned {version} for {target}"))?;
    let text = |key: &str| pin[key].as_str().ok_or(format!("the pin has no {key}"));
    let folder = folder.join("bin").join(agent.id()).join(version);
    fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let archive = folder.join(text("asset_name")?);
    if !archive.exists() {
        download(text("download_url")?, &archive)?;
    }
    let bytes = fs::read(&archive).map_err(|error| error.to_string())?;
    if hex::encode(Sha256::digest(&bytes)) != text("sha256")? {
        return Err(format!(
            "{} is not the pinned release. It was not run. Delete it to fetch it again",
            archive.display()
        ));
    }
    tool(
        Command::new("tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(&folder),
    )?;
    Ok(folder.join(agent.program(target)))
}

/// Replaces `file` once all of it is there.
pub(crate) fn download(url: &str, file: &Path) -> Result<(), String> {
    eprintln!("Downloading {url}");
    let part = file.with_extension("part");
    let secure = ["--proto", "=https", "--proto-redir", "=https"];
    tool(
        Command::new("curl")
            .args(["--fail", "--location"])
            .args(secure)
            .args(["--silent", "--show-error", "--max-time", "900", "--output"])
            .args([part.as_os_str(), url.as_ref()]),
    )?;
    fs::rename(part, file).map_err(|error| error.to_string())
}

fn tool(command: &mut Command) -> Result<(), String> {
    let status = command.status();
    let status = status.map_err(|error| format!("{command:?}: {error}"))?;
    if status.success() {
        return Ok(());
    }
    Err(format!("{command:?}: {status}"))
}
