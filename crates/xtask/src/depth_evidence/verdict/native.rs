//! Read-only native admission. The profile is source-owned: `installed` reads it from the checkout
//! and every approved input must still equal protected staging. Nothing a caller supplies selects it.
use super::*;
use crate::depth_evidence::{native as form, staged::Reporting};
use std::collections::BTreeMap;
mod bundle;
pub(super) mod host;
mod installed;
pub(super) mod kept;
mod population;
pub(super) mod producer;
pub(super) mod propose;

pub(super) struct Profile {
    /// Whose enrollment the packet freezes; it also decides how the packet PR is discovered.
    pub origin: EnrollmentOrigin,
    pub repository: form::Repository,
    pub canonical: form::Repository,
    pub baseline: String,
    pub registry: FileRef,
    pub selection: crate::agent_registry::support_depth::DepthEnrollmentDeclaration,
    pub record_path: String,
    pub collector: FileRef,
    pub native: form::Runtime,
    pub graph: DependencyGraph,
    pub environment: Environment,
    pub toolchain: FileRef,
    pub context: form::context::Expectations,
    pub context_intent_sha256: String,
    pub definition_sha256: String,
    pub specs: BTreeMap<ObligationRef, Vec<AssertionBinding>>,
    /// The reviewer and the executor each approved mapping names.
    pub people: BTreeMap<ObligationRef, (String, String)>,
}
/// The registered profile name each enrollment origin uses on its packet PR.
fn profile_name(origin: &EnrollmentOrigin) -> &'static str {
    match origin {
        EnrollmentOrigin::Production => "codex-native-v1",
        EnrollmentOrigin::Isolated => "isolated-codex-native-v1",
    }
}

/// Why evidence establishes nothing.
#[derive(Debug)]
pub(super) enum Refusal {
    /// The host answered, and what it holds contradicts the packet.
    Denied(String),
    /// What was read changed meanwhile, so only another look can tell.
    Moved(String),
    /// Anything else. Whether it says anything about the evidence depends on what was asked.
    Other(String),
}
impl From<String> for Refusal {
    fn from(reason: String) -> Self {
        Self::Other(reason)
    }
}
impl From<&str> for Refusal {
    fn from(reason: &str) -> Self {
        Self::Other(reason.into())
    }
}
impl From<Refusal> for String {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Denied(reason) | Refusal::Moved(reason) | Refusal::Other(reason) => reason,
        }
    }
}

