//! Check 9: semantic acceptance detection and current record-wide entry matching.
mod adequacy;
pub(crate) mod admission;
mod artifacts;
mod input;
mod integration;
mod isolated;
pub(crate) mod onboarding;
#[cfg(test)]
pub(crate) use isolated::Host as IsolatedHost;
mod manifest;
mod manual;
mod promotion;
mod publication;
mod relay;
mod runtime;
use crate::runtime_advertising::source::Source;
use input::View;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Effect {
    pub version: String,
    pub target: Option<String>,
    pub path: String,
    pub kind: String,
}
#[derive(Debug)]
pub struct MissingEntry {
    pub version: String,
    pub digest: String,
    pub effects: Vec<Effect>,
}

/// Semantic effects remain observable even if ordinary freshness/qualification validation also fails.
#[derive(Debug, Default)]
pub struct Comparison {
    pub effects: Vec<Effect>,
    pub missing_entries: Vec<MissingEntry>,
    pub input_issues: Vec<String>,
}

pub fn compare(workspace: &Path, commit: &str, agent: &str) -> Result<Comparison, String> {
    let before = View::load(Source::tip(workspace, commit)?, agent)?;
    let after = View::load(Source::workspace(workspace)?, agent)?;
    let mut comparison = compare_views(&before, &after)?;
    if !before.records.is_empty() || !after.records.is_empty() {
        comparison.input_issues = publication::validate_current(workspace, &after)
            .err()
            .into_iter()
            .collect();
    }
    Ok(comparison)
}

/// Read-only preparation adapter. Supplied registry/proposed bytes confer no write admission.
/// Rejects effects themselves, including effects already carrying an acceptance entry.
pub fn check_reporting_preparation(
    workspace: &Path,
    registry: &crate::agent_registry::AgentRegistry,
    proposed: BTreeMap<String, String>,
) -> Result<(), String> {
    for entry in &registry.agents {
        let before = View::with_registry(Source::workspace(workspace)?, registry, &entry.agent_id)?;
        let after = View::with_registry(
            Source::proposed(workspace, proposed.clone())?,
            registry,
            &entry.agent_id,
        )?;
        let comparison = compare_views(&before, &after)?;
        if !comparison.effects.is_empty() {
            return Err(format!(
                "reporting-only preparation agent={} would create acceptance effects: {:?}",
                entry.agent_id, comparison.effects
            ));
        }
    }
    Ok(())
}

/// The same check for a writer that owns no record. It also may not be the first to publish an
/// obligation as verified: only closeout and promotion do that, for exactly the record they own.
pub(crate) fn check_neutral_reporting(
    workspace: &Path,
    registry: &crate::agent_registry::AgentRegistry,
    proposed: BTreeMap<String, String>,
) -> Result<(), String> {
    if proposed.contains_key(crate::support_matrix::JSON_OUTPUT_PATH) {
        let published = publication::verified(&Source::workspace(workspace)?)?;
        let stated = publication::verified(&Source::proposed(workspace, proposed.clone())?)?;
        if let Some(new) = stated.difference(&published).next() {
            return Err(format!("would publish {new} as verified"));
        }
    }
    check_reporting_preparation(workspace, registry, proposed)
}

