//! Runs one agent through the shared API in throwaway folders, and says what a caller saw.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    future::Future,
    path::{Path, PathBuf},
    pin::pin,
    process::Command,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use agent_api::{
    AgentWrapperBackendOptions, AgentWrapperCompletion, AgentWrapperError, AgentWrapperErrorReason,
    AgentWrapperEvent, AgentWrapperEventKind, AgentWrapperGateway, AgentWrapperKind,
    AgentWrapperRunRequest, AgentWrapperUsage,
};
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::time::Instant;

use super::{
    recordings::{self, Recording},
    script::{say, ModelRequest, Script},
    server::Server,
    Agent, BackendOptions, KEY_ENV, SECRET_KEY,
};

mod launcher;
use launcher::{names, signal, write_launcher};

/// No scenario needs more than a few seconds. A run still going after this is a failure.
const RUN_LIMIT: Duration = Duration::from_secs(45);
/// How long a finished run may take to leave no process behind.
const SETTLE_LIMIT: Duration = Duration::from_secs(8);

pub const MODEL: &str = "agent_api.config.model.v1";
pub const ADD_DIRS: &str = "agent_api.exec.add_dirs.v1";
pub const RESUME: &str = "agent_api.session.resume.v1";
pub const FORK: &str = "agent_api.session.fork.v1";
pub const EFFORT: &str = "agent_api.config.effort.v1";
pub const SAFETY_LEVEL: &str = "agent_api.exec.safety_level.v1";
pub const SANDBOX_UNAVAILABLE: &str = "agent_api.exec.sandbox_unavailable.v1";
pub const APPROVAL_HOOKS: &str = "agent_api.exec.approval_hooks.v1";
pub const PROJECT_SETTINGS: &str = "agent_api.exec.project_settings.v1";

/// What the session was told that a fork begins with.
pub const SOURCE_PROMPT: &str = "remember KIWI";

/// The ways a caller can start a run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Route {
    Run,
    /// A run that begins with everything said in a session that this check made for it.
    Fork,
}

impl Route {
    pub const ALL: [Self; 2] = [Self::Run, Self::Fork];

    pub fn name(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Fork => "fork",
        }
    }

    /// How many runs its first session holds. A fork has that of its source too.
    pub fn first_runs(self) -> u64 {
        match self {
            Self::Run => 1,
            Self::Fork => 2,
        }
    }
}

/// The folders and addresses of one scenario.
pub struct Place {
    /// Runs the real CLI after noting its arguments, and keeps a copy of its output.
    pub launcher: PathBuf,
    /// Stands for the user's own home. Nothing may change here.
    pub home: PathBuf,
    /// The agent's settings folder for this scenario.
    pub settings: PathBuf,
    pub work: PathBuf,
    /// Outside the working folder.
    pub extra: PathBuf,
    pub server_url: String,
    log: PathBuf,
    temp: PathBuf,
}

/// A line of a type no CLI has, added to the output of a real run.
///
/// This is the only invented output in the check: a real CLI cannot be made to print an event that
/// does not exist. It is a copy of a line of the same run with its type changed, so that nothing
/// else about it is unusual. Recordings are taken before it is added and never hold it.
pub struct Unknown {
    pub route: Route,
    pub what: &'static str,
    /// The first line with this text is the one to copy, and the new line comes right after it.
    pub after: &'static str,
    /// What to replace in the copy.
    pub changes: &'static [(&'static str, &'static str)],
}

/// The made-up type's name, in any spelling an agent needs.
pub const UNKNOWN_NAME: &str = "uaa_check_unknown";

pub struct Launch {
    pub pid: String,
    pub arguments: String,
}