pub(super) fn evaluate(
    root: &Path,
    view: &mut GitInputs,
    selected: &FileRef,
    current: &Evaluation,
    raw: &str,
) -> Result<Verdict, String> {
    let receipt = form::NativeReceipt::parse(raw)?;
    record(current)?;
    crate::depth_evidence::validate::sha256("obligation definition", &current.definition_sha256)?;
    // Form errors in available payloads remain errors even without a live profile.
    for (f, graph) in [
        (&receipt.build.dependency_graph, true),
        (&receipt.build.environment, false),
    ] {
        if let Some(bytes) = read(view, f)? {
            if graph {
                DependencyGraph::parse(text(&bytes)?)?;
            } else {
                Environment::parse(text(&bytes)?)?;
            }
        }
    }
    let Some(profile) = installed::profile(root, view)? else {
        return Ok(Verdict::unverified(
            "native evidence profile is not installed",
        ));
    };
    Ok(admit(
        root,
        view,
        selected,
        current,
        &receipt,
        &profile,
        &host::Github,
    )
    .unwrap_or_else(|_| {
        Verdict::unverified("native proof is unavailable, incomplete or untrusted")
    }))
}
fn record(current: &Evaluation) -> Result<DepthRecord, String> {
    DepthRecord::parse(
        &serde_json::to_string(&current.record).map_err(|e| e.to_string())?,
        &current.current.agent_id,
        &current.current.version,
    )
}
fn bound(
    view: &mut GitInputs,
    record: &DepthRecord,
) -> Result<BTreeMap<u64, form::CommentRef>, String> {
    let results = record.execution.iter().flat_map(|e| &e.results);
    let mut receipts = Vec::new();
    for reference in results.flat_map(|r| &r.evidence) {
        receipts.push(read(view, reference)?.ok_or("missing bound evidence")?);
    }
    commitments(&receipts)
}
/// The host records these receipts bind, by id.
pub(super) fn commitments<'a>(
    receipts: impl IntoIterator<Item = &'a Vec<u8>>,
) -> Result<BTreeMap<u64, form::CommentRef>, String> {
    let mut ids = BTreeMap::new();
    for raw in receipts {
        if raw.len() > 1_048_576 {
            return Err("bound receipt exceeds size limit".into());
        }
        let value: serde_json::Value =
            serde_json::from_slice(raw).map_err(|_| "invalid bound receipt")?;
        if value["schema_version"] == 2 {
            let r = form::NativeReceipt::parse(text(raw)?)?;
            for reference in [r.producer.registration, r.producer.completion] {
                if ids
                    .insert(reference.id, reference.clone())
                    .is_some_and(|prior| prior != reference)
                {
                    return Err("conflicting bound native host body commitments".into());
                }
            }
        }
    }
    Ok(ids)
}
fn registry(
    root: &Path,
    api: &impl host::Api,
    p: &Profile,
    binding: &host::Binding,
    view: &mut GitInputs,
) -> Result<(), String> {
    use crate::agent_registry::{AgentRegistry, REGISTRY_RELATIVE_PATH};
    view.required(REGISTRY_RELATIVE_PATH)?;
    if p.registry.path != REGISTRY_RELATIVE_PATH
        || view.reference(REGISTRY_RELATIVE_PATH)? != p.registry
    {
        return Err("native governing registry differs".into());
    }
    let tree = host::Tree::read(api, &p.repository, &binding.isolated_tip)?;
    let raw = tree.file(root, &p.registry)?;
    let registry = AgentRegistry::parse_unenforced(text(&raw)?).map_err(|e| e.to_string())?;
    let codex = registry
        .find("codex")
        .ok_or("missing isolated Codex registry")?;
    let depth = codex
        .support_depth
        .as_ref()
        .ok_or("isolated Codex is not declared")?;
    if depth.enabled_paths.as_deref()
        != Some(&[crate::agent_registry::support_depth::LifecyclePath::Maintenance])
        || depth.enrollments.as_deref() != Some(std::slice::from_ref(&p.selection))
        || registry
            .agents
            .iter()
            .any(|a| a.agent_id != "codex" && a.support_depth.is_some())
    {
        return Err("native isolated declaration differs from fixed profile".into());
    }
    Ok(())
}
fn adoption(
    comments: &[population::Comment],
    mapping: &AdequacyMapping,
    executor: &str,
    repository: &str,
    pr: u64,
) -> Result<Adoption, String> {
    for c in comments.iter().filter(|c| c.authorized) {
        let Some(body) = super::github::adoption::body(&c.body)? else {
            continue;
        };
        if body.schema_version != 1 {
            continue;
        }
        crate::depth_evidence::validate::git_identity(&body.source_commit)?;
        for entry in body.mappings {
            if entry.mapping_sha256 == mapping.sha256()?
                && entry.reviewer_identity == mapping.reviewer_identity
                && entry.executor_identity == executor
                && mapping.executor_identity == executor
                && entry.reviewer_identity != executor
                && entry.independence_attested
                && entry.counterfactual_adopted
            {
                return Ok(Adoption {
                    endorsement: Endorsement {
                        kind: EndorsementKind::IssueComment,
                        repository: repository.into(),
                        pull_request: pr,
                        id: c.id,
                        author: c.login.clone(),
                        source_commit: body.source_commit,
                        body_sha256: c.reference().body_sha256,
                        mapping_sha256: entry.mapping_sha256,
                    },
                    reviewer: mapping.reviewer_identity.clone(),
                    executor: executor.into(),
                });
            }
        }
    }
    Err("missing exact independently adopted native mapping".into())
}
/// Everything the host establishes for one frozen generation, before any obligation is decided.
/// Resolving it reads the whole approved source closure, so one record's obligations share it.
struct Facts {
    binding: host::Binding,
    bound: BTreeSet<u64>,
    comments: Vec<population::Comment>,
    attempts: Vec<(population::Attempt, Result<bundle::Resolved, String>)>,
}
fn supported(rec: &DepthRecord, current: &Evaluation, p: &Profile) -> Result<(), String> {
    if !generation(rec, &current.current)
        || current.current.enrollment_origin != p.origin
        || current.current.agent_id != "codex"
        || current.current.version != p.native.version
        || current.current.obligation.target != p.native.target
        || current.current.trust_revision != "maintainer-native-v1"
        || current.current.review_revision != "maintainer-mapping-v1"
        || rec.policy.selection.enrollment != p.selection
        || current.definition_sha256 != p.definition_sha256
        || current.environment != p.environment
        || current.toolchain != p.toolchain
    {
        return Err("unsupported native generation/profile/current inputs".into());
    }
    if crate::depth_record::due(rec)? != p.specs.keys().cloned().collect() {
        return Err("native profile does not cover the complete due set".into());
    }
    Ok(())
}
/// E must select exactly this receipt for the obligation, under the same frozen P and O.
fn selects(rec: &DepthRecord, current: &Evaluation, selected: &FileRef) -> Result<(), String> {
    if !rec.execution.as_ref().is_some_and(|e| {
        e.policy_identity == current.current.policy_identity
            && e.obligations_identity == current.current.obligations_identity
            && e.results.iter().any(|row| {
                row.obligation == current.current.obligation && row.evidence.contains(selected)
            })
    }) {
        return Err("unsupported native generation/profile/current inputs".into());
    }
    Ok(())
}
fn facts(
    root: &Path,
    view: &mut GitInputs,
    current: &Evaluation,
    p: &Profile,
    stated: &DepthRecord,
    api: &impl host::Api,
) -> Result<Facts, Refusal> {
    let binding = host::bind(root, api, p, current)?;
    registry(root, api, p, &binding, view)?;
    // What the packet already committed to must still be there, also when E is being replaced.
    let commitments = bound(view, stated)?;
    let bound = commitments.keys().copied().collect();
    let comments = host::comments(api, p, binding.pr, &bound)?;
    for (id, expected) in &commitments {
        if !comments
            .iter()
            .any(|c| c.id == *id && c.authorized && c.reference() == *expected)
        {
            let reason = "bound native host body changed or lost authority";
            return Err(Refusal::Denied(reason.into()));
        }
    }
    let attempts = population::discover(
        &comments,
        &current.current,
        &p.repository,
        binding.pr,
        &bound,
    )
    .map_err(Refusal::Denied)?
    .into_iter()
    .map(|a| {
        let resolved = bundle::resolve(root, api, p, &binding, &a, current);
        (a, resolved)
    })
    .collect();
    Ok(Facts {
        binding,
        bound,
        comments,
        attempts,
    })
}
/// Close the read: the host population, packet, source tips and authority must not have moved.
fn unchanged(
    root: &Path,
    current: &Evaluation,
    p: &Profile,
    api: &impl host::Api,
    facts: &Facts,
) -> Result<(), String> {
    if host::comments(api, p, facts.binding.pr, &facts.bound)? != facts.comments
        || host::bind(root, api, p, current)? != facts.binding
    {
        return Err("native host population/source/authority changed".into());
    }
    Ok(())
}
/// The receipt an authenticated attempt supports for one obligation, with its adoption.
fn receipt(
    p: &Profile,
    facts: &Facts,
    a: &population::Attempt,
    resolved: &bundle::Resolved,
    obligation: &ObligationRef,
) -> Result<(form::NativeReceipt, Adoption), String> {
    let claim = resolved
        .claims
        .iter()
        .find(|claim| claim.scope.obligation == *obligation)
        .ok_or("native attempt has no claim for the obligation")?;
    let adoption = adoption(
        &facts.comments,
        &claim.mapping,
        &a.finish.executor_identity,
        &p.repository.name,
        facts.binding.pr,
    )?;
    let receipt = form::NativeReceipt {
        schema_version: 2,
        scope: claim.scope.clone(),
        producer: form::NativeProducer {
            kind: form::Kind::MaintainerNative,
            repository: p.repository.clone(),
            pull_request: facts.binding.pr,
            registration: a.registration.clone(),
            completion: a.completion.clone(),
            collector: p.collector.clone(),
        },
        build: claim.build.clone(),
        provenance: claim.provenance.clone(),
        cases: claim.cases.clone(),
        adequacy: Adequacy {
            mapping: claim.mapping.clone(),
            endorsement: adoption.endorsement.clone(),
        },
    };
    Ok((receipt, adoption))
}
/// What the complete population establishes for one obligation. A stated receipt must be exactly one
/// authenticated attempt's; without one the population alone decides.
fn decide(
    root: &Path,
    view: &mut GitInputs,
    current: &Evaluation,
    stated: Option<&form::NativeReceipt>,
    p: &Profile,
    facts: &Facts,
) -> Result<Verdict, String> {
    if stated.is_some_and(|r| {
        r.producer.repository != p.repository || r.producer.pull_request != facts.binding.pr
    }) {
        return Err("native packet claim differs from host".into());
    }
    let mut passed = false;
    let mut failed = false;
    let mut incomplete = false;
    let mut found = stated.is_none();
    for (a, resolved) in &facts.attempts {
        let selected = stated.filter(|r| r.producer.registration.id == a.registration.id);
        let resolved = match resolved {
            Ok(v) => v,
            Err(reason) if selected.is_some() => return Err(reason.clone()),
            Err(_) => {
                incomplete = true;
                continue;
            }
        };
        let Ok((actual, adoption)) = receipt(p, facts, a, resolved, &current.current.obligation)
        else {
            incomplete = true;
            continue;
        };
        if let Some(r) = selected {
            if *r != actual {
                return Err("selected native receipt differs from authenticated execution".into());
            }
            let index = form::Bundle::parse(text(&resolved.source.file(root, &a.finish.bundle)?)?)?;
            for f in index.files.iter().chain(std::iter::once(&a.finish.bundle)) {
                if read(view, f)?.as_deref() != Some(resolved.source.file(root, f)?.as_slice()) {
                    return Err("selected native proof is not coherently staged".into());
                }
            }
            found = true;
        }
        if qualify_claims(
            root,
            view,
            current,
            actual.claims(),
            Proof {
                graph: &resolved.graph,
                environment: &resolved.environment,
                adoption: Some(&adoption),
                repository: &p.repository.name,
                hosted: true,
            },
        )
        .is_err()
        {
            incomplete = true;
            continue;
        }
        let mut cases = actual.cases.clone();
        (cases.executed).retain(|result| !resolved.unobserved.contains(&result.case));
        let (complete, counterexample) = case_outcomes(&cases);
        let complete = complete && resolved.qualifies;
        passed |= complete;
        failed |= counterexample;
        incomplete |= !complete && !counterexample;
    }
    if !found {
        return Err("selected native attempt is not in complete authenticated population".into());
    }
    Ok(outcome_verdict(passed, failed, incomplete))
}
// Private adapter entry: neither Profile nor host facts can be supplied by an external caller.
pub(super) fn admit(
    root: &Path,
    view: &mut GitInputs,
    selected: &FileRef,
    current: &Evaluation,
    r: &form::NativeReceipt,
    p: &Profile,
    api: &impl host::Api,
) -> Result<Verdict, String> {
    let rec = record(current)?;
    supported(&rec, current, p)?;
    selects(&rec, current, selected)?;
    let facts = facts(root, view, current, p, &rec, api)?;
    let verdict = decide(root, view, current, Some(r), p, &facts)?;
    unchanged(root, current, p, api, &facts)?;
    view.verify()?;
    Ok(verdict)
}
/// The obligation's evaluation under `p`, for the exact record a consumer holds.
fn evaluation(
    rec: &DepthRecord,
    p: &Profile,
    obligation: ObligationRef,
) -> Result<Evaluation, String> {
    Ok(Evaluation {
        current: Scope {
            agent_id: "codex".into(),
            version: p.native.version.clone(),
            event: rec.event.clone(),
            enrollment_origin: p.origin.clone(),
            obligation,
            policy_identity: rec.policy.identity.clone(),
            obligations_identity: rec
                .obligations
                .as_ref()
                .ok_or("native packet has no frozen O")?
                .identity
                .clone(),
            rules_revision: rec.policy.rules_revision.clone(),
            trust_revision: "maintainer-native-v1".into(),
            review_revision: "maintainer-mapping-v1".into(),
        },
        definition_sha256: p.definition_sha256.clone(),
        record: rec.clone(),
        environment: p.environment.clone(),
        toolchain: p.toolchain.clone(),
    })
}
/// Decide every due obligation of `rec` from one authenticated population. E selects receipts; it
/// never supplies a result. A row that states a failure binds no receipt, so it can only be
/// confirmed as a failure, and an obligation E leaves out stays unverified.
pub(super) fn record_results(
    root: &Path,
    rec: &DepthRecord,
    p: &Profile,
    api: &impl host::Api,
) -> Result<BTreeMap<ObligationRef, DepthResult>, Refusal> {
    decided_results(root, rec, p, api).map(|(results, _)| results)
}
/// With the obligations a failed run speaks against. That stays true whatever else is out of reach.
fn decided_results(
    root: &Path,
    rec: &DepthRecord,
    p: &Profile,
    api: &impl host::Api,
) -> Result<
    (
        BTreeMap<ObligationRef, DepthResult>,
        BTreeSet<ObligationRef>,
    ),
    Refusal,
