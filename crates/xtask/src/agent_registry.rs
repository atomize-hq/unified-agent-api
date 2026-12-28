#![cfg_attr(test, allow(dead_code, unused_imports))]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path},
};

#[path = "agent_registry/release_watch.rs"]
mod release_watch;

use crate::capability_projection::{
    resolve_capability_publication_target, validate_config_key_allowlist,
};
use serde::Deserialize;
use thiserror::Error;

pub use release_watch::{
    ReleaseWatchMetadata, ReleaseWatchSourceKind, ReleaseWatchUpstream, ReleaseWatchVersionPolicy,
};

pub const REGISTRY_RELATIVE_PATH: &str = "crates/xtask/data/agent_registry.toml";
const WRAPPER_COVERAGE_BINDING_KIND_GENERATED_FROM_WRAPPER_CRATE: &str =
    "generated_from_wrapper_crate";
const BACKEND_MODULE_PREFIX: &str = "crates/agent_api/src/backends/";
const CRATE_PATH_PREFIX: &str = "crates/";
const MANIFEST_ROOT_PREFIX: &str = "cli_manifests/";
/// The compiled `agent_api` built-in backend inventory. Membership is fixed here, never by an entry.
pub const BUILT_IN_AGENTS: [&str; 2] = ["claude_code", "codex"];

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentRegistry {
    pub agents: Vec<AgentRegistryEntry>,
}

impl AgentRegistry {
    pub fn load(workspace_root: &Path) -> Result<Self, AgentRegistryError> {
        let path = workspace_root.join(REGISTRY_RELATIVE_PATH);
        Self::load_from_path(&path)
    }

    pub fn load_from_path(path: &Path) -> Result<Self, AgentRegistryError> {
        let raw = fs::read_to_string(path).map_err(|source| AgentRegistryError::Read {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse(&raw)
    }

    pub fn parse(raw: &str) -> Result<Self, AgentRegistryError> {
        let registry = toml_edit::de::from_str::<Self>(raw)?;
        registry.validate()?;
        Ok(registry)
    }

    pub fn find(&self, agent_id: &str) -> Option<&AgentRegistryEntry> {
        self.agents.iter().find(|agent| agent.agent_id == agent_id)
    }

    pub fn support_matrix_entries(&self) -> impl Iterator<Item = &AgentRegistryEntry> + '_ {
        self.agents
            .iter()
            .filter(|agent| agent.publication.support_matrix_enabled)
    }

    pub fn capability_matrix_entries(&self) -> impl Iterator<Item = &AgentRegistryEntry> + '_ {
        self.agents
            .iter()
            .filter(|agent| agent.publication.capability_matrix_enabled)
    }

