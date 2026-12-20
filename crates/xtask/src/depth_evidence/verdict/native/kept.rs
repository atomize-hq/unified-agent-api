//! What a reader that owns no depth may keep publishing while nobody answers for the evidence.
//!
//! The proof of a verified result sits in host comments, and reading those takes a sign-in. Everyone
//! regenerates and checks the shared publications, for any agent, also without one. Their lack of an
//! answer says nothing about the evidence, so what the last commit published stands for as long as
//! the record, its proof and everything that covers are what they were. Final integration answers
//! for the publication itself, so it needs the answer, and so do the owning routes.
use super::*;
use crate::{
    agent_registry::{AgentRegistry, REGISTRY_RELATIVE_PATH},
    runtime_advertising::source::Source,
};

/// The same for whoever publishes or checks the shared publications without owning this record. An
/// answer counts for them too, but they do not need one.
pub(in crate::depth_evidence::verdict) fn publication_results(
    root: &Path,
    rec: &DepthRecord,
) -> Result<BTreeMap<ObligationRef, DepthResult>, String> {
    if !relevant(rec) {
        return Ok(BTreeMap::new());
    }
    if !installed::present(&mut GitInputs::new(root)?)? {
        return Ok(unverified(
            "native evidence profile is not installed".into(),
        ));
    }
    // Measuring the profile takes this host's own build tools. Without them nothing is asked either.
    let profile = installed::profile(root, &mut GitInputs::new(root)?);
    let profile = profile.ok().flatten();
    Ok(answered_or_kept(root, rec, profile.as_ref(), &host::Github))
}
pub(in crate::depth_evidence::verdict) fn answered_or_kept(
    root: &Path,
    rec: &DepthRecord,
    p: Option<&Profile>,
    api: &impl host::Api,
) -> BTreeMap<ObligationRef, DepthResult> {
    match p.map(|p| ask(root, rec, p, api)) {
        Some(Answer::Results(results)) => results,
        Some(Answer::Against(reason)) => unverified(reason),
        Some(Answer::Partly(refuted)) => {
            let mut kept = published(root, rec).unwrap_or_else(unverified);
            kept.retain(|obligation, _| !refuted.contains(obligation));
            kept
        }
        Some(Answer::Unasked(_) | Answer::Missing(_)) | None => {
            published(root, rec).unwrap_or_else(unverified)
        }
    }
}

/// What asking about one record's evidence came to.
enum Answer {
    Results(BTreeMap<ObligationRef, DepthResult>),
    /// The host told everything it was asked, and that does not support the evidence.
    Against(String),
    /// This checkout is not what the evidence describes, so there was nothing to ask.
    Unasked(String),
    /// Part of it stayed open. That says nothing about the evidence.
    Missing(String),
    /// The same, but the record's own attempts could be read. For these obligations a run failed.
    Partly(BTreeSet<ObligationRef>),
}
fn ask(root: &Path, rec: &DepthRecord, p: &Profile, api: &impl host::Api) -> Answer {
    let heard = host::Heard::new(api, root);
    match decided_results(root, rec, p, &heard) {
        Ok((results, _)) if !heard.silent() => Answer::Results(results),
        Ok((_, refuted)) => Answer::Partly(refuted),
        // Enough was answered to tell, whatever else stayed open.
        Err(Refusal::Denied(reason)) => Answer::Against(reason),
        Err(Refusal::Other(reason)) if !heard.asked() => Answer::Unasked(reason),
        Err(Refusal::Other(reason)) if !heard.silent() => Answer::Against(reason),
        Err(refusal) => Answer::Missing(refusal.into()),
    }
}

/// For final integration. Evidence that does not hold reads unverified there too, but a missing
/// answer is not such evidence: it would let a candidate drop a result nobody looked into.
pub(in crate::depth_evidence::verdict) fn integration_results(
    root: &Path,
    rec: &DepthRecord,
) -> Result<BTreeMap<ObligationRef, DepthResult>, String> {
    if !relevant(rec) {
        return Ok(BTreeMap::new());
    }
    installed::present(&mut GitInputs::new(root)?)?;
    match installed::profile(root, &mut GitInputs::new(root)?) {
        Ok(Some(p)) => authenticated(root, rec, &p, &host::Github),
        Ok(None) => Ok(unverified(
            "native evidence profile is not installed".into(),
        )),
        // That may as well be this machine, which then has nobody to ask.
        Err(reason) => unanswered(root, rec, reason),
    }
}
pub(in crate::depth_evidence::verdict) fn authenticated(
    root: &Path,
    rec: &DepthRecord,
    p: &Profile,
    api: &impl host::Api,
) -> Result<BTreeMap<ObligationRef, DepthResult>, String> {
    match ask(root, rec, p, api) {
        Answer::Results(results) => Ok(results),
        Answer::Against(reason) | Answer::Unasked(reason) => Ok(unverified(reason)),
        Answer::Missing(reason) => unanswered(root, rec, reason),
        Answer::Partly(_) => unanswered(root, rec, "part of it is out of reach".into()),
    }
}
/// Nobody answered. That takes no answer where the files alone show that the proof is out of date.
pub(in crate::depth_evidence::verdict) fn unanswered(
    root: &Path,
    rec: &DepthRecord,
    reason: String,
) -> Result<BTreeMap<ObligationRef, DepthResult>, String> {
    match current(root, rec) {
        Ok(current) if current.is_empty() => Ok(unverified(
            "what its proof covers has changed in this checkout".into(),
        )),
        _ => Err(format!(
            "codex depth evidence has no answer from its host: {reason}"
        )),
    }
}

