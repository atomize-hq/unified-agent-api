//! `agent update <agent> --version <version>`: brings an agent to a version, with Codex's help where a check
//! fails. This command decides what is run and what passed. Codex gets `.claude/skills/update-agent/SKILL.md`.
//!
//! All work is done in a copy of the repo on a new local branch. Nothing is pushed.

mod checks;
mod launcher;
mod process;
mod review;
mod summary;
mod text;
mod version;

use std::{
    cell::Cell,
    collections::BTreeSet,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::Duration,
};

use clap::Args as ClapArgs;

use crate::agent_check;
use checks::Failure;
use launcher::{Job, Worker};
use review::{git, is_kept, Repo};
use text::{end_of, read, write};
use version::Version;

const ATTEMPTS: usize = 3;
const COPIES: &str = "/var/tmp";
const SKILL: &str = ".claude/skills/update-agent/SKILL.md";

#[derive(Debug, ClapArgs)]
pub struct UpdateArgs {
    /// The agent's id in the registry, such as `codex`.
    agent: String,
    /// The version to bring it to. The one in use can be named too, to have it checked and repaired.
    #[arg(long)]
    version: semver::Version,
    /// The Codex that does the work. The default is the one on PATH.
    #[arg(long)]
    codex: Option<PathBuf>,
    /// The model that does the work. The default is the one in your Codex settings.
    #[arg(long)]
    model: Option<String>,
    /// Its effort. The default is the one in your Codex settings.
    #[arg(long)]
    effort: Option<String>,
    /// How long Codex may work in each of its three attempts. Then it is stopped with all it started. On a Mac,
    /// a program that cut itself loose from Codex can be left running, also when you stop the run yourself.
    #[arg(long, default_value_t = 60.0)]
    minutes: f64,
    /// How much room `/var/tmp` must have. A run fills about 12 GB there, and more when Codex builds too.
    #[arg(long, default_value_t = 25)]
    free_gb: u64,
}

/// Exit code 0 when the version passes, 1 when it does not, 2 when the command could not run.
pub fn run(args: &UpdateArgs) -> i32 {
    match update(args) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(error) => {
            eprintln!("agent update could not run: {error}");
            2
        }
    }
}

fn update(args: &UpdateArgs) -> Result<bool, String> {
    launcher::refuse_inside()?;
    let limit = Duration::try_from_secs_f64(args.minutes * 60.0);
    let limit = limit.map_err(|error| format!("--minutes: {error}"))?;
    agent_check::agent(&args.agent)?;
    let here = std::env::current_dir().map_err(|error| error.to_string())?;
    let root = git(&here, &["rev-parse", "--show-toplevel"], &[])?;
    let root = PathBuf::from(root.trim());
    let _alone = lock(&root)?;
    process::stop_on_signal()?;
    let worker = Worker::find(
        args.codex.as_deref(),
        args.model.clone(),
        args.effort.clone(),
    );
    if let Err(error) = &worker {
        eprintln!("Codex cannot be started, which matters only if a check fails: {error}");
    }
    if !git(&root, &["status", "--porcelain"], &[])?.is_empty() {
        eprintln!("Changes that are not committed are not part of this run.");
    }

    enough_room(args.free_gb)?;
    let name = format!("{}-{}", args.agent, args.version);
    // Short, as some tests make sockets there, whose paths have a small limit. On disk, as builds need room.
    // And not in the repo: tools and agents also read what is in the folders above theirs.
    let folder = tempfile::Builder::new().prefix("uaa-").tempdir_in(COPIES);
    let folder = folder.map_err(|error| error.to_string())?;
    let scratch = folder.path().join("tmp");
    fs::create_dir(&scratch).map_err(|error| error.to_string())?;
    let place = Place {
        copy: folder.path().join("repo"),
        logs: root.join("target/agent-update").join(&name),
        branch: format!("agent-update/{name}"),
        root,
    };
    place.make()?;
    let worked = Cell::new(false);
    let run = || {
        let mut work = Work::new(args, limit, &place, &scratch)?;
        let version = work.get()?;
        let ended = work.until_it_passes(&version, worker);
        if let Err(error) = ended {
            if work.attempts.is_empty() {
                return Err(error);
            }
            // What Codex did so far is worth keeping.
            work.gave_up = Some(error);
        }
        worked.set(!work.attempts.is_empty());
        work.hand_over(&version)
    };
    let passed = run();
    if let Err(error) = &passed {
        if worked.get() {
            // Its work could not be committed, so the copy is all there is of it.
            let _ = folder.keep();
            return Err(format!(
                "{error}. The copy is still at {}",
                place.copy.display()
            ));
        }
        if let Err(more) = place.remove(true) {
            eprintln!("{more}");
        }
    }
    passed
}