fn compare_views(before: &View, after: &View) -> Result<Comparison, String> {
    let agent = &after.entry.agent_id;
    // A declared version is depth before its first record is frozen.
    if before.records.is_empty() && after.records.is_empty() && after.entry.support_depth.is_none()
    {
        return Ok(Comparison::default());
    }
    if before.entry.manifest_root != after.entry.manifest_root {
        return Err("record root was relocated".into());
    }
    for version in before.records.keys() {
        if !after.records.contains_key(version) {
            return Err(format!("candidate record missing for {agent}/{version}"));
        }
    }
    let mut effects = BTreeSet::new();
    manifest::detect(before, after, &mut effects)?;
    artifacts::detect(before, after, &mut effects)?;
    publication::detect(before, after, &mut effects)?;
    let mut by_version: BTreeMap<String, Vec<Effect>> = BTreeMap::new();
    let effects: Vec<_> = effects
        .into_iter()
        .filter(|e| after.covered(&e.version, e.target.as_deref()))
        .collect();
    for effect in &effects {
        {
            by_version
                .entry(effect.version.clone())
                .or_default()
                .push(effect.clone());
        }
    }
    let mut missing = Vec::new();
    for (version, effects) in by_version {
        let record = after.records.get(&version).ok_or_else(|| {
            format!("would create acceptance effects for {agent}/{version}, which has no depth record: {effects:?}")
        })?;
        let digest = record.stated_sha256()?;
        if !record
            .acceptance_entries
            .iter()
            .any(|e| e.record_sha256() == digest)
        {
            missing.push(MissingEntry {
                version,
                digest,
                effects,
            });
        }
    }
    Ok(Comparison {
        effects,
        missing_entries: missing,
        input_issues: Vec::new(),
    })
}
fn effect(out: &mut BTreeSet<Effect>, version: &str, target: Option<&str>, path: &str, kind: &str) {
    out.insert(Effect {
        version: version.into(),
        target: target.map(str::to_owned),
        path: path.into(),
        kind: kind.into(),
    });
}

/// Read-only relay comparison; success supplies no write or integration authority.
pub fn check_reporting_relay(workspace: &Path, baseline: &str) -> Result<(), String> {
    relay::check(
        Source::tip(workspace, baseline)?,
        Source::workspace(workspace)?,
        workspace,
    )
}

/// Host-memory relay views; neither side is read from executor-writable Git objects.
pub(crate) fn check_captured_relay(
    before: Source,
    after: Source,
    workspace: &Path,
) -> Result<(), String> {
    relay::check(before, after, workspace)
}

/// The host that owns an admission (CP-P1). `Isolated` borrows a resolved isolated context, and
/// only `isolated_maintenance::Context::resolve` makes one: no flag, label, receipt or E selects
/// it. Either variant runs the same predicates; only bindings, evidence and the tip differ.
#[derive(Clone, Copy)]
pub(crate) enum Authority<'a> {
    Production,
    Isolated(&'a crate::isolated_maintenance::Context),
}

/// Owning manual-closeout adapter; returned bytes are a proposal, not integration authority.
pub(crate) fn plan_manual_closeout(
    authority: Authority<'_>,
    workspace: &Path,
    before: Source,
    after: Source,
    written: &BTreeSet<String>,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    match authority {
        Authority::Production => manual::plan(workspace, before, after, written),
        Authority::Isolated(context) => manual::plan_with(
            workspace,
            before,
            after,
            written,
            &isolated::Host::closeout(context),
        ),
    }
}

/// Owning promotion adapter, never a reusable authority receipt.
pub(crate) fn plan_promotion(
    workspace: &Path,
    before: Source,
    after: Source,
    written: &BTreeSet<String>,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    plan_promotion_as(Authority::Production, workspace, before, after, written)
}

/// [`plan_promotion`] under an explicit owning authority.
pub(crate) fn plan_promotion_as(
    authority: Authority<'_>,
    workspace: &Path,
    before: Source,
    after: Source,
    written: &BTreeSet<String>,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    match authority {
        Authority::Production => promotion::plan(workspace, before, after, written),
        Authority::Isolated(context) => promotion::plan_with(
            workspace,
            before,
            after,
            written,
            &isolated::Host::promotion(context),
        ),
    }
}

/// Re-establish full admission against the supplied integration parent for every registered agent.
/// This read-only check is not a reusable receipt or a substitute for the queue's conditional update.
pub fn check_integration(workspace: &Path, revision: &str) -> Result<(), String> {
    check_integration_as(Authority::Production, workspace, revision)
}

/// [`check_integration`] under an explicit owning authority. Selecting the authority from a
/// resolved route, and the admission/observation binding (CP-P1, G8), are slice B.5c.
pub(crate) fn check_integration_as(
    authority: Authority<'_>,
    workspace: &Path,
    revision: &str,
) -> Result<(), String> {
    match authority {
        Authority::Production => integration::check(workspace, revision),
        Authority::Isolated(context) => integration::check_with(
            workspace,
            revision,
            &isolated::Host::closeout(context),
            &isolated::Host::promotion(context),
        ),
    }
}
