//! Which evaluated results production publishes, and when.
use std::path::Path;

impl crate::depth_evidence::EvidenceVerdicts {
    /// Production publishes a record's evaluated results only once closeout or promotion owns
    /// exactly this record. Before that every reader, an offline worker included, publishes the
    /// same `unverified`.
    pub(super) fn owned_results(
        root: &Path,
        record: &crate::depth_record::DepthRecord,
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
        crate::depth_evidence::production_results(root, record)
    }

    /// Render a production proposal from a scratch copy. The copy has no Git or host authority, so
    /// its exact proposed records are evaluated against the caller first.
    pub(crate) fn with_production_view<T>(
        caller: &Path,
        root: &Path,
        render: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let registry =
            crate::agent_registry::AgentRegistry::load(root).map_err(|e| e.to_string())?;
        let source = crate::runtime_advertising::source::Source::workspace(caller)?;
        let mut values = std::collections::BTreeMap::new();
        let mut evidence = std::collections::BTreeMap::new();
        for entry in &registry.agents {
            for (version, path) in
                crate::depth_record::record_files(&root.join(&entry.manifest_root))
            {
                let record = crate::depth_record::DepthRecord::parse(
                    &std::fs::read_to_string(&path).map_err(|e| e.to_string())?,
                    &entry.agent_id,
                    &version,
                )?;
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
                    Self::owned_results(caller, &record)?,
                );
            }
        }
        Self::with_publication_results(root, values, Some(evidence), render)
    }
}