> {
    let mut view = GitInputs::new(root)?;
    let rows: BTreeMap<_, _> = rec
        .execution
        .iter()
        .flat_map(|e| &e.results)
        .filter(|row| states_outcome(row))
        .map(|row| (&row.obligation, row))
        .collect();
    let mut shared: Option<(Evaluation, Facts)> = None;
    let mut results = BTreeMap::new();
    let mut refuted = BTreeSet::new();
    for obligation in crate::depth_record::due(rec)? {
        let Some(row) = rows.get(&obligation) else {
            results.insert(obligation, DepthResult::Unverified);
            continue;
        };
        let current = evaluation(rec, p, obligation.clone())?;
        supported(rec, &current, p)?;
        if shared.is_none() {
            let facts = facts(root, &mut view, &current, p, rec, api)?;
            shared = Some((current.clone(), facts));
        }
        let facts = &shared.as_ref().ok_or("native facts are unavailable")?.1;
        let mut decided = Vec::new();
        if row.evidence.is_empty() {
            let verdict = decide(root, &mut view, &current, None, p, facts)?.result;
            decided.push(match verdict {
                DepthResult::Failed => DepthResult::Failed,
                _ => DepthResult::Unverified,
            });
        }
        for selected in &row.evidence {
            selects(rec, &current, selected)?;
            let raw = read(&mut view, selected)?.ok_or("missing or changed selected receipt")?;
            let receipt = form::NativeReceipt::parse(text(&raw)?)?;
            let verdict = decide(root, &mut view, &current, Some(&receipt), p, facts)?;
            if verdict.refuted() {
                refuted.insert(obligation.clone());
            }
            decided.push(verdict.result);
        }
        results.insert(obligation, agreed(&decided));
    }
    if let Some((current, facts)) = &shared {
        unchanged(root, current, p, api, facts).map_err(Refusal::Moved)?;
    }
    view.verify().map_err(Refusal::Moved)?;
    Ok((results, refuted))
}
/// Selections that disagree establish nothing for the obligation.
fn agreed(decided: &[DepthResult]) -> DepthResult {
    match decided.split_first() {
        Some((first, rest)) if rest.iter().all(|r| r == first) => *first,
        _ => DepthResult::Unverified,
    }
}
fn states_outcome(row: &crate::depth_record::ObligationResult) -> bool {
    !row.evidence.is_empty() || row.result == DepthResult::Failed
}

