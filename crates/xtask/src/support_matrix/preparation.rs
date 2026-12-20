//! Read-only preparation preview using the ordinary loaded-root derivation and renderers.
use super::{
    derive::{derive_rows_for_loaded_roots, load_agent_root, AgentRoot},
    render_publication_artifacts,
    runtime_support::{
        derive_runtime_support_projection_for_loaded_roots,
        render_agent_api_runtime_support_data_from_projection, EMBEDDED_RUNTIME_SUPPORT_FAMILIES,
    },
    PublicationBundle, SupportMatrixArtifact, SupportRow, JSON_OUTPUT_PATH, MARKDOWN_OUTPUT_PATH,
};
use crate::depth_record::DepthResult;
use crate::{
    agent_registry::{AgentRegistry, AgentRegistryEntry},
    depth_record::DepthRecord,
};
use std::{collections::BTreeSet, fs, path::Path};

/// Proposed data is not admission. Command writers must retain their guarded registry loader.
pub fn preview_preparation(
    workspace: &Path,
    registry: &AgentRegistry,
    record: &DepthRecord,
) -> Result<PublicationBundle, String> {
    load_preparation(workspace, registry, record)?.render()
}

impl AgentRoot {
    /// The root of a registered agent, with what its entry declares.
    pub(super) fn registered(workspace_root: &Path, entry: &AgentRegistryEntry) -> Self {
        let depth = entry.support_depth.iter();
        let declared = depth
            .flat_map(|depth| depth.enrollments.iter().flatten())
            .map(|one| (one.version.clone(), one.targets.iter().cloned().collect()))
            .collect();
        let mut root = Self::new(workspace_root, &entry.agent_id, &entry.manifest_root);
        root.declared = declared;
        root
    }
}

pub fn load_preparation(
    workspace: &Path,
    registry: &AgentRegistry,
    record: &DepthRecord,
) -> Result<PreparationInputs, String> {
    let selection = &record.policy.selection;
    let mut roots = Vec::new();
    for entry in registry
        .agents
        .iter()
        .filter(|e| !e.publication.support_matrix_enabled)
    {
        if !crate::depth_record::record_files(&workspace.join(&entry.manifest_root)).is_empty() {
            return Err(format!(
                "depth record root for {} is not published",
                entry.agent_id
            ));
        }
    }
    for entry in registry.support_matrix_entries() {
        let mut loaded = load_agent_root(&AgentRoot::registered(workspace, entry))?;
        if entry.agent_id == selection.agent_id {
            loaded
                .records
                .insert(selection.enrollment.version.clone(), record.clone());
        }
        for version in loaded.records.keys() {
            if !loaded.declared.contains_key(version) {
                return Err(format!(
                    "missing policy for retained depth record {}/{version}",
                    entry.agent_id
                ));
            }
        }
        roots.push(loaded);
    }
    if !roots.iter().any(|root| root.agent == selection.agent_id) {
        return Err("depth preparation agent is not published".into());
    }
    Ok(PreparationInputs {
        rows: derive_rows_for_loaded_roots(&roots)?,
        projection: derive_runtime_support_projection_for_loaded_roots(&roots)?,
        before: serde_json::from_slice(
            &fs::read(workspace.join(JSON_OUTPUT_PATH)).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?,
        markdown: fs::read_to_string(workspace.join(MARKDOWN_OUTPUT_PATH))
            .map_err(|e| e.to_string())?,
    })
}

/// Independently derived reporting rows, runtime projection and predecessor publication.
/// All filesystem-backed report intake finishes before this pure rendering input is returned.
pub struct PreparationInputs {
    rows: Vec<SupportRow>,
    projection: Vec<super::runtime_support::RuntimeSupportProjectionRecord>,
    before: SupportMatrixArtifact,
    markdown: String,
}
impl PreparationInputs {
    pub fn render(&self) -> Result<PublicationBundle, String> {
        let rows = &self.rows;
        let before = &self.before;
        if let Some(error) = before.revision_error() {
            return Err(error);
        }
        // C can retain E mechanically, but cannot newly assert its execution/reuse/debt verdicts.
        // These reporting-only limits are stricter than check 9's qualified-acceptance categories.
        let previous = positive_results(&before.rows)?;
        if let Some(fact) = positive_results(rows)?.difference(&previous).next() {
            return Err(format!(
                "preparation requires a deferred execution/debt verdict for {fact:?}"
            ));
        }
        render_publication_artifacts(
            &self.markdown,
            rows,
            render_agent_api_runtime_support_data_from_projection(
                &self.projection,
                EMBEDDED_RUNTIME_SUPPORT_FAMILIES,
            ),
        )
    }
}

type PositiveResult = (String, String, String, String);
fn positive_results(rows: &[SupportRow]) -> Result<BTreeSet<PositiveResult>, String> {
    let mut result = BTreeSet::new();
    for row in rows {
        let Some(depth) = &row.depth else {
            continue;
        };
        let mut atoms = Vec::new();
        for promise in &depth.promises {
            for obligation in &promise.obligations {
                if matches!(
                    obligation.result,
                    DepthResult::Verified | DepthResult::NotApplicable
                ) {
                    atoms.push(
                        serde_json::to_string(&("obligation", &promise.operation, obligation))
                            .map_err(|e| e.to_string())?,
                    );
                }
            }
            if promise
                .outcomes
                .contains(&super::depth::Outcome::AuthorizedDebt)
            {
                atoms.push(
                    serde_json::to_string(&("authorized_debt", &promise.operation))
                        .map_err(|e| e.to_string())?,
                );
            }
        }
        for exclusion in &depth.mode_exclusions {
            if matches!(
                exclusion.result,
                DepthResult::Verified | DepthResult::NotApplicable
            ) {
                atoms.push(
                    serde_json::to_string(&("exclusion", exclusion)).map_err(|e| e.to_string())?,
                );
            }
        }
        result.extend(atoms.into_iter().map(|atom| {
            (
                row.agent.clone(),
                row.version.clone(),
                row.target.clone(),
                atom,
            )
        }));
    }
    Ok(result)
}