/// Two runs would use the same files. The lock is in the `.git` folder, which Codex's sandbox makes
/// read-only, so a Codex that was launched here cannot get past it.
fn lock(root: &Path) -> Result<fs::File, String> {
    let folder = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        &[],
    )?;
    let path = Path::new(folder.trim()).join("agent-update.lock");
    let file = fs::OpenOptions::new().create(true).append(true).open(&path);
    let file = file.map_err(|error| format!("{}: {error}", path.display()))?;
    rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| "another `agent update` is running in this repo".to_string())?;
    Ok(file)
}

/// A full disk would look like failed checks, which Codex would then try to repair.
fn enough_room(wanted: u64) -> Result<(), String> {
    let disk = rustix::fs::statvfs(COPIES).map_err(|error| format!("{COPIES}: {error}"))?;
    let free = disk.f_bavail * disk.f_frsize / 1_000_000_000;
    if free < wanted {
        return Err(format!(
            "{COPIES} has {free} GB free, and a run wants {wanted} GB (--free-gb)"
        ));
    }
    Ok(())
}

struct Place {
    root: PathBuf,
    copy: PathBuf,
    logs: PathBuf,
    branch: String,
}

impl Place {
    fn make(&self) -> Result<(), String> {
        let branch = format!("refs/heads/{}", self.branch);
        if git(
            &self.root,
            &["rev-parse", "--verify", "--quiet", &branch],
            &[],
        )
        .is_ok()
        {
            return Err(format!(
                "the branch {} of an earlier run is still there. Merge or delete it first",
                self.branch
            ));
        }
        if self.logs.exists() {
            fs::remove_dir_all(&self.logs).map_err(|error| error.to_string())?;
        }
        fs::create_dir_all(&self.logs).map_err(|error| error.to_string())?;
        let copy = self.copy.display().to_string();
        let add = [
            "worktree",
            "add",
            "--quiet",
            "-b",
            &self.branch,
            &copy,
            "HEAD",
        ];
        git(&self.root, &add, &[]).map(drop)
    }

    fn remove(&self, branch_too: bool) -> Result<(), String> {
        let copy = self.copy.display().to_string();
        git(&self.root, &["worktree", "remove", "--force", &copy], &[])?;
        if branch_too {
            git(&self.root, &["branch", "--quiet", "-D", &self.branch], &[])?;
        }
        Ok(())
    }
}

/// One go of Codex.
struct Attempt {
    repaired: Vec<String>,
    said: String,
    took: Duration,
    tokens: Option<u64>,
    at_the_limit: bool,
}

/// What happened so far.
struct Work<'a> {
    args: &'a UpdateArgs,
    /// For each attempt.
    limit: Duration,
    place: &'a Place,
    scratch: &'a Path,
    repo: Repo<'a>,
    /// The repo before anything was done.
    start: String,
    /// Files that the command makes itself.
    generated: BTreeSet<String>,
    commands: (Vec<String>, Vec<String>),
    settings: (Vec<String>, Vec<String>),
    worker: String,
    attempts: Vec<Attempt>,
    put_back: BTreeSet<String>,
    passed: Vec<String>,
    failures: Vec<Failure>,
    gave_up: Option<String>,
}

