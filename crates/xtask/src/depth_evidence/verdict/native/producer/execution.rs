//! Run the reviewed tests, then the closed-built live collector: once with native's own sandbox and
//! once inside an enclosing one. Native authentication remains caller-owned.
use super::*;
use crate::depth_evidence::{CaseIdentity, CaseOutcome, CaseResult};
use serde_json::Value;
use std::{
    io::Read,
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;
pub(super) fn fingerprint(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut f = fs::File::open(path).map_err(|_| "native executable unavailable")?;
    if !f
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 512 * 1024 * 1024)
    {
        return Err("invalid native executable type/size".into());
    }
    let mut h = Sha256::new();
    let mut buf = [0; 65536];
    let mut total = 0;
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|_| "cannot measure native executable")?;
        if n == 0 {
            break;
        }
        total += n;
        if total > 512 * 1024 * 1024 {
            return Err("native executable exceeds bound".into());
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}
/// Every case of one attempt: the reviewed tests in table order, then the live cases.
pub(in crate::depth_evidence::verdict) fn requested(
    built: &crate::depth_ci::native::Built,
) -> Result<Vec<CaseIdentity>, String> {
    form::cases::population(
        &built.executable_sha256,
        &built
            .programs
            .iter()
            .map(|(name, program)| (name.clone(), program.sha256.clone()))
            .collect(),
    )
}
/// The finite report one attempt retains. Admission reads it again: a run that did not finish, or
/// whose programs changed, proves nothing it would otherwise show as passed.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::depth_evidence::verdict) struct Report {
    pub schema_version: u64,
    pub tests: Vec<CaseResult>,
    pub runs: Vec<Run>,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::depth_evidence::verdict) struct Run {
    pub collector_finished: bool,
    pub final_identity_matches: bool,
    pub journal_valid: bool,
    pub results: Vec<form::NativeStep>,
}
/// One collector run keeps native's own sandbox and one encloses it.
const RUNS: usize = 2;
/// The live cases one run was asked for, in order.
fn asked(requested: &[CaseIdentity], enclosed: bool) -> Vec<CaseIdentity> {
    let own = |case: &&CaseIdentity| {
        form::cases::live(case).is_some_and(|(variant, _)| (variant == "external") == enclosed)
    };
    requested.iter().filter(own).cloned().collect()
}
impl Report {
    /// Each test must be one of the reviewed ones, and each step of a run one that run was asked for,
    /// in the same form its journal had to have.
    pub fn parse(raw: &[u8], requested: &[CaseIdentity]) -> Result<Self, String> {
        let report: Self =
            serde_json::from_slice(raw).map_err(|_| "invalid retained native report")?;
        let test = |result: &CaseResult| {
            requested.contains(&result.case) && form::cases::live(&result.case).is_none()
        };
        if report.schema_version != 1 || report.runs.len() > RUNS || !report.tests.iter().all(test)
        {
            return Err("invalid retained native report".into());
        }
        for (run, enclosed) in report.runs.iter().zip([false, true]) {
            let asked = asked(requested, enclosed);
            for step in &run.results {
                let case = asked.iter().find(|case| **case == step.case);
                step.check(case.ok_or("retained native step was not asked of its run")?)?;
            }
        }
        Ok(report)
    }
    pub fn outcomes(&self) -> Vec<CaseResult> {
        let live = self.runs.iter().flat_map(|run| results(&run.results));
        self.tests.iter().cloned().chain(live).collect()
    }
    pub fn finished(&self) -> bool {
        self.runs.len() == RUNS
            && self
                .runs
                .iter()
                .all(|r| r.collector_finished && r.final_identity_matches && r.journal_valid)
    }
}
pub(in crate::depth_evidence::verdict) struct Execution {
    pub cases: Cases,
    pub context: form::context::Observation,
    pub observations: Report,
    pub complete: bool,
}
pub(super) fn incomplete(plan: &form::Plan) -> Execution {
    Execution {
        cases: Cases {
            requested: plan.requested.clone(),
            executed: vec![],
            raw_output: crate::depth_ci::reference("unavailable", b""),
        },
        context: form::context::Observation::incomplete(),
        observations: Report {
            schema_version: 1,
            tests: vec![],
            runs: vec![],
        },
        complete: false,
    }
}
fn bounded(root: &Path, path: &str) -> Result<Vec<u8>, String> {
    let mut full = root.to_path_buf();
    for part in path.split('/') {
        full.push(part);
        let m = fs::symlink_metadata(&full).map_err(|_| "native output unavailable")?;
        if m.is_symlink() {
            return Err("native output symlink refused".into());
        }
    }
    let f = fs::File::open(&full).map_err(|_| "native output unavailable")?;
    if !f
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 1_048_576)
    {
        return Err("native output type/size refused".into());
    }
    let mut bytes = Vec::new();
    f.take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(|_| "native output unreadable")?;
    if bytes.len() > 1_048_576 {
        return Err("native output bound exceeded".into());
    }
    Ok(bytes)
}
struct Owned(std::process::Child);
impl Drop for Owned {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            let _ = Command::new("/usr/bin/kill")
                .env_clear()
                .args(["--signal", "KILL", "--"])
                .arg(format!("-{}", self.0.id()))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn wait_owned(
    mut command: Command,
    cancel: &std::sync::atomic::AtomicBool,
    timeout: Duration,
) -> Result<Option<std::process::ExitStatus>, String> {
    super::control::check(cancel)?;
    let mut child = Owned(
        command
            .spawn()
            .map_err(|_| "cannot start registered native collector")?,
    );
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        if super::control::check(cancel).is_err() {
            break None;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break None;
        }
        if let Some(status) = child
            .0
            .wait_timeout(remaining.min(Duration::from_millis(25)))
            .map_err(|_| "cannot wait for native collector")?
        {
            break Some(status);
        }
    };
    // Also kills descendants when the direct collector exited first. Always reap the direct child.
    drop(child);
    Ok(status)
}
const ENCLOSURE: &str = "/usr/bin/bwrap";
/// Refuse before a start is registered when this host cannot enclose an external-sandbox run.
pub(super) fn preflight() -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Err("owned native execution requires Linux".into());
    }
    let status = Command::new(ENCLOSURE)
        .env_clear()
        .args(["--ro-bind", "/", "/", "--unshare-pid", "--die-with-parent"])
        .args(["--", "/usr/bin/true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !status.is_ok_and(|s| s.success()) {
        return Err("the external-sandbox cases need a working /usr/bin/bwrap".into());
    }
    Ok(())
}
/// The reviewed tests, one process each in the closed environment. A program that cannot run
/// leaves its tests unexecuted instead of inventing an outcome.
pub(in crate::depth_evidence::verdict) fn tests(
    run: impl Fn(&str, &[String]) -> Result<Vec<CaseOutcome>, String>,
    requested: &[CaseIdentity],
    cancel: &std::sync::atomic::AtomicBool,
) -> Vec<CaseResult> {
    let mut executed = Vec::new();
    for program in form::cases::programs() {
        if super::control::check(cancel).is_err() {
            break;
        }
        let prefix = format!("{program}::");
        let own: Vec<_> = requested
            .iter()
            .filter(|case| case.name.starts_with(&prefix))
            .collect();
        let names: Vec<_> = own
            .iter()
            .map(|case| case.name[prefix.len()..].to_owned())
            .collect();
        if let Ok(outcomes) = run(program, &names) {
            executed.extend(
                own.into_iter()
                    .zip(outcomes)
                    .map(|(case, outcome)| CaseResult {
                        case: case.clone(),
                        outcome,
                    }),
            );
        }
    }
    executed
}
fn native_home(args: &CollectArgs) -> Result<PathBuf, String> {
    let home = args
        .codex_home
        .clone()
        .or_else(|| std::env::var_os("CODEX_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex")))
        .ok_or("native home unavailable")?;
    form::context::guard::role(&home).map_err(|_| "native home role refused".into())
}
/// What one live collector process left behind.
struct Live {
    steps: Vec<form::NativeStep>,
    contexts: Vec<form::context::CaseContext>,
    finished: bool,
    succeeded: bool,
    identity: bool,
    journal: bool,
}
/// One registered attempt: what runs, and the reviewed context it is judged against.
pub(super) struct Native<'a> {
    pub root: &'a Path,
    pub args: &'a CollectArgs,
    pub binary: &'a Path,
    pub built: &'a crate::depth_ci::native::Built,
    pub plan: &'a form::Plan,
    pub expected: &'a form::context::Expectations,
    pub approved: &'a [FileRef],
    pub cancel: &'a std::sync::atomic::AtomicBool,
}
impl Native<'_> {
    pub fn run(&self) -> Result<Execution, String> {
        self.check()?;
        self.after(tests(
            |program, names| self.built.run_tests(program, names, self.cancel),
            &self.plan.requested,
            self.cancel,
        ))
    }
    /// Refuse changed programs and an aliased project before anything runs.
    fn check(&self) -> Result<PathBuf, String> {
        super::control::check(self.cancel)?;
        if fingerprint(self.binary)? != self.plan.native.executable_sha256
            || fingerprint(&self.built.executable)? != self.built.executable_sha256
        {
            return Err("native/collector executable changed after registration".into());
        }
        let work = form::context::guard::role(&self.args.working_dir)
            .map_err(|_| "native working directory role refused")?;
        if !work.is_dir() || work == self.root || work.starts_with(self.root) {
            return Err("native project must be separate from producer source".into());
        }
        Ok(work)
    }
    /// The caller's usage is spent only when every reviewed test passed. Whatever stops the attempt,
    /// every outcome already reached stays in it.
    fn after(&self, mut executed: Vec<CaseResult>) -> Result<Execution, String> {
        let attempt = Path::new(&self.plan.context.path)
            .parent()
            .and_then(Path::to_str)
            .ok_or("missing attempt root")?;
        let passed =
            |results: &[CaseResult]| results.iter().all(|r| r.outcome == CaseOutcome::Passed);
        let live = live_cases(&self.plan.requested);
        let mut open =
            executed.len() + live.len() == self.plan.requested.len() && passed(&executed);
        let mut runs = Vec::new();
        for variant in [None, Some("external")] {
            if !open {
                break;
            }
            let Ok(run) = self
                .check()
                .and_then(|work| self.collect(attempt, &work, variant))
            else {
                open = false;
                break;
            };
            open = run.succeeded && run.identity && run.journal && passed(&results(&run.steps));
            runs.push(run);
        }
        let tests = executed.clone();
        let steps: Vec<_> = runs.iter().flat_map(|run| run.steps.clone()).collect();
        executed.extend(results(&steps));
        let observed = runs.iter().flat_map(|run| run.contexts.clone()).collect();
        let context = self.settle(observed, &live, &executed);
        // Copy only typed finite fields, never arbitrary child JSON, stdout, stderr or error text.
        let observations = Report {
            schema_version: 1,
            tests,
            runs: runs
                .iter()
                .map(|run| Run {
                    collector_finished: run.finished && run.succeeded,
                    final_identity_matches: run.identity,
                    journal_valid: run.journal,
                    results: run.steps.clone(),
                })
                .collect(),
        };
        let complete = super::control::check(self.cancel).is_ok()
            && open
            && observations.finished()
            && context.complete
            && fingerprint(self.binary).ok().as_deref()
                == Some(self.plan.native.executable_sha256.as_str())
            && executed.len() == self.plan.requested.len();
        Ok(Execution {
            cases: Cases {
                requested: self.plan.requested.clone(),
                executed,
                raw_output: crate::depth_ci::reference(
                    format!("{attempt}/journal.json"),
                    &canonical(&steps)?,
                ),
            },
            context,
            observations,
            complete,
        })
    }
    /// Attach the reviewed source and corroborating case to each fact a case observed, then judge
    /// the whole set exactly as admission will. The collector cannot call its own context complete.
    fn settle(
        &self,
        mut observed: Vec<form::context::CaseContext>,
        live: &[CaseIdentity],
        executed: &[CaseResult],
    ) -> form::context::Observation {
        for context in &mut observed {
            if let Some(expected) = self.expected.cases.iter().find(|e| e.case == context.case) {
                context.bindings = expected
                    .bindings
                    .iter()
                    .filter(|b| !context.missing.contains(&b.fact))
                    .cloned()
                    .collect();
            }
        }
        let mut context = form::context::Observation {
            schema_version: 1,
            complete: true,
            cases: observed,
        };
        context.complete = context
            .validate(
                self.expected,
                live,
                executed,
                self.approved,
                &self.plan.native.executable_sha256,
            )
            .is_ok();
        context
    }
    /// `variant` is `None` for the two variants that keep native's own sandbox.
    fn collect(&self, attempt: &str, work: &Path, variant: Option<&str>) -> Result<Live, String> {
        let output = format!("{attempt}/{}", variant.unwrap_or("execution"));
        let requested = asked(&self.plan.requested, variant.is_some());
        let home = native_home(self.args)?;
        // Native sees its own home, the disposable project and nothing else of the caller: no
        // variable, shell start-up file or second sign-in can change what a case runs with.
        let caller = work.join("caller-home");
        if variant.is_none() {
            fs::create_dir(&caller).map_err(|_| "the disposable project was already used")?;
        }
        let mut c = match variant {
            None => Command::new(&self.built.executable),
            Some(_) => {
                // Only the native home, the disposable project, this attempt and an empty temporary
                // folder, where native leaves its final message, stay writable.
                let mut c = Command::new(ENCLOSURE);
                c.args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"]);
                c.args(["--tmpfs", "/tmp"]);
                for path in [self.root, self.binary] {
                    c.arg("--ro-bind").args([path, path]);
                }
                for path in [home.as_path(), work, &self.root.join(attempt)] {
                    c.arg("--bind").args([path, path]);
                }
                c.args(["--unshare-pid", "--die-with-parent", "--"])
                    .arg(&self.built.executable);
                c
            }
        };
        c.args(["--live", "--context-guard", "--workspace"])
            .arg(self.root)
            .arg("--binary")
            .arg(self.binary)
            .arg("--working-dir")
            .arg(work)
            .arg("--expected-version")
            .arg(&self.plan.native.version)
            .arg("--output-dir")
            .arg(&output)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // The collector's own refusals reach the person running it. Nothing here is retained.
            .stderr(Stdio::inherit());
        if let Some(variant) = variant {
            c.args(["--variant", variant]);
        }
        c.arg("--codex-home")
            .arg(&home)
            .env_clear()
            .env("HOME", &caller)
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8");
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            c.process_group(0);
        }
        let status = wait_owned(
            c,
            self.cancel,
            Duration::from_secs(form::cases::ATTEMPT_TIMEOUT_SECONDS),
        )?;
        // Completed finite journals survive timeout, a missing final file, or a failed final probe.
        let (steps, journal) = read_steps(self.root, &output, &requested);
        let identity = self.identity(&output, &requested, &steps).unwrap_or(false);
        let contexts = steps
            .iter()
            .enumerate()
            .filter_map(|(i, step)| context(self.root, &output, i, step).ok())
            .collect();
        Ok(Live {
            steps,
            contexts,
            finished: status.is_some(),
            succeeded: status.is_some_and(|s| s.success()),
            identity,
            journal,
        })
    }
    fn identity(
        &self,
        output: &str,
        requested: &[CaseIdentity],
        steps: &[form::NativeStep],
    ) -> Result<bool, String> {
        let raw = bounded(self.root, &format!("{output}/observations.json"))?;
        let cases_bytes = bounded(self.root, &format!("{output}/cases.json"))?;
        let cases: Cases =
            serde_json::from_slice(&cases_bytes).map_err(|_| "invalid native cases")?;
        crate::depth_evidence::validate::cases(&cases)?;
        let observations: Value =
            serde_json::from_slice(&raw).map_err(|_| "invalid native observations")?;
        Ok(cases.requested == requested
            && cases.executed == results(steps)
            && cases.raw_output
                == crate::depth_ci::reference(format!("{output}/observations.json"), &raw)
            && observations["runner_sha256"] == self.built.executable_sha256
            && observations["selected_binary_sha256"] == self.plan.native.executable_sha256
            && observations["runtime_version"] == self.plan.native.version)
    }
}
fn context(
    root: &Path,
    output: &str,
    index: usize,
    step: &form::NativeStep,
) -> Result<form::context::CaseContext, String> {
    let raw = bounded(root, &format!("{output}/context-{index}.json"))?;
    let c: form::context::CaseContext =
        serde_json::from_slice(&raw).map_err(|_| "invalid finite context journal")?;
    if c.case != step.case
        || c.launches.len() > form::context::MAX_LAUNCHES
        || !c.bindings.is_empty()
        || !c.derived_defaults.is_empty()
    {
        return Err("native context journal differs".into());
    }
    Ok(c)
}
pub(in crate::depth_evidence::verdict) fn live_cases(cases: &[CaseIdentity]) -> Vec<CaseIdentity> {
    cases
        .iter()
        .filter(|case| form::cases::live(case).is_some())
        .cloned()
        .collect()
}
fn results(steps: &[form::NativeStep]) -> Vec<CaseResult> {
    steps
        .iter()
        .map(|s| CaseResult {
            case: s.case.clone(),
            outcome: s.outcome.clone(),
        })
        .collect()
}

