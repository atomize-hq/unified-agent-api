//! Runs a program with a time limit, a log and a clean environment, and leaves nothing behind.

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

/// All that a started program gets to know of this environment. A list of what to pass on cannot miss a
/// credential, as a list of what to remove can.
const PASSED_ON: [&str; 30] = [
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "TZ",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "CODEX_HOME",
    "DEVELOPER_DIR",
    "SDKROOT",
    "NVM_DIR",
    "NVM_BIN",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "NIX_SSL_CERT_FILE",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

/// Marks all that a run starts, so that what lost its parent is found too.
const MARK: &str = "UAA_STARTED_BY";

/// How long a program gets to end by itself once it was asked to.
const GRACE: Duration = Duration::from_secs(5);

static STOPPED: AtomicBool = AtomicBool::new(false);
static UNTIL: OnceLock<Instant> = OnceLock::new();
static RUNS: AtomicU32 = AtomicU32::new(0);

/// Started programs have a process group of their own, so Ctrl-C does not reach them.
pub fn stop_on_signal() -> Result<(), String> {
    use tokio::signal::unix::{signal, SignalKind};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let (mut interrupt, mut terminate) = {
        let _entered = runtime.enter();
        (
            signal(SignalKind::interrupt()).map_err(|error| error.to_string())?,
            signal(SignalKind::terminate()).map_err(|error| error.to_string())?,
        )
    };
    thread::spawn(move || {
        runtime.block_on(async {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = terminate.recv() => {}
            }
        });
        STOPPED.store(true, Ordering::SeqCst);
    });
    Ok(())
}

pub fn stopped() -> bool {
    STOPPED.load(Ordering::SeqCst)
}

/// Whatever still runs when this time is over is ended.
pub fn end_after(limit: Duration) {
    if let Some(until) = Instant::now().checked_add(limit) {
        let _ = UNTIL.set(until);
    }
}

pub fn time_left() -> Duration {
    let until = UNTIL.get();
    until.map_or(Duration::MAX, |until| {
        until.saturating_duration_since(Instant::now())
    })
}

/// Why nothing more may run, if so.
pub fn interrupted() -> Option<String> {
    if stopped() {
        return Some("stopped by the user".into());
    }
    let over = time_left().is_zero();
    over.then(|| "the time limit of the whole run is over (--hours)".into())
}

#[derive(Clone, Copy, Debug)]
pub enum Ended {
    Itself(ExitStatus),
    AtTheLimit,
}

impl Ended {
    pub fn well(self) -> bool {
        matches!(self, Self::Itself(status) if status.success())
    }
}

/// Without tokens and without the saved GitHub sign-in. No `GIT_` variable may be set: older tests refuse them.
pub fn clean(command: &mut Command, scratch: &Path) {
    command.env_clear();
    for name in PASSED_ON {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
        .env("TMPDIR", scratch)
        .env("GH_CONFIG_DIR", scratch.join("no-github-sign-in"))
        // All tests of the repo take some 35 GB otherwise.
        .env("CARGO_INCREMENTAL", "0")
        .env("CARGO_PROFILE_DEV_DEBUG", "line-tables-only");
}

/// Runs `command` until it ends or `limit` is over, then ends everything it started. What it prints
/// goes to `log`.
pub fn run(
    command: &mut Command,
    input: Option<&Path>,
    log: &Path,
    limit: Duration,
) -> Result<Ended, String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let fail = |error: std::io::Error| format!("{name}: {error}");
    if let Some(why) = interrupted() {
        return Err(why);
    }
    let output = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(fail)?;
    let input = match input {
        Some(file) => File::open(file).map_err(fail)?.into(),
        None => Stdio::null(),
    };
    let run = RUNS.fetch_add(1, Ordering::SeqCst);
    let mark = format!("{}-{run}", std::process::id());
    let mut child = command
        .env(MARK, &mark)
        .stdin(input)
        .stdout(output.try_clone().map_err(fail)?)
        .stderr(output)
        .process_group(0)
        .spawn()
        .map_err(fail)?;
    let mut family = Family::of(child.id(), format!("{MARK}={mark}"));
    let started = Instant::now();
    let mut looked = Instant::now();
    let ended = loop {
        if let Some(status) = child.try_wait().map_err(fail)? {
            break Ok(Ended::Itself(status));
        }
        if let Some(why) = interrupted() {
            break Err(why);
        }
        if started.elapsed() > limit {
            break Ok(Ended::AtTheLimit);
        }
        if looked.elapsed() > Duration::from_millis(500) {
            family.look(false);
            looked = Instant::now();
        }
        thread::sleep(Duration::from_millis(20));
    };
    family.end(|| {
        // A child nobody waited for still counts as alive.
        let _ = child.try_wait();
    })?;
    ended
}

/// A program and all it started, also what got a process group or session of its own.
struct Family {
    first: u32,
    mark: String,
    /// By id, with the time each one started: an id can be used again.
    known: BTreeMap<u32, String>,
}

struct Process {
    id: u32,
    parent: u32,
    group: u32,
    started: String,
}