/// The stated obligations whose retained proof still describes this checkout. Only files decide that.
fn current(root: &Path, rec: &DepthRecord) -> Result<BTreeSet<ObligationRef>, String> {
    let mut view = GitInputs::new(root)?;
    let mut builds: Vec<(Build, bool)> = Vec::new();
    let mut current = BTreeSet::new();
    let identity = rec.obligations.as_ref().map(|o| &o.identity);
    for row in rec.execution.iter().flat_map(|e| &e.results) {
        // A record binds evidence to nothing but a verified result.
        let mut holds = !row.evidence.is_empty();
        for reference in &row.evidence {
            let Some(raw) = read(&mut view, reference)? else {
                holds = false;
                continue;
            };
            let receipt = form::NativeReceipt::parse(text(&raw)?)?;
            holds &= receipt.scope.obligation == row.obligation
                && receipt.scope.event == rec.event
                && receipt.scope.policy_identity == rec.policy.identity
                && Some(&receipt.scope.obligations_identity) == identity;
            holds &= read(&mut view, &receipt.cases.raw_output)?.is_some();
            let known = builds.iter().find(|(build, _)| *build == receipt.build);
            holds &= match known {
                Some((_, describes)) => *describes,
                None => {
                    // A covered file with uncommitted changes cannot be read, and no longer counts.
                    let describes = describes(&mut view, &receipt.build).unwrap_or(false);
                    builds.push((receipt.build, describes));
                    describes
                }
            };
        }
        if holds {
            current.insert(row.obligation.clone());
        }
    }
    view.verify()?;
    Ok(current)
}
/// Everything the attempt retained is here, every input its build covered is unchanged, and nothing
/// was added beside them.
fn describes(view: &mut GitInputs, build: &Build) -> Result<bool, String> {
    let Some(raw) = read(view, &build.dependency_graph)? else {
        return Ok(false);
    };
    let graph = DependencyGraph::parse(text(&raw)?)?;
    let (attempt, _) = (build.dependency_graph.path.rsplit_once('/')).ok_or("missing attempt")?;
    let index = view.required(&format!("{attempt}/bundle.json"))?;
    for file in &form::Bundle::parse(text(&index)?)?.files {
        if read(view, file)?.is_none() {
            return Ok(false);
        }
    }
    // A content hash does not cover the file's mode. Only the built commit tells, where it is held.
    let built = view.provenance(&build.source_commit).ok();
    for file in &build.covered_inputs {
        if view.optional(&file.path)?.is_none() || view.reference(&file.path)? != *file {
            return Ok(false);
        }
        if let Some(built) = &built {
            if built.executable(&file.path)? != view.executable(&file.path)? {
                return Ok(false);
            }
        }
    }
    for path in &build.absent_inputs {
        if view.optional(path)?.is_some() {
            return Ok(false);
        }
    }
    for scope in &graph.scopes {
        let inside = |path: &&String| path.starts_with(&format!("{scope}/"));
        let covered: BTreeSet<_> = (build.covered_inputs.iter().map(|f| &f.path))
            .filter(inside)
            .cloned()
            .collect();
        if view
            .files_under(scope)?
            .into_iter()
            .collect::<BTreeSet<_>>()
            != covered
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// What the last commit published for exactly this record, as far as its proof is still current.
fn published(
    root: &Path,
    rec: &DepthRecord,
) -> Result<BTreeMap<ObligationRef, DepthResult>, String> {
    let current = current(root, rec)?;
    if current.is_empty() {
        return Err("what its proof covers has changed, or nobody could confirm it".into());
    }
    let last = Source::tip(root, "HEAD")?;
    let selection = &rec.policy.selection;
    let (agent, version) = (&selection.agent_id, &selection.enrollment.version);
    let registry = AgentRegistry::parse_unenforced(&last.read(REGISTRY_RELATIVE_PATH)?)
        .map_err(|e| e.to_string())?;
    let entry = registry
        .find(agent)
        .ok_or("the last commit does not register the agent")?;
    let path = format!(
        "{}/reports/{version}/{}",
        entry.manifest_root,
        crate::depth_record::DEPTH_RECORD_FILE_NAME
    );
    if DepthRecord::parse(&last.read(&path)?, agent, version)? != *rec {
        return Err("the depth record changed since the last commit".into());
    }
    let raw = last.read(crate::support_matrix::JSON_OUTPUT_PATH)?;
    let mut results = crate::depth_acceptance::published_results(&raw, agent, version)?;
    results.retain(|obligation, _| current.contains(obligation));
    Ok(results)
}
