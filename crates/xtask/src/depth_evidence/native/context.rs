//! Untrusted finite observations. Only private native admission can make a verdict.
use super::{CaseIdentity, CaseOutcome, CaseResult, FileRef};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
#[path = "../../../../codex/src/native_context/projection.rs"]
mod projection;
pub(crate) use projection::environment_known;
pub use projection::{
    Approval, Config, Launch, Route, Sandbox, ThreadApproval, ThreadOperation, ThreadSettings,
    REVIEWED_MODEL,
};
pub const TRACE_TARGET: &str = projection::TARGET;
pub(crate) const INPUTS: [&str; 2] = [
    "cli_manifests/codex/reports/0.156.1/pilot-runtime-context.json",
    "cli_manifests/codex/reports/0.156.1/pilot-protocol-facts.json",
];
pub mod expected;
pub mod guard;
pub mod turn;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fact {
    LayerInputs,
    AuthenticationResolver,
    TransitiveRuntime,
    EffectiveTurn,
    LoaderEffects,
    MutationScope,
}
impl Fact {
    pub const ALL: [Self; 6] = [
        Self::LayerInputs,
        Self::AuthenticationResolver,
        Self::TransitiveRuntime,
        Self::EffectiveTurn,
        Self::LoaderEffects,
        Self::MutationScope,
    ];
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub fact: Fact,
    pub source: FileRef,
    pub corroboration: CaseIdentity,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultId {
    ToolRegistryErrorOnCollisions,
    ToolRegistryTurnMetadata,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DerivedDefault {
    pub id: DefaultId,
    pub value: bool,
    pub source: FileRef,
    pub upstream_commit: String,
    pub binary_sha256: String,
    pub overrides_absent: bool,
    pub precedence_established: bool,
    pub corroboration: CaseIdentity,
}
/// No case starts more than two programs, and each is recorded twice.
pub const MAX_LAUNCHES: usize = 4;
/// Every program of a case is recorded just before it starts and again once it has, in order.
pub fn launched(seen: &[Launch], programs: &[Route]) -> bool {
    seen.len() == 2 * programs.len()
        && seen.chunks(2).zip(programs).all(|(pair, program)| {
            !pair[0].spawned
                && pair[1].spawned
                && pair.iter().all(|l| {
                    l.route == *program
                        && l.binary_matches
                        && l.cwd_matches
                        && l.home_matches
                        && l.environment_known
                })
        })
}
/// Which of native's sign-in stores is present. Read from names and file metadata only; nothing in
/// a store is opened, measured or retained.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Authentication {
    File,
    Environment,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseContext {
    pub case: CaseIdentity,
    pub route: Route,
    pub local_before: bool,
    pub local_after: bool,
    pub launches: Vec<Launch>,
    #[serde(deserialize_with = "projection::required_nullable")]
    pub config: Option<Config>,
    #[serde(deserialize_with = "projection::required_nullable")]
    pub thread_settings: Option<ThreadSettings>,
    #[serde(deserialize_with = "projection::required_nullable")]
    pub turn_accepted: Option<bool>,
    #[serde(deserialize_with = "projection::required_nullable")]
    pub project_unchanged: Option<bool>,
    #[serde(deserialize_with = "projection::required_nullable")]
    pub authentication: Option<Authentication>,
    /// The selected program and the reviewed code-mode host beside it link nothing at run time, so
    /// their digests cover the code a turn runs.
    pub self_contained: bool,
    /// What native recorded for this case's own turn.
    #[serde(deserialize_with = "projection::required_nullable")]
    pub turn: Option<turn::TurnSettings>,
    pub bindings: Vec<Binding>,
    pub missing: Vec<Fact>,
    pub derived_defaults: Vec<DerivedDefault>,
    pub diagnostics_valid: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub schema_version: u64,
    pub complete: bool,
    pub cases: Vec<CaseContext>,
}
// Source-owned by private Profile, not constructed from the receipt or CLI intent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedCase {
    pub case: CaseIdentity,
    pub route: Route,
    /// The programs the case starts, in order.
    pub programs: Vec<Route>,
    pub config: Option<Config>,
    pub thread_settings: Option<ThreadSettings>,
    pub turn_accepted: Option<bool>,
    pub project_unchanged: Option<bool>,
    pub authentication: Option<Authentication>,
    pub turn: Option<turn::TurnSettings>,
    pub bindings: Vec<Binding>,
    pub derived_defaults: Vec<DerivedDefault>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expectations {
    pub cases: Vec<ExpectedCase>,
}
impl Observation {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > 1_048_576 {
            return Err("native context exceeds bound".into());
        }
        let v: Self = serde_json::from_slice(bytes).map_err(|_| "invalid finite native context")?;
        if v.schema_version != 1
            || v.cases.len() > 4096
            || v.cases.iter().any(|c| {
                c.launches.len() > MAX_LAUNCHES
                    || c.bindings.len() > 6
                    || c.missing.len() > 6
                    || c.derived_defaults.len() > 2
            })
        {
            return Err("invalid finite native context".into());
        }
        let cases: BTreeSet<_> = v.cases.iter().map(|c| &c.case).collect();
        if cases.len() != v.cases.len() {
            return Err("duplicate native context case".into());
        }
        Ok(v)
    }
    pub fn incomplete() -> Self {
        Self {
            schema_version: 1,
            complete: false,
            cases: vec![],
        }
    }
    pub fn validate(
        &self,
        expected: &Expectations,
        requested: &[CaseIdentity],
        executed: &[CaseResult],
        approved: &[FileRef],
        binary: &str,
    ) -> Result<(), String> {
        let fail = || INCOMPLETE.to_owned();
        if Self::parse(&serde_json::to_vec(self).map_err(|_| fail())?)? != *self {
            return Err(fail());
        }
        let set: BTreeSet<_> = requested.iter().collect();
        if set.len() != requested.len()
            || set.is_empty()
            || expected.cases.len() != set.len()
            || self.cases.len() != set.len()
            || expected
                .cases
                .iter()
                .map(|c| &c.case)
                .collect::<BTreeSet<_>>()
                != set
            || self.cases.iter().map(|c| &c.case).collect::<BTreeSet<_>>() != set
        {
            return Err(fail());
        }
        for c in &self.cases {
            c.admit(expected, &set, executed, approved, binary, true)?;
        }
        // The claimed flag cannot substitute for any predicate above.
        if !self.complete {
            return Err(fail());
        }
        Ok(())
    }
    /// A stopped attempt: every context it kept is valid and belongs to a live case it reached. It may
    /// have stopped between a case's outcome and its context. It never qualifies. A case that failed
    /// in it counts as that failure when its own context was kept; anything else is only incomplete.
    pub fn stopped(
        &self,
        expected: &Expectations,
        requested: &[CaseIdentity],
        executed: &[CaseResult],
        approved: &[FileRef],
        binary: &str,
    ) -> Result<(), String> {
        let set: BTreeSet<_> = requested.iter().collect();
        let reached: BTreeSet<_> = executed
            .iter()
            .map(|r| &r.case)
            .filter(|case| set.contains(case))
            .collect();
        let kept: BTreeSet<_> = self.cases.iter().map(|c| &c.case).collect();
        if kept.len() != self.cases.len() || !kept.is_subset(&reached) {
            return Err(INCOMPLETE.into());
        }
        for c in &self.cases {
            c.admit(expected, &set, executed, approved, binary, false)?;
        }
        Ok(())
    }
}
const INCOMPLETE: &str = "native context is incomplete or differs from approved facts";
impl CaseContext {
    /// Whether this case observed exactly what was approved for it. In a stopped attempt the case
    /// that corroborates a fact may not have been reached.
    fn admit(
        &self,
        expected: &Expectations,
        set: &BTreeSet<&CaseIdentity>,
        executed: &[CaseResult],
        approved: &[FileRef],
        binary: &str,
        finished: bool,
    ) -> Result<(), String> {
        let fail = || INCOMPLETE.to_owned();
        let c = self;
        if !c.missing.is_empty()
            || c.config.as_ref().is_some_and(|p| {
                !p.model_reviewed
                    || !p.provider_openai
                    || p.approval.is_none()
                    || p.sandbox.is_none()
                    || !p.origins_present
                    || !p.requirements_empty
            })
        {
            return Err(fail());
        }
        let e = expected
            .cases
            .iter()
            .find(|e| e.case == c.case)
            .ok_or_else(fail)?;
        // Native may be stopped before it accepts or records an interrupted turn. Anything it
        // did record must still be what was approved.
        let interrupted =
            super::cases::live(&c.case).is_some_and(|(_, step)| super::cases::interrupted(step));
        let stopped = |absent: bool| interrupted && absent;
        if c.route != e.route
            || c.authentication != e.authentication
            || !c.self_contained
            || (c.turn != e.turn && !stopped(c.turn.is_none()))
            || !c.local_before
            || !c.local_after
            || !c.diagnostics_valid
            || c.config != e.config
            || c.thread_settings != e.thread_settings
            || (c.turn_accepted != e.turn_accepted && !stopped(c.turn_accepted.is_none()))
            || c.project_unchanged != e.project_unchanged
            || !launched(&c.launches, &e.programs)
            || c.bindings != e.bindings
            || c.derived_defaults != e.derived_defaults
        {
            return Err(fail());
        }
        let facts: BTreeSet<_> = c.bindings.iter().map(|b| b.fact).collect();
        if facts != Fact::ALL.into_iter().collect() || facts.len() != c.bindings.len() {
            return Err(fail());
        }
        let passed = |case: &CaseIdentity| {
            executed
                .iter()
                .any(|r| r.case == *case && r.outcome == CaseOutcome::Passed)
                && !executed
                    .iter()
                    .any(|r| r.case == *case && r.outcome != CaseOutcome::Passed)
        };
        for b in &c.bindings {
            if !approved.contains(&b.source)
                || !set.contains(&b.corroboration)
                || (finished && !executed.iter().any(|r| r.case == b.corroboration))
            {
                return Err(fail());
            }
        }
        let mut defaults = BTreeSet::new();
        for d in &c.derived_defaults {
            if !defaults.insert(format!("{:?}", d.id))
                || d.value
                || !d.overrides_absent
                || !d.precedence_established
                || d.upstream_commit != "b412ff32c417f855c2b2d1581b77058eed87c84b"
                || d.binary_sha256 != binary
                || !approved.contains(&d.source)
                || !set.contains(&d.corroboration)
                || !passed(&d.corroboration)
            {
                return Err(fail());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn synthetic(cases: &[CaseIdentity], source: &FileRef) -> (Observation, Expectations) {
    let observations = cases
        .iter()
        .map(|case| {
            let route = if case.name.contains("interactive/") && !case.name.contains("unattended/")
                || case.name.contains("fork-")
            {
                Route::AppServer
            } else if case.name.contains("resume-") {
                Route::ResumeExec
            } else {
                Route::InitialExec
            };
            let launches = expected::programs(case, route)
                .into_iter()
                .flat_map(|route| {
                    [false, true].map(|spawned| Launch {
                        route,
                        spawned,
                        binary_matches: true,
                        cwd_matches: true,
                        home_matches: true,
                        environment_known: true,
                    })
                })
                .collect();
            CaseContext {
                case: case.clone(),
                route,
                local_before: true,
                local_after: true,
                launches,
                config: None,
                thread_settings: None,
                turn_accepted: None,
                project_unchanged: None,
                authentication: Some(Authentication::File),
                self_contained: true,
                turn: None,
                bindings: Fact::ALL
                    .into_iter()
                    .map(|fact| Binding {
                        fact,
                        source: source.clone(),
                        corroboration: case.clone(),
                    })
                    .collect(),
                missing: vec![],
                derived_defaults: vec![],
                diagnostics_valid: true,
            }
        })
        .collect::<Vec<_>>();
    let expected = Expectations {
        cases: observations
            .iter()
            .map(|c| ExpectedCase {
                case: c.case.clone(),
                route: c.route,
                programs: expected::programs(&c.case, c.route),
                config: c.config.clone(),
                thread_settings: c.thread_settings.clone(),
                turn_accepted: c.turn_accepted,
                project_unchanged: c.project_unchanged,
                authentication: c.authentication,
                turn: c.turn.clone(),
                bindings: c.bindings.clone(),
                derived_defaults: vec![],
            })
            .collect(),
    };
    (
        Observation {
            schema_version: 1,
            complete: true,
            cases: observations,
        },
        expected,
    )
}