/// Reporting E for `rec` from the newest authenticated attempt and every attempt `rec` already binds.
/// Each row states what the complete population decides, never more; consumers re-authenticate it
/// all. E that would drop a host record the packet already committed to is refused.
pub(super) fn assemble(
    root: &Path,
    rec: &DepthRecord,
    p: &Profile,
    api: &impl host::Api,
) -> Result<Reporting, String> {
    let mut original = rec.clone();
    original.execution = None;
    original.acceptance_entries.clear();
    let mut view = GitInputs::new(root)?;
    let due = crate::depth_record::due(&original)?;
    let first = due.first().ok_or("native packet has no due work")?.clone();
    let current = evaluation(&original, p, first)?;
    supported(&original, &current, p)?;
    let facts = facts(root, &mut view, &current, p, rec, api)?;
    let mut attempts: Vec<_> = facts
        .attempts
        .iter()
        .filter_map(|(a, r)| r.as_ref().ok().map(|r| (a, r)))
        .collect();
    let newest = attempts
        .last()
        .ok_or("no signed-off native attempt is available for this packet")?
        .0
        .registration
        .id;
    attempts
        .retain(|(a, _)| a.registration.id == newest || facts.bound.contains(&a.registration.id));
    let mut files = Vec::new();
    let mut results = Vec::new();
    for obligation in due {
        let current = evaluation(&original, p, obligation.clone())?;
        let name = crate::depth_ci::reference("", &producer::canonical(&obligation)?).sha256;
        let mut decided = vec![];
        let mut receipts = vec![];
        for (attempt, resolved) in &attempts {
            let (receipt, _) = receipt(p, &facts, attempt, resolved, &obligation)?;
            decided.push(decide(root, &mut view, &current, Some(&receipt), p, &facts)?.result);
            let directory = attempt
                .finish
                .bundle
                .path
                .rsplit_once('/')
                .ok_or("native bundle has no directory")?
                .0;
            let raw = producer::canonical(&receipt)?;
            form::NativeReceipt::parse(text(&raw)?)?;
            receipts.push((
                crate::depth_ci::reference(format!("{directory}/receipts/{name}.json"), &raw),
                raw,
            ));
        }
        let result = agreed(&decided);
        let mut evidence = vec![];
        // Only a verified row binds evidence; the proof itself stays on the packet either way.
        if result == DepthResult::Verified {
            evidence.extend(receipts.iter().map(|(reference, _)| reference.clone()));
            files.extend(receipts);
        }
        results.push(crate::depth_record::ObligationResult {
            obligation,
            result,
            rationale: None,
            evidence,
        });
    }
    let kept: BTreeSet<_> = attempts
        .iter()
        .filter(|_| !files.is_empty())
        .flat_map(|(a, _)| [a.registration.id, a.completion.id])
        .collect();
    if !facts.bound.is_subset(&kept) {
        return Err(
            "new evidence would drop native host records this packet already binds; prepare \
                    the packet again to start a new population"
                .into(),
        );
    }
    unchanged(root, &current, p, api, &facts)?;
    view.verify()?;
    // Annex B derived arrays sort by canonical serialized entries, not Rust enum order.
    results.sort_by_cached_key(|r| producer::canonical(r).unwrap_or_default());
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut execution = crate::depth_record::ExecutionPart {
        identity: String::new(),
        policy_identity: current.current.policy_identity.clone(),
        obligations_identity: current.current.obligations_identity.clone(),
        results,
        reuse_bindings: vec![],
        debt_grants: vec![],
        debt_retired: vec![],
    };
    execution.identity = crate::depth_record::part_identity(&execution)?;
    Ok(Reporting {
        agent_id: current.current.agent_id,
        version: current.current.version,
        original,
        execution,
        files,
    })
}
/// The same, for the packet this checkout holds and production's own installed profile.
pub(super) fn production_assembly(root: &Path) -> Result<Reporting, String> {
    let mut view = GitInputs::new(root)?;
    let p =
        installed::profile(root, &mut view)?.ok_or("native evidence profile is not installed")?;
    let rec = DepthRecord::parse(
        text(&view.required(&p.record_path)?)?,
        "codex",
        &p.native.version,
    )?;
    assemble(root, &rec, &p, &host::Github)
}