impl<'a> Work<'a> {
    fn new(
        args: &'a UpdateArgs,
        limit: Duration,
        place: &'a Place,
        scratch: &'a Path,
    ) -> Result<Self, String> {
        let repo = Repo {
            folder: &place.copy,
            scratch,
        };
        Ok(Self {
            args,
            limit,
            place,
            scratch,
            start: repo.tree()?,
            repo,
            generated: BTreeSet::new(),
            commands: Default::default(),
            settings: Default::default(),
            worker: String::new(),
            attempts: Vec::new(),
            put_back: BTreeSet::new(),
            passed: Vec::new(),
            failures: Vec::new(),
            gave_up: None,
        })
    }

    fn get(&mut self) -> Result<Version<'a>, String> {
        let agent = &self.args.agent;
        println!("Getting {agent} {}", self.args.version);
        let version = Version::get(
            &self.place.copy,
            self.scratch,
            self.place.logs.join("version.log"),
            &self.place.root.join("target/agent-check"),
            agent,
            &self.args.version.to_string(),
        )?;
        self.note_generated(&self.start.clone())?;
        if version.is_new() {
            println!("Comparing its settings with those of {}", version.last);
            let home = self.scratch.join("names");
            fs::create_dir(&home).map_err(|error| error.to_string())?;
            let list = format!("crates/xtask/src/agent_check/{agent}/setting_names.txt");
            let list = read(&self.place.copy.join(list))?;
            let checks = agent_check::agent(agent)?;
            let names = agent_check::compare_setting_names(checks, &list, &version.program, &home);
            self.settings = match names {
                Ok(names) => (names.new, names.gone),
                // The real CLI check then fails for the same reason, which Codex can repair.
                Err(error) => (vec![format!("not read: {error}")], Vec::new()),
            };
        }
        Ok(version)
    }

    fn note_generated(&mut self, before: &str) -> Result<(), String> {
        let now = self.repo.tree()?;
        let changed = self.repo.changed(before, &now)?;
        self.generated.extend(changed.into_keys());
        Ok(())
    }

    fn until_it_passes(
        &mut self,
        version: &Version,
        worker: Result<Worker, String>,
    ) -> Result<(), String> {
        self.check(version)?;
        while !self.failures.is_empty() && self.attempts.len() < ATTEMPTS {
            let worker = match &worker {
                Ok(worker) => worker,
                Err(error) => {
                    self.gave_up = Some(error.clone());
                    return Ok(());
                }
            };
            self.worker = worker.describe();
            if !self.repair(version, worker)? {
                return Ok(());
            }
            self.check(version)?;
        }
        Ok(())
    }

    /// Makes the version's files again and runs all checks. What they say is all that counts.
    fn check(&mut self, version: &Version) -> Result<(), String> {
        let before = self.repo.tree()?;
        let ended = self.record_and_check(version);
        // Also when it was stopped, as a failed run has to take these back.
        self.note_generated(&before)?;
        ended
    }

    fn record_and_check(&mut self, version: &Version) -> Result<(), String> {
        let logs = self
            .place
            .logs
            .join(format!("checks-{}", self.attempts.len() + 1));
        fs::create_dir_all(&logs).map_err(|error| error.to_string())?;
        self.passed.clear();
        self.failures.clear();
        println!("Recording its commands and support tables");
        if let Err(why) = version.record() {
            println!("FAILED");
            self.failures.push(Failure {
                name: "recording the version".into(),
                why,
            });
        }
        if process::stopped() {
            return Err("stopped by the user".into());
        }
        let agent = &self.args.agent;
        let recordings = format!(
            "crates/xtask/tests/recordings/{agent}/{}",
            self.args.version
        );
        // Those that are committed stay as they are.
        let record = !self.repo.has(&self.start, &recordings);
        if version.is_new() {
            // Without its commands there is nothing to compare, and that is a failure already.
            self.commands = version.compare_commands().unwrap_or_default();
        }
        for check in checks::all(agent, version.manifests(), record) {
            print!("Checking: {}", check.name);
            let _ = io::stdout().flush();
            // Some checks and tests see only the files that git lists. New ones are to count as they will on
            // the branch.
            self.repo.git(&["add", "--all"])?;
            match check.run(&self.place.copy, self.scratch, &logs)? {
                None => {
                    println!(", passed");
                    self.passed.push(check.name.to_string());
                }
                Some(failure) => {
                    println!(", FAILED");
                    self.failures.push(failure);
                }
            }
        }
        Ok(())
    }

    /// Has Codex work once. False when it did nothing and going on makes no sense.
    fn repair(&mut self, version: &Version, worker: &Worker) -> Result<bool, String> {
        let number = self.attempts.len() + 1;
        let logs = self.place.logs.join(format!("attempt-{number}"));
        fs::create_dir_all(&logs).map_err(|error| error.to_string())?;
        println!("Attempt {number} of {ATTEMPTS}: {}", self.worker);
        let before = self.repo.tree()?;
        let answer = worker.launch(&Job {
            copy: &self.place.copy,
            scratch: self.scratch,
            prompt: &self.prompt(version)?,
            logs: &logs,
            limit: self.limit,
        })?;
        let mut changed = self.repo.changed(&before, &self.repo.tree()?)?;
        let agent = &self.args.agent;
        let mut kept = changed.clone();
        kept.retain(|path, _| is_kept(path, agent, version.manifests()));
        self.repo.put_back(&before, &kept)?;
        changed.retain(|path, _| !kept.contains_key(path));
        self.put_back.extend(kept.into_keys());
        let repaired = self.failures.iter().map(|failure| failure.name.clone());
        self.attempts.push(Attempt {
            repaired: repaired.collect(),
            said: answer.said,
            took: answer.took,
            tokens: answer.tokens,
            at_the_limit: matches!(answer.ended, process::Ended::AtTheLimit),
        });
        if changed.is_empty() && !answer.ended.well() {
            self.gave_up = Some(format!(
                "Codex failed and changed nothing. The end of its log:\n{}",
                end_of(&logs.join("codex.log"))
            ));
            return Ok(false);
        }
        Ok(true)
    }

    fn prompt(&self, version: &Version) -> Result<String, String> {
        let skill = read(&self.place.copy.join(SKILL))?;
        // Without the part that is for tools.
        let skill = skill.splitn(3, "---\n").nth(2).unwrap_or(&skill).trim();
        let mut parts = vec![skill.to_string(), self.facts(version)];
        if let Some(last) = self.attempts.last() {
            parts.push(format!(
                "## The attempt before this one\n\nIts changes are in the repo. It was not enough. It said:\n\n{}",
                last.said
            ));
        }
        parts.push("## What failed, to be repaired now".into());
        for failure in &self.failures {
            parts.push(format!(
                "### {}\n\n```text\n{}\n```",
                failure.name, failure.why
            ));
        }
        Ok(parts.join("\n\n") + "\n")
    }

    /// Leaves a branch and a summary. A version that does not pass is not marked as supported there.
    fn hand_over(&mut self, version: &Version) -> Result<bool, String> {
        let passed = self.failures.is_empty() && self.gave_up.is_none();
        let changed = |work: &Self| work.repo.changed(&work.start, &work.repo.tree()?);
        let summary = self.summary(version, passed)?;
        if !passed {
            let mut made = changed(self)?;
            made.retain(|path, _| self.generated.contains(path));
            self.repo.put_back(&self.start, &made)?;
        }
        let is_changed = !changed(self)?.is_empty();
        let summary = if is_changed {
            let title = if passed {
                "support"
            } else {
                "failed update to"
            };
            let kind = if passed { "feat" } else { "wip" };
            let (agent, version) = (&self.args.agent, &self.args.version);
            let message = format!("{kind}({agent}): {title} {version}\n\n{summary}");
            let commit = self.repo.commit(&message)?;
            format!(
                "{summary}\nBranch: {} ({commit}), not pushed\n",
                self.place.branch
            )
        } else {
            format!("{summary}\nNo branch, as nothing changed.\n")
        };
        write(&self.place.logs.join("summary.md"), &summary)?;
        println!("\n{summary}");
        self.place.remove(!is_changed)?;
        Ok(passed)
    }
}