/// When to interrupt a run that is under way.
#[derive(Clone, Debug)]
pub enum When {
    /// The model has the request and is not answering.
    ModelIsSilent,
    FileExists(PathBuf),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Interrupt {
    Cancel,
    KillCli,
    DropHandle,
}

pub struct Ask {
    route: Route,
    request: AgentWrapperRunRequest,
    options: BackendOptions,
    interrupt: Option<(Interrupt, When)>,
    /// How long the caller waits before it reads the first event.
    read_after: Duration,
    /// Has the shared API create the agent from its name alone.
    by_name: bool,
}

impl Ask {
    pub fn new(route: Route, prompt: &str) -> Self {
        Self {
            route,
            request: AgentWrapperRunRequest {
                prompt: prompt.into(),
                ..AgentWrapperRunRequest::default()
            },
            options: BackendOptions::default(),
            interrupt: None,
            read_after: Duration::ZERO,
            by_name: false,
        }
    }

    pub fn by_name(mut self) -> Self {
        self.by_name = true;
        self
    }

    pub fn with(mut self, key: &str, value: Value) -> Self {
        self.request.extensions.insert(key.into(), value);
        self
    }

    /// Begins with the session `World::source` made, if there is one.
    pub fn after(self, source: Option<&String>) -> Self {
        match source {
            Some(id) => self.with(FORK, json!({"selector": "id", "id": id})),
            None => self,
        }
    }

    pub fn env(mut self, key: &str, value: &str) -> Self {
        self.request.env.insert(key.into(), value.into());
        self
    }

    pub fn folder(mut self, folder: &Path) -> Self {
        self.request.working_dir = Some(folder.into());
        self
    }

    pub fn timeout(mut self, limit: Duration) -> Self {
        self.request.timeout = Some(limit);
        self
    }

    pub fn read_after(mut self, wait: Duration) -> Self {
        self.read_after = wait;
        self
    }

    pub fn options(mut self, options: BackendOptions) -> Self {
        self.options = options;
        self
    }

    pub fn interrupt(mut self, how: Interrupt, when: When) -> Self {
        self.interrupt = Some((how, when));
        self
    }
}

/// What the caller saw, plus what the CLI and the model server saw.
#[derive(Default)]
pub struct Seen {
    pub events: Vec<AgentWrapperEvent>,
    /// `None` only when the run did not end, or the handle was dropped.
    pub completion: Option<Result<AgentWrapperCompletion, AgentWrapperError>>,
    /// Events that came after the completion. The shared API promises none.
    pub late: usize,
    pub launched: usize,
    pub requests: Vec<ModelRequest>,
    pub took: Duration,
    /// Processes of this run that were still alive after it ended.
    pub leftovers: Vec<String>,
}

impl Seen {
    pub fn succeeded(&self) -> bool {
        matches!(&self.completion, Some(Ok(done)) if done.status.success() && done.lost_events == 0)
    }

    pub fn reason(&self) -> Option<AgentWrapperErrorReason> {
        match &self.completion {
            Some(Err(AgentWrapperError::Backend { reason, .. })) => Some(*reason),
            _ => None,
        }
    }

    /// The run in the words a caller can read: how it ended, and the last error event.
    pub fn ending(&self) -> String {
        let ended = match &self.completion {
            None => "did not end".to_string(),
            Some(Ok(done)) if done.lost_events > 0 => {
                format!(
                    "ended with {} and lost {} events",
                    done.status, done.lost_events
                )
            }
            Some(Ok(done)) if done.status.success() => "succeeded".to_string(),
            Some(Ok(done)) => format!("ended with {}", done.status),
            Some(Err(AgentWrapperError::Backend { message, reason })) => {
                format!("failed as {reason:?}: \"{message}\"")
            }
            Some(Err(error)) => format!("error \"{error}\""),
        };
        match self.errors().last() {
            Some(message) => format!("{ended}, last error event \"{message}\""),
            None => ended,
        }
    }

    pub fn errors(&self) -> impl Iterator<Item = &str> {
        self.of(AgentWrapperEventKind::Error)
            .map(|event| event.message.as_deref().unwrap_or("no message"))
    }