    fn validate(&self) -> Result<(), AgentRegistryError> {
        if self.agents.is_empty() {
            return Err(AgentRegistryError::Validation(
                "registry must contain at least one [[agents]] entry".to_string(),
            ));
        }

        let mut seen_agent_ids = BTreeMap::<&str, &str>::new();
        let mut seen_crate_paths = BTreeMap::<&str, &str>::new();
        let mut seen_backend_modules = BTreeMap::<&str, &str>::new();
        let mut seen_manifest_roots = BTreeMap::<&str, &str>::new();
        let mut seen_package_names = BTreeMap::<&str, &str>::new();

        for agent in &self.agents {
            agent.validate()?;
            record_unique(
                "agent_id",
                &agent.agent_id,
                &agent.agent_id,
                &mut seen_agent_ids,
            )?;
            record_unique(
                "crate_path",
                &agent.crate_path,
                &agent.agent_id,
                &mut seen_crate_paths,
            )?;
            if let Some(backend_module) = &agent.backend_module {
                record_unique(
                    "backend_module",
                    backend_module,
                    &agent.agent_id,
                    &mut seen_backend_modules,
                )?;
            }
            record_unique(
                "manifest_root",
                &agent.manifest_root,
                &agent.agent_id,
                &mut seen_manifest_roots,
            )?;
            record_unique(
                "package_name",
                &agent.package_name,
                &agent.agent_id,
                &mut seen_package_names,
            )?;
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentRegistryEntry {
    pub agent_id: String,
    pub display_name: String,
    pub crate_path: String,
    /// Present exactly for an `agent_api` runtime backend. An entry without it is a non-runtime
    /// agent and MUST NOT carry any capability claim (see `validate_non_runtime`).
    #[serde(default)]
    pub backend_module: Option<String>,
    pub manifest_root: String,
    pub package_name: String,
    pub canonical_targets: Vec<String>,
    pub wrapper_coverage: WrapperCoverageBinding,
    pub capability_declaration: CapabilityDeclaration,
    pub publication: PublicationFlags,
    pub release: ReleaseMetadata,
    #[serde(default)]
    pub maintenance: MaintenanceMetadata,
}

impl AgentRegistryEntry {
    fn validate_non_runtime(&self) -> Result<(), AgentRegistryError> {
        let invalid = |what: &str| {
            Err(AgentRegistryError::Validation(format!(
                "agent `{}` declares no `backend_module`, so it is not an agent_api runtime \
                 backend and must not {what}",
                self.agent_id
            )))
        };
        if BUILT_IN_AGENTS.contains(&self.agent_id.as_str()) {
            return invalid("be a compiled built-in backend");
        }
        let declaration = &self.capability_declaration;
        if !declaration.always_on.is_empty()
            || !declaration.target_gated.is_empty()
            || !declaration.config_gated.is_empty()
            || !declaration.backend_extensions.is_empty()
        {
            return invalid("declare capabilities");
        }
        if self.publication.capability_matrix_enabled
            || self.publication.capability_matrix_target.is_some()
        {
            return invalid("enable capability publication");
        }
        Ok(())
    }

    fn validate(&self) -> Result<(), AgentRegistryError> {
        validate_non_empty_scalar("agent_id", &self.agent_id)?;
        validate_non_empty_scalar("display_name", &self.display_name)?;
        validate_non_empty_scalar("package_name", &self.package_name)?;

        validate_repo_relative_path("crate_path", &self.crate_path)?;
        match &self.backend_module {
            Some(backend_module) => {
                validate_repo_relative_path("backend_module", backend_module)?;
                ensure_has_prefix("backend_module", backend_module, BACKEND_MODULE_PREFIX)?;
            }
            None => self.validate_non_runtime()?,
        }
        validate_repo_relative_path("manifest_root", &self.manifest_root)?;

        ensure_has_prefix("crate_path", &self.crate_path, CRATE_PATH_PREFIX)?;
        ensure_has_prefix("manifest_root", &self.manifest_root, MANIFEST_ROOT_PREFIX)?;
        validate_lib_name(&self.crate_path)?;

        validate_non_empty_string_array("canonical_targets", &self.canonical_targets)?;
        self.wrapper_coverage.validate()?;
        self.capability_declaration.validate()?;
        self.publication.validate(self)?;
        self.release.validate()?;
        if let Some(release_watch) = &self.maintenance.release_watch {
            release_watch.validate()?;
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrapperCoverageBinding {
    pub binding_kind: String,
    pub source_path: String,
}

impl WrapperCoverageBinding {
    fn validate(&self) -> Result<(), AgentRegistryError> {
        validate_non_empty_scalar("wrapper_coverage.binding_kind", &self.binding_kind)?;
        if self.binding_kind != WRAPPER_COVERAGE_BINDING_KIND_GENERATED_FROM_WRAPPER_CRATE {
            return Err(AgentRegistryError::Validation(format!(
                "wrapper_coverage.binding_kind must be `{WRAPPER_COVERAGE_BINDING_KIND_GENERATED_FROM_WRAPPER_CRATE}` (got `{}`)",
                self.binding_kind
            )));
        }

        validate_repo_relative_path("wrapper_coverage.source_path", &self.source_path)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityDeclaration {
    pub always_on: Vec<String>,
    #[serde(default)]
    pub target_gated: Vec<TargetGatedCapability>,
    #[serde(default)]
    pub config_gated: Vec<ConfigGatedCapability>,
    pub backend_extensions: Vec<String>,
}

impl CapabilityDeclaration {
    fn validate(&self) -> Result<(), AgentRegistryError> {
        validate_string_array("capability_declaration.always_on", &self.always_on)?;
        validate_string_array(
            "capability_declaration.backend_extensions",
            &self.backend_extensions,
        )?;

        for entry in &self.target_gated {
            entry.validate()?;
        }
        for entry in &self.config_gated {
            entry.validate()?;
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetGatedCapability {
    pub capability_id: String,
    pub targets: Vec<String>,
}

impl TargetGatedCapability {
    fn validate(&self) -> Result<(), AgentRegistryError> {
        validate_non_empty_scalar(
            "capability_declaration.target_gated.capability_id",
            &self.capability_id,
        )?;
        validate_gate_targets("capability_declaration.target_gated.targets", &self.targets)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigGatedCapability {
    pub capability_id: String,
    pub config_key: String,
    pub targets: Option<Vec<String>>,
}

impl ConfigGatedCapability {
    fn validate(&self) -> Result<(), AgentRegistryError> {
        validate_non_empty_scalar(
            "capability_declaration.config_gated.capability_id",
            &self.capability_id,
        )?;
        validate_non_empty_scalar(
            "capability_declaration.config_gated.config_key",
            &self.config_key,
        )?;
        validate_config_key_allowlist(
            &self.config_key,
            "capability_declaration.config_gated.config_key",
        )
        .map_err(AgentRegistryError::Validation)?;
        if let Some(targets) = &self.targets {
            validate_gate_targets("capability_declaration.config_gated.targets", targets)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicationFlags {
    pub support_matrix_enabled: bool,
    pub capability_matrix_enabled: bool,
    #[serde(default)]
    pub capability_matrix_target: Option<String>,
}

impl PublicationFlags {
    fn validate(&self, entry: &AgentRegistryEntry) -> Result<(), AgentRegistryError> {
        if let Some(target) = &self.capability_matrix_target {
            validate_non_empty_scalar("publication.capability_matrix_target", target)?;
        }
        resolve_capability_publication_target(entry)
            .map(|_| ())
            .map_err(AgentRegistryError::Validation)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseMetadata {
    pub docs_release_track: String,
}

impl ReleaseMetadata {
    fn validate(&self) -> Result<(), AgentRegistryError> {
        validate_non_empty_scalar("release.docs_release_track", &self.docs_release_track)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaintenanceMetadata {
    #[serde(default)]
    pub release_watch: Option<ReleaseWatchMetadata>,
}

#[derive(Debug, Error)]
pub enum AgentRegistryError {
    #[error("read {path}: {source}")]
    Read {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("parse agent registry TOML: {0}")]
    Toml(#[from] toml_edit::de::Error),
    #[error("{0}")]
    Validation(String),
}

fn record_unique<'a>(
    field_name: &str,
    value: &'a str,
    agent_id: &'a str,
    seen: &mut BTreeMap<&'a str, &'a str>,
) -> Result<(), AgentRegistryError> {
    if let Some(previous_agent) = seen.insert(value, agent_id) {
        return Err(AgentRegistryError::Validation(format!(
            "duplicate {field_name} `{value}` for agents `{previous_agent}` and `{agent_id}`"
        )));
    }
    Ok(())
}

fn validate_non_empty_scalar(field_name: &str, value: &str) -> Result<(), AgentRegistryError> {
    if value.trim().is_empty() {
        return Err(AgentRegistryError::Validation(format!(
            "{field_name} must not be empty"
        )));
    }
    Ok(())
}

/// The crate folder's name must work as a Rust library name.
fn validate_lib_name(crate_path: &str) -> Result<(), AgentRegistryError> {
    let Some(crate_basename) = Path::new(crate_path)
        .file_name()
        .and_then(|part| part.to_str())
    else {
        return Err(AgentRegistryError::Validation(format!(
            "crate_path `{crate_path}` must end with a UTF-8 basename that can be normalized into an ASCII lib target name"
        )));
    };

    let lib_name = crate_basename.replace('-', "_");
    if lib_name.is_empty()
        || !lib_name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return Err(AgentRegistryError::Validation(format!(
            "crate_path `{crate_path}` has unsupported lib target basename `{crate_basename}`; normalized lib name candidate `{lib_name}` must contain only ASCII letters, digits, or `_` after `-` to `_` normalization"
        )));
    }

    Ok(())
}

fn validate_repo_relative_path(field_name: &str, value: &str) -> Result<(), AgentRegistryError> {
    validate_non_empty_scalar(field_name, value)?;

    let path = Path::new(value);
    if path.is_absolute() {
        return Err(AgentRegistryError::Validation(format!(
            "{field_name} must be repo-relative (got absolute path `{value}`)"
        )));
    }

    for component in path.components() {
        match component {
            Component::Normal(_) => {}
            Component::CurDir | Component::ParentDir => {
                return Err(AgentRegistryError::Validation(format!(
                    "{field_name} must be normalized and repo-relative (got `{value}`)"
                )));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(AgentRegistryError::Validation(format!(
                    "{field_name} must be repo-relative (got `{value}`)"
                )));
            }
        }
    }

    Ok(())
}

fn ensure_has_prefix(
    field_name: &str,
    value: &str,
    expected_prefix: &str,
) -> Result<(), AgentRegistryError> {
    if !value.starts_with(expected_prefix) {
        return Err(AgentRegistryError::Validation(format!(
            "{field_name} must start with `{expected_prefix}` (got `{value}`)"
        )));
    }
    Ok(())
}

fn validate_non_empty_string_array<'a>(
    field_name: &str,
    values: &'a [String],
) -> Result<BTreeSet<&'a str>, AgentRegistryError> {
    if values.is_empty() {
        return Err(AgentRegistryError::Validation(format!(
            "{field_name} must contain at least one entry"
        )));
    }

    let mut out = BTreeSet::new();
    for value in values {
        validate_non_empty_scalar(field_name, value)?;
        if !out.insert(value.as_str()) {
            return Err(AgentRegistryError::Validation(format!(
                "{field_name} contains duplicate entry `{value}`"
            )));
        }
    }

    Ok(out)
}

fn validate_string_array(field_name: &str, values: &[String]) -> Result<(), AgentRegistryError> {
    let mut seen = BTreeSet::new();
    for value in values {
        validate_non_empty_scalar(field_name, value)?;
        if !seen.insert(value.as_str()) {
            return Err(AgentRegistryError::Validation(format!(
                "{field_name} contains duplicate entry `{value}`"
            )));
        }
    }
    Ok(())
}

/// Which targets exist is for `runtime_advertising::projection::host_for_target` to say.
fn validate_gate_targets(field_name: &str, targets: &[String]) -> Result<(), AgentRegistryError> {
    if targets.is_empty() {
        return Err(AgentRegistryError::Validation(format!(
            "{field_name} must contain at least one target"
        )));
    }

    let mut seen = BTreeSet::new();
    for target in targets {
        validate_non_empty_scalar(field_name, target)?;
        if !seen.insert(target.as_str()) {
            return Err(AgentRegistryError::Validation(format!(
                "{field_name} contains duplicate target `{target}`"
            )));
        }
    }

    Ok(())
}
