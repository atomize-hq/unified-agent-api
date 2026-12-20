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
use std::{collections::BTreeMap, path::PathBuf};

pub struct Reporting {
    root: PathBuf,
    registry: AgentRegistry,
    /// The registry and depth records the decision was made on.
    authority: BTreeMap<String, String>,
    route: String,
}

/// `None` is a workspace without depth, where the caller keeps its ordinary delivery. Depth that no
/// enabled production agent owns keeps the plain refusal.
pub fn reporting(start: &Path, route: &str) -> Result<Option<Reporting>, String> {
    let Err(refusal) = refuse_workspace(start, route) else {
        return Ok(None);
    };
    match enabled(start, route) {
        Ok(Some((root, registry, authority))) => Ok(Some(Reporting {
            root,
            registry,
            authority,
            route: route.into(),
        })),
        // The specific refusal stays the reported one; this path only ever narrows it.
        Ok(None) | Err(_) => Err(refusal),
    }
}

type Enabled = (PathBuf, AgentRegistry, BTreeMap<String, String>);
/// The registry and every depth record, as they are now.
fn authority(root: &Path) -> Result<BTreeMap<String, String>, String> {
    let source = Source::workspace(root)?;
    let mut files = BTreeMap::from([(
        REGISTRY_RELATIVE_PATH.to_owned(),
        source.read(REGISTRY_RELATIVE_PATH)?,
    )]);
    for prefix in ["cli_manifests", "reports"] {
        for path in source.paths(prefix)? {
            if path.ends_with("/depth-record.json") {
                let text = source.read(&path)?;
                files.insert(path, text);
            }
        }
    }
    Ok(files)
}
fn enabled(start: &Path, route: &str) -> Result<Option<Enabled>, String> {
    let start = start.canonicalize().map_err(|e| e.to_string())?;
    let Some(root) = start
        .ancestors()
        .find(|p| p.join(REGISTRY_RELATIVE_PATH).is_file())
    else {
        return Ok(None);
    };
    for parent in root.ancestors().skip(1) {
        refuse_here(parent, route)?;
    }
    // An isolated workspace has its own owning routes and never borrows production enablement.
    if crate::isolated_maintenance::route(root)?.is_some() {
        return Ok(None);
    }
    let authority = authority(root)?;
    // The enforcing parser refuses a declaration whose agent is not enabled.
    let registry =
        AgentRegistry::parse(&authority[REGISTRY_RELATIVE_PATH]).map_err(|e| e.to_string())?;
    let owned: Vec<_> = registry
        .agents
        .iter()
        .filter(|entry| entry.depth_maintenance_enabled())
        .map(|entry| format!("{}/reports/", entry.manifest_root))
        .collect();
    if authority
        .keys()
        .any(|path| path != REGISTRY_RELATIVE_PATH && !owned.iter().any(|o| path.starts_with(o)))
    {
        return Ok(None);
    }
    Ok((!owned.is_empty()).then(|| (root.to_owned(), registry, authority)))
}

impl Reporting {
    /// Check every output together, then write. Relative paths are relative to the workspace root.
    pub fn deliver(&self, files: Vec<(PathBuf, Vec<u8>)>) -> Result<ApplySummary, String> {
        let jail = WorkspacePathJail::new(&self.root).map_err(|e| e.to_string())?;
        let mut proposed = BTreeMap::new();
        let mut mutations = Vec::new();
        for (path, bytes) in files {
            let full = self.root.join(path);
            let relative: PathBuf = full
                .strip_prefix(&self.root)
                .map_err(|_| format!("{}: output is outside the workspace", self.route))?
                .components()
                .collect();
            let name = relative
                .to_str()
                .ok_or_else(|| format!("{}: non-UTF8 output path", self.route))?
                .to_owned();
            if name == REGISTRY_RELATIVE_PATH || name.ends_with("/depth-record.json") {
                return Err(format!(
                    "{}: unsupported depth write (proposed depth authority {name})",
                    self.route
                ));
            }
            let text = String::from_utf8(bytes.clone())
                .map_err(|_| format!("{}: non-UTF8 output {name}", self.route))?;
            mutations
                .push(plan_create_or_replace(&jail, relative, bytes).map_err(|e| e.to_string())?);
            if proposed.insert(name.clone(), text).is_some() {
                return Err(format!("{}: duplicate output {name}", self.route));
            }
        }
        crate::depth_acceptance::check_neutral_reporting(&self.root, &self.registry, proposed)
            .map_err(|e| format!("{}: unsupported depth write ({e})", self.route))?;
        // A record frozen since the decision could turn the same bytes into an acceptance.
        apply_checked_mutations(&self.root, &mutations, || {
            if authority(&self.root).as_ref() == Ok(&self.authority) {
                return Ok(());
            }
            Err(WorkspaceMutationError::Validation(format!(
                "{}: unsupported depth write (depth authority changed during delivery)",
                self.route
            )))
        })
        .map_err(|e| e.to_string())
    }
}