    pub fn of(&self, kind: AgentWrapperEventKind) -> impl Iterator<Item = &AgentWrapperEvent> {
        self.events.iter().filter(move |event| event.kind == kind)
    }

    pub fn text(&self) -> String {
        self.joined(AgentWrapperEventKind::TextOutput)
    }

    /// Streamed text comes in pieces, cut anywhere.
    pub fn joined(&self, kind: AgentWrapperEventKind) -> String {
        self.of(kind)
            .filter_map(|event| event.text.as_deref())
            .collect()
    }

    pub fn final_text(&self) -> Option<&str> {
        match &self.completion {
            Some(Ok(done)) => done.final_text.as_deref(),
            _ => None,
        }
    }

    pub fn usage(&self) -> Option<AgentWrapperUsage> {
        match &self.completion {
            Some(Ok(done)) => done.usage,
            _ => None,
        }
    }

    pub fn session_id(&self) -> Option<String> {
        let completed = match &self.completion {
            Some(Ok(done)) => done.data.as_ref(),
            _ => None,
        };
        completed
            .into_iter()
            .chain(self.events.iter().filter_map(|event| event.data.as_ref()))
            .find_map(|data| data["session"]["id"].as_str().map(str::to_string))
    }

    /// Everything the caller was given, as text to search.
    pub fn everything(&self) -> String {
        let mut all: Vec<String> = self.events.iter().map(event_text).collect();
        all.push(match &self.completion {
            Some(Ok(done)) => format!("{:?} {}", done.final_text, json!(done.data)),
            Some(Err(error)) => error.to_string(),
            None => String::new(),
        });
        all.join("\n")
    }

    pub fn tool_outputs(&self) -> String {
        let outputs = self.requests.iter().flat_map(ModelRequest::tool_outputs);
        outputs.collect::<Vec<_>>().join("\n")
    }
}

pub fn event_text(event: &AgentWrapperEvent) -> String {
    json!([event.channel, event.text, event.message, event.data]).to_string()
}

pub(super) fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Bench {
    pub agent: &'static dyn Agent,
    binary: PathBuf,
    root: PathBuf,
    /// For the CLI's own temporary files. Its path is short, because sockets go there.
    temp: PathBuf,
    runtime: tokio::runtime::Runtime,
    outside: Mutex<BTreeSet<String>>,
    /// Every run's caller-visible text, for the check that no secret is in it.
    given: Mutex<Vec<(String, String)>>,
    /// What each run said of events nobody knows, except the made-up ones.
    unknown: Mutex<BTreeSet<(&'static str, String)>>,
    changed_homes: Mutex<BTreeSet<String>>,
    recorded: Mutex<Vec<Recording>>,
}

impl Bench {
    pub fn new(
        agent: &'static dyn Agent,
        binary: PathBuf,
        root: PathBuf,
        temp: PathBuf,
    ) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|error| format!("start the async runtime: {error}"))?;
        Ok(Self {
            agent,
            binary,
            root,
            temp,
            runtime,
            outside: Mutex::default(),
            given: Mutex::default(),
            unknown: Mutex::default(),
            changed_homes: Mutex::default(),
            recorded: Mutex::default(),
        })
    }

    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.runtime.block_on(future)
    }

    pub fn program(&self) -> &Path {
        &self.binary
    }

    /// An empty folder for a check without a scenario.
    pub fn folder(&self, name: &str) -> Result<PathBuf, String> {
        let folder = self.root.join(name);
        let made = fs::create_dir(&folder);
        made.map_err(|error| format!("{}: {error}", folder.display()))?;
        Ok(folder)
    }

    pub fn outside(&self) -> Vec<String> {
        locked(&self.outside).iter().cloned().collect()
    }

    pub fn given(&self) -> Vec<(String, String)> {
        locked(&self.given).clone()
    }

    /// Whatever the CLI prints that arrives as unknown on this route.
    pub fn unknown(&self, route: Route) -> Vec<String> {
        let unknown = locked(&self.unknown);
        let here = unknown.iter().filter(|(name, _)| *name == route.name());
        here.map(|(_, what)| what.clone()).collect()
    }

    /// What runs added, changed or took away in the user's own home.
    pub fn changed_homes(&self) -> BTreeSet<String> {
        locked(&self.changed_homes).clone()
    }

    pub fn recorded(&self) -> Vec<Recording> {
        locked(&self.recorded).clone()
    }

    pub fn world(&self, name: &str, scripts: Vec<Script>) -> Result<World<'_>, String> {
        World::new(self, name, scripts).map_err(|error| format!("prepare `{name}`: {error}"))
    }

    /// One scenario that needs a single run.
    pub fn one(&self, name: &str, scripts: Vec<Script>, ask: Ask) -> Result<Seen, String> {
        let name = format!("{}-{name}", ask.route.name());
        let world = self.world(&name, scripts)?;
        Ok(world.run(ask))
    }
}

