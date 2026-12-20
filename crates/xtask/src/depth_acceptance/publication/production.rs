//! Which evaluated results production publishes, and when.
use crate::{
    depth_record::{self, DepthRecord, DepthResult, ObligationRef},
    support_matrix::SupportMatrixArtifact,
};
use std::{collections::BTreeMap, path::Path};

type Evaluate = fn(&Path, &DepthRecord) -> Result<crate::depth_evidence::EvidenceVerdicts, String>;

/// Every registered agent's depth records.
fn retained(root: &Path) -> Result<Vec<DepthRecord>, String> {
    let registry = crate::agent_registry::AgentRegistry::load(root).map_err(|e| e.to_string())?;
    let mut records = Vec::new();
    for entry in &registry.agents {
        for (version, path) in depth_record::record_files(&root.join(&entry.manifest_root)) {
            let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            records.push(DepthRecord::parse(&raw, &entry.agent_id, &version)?);
        }
    }
    Ok(records)
}

impl crate::depth_evidence::EvidenceVerdicts {
    /// Production publishes a record's evaluated results only once closeout or promotion owns
    /// exactly this record. Before that every reader, an offline worker included, publishes the
    /// same `unverified`.
    /// `evaluate` says who asks: a reader that may have no evidence host, or an owning route.
    pub(super) fn owned_results(
        root: &Path,
        record: &crate::depth_record::DepthRecord,
        evaluate: Evaluate,
    ) -> Result<Self, String> {
        let digest = record.stated_sha256()?;
        let owned = record.acceptance_entries.iter().any(|entry| {
            matches!(
                entry,
                crate::depth_record::AcceptanceEntry::MaintenanceCloseout { .. }
                    | crate::depth_record::AcceptanceEntry::Promotion { .. }
            ) && entry.record_sha256() == digest
        });
        if !owned {
            return Ok(Self::default());
        }
        evaluate(root, record)
    }

    /// Final integration answers for the publication itself, so it refuses without an answer.
    pub(in crate::depth_acceptance) fn with_authenticated_publication<T>(
        root: &Path,
        validate: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let mut values = std::collections::BTreeMap::new();
        for record in retained(root)? {
            values.insert(
                serde_json::to_string(&record).map_err(|e| e.to_string())?,
                Self::owned_results(root, &record, crate::depth_evidence::integration_results)?,
            );
        }
        Self::with_publication_results(root, values, None, validate)
    }

    /// Render a production proposal from a scratch copy. The copy has no Git or host authority, so
    /// its exact proposed records are evaluated against the caller first.
    pub(crate) fn with_production_view<T>(
        caller: &Path,
        root: &Path,
        render: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let source = crate::runtime_advertising::source::Source::workspace(caller)?;
        let mut values = std::collections::BTreeMap::new();
        let mut evidence = std::collections::BTreeMap::new();
        for record in retained(root)? {
            for file in record
                .execution
                .iter()
                .flat_map(|e| &e.results)
                .flat_map(|r| &r.evidence)
            {
                if let Some(bytes) = source.optional_bytes(&file.path)? {
                    evidence.insert(
                        file.path.clone(),
                        crate::depth_ci::reference(&file.path, &bytes).sha256,
                    );
                }
            }
            values.insert(
                serde_json::to_string(&record).map_err(|e| e.to_string())?,
                Self::owned_results(caller, &record, crate::depth_evidence::publication_results)?,
            );
        }
        Self::with_publication_results(root, values, Some(evidence), render)
    }
}

/// What a support matrix states for every obligation of one agent's version.
pub(crate) fn published_results(
    raw: &str,
    agent: &str,
    version: &str,
) -> Result<BTreeMap<ObligationRef, DepthResult>, String> {
    let artifact: SupportMatrixArtifact = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let mut results = BTreeMap::new();
    let rows = artifact.rows.into_iter();
    for row in rows.filter(|row| row.agent == agent && row.version == version) {
        for promise in row.depth.into_iter().flat_map(|depth| depth.promises) {
            for stated in promise.obligations {
                let obligation = ObligationRef {
                    operation: promise.operation.clone(),
                    id: stated.id,
                    capability: stated.capability,
                    target: row.target.clone(),
                };
                if results.insert(obligation, stated.result).is_some() {
                    return Err("support publication states an obligation twice".into());
                }
            }
        }
    }
    Ok(results)
}
