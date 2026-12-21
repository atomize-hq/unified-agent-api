//! What each live case must observe, and which observation closes each context fact.
//!
//! The expected values are written from the approved native regime, never copied from a run. No
//! request asks for the dedicated home's own pair of approval policy and sandbox, so a turn that ran
//! with the home's settings instead of the request's cannot pass.
use super::{
    turn::TurnSettings, Approval, Authentication, Binding, CaseContext, Config, ExpectedCase, Fact,
    FileRef, Route, Sandbox, ThreadApproval, ThreadOperation, ThreadSettings,
};
use crate::depth_evidence::{
    native::cases::{self, Effect},
    CaseIdentity,
};

/// The complete `config.toml` of the dedicated Codex home a live attempt uses. Its model is
/// [`super::REVIEWED_MODEL`]. Account plugins and apps stay off, so a signed-in account loads nothing
/// into the turn that this review did not see.
pub const HOME_CONFIG: &str = "\
model = \"gpt-6-sol\"
model_reasoning_effort = \"high\"
model_provider = \"openai\"
approval_policy = \"on-request\"
sandbox_mode = \"read-only\"
cli_auth_credentials_store = \"file\"

[features]
apps = false
plugins = false
remote_plugin = false
";
/// The reasoning effort of the reviewed home.
pub const REASONING_EFFORT: &str = "high";
/// SHA-256 of `codex-code-mode-host` from the Codex 0.156.1 release archive
/// `codex-code-mode-host-x86_64-unknown-linux-musl.tar.gz` (archive
/// `sha256:a929daa9f6a0bddc00c0c9e6402df117b125acd96f9d554f6c99c32c7e66c608`). Native runs the
/// tools of every model it offers this sign-in through that host, so it sits beside the binary.
pub const CODE_MODE_HOST_SHA256: &str =
    "45ba654b0e145406f3316be4729b886980ce811aa2e3b6ed4e033dd41ab524f1";