enum Create {
    /// With the agent's own backend type.
    Own(BackendOptions),
    Named(AgentWrapperBackendOptions),
}

pub struct World<'a> {
    bench: &'a Bench,
    name: String,
    pub place: Place,
    server: Server,
    home_before: BTreeMap<PathBuf, Vec<u8>>,
}

impl<'a> World<'a> {
    fn new(bench: &'a Bench, name: &str, mut scripts: Vec<Script>) -> std::io::Result<Self> {
        // Otherwise a script for another prompt answers, if a word of it is in the CLI's own instructions.
        scripts.push(Script::new(SOURCE_PROMPT, vec![say("ok")]));
        let root = bench.root.join(name);
        // Two scenarios in one folder would see each other's files.
        fs::create_dir(&root)?;
        let folder = |name: &str| {
            let path = root.join(name);
            fs::create_dir_all(&path).map(|()| path)
        };
        let server = Server::start(bench.agent, scripts)?;
        let place = Place {
            launcher: root.join("launch"),
            home: folder("home")?,
            settings: folder("settings")?,
            work: folder("work")?,
            extra: folder("extra")?,
            log: folder("log")?,
            temp: tempfile::tempdir_in(&bench.temp)?.keep(),
            server_url: server.url(),
        };
        // Its own project, so that no agent reads this repository's instructions.
        run_tool(Command::new("git").args(["init", "-q"]).arg(&place.work))?;
        // The user's own settings name a model nobody asked for. Using it would show.
        let own = bench.agent.settings_file_in(&place.home);
        if let Some(parent) = own.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(
            own,
            bench
                .agent
                .settings_text(&json!({"model": "users-own-model"})),
        )?;
        bench.agent.write_settings(&place)?;
        write_launcher(&place, &bench.binary, None)?;
        let home_before = snapshot(&place.home)?;
        Ok(Self {
            bench,
            name: name.into(),
            place,
            server,
            home_before,
        })
    }

