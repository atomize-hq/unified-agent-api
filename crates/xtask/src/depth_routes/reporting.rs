//! Reporting-only delivery for neutral writers once a production agent owns depth.
//!
//! A reporting effect needs no lifecycle-path authority, so a writer that every agent's automation
//! shares may run beside an enabled enrollment. It still cannot accept anything: the registry and
//! depth records are never its outputs, and any acceptance effect refuses before the first write.
use super::*;
use crate::workspace_mutation::{
    apply_checked_mutations, plan_create_or_replace, ApplySummary, WorkspaceMutationError,
    WorkspacePathJail,
};
use std::path::PathBuf;

/// A neutral writer, with the outputs its command owns. It may deliver nothing else.
pub enum Route {
    SupportMatrix,
    CapabilityMatrix,
    VersionMetadata,
    RuntimeAdvertising,
    /// `refresh-agent`: the publications, the release document and this packet's own documents.
    Refresh(std::collections::BTreeSet<String>),
}
impl Route {
    fn label(&self) -> &'static str {
        match self {
            Route::SupportMatrix => "support-matrix writer",
            Route::CapabilityMatrix => "capability-matrix",
            Route::VersionMetadata => "manifest-version-metadata",
            Route::RuntimeAdvertising => "runtime-advertising-model",
            Route::Refresh(_) => "refresh apply",
        }
    }
    fn owns(&self, registry: &AgentRegistry, path: &str) -> bool {
        use crate::{capability_matrix::DEFAULT_OUT_PATH, runtime_advertising, support_matrix};
        let support = [
            support_matrix::JSON_OUTPUT_PATH,
            support_matrix::MARKDOWN_OUTPUT_PATH,
            support_matrix::AGENT_API_RUNTIME_SUPPORT_DATA_OUTPUT_PATH,
        ];
        match self {
            Route::SupportMatrix => support.contains(&path),
            Route::CapabilityMatrix => path == DEFAULT_OUT_PATH,
            Route::RuntimeAdvertising => path == runtime_advertising::DATA,
            Route::VersionMetadata => registry.agents.iter().any(|entry| {
                path.strip_prefix(&format!("{}/versions/", entry.manifest_root))
                    .is_some_and(|name| name.ends_with(".json") && !name.contains('/'))
            }),
            Route::Refresh(packet) => {
                support.contains(&path) || path == DEFAULT_OUT_PATH || packet.contains(path)
            }
        }
    }
}

pub struct Reporting {
    beside: Beside,
    route: Route,
}

/// `None` is a workspace without depth, where the caller keeps its ordinary delivery.
pub fn reporting(start: &Path, route: Route) -> Result<Option<Reporting>, String> {
    Ok(beside(start, route.label())?.map(|beside| Reporting { beside, route }))
}

impl Reporting {
    /// Check every output together, then write. Relative paths are relative to the workspace root.
    pub fn deliver(&self, files: Vec<(PathBuf, Vec<u8>)>) -> Result<ApplySummary, String> {
        let route = self.route.label();
        let root = &self.beside.root;
        let jail = WorkspacePathJail::new(root).map_err(|e| e.to_string())?;
        let mut mutations = Vec::new();
        for (path, bytes) in &files {
            let full = root.join(path);
            let relative: PathBuf = full
                .strip_prefix(root)
                .map_err(|_| format!("{route}: output is outside the workspace"))?
                .components()
                .collect();
            let name = relative.to_string_lossy().replace('\\', "/");
            if !self.route.owns(&self.beside.registry, &name) {
                return Err(format!(
                    "{route}: unsupported depth write ({name} is not an output of this command)"
                ));
            }
            mutations.push(
                plan_create_or_replace(&jail, relative, bytes.clone())
                    .map_err(|e| e.to_string())?,
            );
        }
        let written: Vec<_> = files
            .iter()
            .map(|(p, b)| (p.clone(), b.as_slice()))
            .collect();
        self.beside.check(route, &written, &[])?;
        apply_checked_mutations(root, &mutations, || {
            self.beside
                .unchanged(route, None)
                .map_err(WorkspaceMutationError::Validation)
        })
        .map_err(|e| e.to_string())
    }
}
