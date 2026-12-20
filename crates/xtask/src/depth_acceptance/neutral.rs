//! What a command that owns no depth record may publish.
//!
//! Every agent's automation shares these commands, and they also run while another agent is only
//! half there: registered but not compiled in, or promoted but not regenerated. So they answer for
//! what they change about an agent that has depth, never for the state of the whole revision. The
//! owning routes and integration keep answering for all of it.
use super::{artifacts, compare_with, input::View, manifest, publication, runtime, Effect};
use crate::{
    agent_registry::{AgentRegistry, AgentRegistryEntry},
    runtime_advertising::source::Source,
    support_matrix,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Refuse acceptance effects, and the first publication of an obligation as verified: only closeout
/// and promotion make those, for exactly the record they own. What this repeats as verified must
/// still follow from the evidence, which `derive` evaluates anew: a proposal prepared earlier may
/// state what has since stopped being true.
pub(crate) fn check_neutral_reporting(
    workspace: &Path,
    registry: &AgentRegistry,
    mut proposed: BTreeMap<String, String>,
    derive: impl FnOnce() -> Result<String, String>,
) -> Result<(), String> {
    let current = Source::workspace(workspace)?;
    if proposed.contains_key(support_matrix::JSON_OUTPUT_PATH) {
        let before = held(
            &current,
            support_matrix::JSON_OUTPUT_PATH,
            publication::verified,
        );
        let stated = publication::verified(&Source::proposed(workspace, proposed.clone())?)?;
        if let Some(new) = stated.difference(&before).next() {
            return Err(format!("would publish {new} as verified"));
        }
        if !stated.is_empty() {
            let derived = publication::verified_in(&derive()?)?;
            if let Some(stale) = stated.difference(&derived).next() {
                return Err(format!(
                    "would publish {stale} as verified, which its evidence no longer shows"
                ));
            }
        }
    }
    // Only what changes can have an effect.
    let mut unchanged = Vec::new();
    for (path, text) in &proposed {
        if current.optional_bytes(path)?.as_deref() == Some(text.as_bytes()) {
            unchanged.push(path.clone());
        }
    }
    unchanged.iter().for_each(|path| {
        proposed.remove(path);
    });
    for entry in &registry.agents {
        let view = match touches(entry, &proposed) {
            true => View::with_registry,
            false => View::beside,
        };
        let before = view(current.clone(), registry, &entry.agent_id)?;
        let after = Source::proposed(workspace, proposed.clone())?;
        let after = view(after, registry, &entry.agent_id)?;
        let comparison = compare_with(&before, &after, detect_touched)?;
        if !comparison.effects.is_empty() {
            return Err(format!(
                "reporting-only preparation agent={} would create acceptance effects: {:?}",
                entry.agent_id, comparison.effects
            ));
        }
    }
    Ok(())
}

/// What the publication at `path` held before the proposal. One that is missing or cannot be read may
/// be replaced like any other broken file. The last commit in which it can be read then says what it
/// held. Without one nothing counts as published: whatever the replacement claims would first have to
/// be accepted.
fn held<T: Default>(before: &Source, path: &str, read: fn(&Source) -> Result<T, String>) -> T {
    read(before)
        .ok()
        .or_else(|| {
            let root = before.root();
            (before.revisions(path).into_iter())
                .find_map(|revision| read(&Source::tip(root, &revision).ok()?).ok())
        })
        .unwrap_or_default()
}

/// The folders that hold one agent's own files: its manifest root, then its lifecycle records.
fn own(entry: &AgentRegistryEntry) -> [String; 3] {
    let lifecycle = "docs/agents/lifecycle";
    [
        entry.manifest_root.clone(),
        format!("{lifecycle}/{}-maintenance", entry.agent_id),
        format!("{lifecycle}/{}", entry.scaffold.onboarding_pack_prefix),
    ]
}
/// Whether a proposal changes any of them.
pub(super) fn touches(entry: &AgentRegistryEntry, proposed: &BTreeMap<String, String>) -> bool {
    own(entry).iter().any(|folder| holds(proposed, folder))
}
fn holds(proposed: &BTreeMap<String, String>, folder: &str) -> bool {
    let mut paths = proposed.keys();
    paths.any(|path| (path.strip_prefix(folder)).is_some_and(|rest| rest.starts_with('/')))
}

/// The effects of what is proposed. A file that only says something about another agent, or one that
/// stays as it is, says nothing about this one, not even when it is broken.
pub(super) fn detect_touched(
    before: &View,
    after: &View,
    effects: &mut BTreeSet<Effect>,
) -> Result<(), String> {
    let touched = |folder: &String| holds(after.source.proposed_files(), folder);
    let [manifest_root, lifecycle @ ..] = own(&after.entry);
    if touched(&manifest_root) {
        manifest::detect(before, after, effects)?;
    }
    if lifecycle.iter().any(touched) {
        artifacts::detect(before, after, effects)?;
    }
    // The two publications do not depend on each other, so a broken one does not stop the other.
    let proposes = |path: &str| after.source.proposed_files().contains_key(path);
    let support = proposes(support_matrix::JSON_OUTPUT_PATH)
        || proposes(support_matrix::MARKDOWN_OUTPUT_PATH);
    if support {
        publication::detect_support(
            &held(
                &before.source,
                support_matrix::JSON_OUTPUT_PATH,
                publication::qualifications,
            ),
            after,
            effects,
        )?;
    }
    if proposes(crate::capability_matrix::DEFAULT_OUT_PATH) {
        publication::detect_capabilities(
            &held(
                &before.source,
                crate::capability_matrix::DEFAULT_OUT_PATH,
                publication::cells,
            ),
            after,
            effects,
        )?;
    }
    runtime::detect_own(before, after, effects)
}
