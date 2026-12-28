use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use agent_api::AgentWrapperCapabilities;
use serde::Deserialize;

use crate::{
    agent_registry::{AgentRegistry, AgentRegistryEntry},
    capability_projection::{
        project_advertised_capabilities, resolve_capability_publication_target,
        CapabilityCommandView, CapabilityManifestView, CapabilityPublicationTarget,
    },
};

pub const CURRENT_MANIFEST_FILENAME: &str = "current.json";
pub const AGENT_API_ORTHOGONALITY_ALLOWLIST: [&str; 8] = [
    "agent_api.run",
    "agent_api.events",
    "agent_api.events.live",
    "agent_api.exec.non_interactive",
    "agent_api.tools.mcp.list.v1",
    "agent_api.tools.mcp.get.v1",
    "agent_api.tools.mcp.add.v1",
    "agent_api.tools.mcp.remove.v1",
];

#[derive(Debug, Clone)]
pub struct CapabilityPublicationInventory {
    pub backends: BTreeMap<String, AgentWrapperCapabilities>,
    pub canonical_target_header: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ManifestCurrent {
    #[serde(default)]
    pub expected_targets: Vec<String>,
    #[serde(default)]
    pub commands: Vec<ManifestCommand>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ManifestCommand {
    pub path: Vec<String>,
    #[serde(default)]
    pub available_on: Vec<String>,
}

pub fn collect_capability_publication_inventory(
    workspace_root: &Path,
) -> Result<CapabilityPublicationInventory, String> {
    let registry = AgentRegistry::load(workspace_root).map_err(|err| err.to_string())?;
    let mut backends = BTreeMap::<String, AgentWrapperCapabilities>::new();
    let mut eligible_entries = Vec::<&AgentRegistryEntry>::new();

    for entry in registry.capability_matrix_entries() {
        let manifest = load_manifest_for_entry(workspace_root, entry)?;
        validate_manifest_targets(entry, &manifest)?;
        let advertised = project_manifest_advertised_capabilities(entry, &manifest)?;
        backends.insert(
            entry.agent_id.clone(),
            AgentWrapperCapabilities { ids: advertised },
        );
        eligible_entries.push(entry);
    }

    Ok(CapabilityPublicationInventory {
        backends,
        canonical_target_header: render_canonical_target_header(&eligible_entries)?,
    })
}

pub fn collect_published_backend_capabilities(
    workspace_root: &Path,
) -> Result<BTreeMap<String, AgentWrapperCapabilities>, String> {
    collect_capability_publication_inventory(workspace_root).map(|inventory| inventory.backends)
}

pub fn audit_capability_publication(
    backends: &BTreeMap<String, AgentWrapperCapabilities>,
) -> Result<(), String> {
    let all_capability_ids = backends
        .values()
        .flat_map(|caps| caps.ids.iter().cloned())
        .collect::<BTreeSet<_>>();

    let mut violations = Vec::<(String, Vec<String>)>::new();
    for capability_id in all_capability_ids {
        if !capability_id.starts_with("agent_api.") {
            continue;
        }
        if AGENT_API_ORTHOGONALITY_ALLOWLIST.contains(&capability_id.as_str()) {
            continue;
        }

        let supported_by = backends
            .iter()
            .filter_map(|(backend_id, capabilities)| {
                if capabilities.contains(&capability_id) {
                    Some(backend_id.clone())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        if supported_by.len() < 2 {
            violations.push((capability_id, supported_by));
        }
    }

    if violations.is_empty() {
        return Ok(());
    }

    violations.sort_by(|a, b| a.0.cmp(&b.0));
    let published_agents = backends.keys().map(String::as_str).collect::<Vec<_>>();
    let mut allowlist_sorted = AGENT_API_ORTHOGONALITY_ALLOWLIST.to_vec();
    allowlist_sorted.sort();

    let mut out = String::new();
    out.push_str(&format!(
        "published agents: [{}]\n",
        published_agents.join(", ")
    ));
    out.push_str(&format!(
        "capability-matrix-audit failed: {} violation(s)\n",
        violations.len()
    ));
    for (capability_id, supported_by) in violations {
        out.push_str(&format!(
            "- {capability_id}: supported by {} agent(s): [{}]\n",
            supported_by.len(),
            supported_by.join(", ")
        ));
    }
    out.push_str(&format!("allowlist: [{}]\n", allowlist_sorted.join(", ")));
    Err(out)
}

/// Audits the capabilities of every agent that the table shows.
pub fn check_in_workspace(workspace_root: &Path) -> Result<(), String> {
    audit_capability_publication(&collect_published_backend_capabilities(workspace_root)?)
}

pub fn manifest_command_available_on_target(
    manifest: &ManifestCurrent,
    path: &[&str],
    target: &str,
) -> bool {
    manifest.commands.iter().any(|command| {
        command
            .path
            .iter()
            .map(String::as_str)
            .eq(path.iter().copied())
            && command
                .available_on
                .iter()
                .any(|candidate| candidate == target)
    })
}

pub fn project_manifest_advertised_capabilities(
    entry: &AgentRegistryEntry,
    manifest: &ManifestCurrent,
) -> Result<BTreeSet<String>, String> {
    let command_views = manifest
        .commands
        .iter()
        .map(|command| CapabilityCommandView {
            path: command.path.as_slice(),
            available_on: command.available_on.as_slice(),
        })
        .collect::<Vec<_>>();
    project_advertised_capabilities(
        entry,
        CapabilityManifestView {
            expected_targets: &manifest.expected_targets,
            commands: &command_views,
        },
    )
    .map_err(|err| {
        format!(
            "capability publication registry entry `{}` has invalid publication projection: {err}",
            entry.agent_id
        )
    })
}

pub fn validate_capability_publication_target(
    entry: &AgentRegistryEntry,
    manifest: &ManifestCurrent,
) -> Result<(), String> {
    match resolve_capability_publication_target(entry)? {
        CapabilityPublicationTarget::DefaultBuiltInConfig => Ok(()),
        CapabilityPublicationTarget::Explicit(target) => {
            if manifest
                .expected_targets
                .iter()
                .any(|candidate| candidate == target)
            {
                Ok(())
            } else {
                Err(format!(
                    "capability publication manifest `{}{}` is missing publication.capability_matrix_target `{target}` in expected_targets",
                    entry.manifest_root, "/current.json"
                ))
            }
        }
    }
}

pub fn render_canonical_target_header(entries: &[&AgentRegistryEntry]) -> Result<String, String> {
    if entries.is_empty() {
        return Ok(
            "Canonical publication target profile: none; no agent is enrolled.\n".to_string(),
        );
    }

    let mut canonical_targets = Vec::<String>::new();
    let mut default_backends = Vec::<String>::new();

    for entry in entries.iter().copied() {
        match resolve_capability_publication_target(entry)? {
            CapabilityPublicationTarget::Explicit(target) => {
                canonical_targets.push(format!("`{}={target}`", entry.agent_id));
            }
            CapabilityPublicationTarget::DefaultBuiltInConfig => {
                default_backends.push(format!("`{}`", entry.agent_id));
            }
        }
    }

    let mut out = String::from("Canonical publication target profile: ");
    if !canonical_targets.is_empty() {
        out.push_str(&canonical_targets.join(", "));
    }
    if !canonical_targets.is_empty() && !default_backends.is_empty() {
        out.push_str("; ");
    }
    if !default_backends.is_empty() {
        out.push_str(&default_backends.join(", "));
        out.push(' ');
        out.push_str(if default_backends.len() == 1 {
            "uses its"
        } else {
            "use their"
        });
        out.push_str(" default target profile");
    }
    out.push_str(".\n");
    Ok(out)
}

pub fn read_manifest_current(path: &Path) -> Result<ManifestCurrent, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("read({path:?}): {err}"))?;
    serde_json::from_str(&text).map_err(|err| format!("parse({path:?}): {err}"))
}

fn load_manifest_for_entry(
    workspace_root: &Path,
    entry: &AgentRegistryEntry,
) -> Result<ManifestCurrent, String> {
    let manifest_path = workspace_root
        .join(&entry.manifest_root)
        .join(CURRENT_MANIFEST_FILENAME);
    read_manifest_current(&manifest_path)
}

fn validate_manifest_targets(
    entry: &AgentRegistryEntry,
    manifest: &ManifestCurrent,
) -> Result<(), String> {
    if manifest.expected_targets.is_empty() {
        return Err(format!(
            "capability publication manifest `{}{}` must declare at least one expected target",
            entry.manifest_root, "/current.json"
        ));
    }

    let missing_targets = entry
        .canonical_targets
        .iter()
        .filter(|target| {
            !manifest
                .expected_targets
                .iter()
                .any(|candidate| candidate == *target)
        })
        .cloned()
        .collect::<Vec<_>>();
    if !missing_targets.is_empty() {
        return Err(format!(
            "capability publication manifest `{}{}` is missing registry canonical target(s): {}",
            entry.manifest_root,
            "/current.json",
            missing_targets.join(", ")
        ));
    }

    validate_capability_publication_target(entry, manifest)
}