fn relevant(rec: &DepthRecord) -> bool {
    let results = rec.execution.iter().flat_map(|e| &e.results);
    rec.policy.selection.agent_id == "codex" && results.into_iter().any(states_outcome)
}
/// Reasons are fixed strings: they carry no host body, path outside the repository or secret.
fn unverified(reason: String) -> BTreeMap<ObligationRef, DepthResult> {
    eprintln!("codex depth evidence reads unverified: {reason}");
    BTreeMap::new()
}

/// Production's own evidence. Anything the host or source cannot establish reads unverified.
pub(super) fn production_results(
    root: &Path,
    rec: &DepthRecord,
) -> Result<BTreeMap<ObligationRef, DepthResult>, String> {
    if !relevant(rec) {
        return Ok(BTreeMap::new());
    }
    // Only what the host or the source cannot establish reads unverified. A broken installation is
    // a defect of this checkout, so every consumer reports it.
    installed::present(&mut GitInputs::new(root)?)?;
    let resolved = installed::profile(root, &mut GitInputs::new(root)?).and_then(|p| match p {
        Some(p) => record_results(root, rec, &p, &host::Github).map_err(String::from),
        None => Err("native evidence profile is not installed".into()),
    });
    Ok(resolved.unwrap_or_else(unverified))
}

pub(super) fn collect(root: &Path, args: form::CollectArgs) -> Result<(), String> {
    let p = installed::profile(root, &mut GitInputs::new(root)?)?.ok_or(
        "native evidence profile is not installed; no registration or native execution started",
    )?;
    producer::collect(root, args, &p, &host::Github)
}

pub(super) fn prepare_finish(root: &Path, args: form::PrepareFinishArgs) -> Result<String, String> {
    let p = installed::profile(root, &mut GitInputs::new(root)?)?
        .ok_or("native evidence profile is not installed; no completion template prepared")?;
    producer::prepare_finish(root, args, &p, &host::Github)
}