pub fn route(variant: &str, step: &str) -> Route {
    let operation = cases::operation(step);
    if variant == "interactive" || operation.starts_with("fork") {
        Route::AppServer
    } else if operation.starts_with("resume") {
        Route::ResumeExec
    } else {
        Route::InitialExec
    }
}
/// The programs a case starts, in order. An unattended run that resumes the last session first asks
/// an app server which one that is, and starts nothing more when there is none. A request the wrapper
/// refuses starts nothing at all.
pub fn programs(case: &CaseIdentity, route: Route) -> Vec<Route> {
    match cases::live(case) {
        Some((_, step)) if cases::refused(step) => vec![],
        Some((_, step))
            if route == Route::ResumeExec && cases::operation(step) == "resume-last" =>
        {
            let mut programs = vec![Route::AppServer, route];
            programs.truncate(if step.starts_with("no-match-") { 1 } else { 2 });
            programs
        }
        _ => vec![route],
    }
}
/// The programs the wrapper starts first to learn whether native takes one more folder: its version,
/// its features as JSON, which this version refuses, its features as text, and its help. The answer
/// holds for every later case in the same project.
pub fn probes(variant: &str, step: &str) -> usize {
    let first = (cases::steps(variant).into_iter()).find(|s| cases::extra_folder(variant, s));
    if first == Some(step) {
        4
    } else {
        0
    }
}
/// The source that implements each fact's observation.
pub(crate) fn source(fact: Fact) -> &'static str {
    match fact {
        Fact::LayerInputs | Fact::LoaderEffects | Fact::AuthenticationResolver => {
            "crates/xtask/src/depth_evidence/native/context/guard.rs"
        }
        Fact::TransitiveRuntime => {
            "crates/xtask/src/depth_evidence/native/context/guard/runtime.rs"
        }
        Fact::EffectiveTurn => "crates/xtask/src/depth_evidence/native/context/turn.rs",
        Fact::MutationScope => "crates/xtask/src/depth_evidence/native/context/guard/project.rs",
    }
}
/// The case whose own outcome corroborates a fact. A case that completes a turn speaks for itself;
/// one that is stopped or finds no session relies on the same operation completing.
fn corroboration(fact: Fact, variant: &str, step: &str) -> String {
    let completes = !cases::interrupted(step) && !cases::sessionless(step);
    let initial = cases::steps(variant)[0];
    match fact {
        // Only this route reads native's effective configuration and managed requirements.
        Fact::LayerInputs => cases::live_name("interactive", "initial"),
        Fact::AuthenticationResolver | Fact::EffectiveTurn if !completes => {
            cases::live_name(variant, cases::operation(step))
        }
        Fact::TransitiveRuntime => cases::live_name(variant, initial),
        _ => cases::live_name(variant, step),
    }
}
/// The approved context of one live case. `approved` supplies the reviewed source files.
pub(crate) fn case(case: &CaseIdentity, approved: &[FileRef]) -> Result<ExpectedCase, String> {
    let (variant, step) = cases::live(case).ok_or("not a live native case")?;
    let route = route(variant, step);
    let effect = cases::effect(step);
    let absent = cases::sessionless(step);
    let operation = cases::operation(step);
    let approval = match (variant, effect) {
        ("interactive", Some(Effect::Command { .. } | Effect::File { .. })) => {
            let file = matches!(effect, Some(Effect::File { .. }));
            ThreadApproval::Granular {
                sandbox_approval: true,
                rules: !file,
                mcp_elicitations: file,
                request_permissions: false,
                skill_approval: file,
            }
        }
        ("interactive", _) if cases::strict(step) => ThreadApproval::Untrusted,
        ("interactive", _) => ThreadApproval::OnRequest,
        _ => ThreadApproval::Never,
    };
    let sandbox = if variant == "external" {
        Sandbox::DangerFullAccess
    } else if cases::strict(step) {
        Sandbox::ReadOnly
    } else {
        Sandbox::WorkspaceWrite
    };
    let managed = route == Route::AppServer;
    Ok(ExpectedCase {
        case: case.clone(),
        route,
        programs: programs(case, route),
        // Start and resume read the configuration; fork does not, and neither does a resume that
        // stops because the session list is empty, or a request the wrapper refuses.
        config: (managed
            && !cases::refused(step)
            && !operation.starts_with("fork")
            && (!absent || operation != "resume-last"))
            .then_some(Config {
                model_reviewed: true,
                provider_openai: true,
                approval: Some(Approval::OnRequest),
                // The adapter starts the server with the requested sandbox, over the home's read-only.
                sandbox: Some(sandbox),
                origins_present: true,
                layers_complete: false,
                requirements_empty: true,
            }),
        thread_settings: (managed && !absent).then(|| ThreadSettings {
            operation: match operation {
                o if o.starts_with("resume") => ThreadOperation::Resume,
                o if o.starts_with("fork") => ThreadOperation::Fork,
                _ => ThreadOperation::Start,
            },
            model_reviewed: true,
            provider_openai: true,
            service_tier_default: true,
            approval: Some(approval.clone()),
            reviewer_user: true,
            sandbox_mode: Some(sandbox),
            cwd_matches: true,
            // This compares the reply with the roots the request named, and a fork names none. Its
            // effective roots are judged from the turn's own record below.
            runtime_roots_match: !operation.starts_with("fork"),
            instructions_empty: true,
        }),
        turn_accepted: (managed && !absent).then_some(true),
        project_unchanged: Some(true),
        authentication: Some(Authentication::File),
        turn: (!absent).then_some(TurnSettings {
            version_matches: true,
            provider_openai: true,
            model_reviewed: true,
            approval: Some(approval),
            reviewer_user: true,
            sandbox_mode: Some(sandbox),
            sandbox_narrow: true,
            cwd_matches: true,
            roots_match: true,
            source_matches: true,
        }),
        bindings: Fact::ALL
            .into_iter()
            .map(|fact| {
                Ok(Binding {
                    fact,
                    source: approved
                        .iter()
                        .find(|f| f.path == source(fact))
                        .ok_or("a context observation lacks approved source")?
                        .clone(),
                    corroboration: CaseIdentity {
                        name: corroboration(fact, variant, step),
                        executable_sha256: case.executable_sha256.clone(),
                    },
                })
            })
            .collect::<Result<_, String>>()?,
        derived_defaults: vec![],
    })
}
impl CaseContext {
    /// List the facts this case did not establish. It is the collector's own account of what it
    /// saw, and it never approves the values: those are compared with the reviewed ones later.
    pub fn settle(&mut self) {
        let (variant, step) = match cases::live(&self.case) {
            Some((variant, step)) => (variant.to_owned(), step.to_owned()),
            None => (String::new(), String::new()),
        };
        let guarded = self.local_before && self.local_after;
        let count = 2 * programs(&self.case, self.route).len();
        let launched = |check: fn(&super::Launch) -> bool| {
            self.launches.len() == count && self.launches.iter().all(check)
        };
        let recorded =
            self.turn.is_some() || cases::sessionless(&step) || cases::interrupted(&step);
        let observed = |fact: Fact| match fact {
            Fact::LayerInputs => {
                guarded
                    && launched(|l| l.home_matches && l.environment_known)
                    && self
                        .config
                        .as_ref()
                        .map_or(true, |c| c.origins_present && c.requirements_empty)
            }
            Fact::AuthenticationResolver => guarded && self.authentication.is_some(),
            Fact::TransitiveRuntime => self.self_contained && launched(|l| l.binary_matches),
            Fact::EffectiveTurn => recorded,
            Fact::LoaderEffects => {
                guarded
                    && self
                        .thread_settings
                        .as_ref()
                        .map_or(true, |t| t.instructions_empty)
            }
            Fact::MutationScope => self.project_unchanged == Some(true),
        };
        let missing = Fact::ALL
            .into_iter()
            .filter(|fact| variant.is_empty() || !self.diagnostics_valid || !observed(*fact))
            .collect();
        self.missing = missing;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn approved() -> Vec<FileRef> {
        Fact::ALL
            .into_iter()
            .map(|fact| FileRef {
                path: source(fact).into(),
                sha256: "c".repeat(64),
            })
            .collect()
    }
    /// A context that observes exactly what `case` expects.
    fn observed(expected: &ExpectedCase) -> CaseContext {
        let launches = expected.programs.iter().flat_map(|route| {
            [false, true].map(|spawned| super::super::Launch {
                route: *route,
                spawned,
                binary_matches: true,
                cwd_matches: true,
                home_matches: true,
                environment_known: true,
            })
        });
        let mut context = CaseContext {
            case: expected.case.clone(),
            route: expected.route,
            local_before: true,
            local_after: true,
            launches: launches.collect(),
            config: expected.config.clone(),
            thread_settings: expected.thread_settings.clone(),
            turn_accepted: expected.turn_accepted,
            project_unchanged: expected.project_unchanged,
            authentication: expected.authentication,
            self_contained: true,
            turn: expected.turn.clone(),
            bindings: vec![],
            missing: vec![],
            derived_defaults: vec![],
            diagnostics_valid: true,
        };
        context.settle();
        context
    }
    #[test]
    fn every_live_case_has_a_complete_expectation_and_a_live_corroboration() {
        let population = cases::requested(&"a".repeat(64));
        for identity in &population {
            let expected = case(identity, &approved()).unwrap();
            assert_eq!(expected.bindings.len(), Fact::ALL.len());
            for binding in &expected.bindings {
                assert!(
                    population.contains(&binding.corroboration),
                    "{} {:?}",
                    identity.name,
                    binding.fact
                );
            }
            assert!(
                observed(&expected).missing.is_empty(),
                "{:?}",
                identity.name
            );
        }
        assert!(case(&population[0], &[]).is_err());
    }
    #[test]
    fn only_an_unattended_resume_of_the_last_session_asks_first() {
        use Route::{AppServer, ResumeExec};
        for identity in cases::requested("a") {
            let (variant, step) = cases::live(&identity).unwrap();
            let expected = case(&identity, &approved()).unwrap();
            let programs = match step {
                step if cases::refused(step) => vec![],
                _ if variant == "interactive" => vec![AppServer],
                "no-match-resume-last" => vec![AppServer],
                step if step.ends_with("resume-last") => vec![AppServer, ResumeExec],
                _ => vec![expected.route],
            };
            assert_eq!(expected.programs, programs, "{}", identity.name);
            let seen = observed(&expected).launches;
            assert!(super::super::launched(&seen, &programs));
            // Neither a program that never started nor one the case does not need is accepted.
            let one = observed(&case(&cases::requested("a")[0], &approved()).unwrap()).launches;
            assert!(seen.is_empty() || !super::super::launched(&seen[1..], &programs));
            let extra = [seen, one].concat();
            assert!(!super::super::launched(&extra, &programs));
        }
    }
    #[test]
    fn a_home_setting_never_equals_the_requested_one() {
        let home: serde_json::Value = toml_edit::de::from_str(HOME_CONFIG).unwrap();
        for identity in cases::requested("a") {
            let expected = case(&identity, &approved()).unwrap();
            let (_, step) = cases::live(&identity).unwrap();
            let Some(turn) = expected.turn else { continue };
            // Either one may equal the home's: only the pair tells the two apart.
            let own = (
                turn.approval == Some(ThreadApproval::OnRequest),
                turn.sandbox_mode == Some(Sandbox::ReadOnly),
            );
            assert_ne!(own, (true, true), "{step}");
            assert_eq!(own.1, cases::strict(step), "{step}");
        }
        assert_eq!(home["sandbox_mode"], "read-only");
        assert_eq!(home["approval_policy"], "on-request");
    }
    #[test]
    fn each_lost_observation_leaves_its_own_fact_missing() {
        let identity = CaseIdentity {
            name: cases::live_name("interactive", "initial"),
            executable_sha256: "a".repeat(64),
        };
        let complete = observed(&case(&identity, &approved()).unwrap());
        type Edit = fn(&mut CaseContext);
        let edits: [(Fact, Edit); 6] = [
            (Fact::LayerInputs, |c| {
                c.config.as_mut().unwrap().requirements_empty = false
            }),
            (Fact::AuthenticationResolver, |c| c.authentication = None),
            (Fact::TransitiveRuntime, |c| c.self_contained = false),
            (Fact::EffectiveTurn, |c| c.turn = None),
            (Fact::LoaderEffects, |c| {
                c.thread_settings.as_mut().unwrap().instructions_empty = false
            }),
            (Fact::MutationScope, |c| c.project_unchanged = Some(false)),
        ];
        for (fact, edit) in edits {
            let mut context = complete.clone();
            edit(&mut context);
            context.settle();
            assert_eq!(context.missing, vec![fact]);
        }
        let mut context = complete.clone();
        context.diagnostics_valid = false;
        context.settle();
        assert_eq!(context.missing.len(), Fact::ALL.len());
    }
}
