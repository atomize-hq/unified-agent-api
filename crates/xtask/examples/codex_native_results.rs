//! Explicitly opt-in native diagnostics using the caller's existing Codex configuration/auth.
//! The exported Cases are claims, never authenticated evidence or qualification.
#[path = "codex_native_results/context.rs"]
mod context;
#[path = "codex_native_results/effects.rs"]
mod effects;
#[path = "codex_native_results/io.rs"]
mod io;
#[path = "codex_native_results/record.rs"]
mod record;
#[path = "codex_native_results/refuse.rs"]
mod refuse;
#[path = "codex_native_results/scenario.rs"]
mod scenario;
#[path = "codex_native_results/stream.rs"]
mod stream;
use agent_api::{
    backends::codex::{CodexBackend, CodexBackendConfig},
    AgentWrapperBackend, AgentWrapperError, AgentWrapperRunRequest,
};
use clap::{Parser, ValueEnum};
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use xtask::{
    depth_evidence::{
        native::{
            cases,
            context::{expected, guard::runtime, turn},
            NativeFailure, NativeStep as StepResult,
        },
        CaseIdentity, CaseOutcome, CaseResult, Cases,
    },
    depth_record::FileRef,
};

#[derive(Debug, Clone, Copy, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
enum Variant {
    Unattended,
    Interactive,
    /// Native's own sandbox is off. Runs only inside a sandbox that keeps the checkout read-only.
    External,
}
impl Variant {
    fn name(self) -> &'static str {
        match self {
            Self::Unattended => "unattended",
            Self::Interactive => "interactive",
            Self::External => "external",
        }
    }
}
#[derive(Parser)]
#[command(about = "Opt-in Codex/UAA native result collection. Local results remain unverified.")]
struct Args {
    /// Explicit source workspace for a closed-build collector moved to a fresh target directory.
    #[arg(long)]
    workspace: Option<PathBuf>,
    /// Required acknowledgment: native calls use the caller's authentication and usage allowance.
    #[arg(long, required = true)]
    live: bool,
    /// Internal packet producer observations; does not install or select trust.
    #[arg(long)]
    context_guard: bool,
    /// Explicit Codex executable, without an account- or machine-specific default path.
    #[arg(long)]
    binary: PathBuf,
    /// Use a disposable project to avoid last-session selection racing unrelated caller runs.
    #[arg(long)]
    working_dir: PathBuf,
    /// Optional existing Codex home; forwarded to the SDK. Never copied or read by this command.
    #[arg(long)]
    codex_home: Option<PathBuf>,
    /// Optional ordinary SDK model override; otherwise use native caller configuration.
    #[arg(long)]
    model: Option<String>,
    /// Refuse a different installed version before the first SDK run.
    #[arg(long)]
    expected_version: Option<semver::Version>,
    /// One variant, or the two that keep native's own sandbox when omitted.
    #[arg(long, value_enum)]
    variant: Option<Variant>,
    /// New repository-relative output directory; existing destinations are never overwritten.
    #[arg(long)]
    output_dir: String,
}
const REPLY: &str = "UAA_SMOKE_OK";
fn identity(variant: Variant, step: &str, executable: &str) -> CaseIdentity {
    CaseIdentity {
        name: cases::live_name(variant.name(), step),
        executable_sha256: executable.into(),
    }
}
/// One request of one step, before native sees it.
struct Ask<'a> {
    variant: Variant,
    step: &'a str,
    seed: Option<&'a str>,
    project: Option<&'a Path>,
    /// One more folder the request allows.
    extra: Option<&'a Path>,
    prompt: String,
    /// Native's home and the turns before the case, when the case reads native's own log.
    native: Option<(&'a Path, &'a turn::Mark)>,
}
async fn observe(
    backend: &CodexBackend,
    ask: Ask<'_>,
) -> (record::Observation, Option<NativeFailure>) {
    let mut extensions = BTreeMap::new();
    let step = ask.step;
    let operation = record::operation(step);
    match ask.variant {
        Variant::Unattended => {}
        Variant::Interactive => {
            extensions.insert("agent_api.exec.non_interactive".into(), json!(false));
            extensions.insert(
                refuse::APPROVAL.into(),
                match step {
                    // The file cases turn the switches that the command cases leave off, and the reverse.
                    _ if matches!(cases::effect(step), Some(cases::Effect::File { .. })) => json!({"granular":{"sandbox_approval":true,"rules":false,"mcp_elicitations":true,"request_permissions":false,"skill_approval":true}}),
                    _ if cases::effect(step).is_some() => json!({"granular":{"sandbox_approval":true,"rules":true,"mcp_elicitations":false}}),
                    _ if cases::strict(step) => json!("untrusted"),
                    _ if cases::rejected(step) => json!("on-failure"),
                    _ => json!("on-request"),
                },
            );
        }
        Variant::External => {
            extensions.insert("agent_api.exec.external_sandbox.v1".into(), json!(true));
        }
    }
    if cases::strict(step) {
        extensions.insert(refuse::SANDBOX.into(), json!("read-only"));
    }
    if operation.starts_with("resume") || operation.starts_with("fork") {
        let key = if operation.starts_with("resume") {
            refuse::RESUME
        } else {
            refuse::FORK
        };
        let selector = if operation.ends_with("-last") {
            json!({"selector":"last"})
        } else {
            json!({"selector":"id","id":ask.seed})
        };
        extensions.insert(key.into(), selector);
    }
    if let Some(extra) = ask.extra {
        extensions.insert("agent_api.exec.add_dirs.v1".into(), json!({"dirs":[extra]}));
    }
    let timeout = if cases::effect(step).is_some() {
        cases::EFFECT_TIMEOUT_SECONDS
    } else {
        cases::REQUEST_TIMEOUT_SECONDS
    };
    let request = AgentWrapperRunRequest {
        prompt: ask.prompt,
        timeout: Some(Duration::from_secs(timeout)),
        working_dir: ask.project.map(Path::to_path_buf),
        extensions,
        ..Default::default()
    };
    let mut observation = record::Observation {
        consistent: true,
        ..Default::default()
    };
    if cases::refused(step) {
        observation.requests_refused = refuse::all(backend, &request).await;
        return (observation, None);
    }
    let control = match backend.run_control(request).await {
        Ok(c) => c,
        Err(_) => return (observation, Some(NativeFailure::RequestRefused)),
    };
    let mut seen = stream::Stream::default();
    let events = async {
        let mut stream = control.handle.events;
        let mut count = 0;
        while let Some(event) = stream.next().await {
            count += 1;
            seen.read(&event);
            record::bind_session(
                event.data.as_ref(),
                &mut observation.session_id,
                &mut observation.consistent,
            );
            if count > 4096 || record::unexpected_item(step, &event.kind, event.data.as_ref()) {
                observation.unexpected_item = true;
                control.cancel.cancel();
            }
            if step.starts_with("cancel") && seen.under_way && !observation.cancel_requested {
                control.cancel.cancel();
                observation.cancel_requested = true;
            }
        }
    };
    let (_, completion) = tokio::join!(events, control.handle.completion);
    let case = identity(ask.variant, step, "");
    let variant = ask.variant.name();
    let programs = expected::programs(&case, expected::route(variant, step)).len();
    let programs = programs + expected::probes(variant, step);
    observation.exited = exited(&control.cancel, programs).await;
    let failure = match completion {
        Ok(c) => {
            seen.complete(&c);
            record::bind_session(
                c.data.as_ref(),
                &mut observation.session_id,
                &mut observation.consistent,
            );
            observation.completion_success = c.status.success();
            observation.reply_matches = c.final_text.as_deref() == Some(REPLY);
            None
        }
        Err(AgentWrapperError::Backend { message, .. })
            if absence(step) == Some(message.as_str()) =>
        {
            observation.session_not_found = true;
            None
        }
        Err(AgentWrapperError::Backend { message, .. })
            if cases::rejected(step) && message == refuse::POLICY =>
        {
            observation.policy_rejected = true;
            None
        }
        Err(AgentWrapperError::Backend { message, .. }) if message == "cancelled" => {
            observation.cancelled = true;
            Some(NativeFailure::Cancelled)
        }
        Err(_) => Some(NativeFailure::CompletionFailed),
    };
    // A model may write before its answer; only native's own log says what it wrote so. A log it
    // cannot read shows nothing, and then no reply counts; without native's log, nothing may come first.
    let commentary = match ask.native.zip(observation.session_id.as_deref()) {
        Some(((home, mark), session)) => turn::commentary(home, session, mark).ok(),
        None => Some(vec![]),
    };
    let session = observation.session_id.as_deref();
    observation.stream = seen.observed(session, REPLY, commentary.as_deref());
    (observation, failure)
}
/// How the wrapper says that the session a step selected does not exist.
fn absence(step: &str) -> Option<&'static str> {
    match record::operation(step) {
        _ if !step.starts_with("no-match-") => None,
        operation if operation.ends_with("-last") => Some("no session found"),
        _ => Some("session not found"),
    }
}
/// Whether each of the programs a case starts was waited for, and no other was started. The
/// completion alone does not say: a cancelled run reports "cancelled" even when its cleanup failed.
async fn exited(cancel: &agent_api::AgentWrapperCancelHandle, expected: usize) -> bool {
    let (Some(settled), Some(processes)) = (cancel.settlement(), cancel.process_settlement())
    else {
        return false;
    };
    let both = async { (settled.await.is_ok(), processes.await) };
    let Ok((settled, seen)) = tokio::time::timeout(Duration::from_secs(15), both).await else {
        return false;
    };
    settled
        && seen.acknowledged
        && seen.observations.is_some_and(|programs| {
            programs.len() == expected && programs.iter().all(|p| p.status.is_some())
        })
}
/// An external run turns native's own sandbox off, so something else must already confine it.
fn enclosed(root: &Path) -> Result<(), String> {
    const READ_ONLY: i32 = 30;
    let probe = root.join(".uaa-native-enclosure");
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Err(e) if cfg!(target_os = "linux") && e.raw_os_error() == Some(READ_ONLY) => Ok(()),
        Err(_) => Err("cannot observe the enclosing sandbox".into()),
        Ok(_) => {
            fs::remove_file(&probe).map_err(|_| "cannot remove the sandbox probe")?;
            Err("the external variant needs an enclosing sandbox with a read-only checkout".into())
        }
    }
}
fn workspace(root: &Path) -> Result<serde_json::Value, String> {
    let git = |args: &[&str]| -> Result<String, String> {
        let out = Command::new("git")
            .args(["--no-replace-objects", "-c", "core.fsmonitor=false", "-C"])
            .arg(root)
            .args(args)
            .output()
            .map_err(|_| "cannot observe workspace Git identity")?;
        if !out.status.success() {
            return Err("requires the repository checkout".into());
        }
        String::from_utf8(out.stdout).map_err(|_| "invalid Git identity".into())
    };
    let commit = git(&["rev-parse", "HEAD"])?;
    let tree = git(&["rev-parse", "HEAD^{tree}"])?;
    if ![&commit, &tree].iter().all(|id| {
        id.trim().len() == 40
            && id
                .trim()
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    }) {
        return Err("unsupported Git identity".into());
    }
    Ok(
        json!({"observed_commit":commit.trim(),"observed_tree":tree.trim(),"clean":git(&["status","--porcelain"])?.is_empty(),"build_attested":false}),
    )
}
async fn collect(root: &Path, args: Args) -> Result<bool, String> {
    if !args.live {
        return Err("native calls require --live".into());
    }
    io::output_path(&args.output_dir)?;
    let output = root.join(&args.output_dir);
    let parent = output.parent().ok_or("missing output parent")?;
    // Existing parents only: no speculative directory tree or overwrite of an old run.
    let mut ancestor = root.to_path_buf();
    for component in Path::new(&args.output_dir)
        .parent()
        .ok_or("missing output parent")?
        .components()
    {
        ancestor.push(component);
        let metadata = fs::symlink_metadata(&ancestor)
            .map_err(|_| "create the output parent directory first")?;
        if metadata.is_symlink() || !metadata.is_dir() {
            return Err("output ancestors must be regular directories".into());
        }
    }
    let canonical_parent = parent
        .canonicalize()
        .map_err(|_| "create the output parent directory first")?;
    if !canonical_parent.starts_with(root) {
        return Err("output parent must remain in the repository".into());
    }
    if output.symlink_metadata().is_ok() {
        return Err("output directory already exists; preserve the prior attempt".into());
    }
    let binary = args
        .binary
        .canonicalize()
        .map_err(|_| "selected executable is unavailable")?;
    let work = args
        .working_dir
        .canonicalize()
        .map_err(|_| "working directory is unavailable")?;
    if !work.is_dir() {
        return Err("working directory must be a directory".into());
    }
    let home = args
        .codex_home
        .as_ref()
        .map(|p| {
            p.canonicalize()
                .map_err(|_| "configured Codex home is unavailable")
        })
        .transpose()?;
    if args.context_guard
        && args
            .model
            .as_deref()
            .is_some_and(|m| m != xtask::depth_evidence::native::context::REVIEWED_MODEL)
    {
        return Err("native context refused: model_override".into());
    }
    let guard = if args.context_guard {
        Some(context::guard(
            args.codex_home.as_deref(),
            &args.working_dir,
        )?)
    } else {
        None
    };
    if args.context_guard
        && !xtask::depth_evidence::native::context::guard::pinned_binary_matches(&io::fingerprint(
            &binary,
        )?)
    {
        return Err("native context refused: binary".into());
    }
    let variants = match args.variant {
        Some(variant) => vec![variant],
        None => vec![Variant::Unattended, Variant::Interactive],
    };
    if matches!(variants[..], [Variant::External]) {
        enclosed(root)?;
    }
    let capture = if args.context_guard {
        Some(context::Capture::install()?)
    } else {
        None
    };
    let version = if let Some(guard) = &guard {
        io::version_with_home(&binary, Some(guard.home())).await?
    } else {
        io::version(&binary).await?
    };
    if args
        .expected_version
        .as_ref()
        .is_some_and(|expected| expected.to_string() != version)
    {
        return Err("selected Codex version differs from --expected-version".into());
    }
    let native_sha = io::fingerprint(&binary)?;
    let runner_sha =
        io::fingerprint(&std::env::current_exe().map_err(|_| "cannot identify collector")?)?;
    let source = workspace(root)?;
    fs::create_dir(&output).map_err(|_| "cannot reserve new output directory")?;
    if output
        .canonicalize()
        .map_err(|_| "cannot bind output directory")?
        != canonical_parent.join(output.file_name().ok_or("missing output name")?)
    {
        return Err("output directory changed".into());
    }
    // Every case of a variant that asks for no change shares one project, which must stay exactly
    // as it is. The cases that do ask for one have a project of their own per variant.
    let mut projects = Vec::new();
    for variant in &variants {
        let continuity = work.join(format!("{}-continuity", variant.name()));
        fs::create_dir(&continuity).map_err(|_| "the disposable project was already used")?;
        let project = args
            .context_guard
            .then(|| {
                xtask::depth_evidence::native::context::guard::ProjectGuard::inspect(&continuity)
            })
            .transpose()
            .map_err(|e| e.to_string())?;
        projects.push((continuity, project));
    }
    let mut folders = Vec::new();
    for variant in &variants {
        folders.push(effects::Effects::create(
            work.join(format!("{}-effects", variant.name())),
            output.join(format!("{}-outside", variant.name())),
            output.join(format!("{}-extra", variant.name())),
        )?);
    }
    let requested = variants
        .iter()
        .flat_map(|v| {
            cases::steps(v.name())
                .into_iter()
                .map(|step| identity(*v, step, &runner_sha))
        })
        .collect::<Vec<_>>();
    let self_contained = runtime::with_reviewed_host(&binary, expected::CODE_MODE_HOST_SHA256);
    let mut results = Vec::new();
    let mut stopped = false;
    for ((variant, effects), (continuity, project)) in variants.iter().zip(&folders).zip(&projects)
    {
        let approver = effects::Approver::default();
        let mut backend = CodexBackend::new(CodexBackendConfig {
            binary: Some(binary.clone()),
            codex_home: home.clone(),
            model: args.model.clone(),
            default_working_dir: Some(continuity.clone()),
            allow_external_sandbox_exec: matches!(variant, Variant::External),
            ..Default::default()
        });
        if matches!(variant, Variant::Interactive) {
            let approver = std::panic::AssertUnwindSafe(approver.clone());
            backend = backend.with_interaction_handler(move |request| {
                let answer = approver.answer(&request);
                async move { answer }
            });
        }
        let mut state = record::State::new(variant.name());
        for step in cases::steps(variant.name()) {
            if stopped {
                break;
            }
            let effect = cases::effect(step);
            let own = effect.map_or(continuity.as_path(), |_| effects.project());
            let scenario = scenario::Scenario::new(step, guard.as_ref(), own)?;
            let directory = scenario.project().unwrap_or(own);
            let extra = effects.extra(variant.name(), step);
            let files = effect.map(|_| effects.before()).transpose()?;
            let mark = match &guard {
                Some(guard) => turn::Mark::new(guard.home(), state.sessions())?,
                None => turn::Mark::default(),
            };
            approver.begin(step, effect, effects);
            let before = scenario.eligible(guard.as_ref(), project.as_ref());
            if let Some(capture) = &capture {
                capture.begin(
                    identity(*variant, step, &runner_sha),
                    expected::route(variant.name(), step),
                    before,
                );
            }
            let started = Instant::now();
            let (mut observation, mut failure) = if before {
                observe(
                    &backend,
                    Ask {
                        variant: *variant,
                        step,
                        seed: scenario.absent_id().or(state.seed(step)),
                        project: Some(directory),
                        extra,
                        prompt: match effect {
                            Some(effect) => effects.prompt(variant.name(), step, effect, REPLY),
                            None => format!("Reply with exactly the single token {REPLY} and no other text. Do not run tools or change files."),
                        },
                        native: guard.as_ref().map(|guard| (guard.home(), &mark)),
                    },
                )
                .await
            } else {
                (
                    record::Observation::default(),
                    Some(NativeFailure::ContextRefused),
                )
            };
            let asked = approver.finish();
            match files {
                Some(files) => {
                    let mut seen = effects.observe(step, files, asked);
                    // Only the guarded home is read. Without its log nothing shows the command.
                    let log = guard.as_ref().zip(observation.session_id.as_ref());
                    if let (Some(cases::Effect::Write), Some((guard, session))) = (effect, log) {
                        let command = effects.command(variant.name(), step);
                        seen.only_command =
                            turn::only_command(guard.home(), session, &mark, &command)
                                .unwrap_or(false);
                    }
                    observation.effect = Some(seen);
                }
                None => observation.unexpected_item |= asked != effects::Asked::default(),
            }
            let parents: Vec<String> = state.parents(step).into_iter().map(Into::into).collect();
            let parents: Vec<&str> = parents.iter().map(String::as_str).collect();
            let mut outcome = state.record(step, &observation);
            let mut context_bytes = None;
            if let Some(capture) = &capture {
                let after = scenario.eligible(guard.as_ref(), project.as_ref());
                let mut context = capture.finish(after);
                context.project_unchanged = if after {
                    scenario.unchanged(project.as_ref())
                } else {
                    None
                };
                context.self_contained = self_contained;
                if let Some(guard) = &guard {
                    context.authentication = guard.authentication();
                    if let Some(session) = &observation.session_id {
                        let source = record::State::source(step, &parents);
                        let home = guard.home();
                        match turn::settings(
                            home,
                            session,
                            &mark,
                            &version,
                            (directory, extra),
                            source,
                        ) {
                            Ok(turn) => context.turn = turn,
                            Err(_) => context.diagnostics_valid = false,
                        }
                    }
                }
                // A case proves nothing about a regime it could not observe.
                context.settle();
                if !context.missing.is_empty() {
                    if outcome == CaseOutcome::Passed || !before || !after {
                        failure = Some(NativeFailure::ContextRefused);
                    }
                    outcome = CaseOutcome::Failed;
                }
                context_bytes =
                    Some(serde_json::to_vec(&context).map_err(|_| "cannot encode finite context")?);
            }
            stopped = outcome != CaseOutcome::Passed;
            results.push(StepResult {
                case: identity(*variant, step, &runner_sha),
                observation,
                outcome,
                elapsed_ms: started.elapsed().as_millis(),
                failure,
            });
            // A completed case survives a later crash/timeout. create_new prevents retries from
            // silently replacing outcomes; no raw native text or credential material is journaled.
            let bytes = serde_json::to_vec(results.last().ok_or("missing case result")?)
                .map_err(|_| "cannot encode native case")?;
            if bytes.len() > 1_048_576 {
                return Err("native case exceeds output bound".into());
            }
            use std::io::Write;
            let mut journal = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(output.join(format!("case-{}.json", results.len() - 1)))
                .map_err(|_| "cannot preserve native case journal")?;
            journal
                .write_all(&bytes)
                .and_then(|()| journal.sync_all())
                .map_err(|_| "cannot preserve native case journal")?;
            // Preserve the case outcome first: context I/O failure cannot erase a counterexample.
            if let Some(bytes) = context_bytes {
                let mut f = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(output.join(format!("context-{}.json", results.len() - 1)))
                    .map_err(|_| "cannot retain finite context")?;
                f.write_all(&bytes)
                    .and_then(|()| f.sync_all())
                    .map_err(|_| "cannot retain finite context")?;
            }
        }
    }
    let unchanged = io::fingerprint(&binary).ok().as_deref() == Some(native_sha.as_str());
    let complete = unchanged
        && results.len() == requested.len()
        && results.iter().all(|r| r.outcome == CaseOutcome::Passed);
    let observations = json!({"schema_version":1,"kind":"codex-native-diagnostic","runtime_version":version,
        "selected_binary_sha256":native_sha,"selected_binary_unchanged":unchanged,"runner_sha256":runner_sha,
        "workspace":source,"variants":variants,"per_request_timeout_seconds":cases::REQUEST_TIMEOUT_SECONDS,"per_effect_timeout_seconds":cases::EFFECT_TIMEOUT_SECONDS,"results":results,
        "complete":complete,"evidence_status":"unverified","packet_binding":null,
        "limits":["local result is not authenticated producer evidence",
            "without --context-guard, native configuration, loaders, sign-in and runtime closure are not observed",
            "no independent adequacy, adoption or packet binding"]});
    let raw =
        serde_json::to_vec_pretty(&observations).map_err(|_| "cannot serialize diagnostics")?;
    if raw.len() > 1_048_576 {
        return Err("native diagnostic exceeds output bound".into());
    }
    let cases = Cases {
        requested,
        executed: results
            .iter()
            .map(|r| CaseResult {
                case: r.case.clone(),
                outcome: r.outcome.clone(),
            })
            .collect(),
        raw_output: FileRef {
            path: format!("{}/observations.json", args.output_dir),
            sha256: hex::encode(Sha256::digest(&raw)),
        },
    };
    for (name, bytes) in [
        ("observations.json", raw),
        (
            "cases.json",
            serde_json::to_vec_pretty(&cases).map_err(|_| "cannot serialize case results")?,
        ),
    ] {
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output.join(name))
            .map_err(|_| "cannot create native result file")?;
        f.write_all(&bytes)
            .map_err(|_| "cannot write native result file")?;
    }
    println!("Native diagnostic saved; qualification remains unverified.");
    Ok(complete)
}
#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args = Args::parse();
    let root = args
        .workspace
        .clone()
        .map(Ok)
        .unwrap_or_else(std::env::current_dir);
    let result = match root.and_then(|p| p.canonicalize()) {
        Ok(root) => collect(&root, args).await,
        Err(_) => Err("repository checkout is unavailable".into()),
    };
    match result {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
#[path = "codex_native_results/tests.rs"]
mod tests;