impl Family {
    fn of(first: u32, mark: String) -> Self {
        let mut family = Self {
            first,
            mark,
            known: BTreeMap::new(),
        };
        family.look(false);
        family
    }

    /// Adds what was started since the last look, and returns who is alive. With `lost`, also what no longer
    /// has a parent among them. That can be seen on Linux only.
    fn look(&mut self, lost: bool) -> Vec<u32> {
        let all = processes();
        loop {
            let found: Vec<_> = all
                .iter()
                .filter(|process| {
                    !self.known.contains_key(&process.id)
                        && (process.group == self.first
                            || self.is_alive(process.parent, &all)
                            || (lost && self.marked(process.id)))
                })
                .map(|process| (process.id, process.started.clone()))
                .collect();
            if found.is_empty() {
                break;
            }
            self.known.extend(found);
        }
        let known = self.known.keys().copied();
        known.filter(|id| self.is_alive(*id, &all)).collect()
    }

    fn marked(&self, id: u32) -> bool {
        let env = fs::read(format!("/proc/{id}/environ")).unwrap_or_default();
        env.split(|byte| *byte == 0)
            .any(|set| set == self.mark.as_bytes())
    }

    fn is_alive(&self, id: u32, all: &[Process]) -> bool {
        all.iter()
            .any(|process| process.id == id && self.known.get(&id) == Some(&process.started))
    }

    fn end(&mut self, mut reap: impl FnMut()) -> Result<(), String> {
        let started = Instant::now();
        loop {
            reap();
            let alive = self.look(true);
            if alive.is_empty() {
                return Ok(());
            }
            let signal = match started.elapsed() {
                time if time < GRACE => "-TERM",
                time if time < 4 * GRACE => "-KILL",
                _ => return Err(format!("these processes do not end: {alive:?}")),
            };
            let ids = alive.iter().map(u32::to_string);
            let _ = Command::new("kill")
                .arg(signal)
                .args(ids)
                .stderr(Stdio::null())
                .status();
            thread::sleep(Duration::from_millis(200));
        }
    }
}

fn processes() -> Vec<Process> {
    let listed = Command::new("ps")
        .args(["-axo", "pid=,ppid=,pgid=,stat=,lstart="])
        .env("LC_ALL", "C")
        .output();
    let listed = listed.map(|output| output.stdout).unwrap_or_default();
    String::from_utf8_lossy(&listed)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let mut number = || words.next()?.parse().ok();
            let (id, parent, group) = (number()?, number()?, number()?);
            let state = words.next()?;
            (!state.starts_with('Z')).then(|| Process {
                id,
                parent,
                group,
                started: words.collect::<Vec<_>>().join(" "),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alive(id: &str) -> bool {
        let id: u32 = id.trim().parse().unwrap();
        processes().iter().any(|process| process.id == id)
    }

    /// The commands Codex runs have a session of their own, so ending a process group is not enough.
    #[test]
    fn the_limit_ends_the_whole_tree_also_what_left_the_group_or_ignores_the_request() {
        let folder = tempfile::tempdir().unwrap();
        let script = "import os, subprocess, sys, time\n\
             own = subprocess.Popen(['sleep', '300'], start_new_session=True)\n\
             deaf = subprocess.Popen(['sh', '-c', 'trap \"\" TERM; sleep 300 & wait; sleep 300'], start_new_session=True)\n\
             open('ids', 'w').write(f'{os.getpid()} {own.pid} {deaf.pid}')\n\
             time.sleep(300)\n";
        let mut command = Command::new("python3");
        command.args(["-c", script]).current_dir(folder.path());
        let log = folder.path().join("log");
        let ended = run(&mut command, None, &log, Duration::from_secs(3)).unwrap();
        assert!(matches!(ended, Ended::AtTheLimit), "{ended:?}");
        let ids = fs::read_to_string(folder.path().join("ids")).unwrap();
        assert_eq!(ids.split(' ').count(), 3);
        for id in ids.split(' ') {
            assert!(!alive(id), "{id} of {ids} is still there");
        }
    }

    /// What it started has another session and, at once, no parent.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_program_that_lost_its_parent_is_found() {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("log");
        let script = "import subprocess\n\
             print(subprocess.Popen(['sleep', '300'], start_new_session=True).pid)\n";
        let mut command = Command::new("python3");
        command.args(["-c", script]);
        let ended = run(&mut command, None, &log, Duration::from_secs(60)).unwrap();
        assert!(ended.well());
        assert!(!alive(&fs::read_to_string(log).unwrap()));
    }

    #[test]
    fn a_program_that_ends_leaves_nothing_behind_and_its_result_counts() {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("log");
        let mut command = Command::new("sh");
        command
            .args(["-c", "sleep 300 & echo $!; exit 3"])
            .current_dir(folder.path());
        let ended = run(&mut command, None, &log, Duration::from_secs(60)).unwrap();
        assert!(matches!(ended, Ended::Itself(status) if status.code() == Some(3)));
        assert!(!alive(&fs::read_to_string(log).unwrap()));
    }
}
