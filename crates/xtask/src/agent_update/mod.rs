//! `agent update <agent> --version <version>`: brings an agent to a version, with Codex's help where a check
//! fails. This command decides what is run and what passed. Codex gets `.claude/skills/update-agent/SKILL.md`.
//!
//! All work is done in a copy of the repo on a new local branch. Nothing is pushed.
//!
//! A round is quick: the slow tests run only when all other checks pass. Codex gets what failed until all checks
//! pass on the same code, the time is over, or it brings nothing new.

mod alert;
mod checks;
mod launcher;
mod place;
mod process;
mod review;
mod rounds;
mod summary;
mod text;
mod version;

use std::{
    cell::Cell,
    collections::BTreeSet,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use clap::Args as ClapArgs;

use crate::agent_check;
use checks::Failure;
use launcher::{Job, Worker};
use place::Place;
use review::{git, is_kept, Repo};
use rounds::{Change, Progress, Results};
use text::{end_of, read, write};
use version::Version;

/// So many rounds in a row may bring nothing new.
const STALLED: usize = 3;
/// So much goes to Codex: lines of what each attempt said, names in each list, and bytes about earlier runs.
const SAID: usize = 40;
const NAMES: usize = 200;
const EARLIER: usize = 20_000;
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
    /// How long the whole run may take. Then all it started is stopped, and what was done is kept on a branch. It
    /// ends sooner when three rounds in a row bring nothing new.
    #[arg(long, default_value_t = 4.0)]
    hours: f64,
    /// How long Codex may work each time before the checks run again. Then it is stopped with all it started. On a
    /// Mac, a program that cut itself loose from Codex can be left running, also when you stop the run yourself.
    #[arg(long, default_value_t = 60.0)]
    minutes: f64,
    /// Go on from the branch of the last run that failed, with its changes on the code as it is here. That branch
    /// stays, and the new run gets one of its own. Good with another --model or --effort, or after work by hand.
    #[arg(long = "continue")]
    go_on: bool,
    /// Only run the checks, and start no Codex.
    #[arg(long)]
    no_ai: bool,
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
    let time = |name: &str, seconds| {
        Duration::try_from_secs_f64(seconds).map_err(|error| format!("--{name}: {error}"))
    };
    let limit = time("minutes", args.minutes * 60.0)?;
    let whole = time("hours", args.hours * 3600.0)?;
    agent_check::agent(&args.agent)?;
    let here = std::env::current_dir().map_err(|error| error.to_string())?;
    let root = git(&here, &["rev-parse", "--show-toplevel"], &[])?;
    let root = PathBuf::from(root.trim());
    let _alone = place::lock(&root)?;
    process::stop_on_signal()?;
    let worker = Worker::find(
        args.codex.as_deref(),
        args.model.clone(),
        args.effort.clone(),
    );
    if let (Err(error), false) = (&worker, args.no_ai) {
        eprintln!("Codex cannot be started, which matters only if a check fails: {error}");
    }
    if !git(&root, &["status", "--porcelain"], &[])?.is_empty() {
        eprintln!("Changes that are not committed are not part of this run.");
    }

    place::enough_room(args.free_gb)?;
    // Short, as some tests make sockets there, whose paths have a small limit. On disk, as builds need room.
    // And not in the repo: tools and agents also read what is in the folders above theirs.
    // By its real path, as git gives that one: on macOS `/var` is a link.
    let copies = fs::canonicalize(place::COPIES).map_err(|error| error.to_string())?;
    let folder = tempfile::Builder::new().prefix("uaa-").tempdir_in(copies);
    let folder = folder.map_err(|error| error.to_string())?;
    let scratch = folder.path().join("tmp");
    fs::create_dir(&scratch).map_err(|error| error.to_string())?;
    let copy = folder.path().join("repo");
    let place = Place::make(root, copy, &args.agent, &args.version, args.go_on)?;
    process::end_after(whole);
    let worked = Cell::new(false);
    let run = || {
        if let Some(from) = &place.from {
            println!("Going on from {from}");
        }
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
    if !process::stopped() {
        let summary = place.logs.join("summary.md").display().to_string();
        let text = match &passed {
            Ok(true) => format!("It passes. {summary}"),
            Ok(false) => format!("It gave up. What to do now: {summary}"),
            Err(error) => format!("It could not go on: {error}"),
        };
        let title = format!("agent update {} {}", args.agent, args.version);
        alert::show(&title, &text);
    }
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

/// One go of Codex.
struct Attempt {
    said: String,
    took: Duration,
    tokens: Option<u64>,
    at_the_limit: bool,
    /// The files it changed.
    files: Vec<String>,
    /// None until the checks have run on it.
    change: Option<Change>,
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
    /// The same, with the changes of the run it goes on from.
    base: String,
    /// What that run and the work after it say.
    earlier: String,
    /// Files that the command makes itself.
    generated: BTreeSet<String>,
    commands: (Vec<String>, Vec<String>),
    settings: (Vec<String>, Vec<String>),
    worker: String,
    /// The model and effort of Codex, where they are known.
    with: (Option<String>, Option<String>),
    attempts: Vec<Attempt>,
    put_back: BTreeSet<String>,
    /// Of the last checks.
    results: Results,
    progress: Progress,
    quick_checks_took: Duration,
    slow_checks_took: Duration,
    /// What Codex may not change could not be put back, so nothing here may be committed.
    not_put_back: bool,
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
        let start = repo.tree()?;
        let (base, earlier) = match &place.from {
            None => (start.clone(), String::new()),
            Some(from) => {
                let earlier = repo.told(from)?;
                repo.take_over(from)?;
                (repo.tree()?, earlier)
            }
        };
        Ok(Self {
            args,
            limit,
            place,
            scratch,
            start,
            base,
            earlier,
            repo,
            generated: BTreeSet::new(),
            commands: Default::default(),
            settings: Default::default(),
            worker: String::new(),
            with: (None, None),
            attempts: Vec::new(),
            put_back: BTreeSet::new(),
            results: Results::default(),
            progress: Progress::default(),
            quick_checks_took: Duration::ZERO,
            slow_checks_took: Duration::ZERO,
            not_put_back: false,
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
        self.note_generated(&self.base.clone())?;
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
        while !self.results.failures.is_empty() {
            if self.args.no_ai {
                self.gave_up = Some("No Codex was wanted (--no-ai).".into());
                return Ok(());
            }
            if self.progress.stalled >= STALLED {
                self.gave_up = Some(format!(
                    "{STALLED} rounds in a row brought nothing new: nothing that was broken before Codex came was \
                     repaired for the first time."
                ));
                return Ok(());
            }
            // What is not checked is worth little, so the time for that is not Codex's. Twice as much as the last
            // quick checks took, as changed code has to be built again.
            let mut checks = 2 * self.quick_checks_took;
            if self.results.not_run.is_empty() {
                checks += self.slow_checks_took;
            }
            let left = process::time_left().saturating_sub(checks);
            if left < self.quick_checks_took {
                self.gave_up = Some(
                    "The time that is left (--hours) is not enough for Codex and the checks after it.".into(),
                );
                return Ok(());
            }
            let worker = match &worker {
                Ok(worker) => worker,
                Err(error) => {
                    self.gave_up = Some(error.clone());
                    return Ok(());
                }
            };
            self.worker = worker.describe();
            self.with = (worker.model.clone(), worker.effort.clone());
            self.repair(version, worker, self.limit.min(left))?;
            if self.gave_up.is_some() {
                return Ok(());
            }
            // Also when it changed nothing: some checks fail only now and then.
            self.check(version)?;
        }
        Ok(())
    }

    /// Makes the version's files again and runs the checks. What they say is all that counts.
    fn check(&mut self, version: &Version) -> Result<(), String> {
        let before = self.repo.tree()?;
        self.results = Results::default();
        let ended = self.record_and_check(version);
        let change = self.progress.see(&self.results);
        if let Some(attempt) = self.attempts.last_mut() {
            println!(
                "Fixed: {}. Still failing: {}. Broken: {}",
                change.fixed.len(),
                change.still.len(),
                change.broken.len()
            );
            attempt.change = Some(change);
        }
        // Also when it was stopped, as a failed run has to take these back.
        self.note_generated(&before)?;
        write(&self.place.logs.join("failures.md"), &self.what_fails())?;
        ended
    }

    fn record_and_check(&mut self, version: &Version) -> Result<(), String> {
        let started = Instant::now();
        let logs = self
            .place
            .logs
            .join(format!("checks-{}", self.attempts.len() + 1));
        fs::create_dir_all(&logs).map_err(|error| error.to_string())?;
        let agent = &self.args.agent;
        let recordings = format!(
            "crates/xtask/tests/recordings/{agent}/{}",
            self.args.version
        );
        // Those that are committed stay as they are.
        let record = !self.repo.has(&self.start, &recordings);
        let checks = checks::all(agent, version.manifests(), record);
        self.results.not_run = checks.iter().map(|check| check.name.to_string()).collect();

        println!("Recording its commands and support tables");
        let name = "recording the version".to_string();
        let recorded = version.record();
        if let Some(why) = process::interrupted() {
            self.results.not_run.insert(0, name);
            return Err(why);
        }
        match recorded {
            Ok(()) => self.results.passed.push(name),
            Err(why) => {
                println!("FAILED");
                self.results.failures.push(Failure {
                    name,
                    found: Vec::new(),
                    complete: false,
                    why,
                });
            }
        }
        if version.is_new() {
            // Without its commands there is nothing to compare, and that is a failure already.
            self.commands = version.compare_commands().unwrap_or_default();
        }
        for check in checks {
            if !check.quick && !self.results.failures.is_empty() {
                println!("Not run, as a quick check failed: {}", check.name);
                continue;
            }
            print!("Checking: {}", check.name);
            let _ = io::stdout().flush();
            // Some checks and tests see only the files that git lists. New ones are to count as they will on
            // the branch.
            self.repo.git(&["add", "--all"])?;
            let before = Instant::now();
            let failed = check
                .run(&self.place.copy, self.scratch, &logs)
                .inspect_err(|_| println!(", stopped"))?;
            self.results.not_run.retain(|name| name != check.name);
            if check.quick {
                self.quick_checks_took = started.elapsed();
            } else {
                self.slow_checks_took = before.elapsed();
            }
            match failed {
                None => {
                    println!(", passed");
                    self.results.passed.push(check.name.to_string());
                }
                Some(failure) => {
                    println!(", FAILED");
                    self.results.failures.push(failure);
                }
            }
        }
        Ok(())
    }

    /// Has Codex work once.
    fn repair(
        &mut self,
        version: &Version,
        worker: &Worker,
        limit: Duration,
    ) -> Result<(), String> {
        let number = self.attempts.len() + 1;
        let logs = self.place.logs.join(format!("attempt-{number}"));
        fs::create_dir_all(&logs).map_err(|error| error.to_string())?;
        println!("Attempt {number}: {}", self.worker);
        let before = self.repo.tree()?;
        let prompt = self.prompt(version)?;
        let started = Instant::now();
        let answer = worker.launch(&Job {
            copy: &self.place.copy,
            scratch: self.scratch,
            prompt: &prompt,
            logs: &logs,
            limit,
        });
        // Noted first, whatever goes wrong now: what it did so far is worth keeping.
        self.attempts.push(Attempt {
            said: String::new(),
            took: started.elapsed(),
            tokens: None,
            at_the_limit: false,
            files: Vec::new(),
            change: None,
        });
        self.not_put_back = true;
        let files = self.put_back_what_is_ours(version, &before)?;
        self.not_put_back = false;
        let did_nothing = files.is_empty();
        if let Some(attempt) = self.attempts.last_mut() {
            attempt.files = files;
            let answer = answer?;
            attempt.took = answer.took;
            attempt.tokens = answer.tokens;
            attempt.at_the_limit = matches!(answer.ended, process::Ended::AtTheLimit);
            attempt.said = answer.said;
            // Without a sign-in or quota, another round ends the same way. At its limit it may do better next time.
            if did_nothing && !answer.ended.well() && !attempt.at_the_limit {
                self.gave_up = Some(format!(
                    "Codex failed and changed nothing. The end of its log:\n{}",
                    end_of(&logs.join("codex.log"))
                ));
            }
        }
        Ok(())
    }

    /// Takes back what Codex may not change, and returns the files it did change.
    fn put_back_what_is_ours(
        &mut self,
        version: &Version,
        before: &str,
    ) -> Result<Vec<String>, String> {
        let mut changed = self.repo.changed(before, &self.repo.tree()?)?;
        let mut ours = changed.clone();
        ours.retain(|path, _| is_kept(path, &self.args.agent, version.manifests()));
        self.repo.put_back(before, &ours)?;
        changed.retain(|path, _| !ours.contains_key(path));
        self.put_back.extend(ours.into_keys());
        Ok(changed.into_keys().collect())
    }

    fn prompt(&self, version: &Version) -> Result<String, String> {
        let skill = read(&self.place.copy.join(SKILL))?;
        // Without the part that is for tools.
        let skill = skill.splitn(3, "---\n").nth(2).unwrap_or(&skill).trim();
        let mut parts = vec![
            skill.to_string(),
            self.facts(version),
            format!(
                "## What failed, to be repaired now\n\n{}",
                self.what_fails()
            ),
        ];
        if !self.attempts.is_empty() {
            let attempts = (1..).zip(&self.attempts);
            let attempts = attempts.map(|(number, attempt)| attempt.told(number, SAID, NAMES));
            let attempts = attempts.collect::<Vec<_>>().join("\n\n");
            parts.push(format!(
                "## What was tried in this run\n\nThe changes are in the repo. What each attempt says itself is no \
                 proof. What the checks say after it is.\n\n{attempts}"
            ));
        }
        if !self.earlier.is_empty() {
            parts.push(format!(
                "## What was tried before this run\n\nThese changes are in the repo too.\n\n{}",
                text::start_of(&self.earlier, EARLIER)
            ));
        }
        Ok(parts.join("\n\n") + "\n")
    }

    /// All that failed last, with what was said about it.
    fn what_fails(&self) -> String {
        let failures = self.results.failures.iter();
        let failures = failures
            .map(|failure| format!("### {}\n\n```text\n{}\n```", failure.name, failure.why));
        failures.collect::<Vec<_>>().join("\n\n") + "\n"
    }

    /// Leaves a branch and a summary. A version that does not pass is not marked as supported there.
    fn hand_over(&mut self, version: &Version) -> Result<bool, String> {
        if self.not_put_back {
            let why = self.gave_up.take().unwrap_or_default();
            return Err(format!(
                "what Codex may not change could not be put back, so nothing was committed: {why}"
            ));
        }
        let results = &self.results;
        let passed =
            results.failures.is_empty() && results.not_run.is_empty() && self.gave_up.is_none();
        // What the run it goes on from had done is on its branch already.
        let before = if passed { &self.start } else { &self.base };
        if !passed {
            let mut made = self.repo.changed(before, &self.repo.tree()?)?;
            made.retain(|path, _| self.generated.contains(path));
            self.repo.put_back(before, &made)?;
        }
        let is_changed = !self.repo.changed(before, &self.repo.tree()?)?.is_empty();
        let summary = self.summary(version, passed, is_changed)?;
        let summary = if is_changed {
            let (agent, version) = (&self.args.agent, &self.args.version);
            let title = if passed {
                place::passed_title(agent, version)
            } else {
                format!("wip({agent}): failed update to {version}")
            };
            let mut message = format!("{title}\n\n{summary}");
            if !self.earlier.is_empty() {
                message += &format!("\n## Before this run\n\n{}\n", self.earlier);
            }
            let commit = self.repo.commit(&message)?;
            format!(
                "{summary}\nBranch: {} ({commit}), not pushed\n",
                self.place.branch
            )
        } else {
            format!("{summary}\nNo new branch, as this run changed nothing.\n")
        };
        write(&self.place.logs.join("summary.md"), &summary)?;
        println!("\n{summary}");
        self.place.remove(!is_changed)?;
        Ok(passed)
    }
}