#[cfg(test)]
pub(super) fn journal(
    root: &Path,
    output: &str,
    requested: &[CaseIdentity],
) -> Result<Cases, String> {
    let (steps, valid) = read_steps(root, output, requested);
    if !valid {
        return Err("native journal contains unavailable or malformed cases".into());
    }
    project(requested, output, &steps)
}
#[cfg(test)]
fn project(
    requested: &[CaseIdentity],
    output: &str,
    steps: &[form::NativeStep],
) -> Result<Cases, String> {
    Ok(Cases {
        requested: requested.into(),
        executed: results(steps),
        raw_output: crate::depth_ci::reference(
            format!("{output}/journal.json"),
            &canonical(&steps)?,
        ),
    })
}
fn read_steps(
    root: &Path,
    output: &str,
    requested: &[CaseIdentity],
) -> (Vec<form::NativeStep>, bool) {
    let mut steps = Vec::new();
    let mut missing = false;
    let mut valid = true;
    for (i, case) in requested.iter().enumerate() {
        let path = format!("{output}/case-{i}.json");
        match fs::symlink_metadata(root.join(&path)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                missing = true;
                continue;
            }
            Err(_) => {
                valid = false;
                continue;
            }
            Ok(_) => {}
        }
        if missing {
            valid = false;
        }
        let step = bounded(root, &path).and_then(|bytes| form::NativeStep::read(&bytes, case));
        match step {
            Ok(s) => steps.push(s),
            Err(_) => {
                valid = false;
            }
        }
    }
    (steps, valid)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn truncated_case_does_not_erase_an_earlier_finite_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let requested = form::cases::requested(&"a".repeat(64));
        fs::create_dir(tmp.path().join("execution")).unwrap();
        let step = form::NativeStep {
            case: requested[0].clone(),
            observation: form::NativeObservation::default(),
            outcome: CaseOutcome::Failed,
            elapsed_ms: 1,
            failure: Some(form::NativeFailure::RequestRefused),
        };
        fs::write(
            tmp.path().join("execution/case-0.json"),
            canonical(&step).unwrap(),
        )
        .unwrap();
        fs::write(tmp.path().join("execution/case-1.json"), b"{truncated").unwrap();
        let (steps, valid) = read_steps(tmp.path(), "execution", &requested);
        assert!(!valid);
        assert_eq!(steps, vec![step]);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod interruption_tests;
#[cfg(all(test, target_os = "linux"))]
pub(in crate::depth_evidence::verdict::native) mod process_tests;

#[cfg(all(test, target_os = "linux"))]
mod rehearsal;