    /// Replaces the process environment's user values. The key is a dummy.
    pub fn env(&self) -> BTreeMap<String, String> {
        let path = |path: &Path| path.display().to_string();
        let proxy = &self.place.server_url;
        [
            ("HOME", path(&self.place.home)),
            ("TMPDIR", path(&self.place.temp)),
            (KEY_ENV, SECRET_KEY.to_string()),
            // Anything not on this computer goes to the fake server, which refuses and notes it.
            ("HTTPS_PROXY", proxy.clone()),
            ("HTTP_PROXY", proxy.clone()),
            ("ALL_PROXY", proxy.clone()),
            ("NO_PROXY", "127.0.0.1,localhost".to_string()),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect()
    }

    /// From now on, runs of this scenario print this line too.
    pub fn add_unknown(&self, unknown: &Unknown) -> Result<(), String> {
        write_launcher(&self.place, &self.bench.binary, Some(unknown))
            .map_err(|error| format!("write the launcher: {error}"))
    }

    /// Whether the line was really printed.
    pub fn unknown_was_added(&self) -> bool {
        self.place.log.join("added").exists()
    }

    /// Asks the real CLI directly, without the wrapper.
    pub fn cli(&self, arguments: &[&str]) -> Result<String, String> {
        let output = self.cli_command().args(arguments).output();
        let output = output.map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(format!("{arguments:?} ended with {}", output.status));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// The real CLI as this scenario runs it, without the wrapper.
    pub fn cli_command(&self) -> Command {
        let mut command = Command::new(&self.bench.binary);
        command
            .envs(self.env())
            .envs([self.bench.agent.settings_env(&self.place)])
            .current_dir(&self.place.work);
        command
    }

    pub fn launches(&self) -> Vec<Launch> {
        let log = fs::read_to_string(self.place.log.join("launches")).unwrap_or_default();
        log.lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(pid, arguments)| Launch {
                pid: pid.into(),
                arguments: arguments.into(),
            })
            .collect()
    }

    /// What the model was asked, by all runs so far.
    pub fn requests(&self) -> Vec<ModelRequest> {
        self.server.requests()
    }

    pub fn mcp_sign_ins(&self) -> Vec<String> {
        self.server.mcp_sign_ins()
    }

    pub fn backend(
        &self,
        options: BackendOptions,
    ) -> std::sync::Arc<dyn agent_api::AgentWrapperBackend> {
        self.bench.agent.backend(&self.place, options)
    }

    /// This scenario in the words of the shared API: its program and its own settings folder.
    fn shared_options(&self) -> AgentWrapperBackendOptions {
        AgentWrapperBackendOptions {
            binary: Some(self.place.launcher.clone()),
            home: Some(self.place.settings.clone()),
            default_working_dir: Some(self.place.work.clone()),
            env: self.env(),
            ..AgentWrapperBackendOptions::default()
        }
    }

    /// The session that a run of this kind begins with, for a check that must not see its making.
    pub fn source(&self, route: Route) -> Result<Option<String>, String> {
        if route == Route::Run {
            return Ok(None);
        }
        let seen = self.run(Ask::new(Route::Run, SOURCE_PROMPT));
        let id = seen.session_id();
        id.map(Some)
            .ok_or_else(|| format!("no session to fork; the run {}", seen.ending()))
    }

    pub fn run(&self, mut ask: Ask) -> Seen {
        let told = |ask: &Ask, key| ask.request.extensions.contains_key(key);
        if ask.route == Route::Fork && !told(&ask, FORK) && !told(&ask, RESUME) {
            let Some(id) = self.run(Ask::new(Route::Run, SOURCE_PROMPT)).session_id() else {
                // No run at all passes for no kind of result.
                return Seen::default();
            };
            ask = ask.with(FORK, json!({"selector": "id", "id": id}));
        }
        let launches_before = self.launches().len();
        let requests_before = self.server.requests().len();
        let Ask {
            route,
            mut request,
            options,
            interrupt,
            read_after,
            by_name,
        } = ask;
        let folder = || self.place.work.clone();
        request.working_dir.get_or_insert_with(folder);
        for (key, value) in self.env() {
            request.env.entry(key).or_insert(value);
        }
        let backend = if by_name {
            Create::Named(self.shared_options())
        } else {
            Create::Own(options)
        };
        if by_name {
            // Holds even if the shared API ignored the options: never the user's own settings and sign-in.
            let (key, folder) = self.bench.agent.settings_env(&self.place);
            request.env.insert(key.into(), folder.display().to_string());
        }
        let started = Instant::now();
        let mut seen = Seen::default();
        self.bench
            .block_on(self.follow(request, backend, interrupt, read_after, &mut seen));
        seen.took = started.elapsed();
        let launches = self.launches().split_off(launches_before);
        seen.leftovers = self.settle(&launches);
        seen.launched = launches.len();
        seen.requests = self.server.requests().split_off(requests_before);
        locked(&self.bench.given).push((self.name.clone(), seen.everything()));
        // A run with a line added on purpose shows that line, and proves nothing about the CLI.
        if !self.unknown_was_added() {
            let unknown = seen.of(AgentWrapperEventKind::Unknown).map(|event| {
                let what = event.message.as_deref().unwrap_or("without a name");
                (route.name(), format!("{what} (in {})", self.name))
            });
            locked(&self.bench.unknown).extend(unknown);
        }
        seen
    }

    async fn follow(
        &self,
        request: AgentWrapperRunRequest,
        backend: Create,
        interrupt: Option<(Interrupt, When)>,
        read_after: Duration,
        seen: &mut Seen,
    ) {
        let deadline = Instant::now() + RUN_LIMIT;
        let kind = match AgentWrapperKind::new(self.bench.agent.id()) {
            Ok(kind) => kind,
            Err(error) => return seen.completion = Some(Err(error)),
        };
        let mut gateway = AgentWrapperGateway::new();
        let registered = match backend {
            Create::Own(options) => gateway.register(self.backend(options)),
            Create::Named(options) => gateway.register_by_name(&kind, options),
        };
        if let Err(error) = registered {
            return seen.completion = Some(Err(error));
        }
        // Cancelling needs the control entry point. Everything else uses the plain one.
        let wants_cancel = matches!(interrupt, Some((Interrupt::Cancel, _)));
        let start = async {
            if wants_cancel {
                let control = gateway.run_control(&kind, request).await?;
                Ok((control.handle, Some(control.cancel)))
            } else {
                Ok((gateway.run(&kind, request).await?, None))
            }
        };
        let (handle, cancel) = match tokio::time::timeout_at(deadline, start).await {
            Ok(Ok(started)) => started,
            Ok(Err(error)) => return seen.completion = Some(Err(error)),
            Err(_) => return,
        };
        tokio::time::sleep(read_after).await;
        let mut events = handle.events;
        let mut completion = handle.completion;
        let mut open = true;
        let mut waiting = interrupt;
        let mut end = pin!(tokio::time::sleep_until(deadline));
        while open || seen.completion.is_none() {
            tokio::select! {
                event = events.next(), if open => match event {
                    Some(event) => {
                        seen.late += usize::from(seen.completion.is_some());
                        seen.events.push(event);
                    }
                    None => open = false,
                },
                done = &mut completion, if seen.completion.is_none() => {
                    seen.completion = Some(done);
                }
                () = &mut end => return,
                () = tokio::time::sleep(Duration::from_millis(40)), if waiting.is_some() => {
                    let now = waiting.as_ref().is_some_and(|(_, when)| self.is_time(when));
                    let Some((how, _)) = (if now { waiting.take() } else { None }) else {
                        continue;
                    };
                    match (how, &cancel) {
                        (Interrupt::Cancel, Some(cancel)) => cancel.cancel(),
                        (Interrupt::Cancel, None) => {}
                        (Interrupt::KillCli, _) => {
                            if let Some(last) = self.launches().last() {
                                signal("-KILL", &last.pid);
                            }
                        }
                        (Interrupt::DropHandle, _) => return,
                    }
                }
            }
        }
    }

    fn is_time(&self, when: &When) -> bool {
        match when {
            When::ModelIsSilent => self.server.hanging() > 0,
            // A second later, so that news of the command had time to reach the caller.
            When::FileExists(path) => fs::metadata(path)
                .and_then(|file| file.modified())
                .is_ok_and(|made| made.elapsed().is_ok_and(|age| age > Duration::from_secs(1))),
        }
    }

    /// Waits for the CLI and everything it started to go, then stops and names what did not.
    fn settle(&self, launches: &[Launch]) -> Vec<String> {
        let started = Instant::now();
        loop {
            let alive = self.alive(launches);
            if alive.is_empty() || started.elapsed() > SETTLE_LIMIT {
                for (pid, _) in &alive {
                    signal("-KILL", pid);
                }
                return alive.into_iter().map(|(_, command)| command).collect();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The launched processes by id, and any other whose command names this scenario's folder.
    fn alive(&self, launches: &[Launch]) -> Vec<(String, String)> {
        let root = self.bench.root.join(&self.name).display().to_string();
        let Ok(output) = Command::new("ps").args(["-axo", "pid=,command="]).output() else {
            return vec![(String::new(), "ps did not run".into())];
        };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.trim_start().split_once(' '))
            .filter(|(pid, command)| {
                names(command, &root) || launches.iter().any(|launch| launch.pid == *pid)
            })
            .filter(|(_, command)| !command.contains("/log/output."))
            .map(|(pid, command)| {
                let command = command
                    .replace(&root, "<scenario>")
                    .replace(&self.bench.binary.display().to_string(), "<the CLI>");
                (pid.to_string(), command.chars().take(90).collect())
            })
            .collect()
    }

    /// What each run of this scenario printed, in order.
    fn recordings(&self) -> Vec<Recording> {
        let launches = self.launches().into_iter();
        let runs = launches.filter(|launch| self.bench.agent.is_run(&launch.arguments));
        runs.take(recordings::runs_kept(&self.name))
            .enumerate()
            .filter_map(|(at, launch)| {
                let file = self.place.log.join(format!("output.{}", launch.pid));
                Some(Recording {
                    name: match at {
                        0 => self.name.clone(),
                        _ => format!("{}-{}", self.name, at + 1),
                    },
                    arguments: launch.arguments,
                    output: fs::read_to_string(file).ok()?,
                })
            })
            .collect()
    }
}

impl Drop for World<'_> {
    fn drop(&mut self) {
        locked(&self.bench.outside).extend(self.server.outside());
        if recordings::kept(&self.name) {
            let recordings = self.recordings();
            locked(&self.bench.recorded).extend(recordings);
        }
        let changed = home_changes(&self.place.home, &self.home_before);
        locked(&self.bench.changed_homes).extend(changed);
    }
}

fn run_tool(command: &mut Command) -> std::io::Result<()> {
    let status = command.status()?;
    if status.success() {
        return Ok(());
    }
    Err(std::io::Error::other(format!("{command:?}: {status}")))
}

/// An empty `.cache` is no change: some CLIs make it on Linux and leave it unused. `remove_dir` takes
/// away nothing but an empty folder, so a file, a link or a `.cache` in use still counts.
fn home_changes(home: &Path, before: &BTreeMap<PathBuf, Vec<u8>>) -> Vec<String> {
    let _ = fs::remove_dir(home.join(".cache"));
    let after = match snapshot(home) {
        Ok(after) => after,
        Err(error) => return vec![format!("the home can no longer be read: {error}")],
    };
    let paths: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    paths
        .into_iter()
        .filter(|path| before.get(*path) != after.get(*path))
        .map(|path| {
            path.strip_prefix(home)
                .unwrap_or(path)
                .display()
                .to_string()
        })
        .collect()
}

fn snapshot(folder: &Path) -> std::io::Result<BTreeMap<PathBuf, Vec<u8>>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            if path.is_dir() {
                files.insert(path.clone(), Vec::new());
                folders.push(path);
            } else {
                let bytes = fs::read(&path)?;
                files.insert(path, bytes);
            }
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_empty_cache_folder_is_no_change_in_the_home() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let before = snapshot(home).unwrap();
        fs::create_dir(home.join(".cache")).unwrap();
        assert!(home_changes(home, &before).is_empty());
        for made in [".cache/in-use", ".config"] {
            fs::create_dir_all(home.join(made)).unwrap();
            assert!(home_changes(home, &before).contains(&made.to_string()));
            fs::remove_dir(home.join(made)).unwrap();
        }
        fs::write(home.join(".cache-file"), "").unwrap();
        assert_eq!(home_changes(home, &before), [".cache-file"]);
    }
}
