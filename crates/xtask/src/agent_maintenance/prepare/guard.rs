//! Preparation-local binding, not write authority or a cross-route lock.
use super::*;
use crate::workspace_mutation::apply_admitted_mutations as apply_mutations;
use crate::{agent_registry::REGISTRY_RELATIVE_PATH, runtime_advertising::source::Source};
use std::{collections::BTreeMap, fs, process::Command};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Context {
    pub args: Args,
    pub workspace: PathBuf,
    pub inputs: BTreeMap<String, Option<String>>,
    pub index: Option<Vec<u8>>,
    pub before: Vec<Option<Vec<u8>>>,
}

pub(super) fn refuse_retained_depth(root: &Path, registry: &AgentRegistry) -> Result<(), Error> {
    let source = Source::workspace(root).map_err(Error::Validation)?;
    for entry in registry
        .agents
        .iter()
        .filter(|entry| !entry.depth_maintenance_enabled())
    {
        for path in source
            .paths(&format!("{}/reports", entry.manifest_root))
            .map_err(Error::Validation)?
        {
            if path.ends_with("/depth-record.json") {
                return Err(Error::Validation(format!(
                    "production depth preparation is not enabled: retained record {path}"
                )));
            }
        }
    }
    Ok(())
}

impl Context {
    pub fn capture(root: &Path, registry: &AgentRegistry, args: &Args) -> Result<Self, Error> {
        let workspace = fs::canonicalize(root).map_err(|e| Error::Internal(e.to_string()))?;
        let source = Source::workspace(root).map_err(Error::Validation)?;
        let jail = WorkspacePathJail::new(root)?;
        let mut inputs = BTreeMap::new();
        let depth = registry.agents.iter().any(|e| e.support_depth.is_some());
        let mut prefixes = vec![
            args.opened_from.display().to_string(),
            REGISTRY_RELATIVE_PATH.to_owned(),
            super::super::support_audit::NON_TUI_SUPPORT_DEBT_PATH.to_owned(),
        ];
        // Reports include old debt evidence and retained records; directory membership affects
        // coverage selection. Depth publication also reads every published root, not just --agent.
        for entry in &registry.agents {
            if entry.agent_id != args.agent && !depth {
                continue;
            }
            let base = &entry.manifest_root;
            prefixes.extend([
                format!("{base}/RULES.json"),
                format!("{base}/SCHEMA.json"),
                format!("{base}/wrapper_coverage.json"),
                format!("{base}/latest_validated.txt"),
                format!("{base}/current.json"),
            ]);
            for dir in [
                format!("{base}/reports"),
                format!("{base}/versions"),
                format!("{base}/pointers"),
                format!("{base}/snapshots/{}", args.target_version),
                format!(
                    "docs/agents/lifecycle/{}-maintenance/governance",
                    entry.agent_id
                ),
                format!(
                    "docs/agents/lifecycle/{}/governance",
                    entry.scaffold.onboarding_pack_prefix
                ),
            ] {
                let paths = source.paths(&dir).map_err(Error::Validation)?;
                inputs.insert(
                    format!("directory:{dir}"),
                    Some(
                        serde_json::to_string(&paths)
                            .map_err(|e| Error::Internal(e.to_string()))?,
                    ),
                );
                for path in paths {
                    if root.join(&path).is_file() {
                        prefixes.push(path);
                    }
                }
            }
        }
        if depth {
            for entry in &registry.agents {
                for (version, path) in
                    crate::depth_record::record_files(&root.join(&entry.manifest_root))
                {
                    let raw = fs::read(path).map_err(|e| Error::Validation(e.to_string()))?;
                    let record = String::from_utf8(raw).map_err(|e| e.to_string());
                    let record = record.and_then(|raw| {
                        crate::depth_record::DepthRecord::parse(&raw, &entry.agent_id, &version)
                    });
                    // Its bytes are an input already. If it does not read, it names no others.
                    if record.is_err() && entry.agent_id != args.agent {
                        continue;
                    }
                    let record = record.map_err(Error::Validation)?;
                    prefixes.extend(
                        record
                            .execution
                            .iter()
                            .flat_map(|e| &e.results)
                            .flat_map(|r| &r.evidence)
                            .map(|file| file.path.clone()),
                    );
                }
            }
        }
        for path in &prefixes {
            inputs.insert(path.clone(), digest(&jail, path)?);
        }
        if depth {
            for path in [
                crate::support_matrix::JSON_OUTPUT_PATH,
                crate::support_matrix::MARKDOWN_OUTPUT_PATH,
                crate::support_matrix::AGENT_API_RUNTIME_SUPPORT_DATA_OUTPUT_PATH,
                "docs/specs/unified-agent-api/capability-matrix.md",
                "Cargo.toml",
                "crates/agent_api/Cargo.toml",
                "crates/agent_api/build.rs",
                ".cargo/config",
                ".cargo/config.toml",
                "crates/agent_api/.cargo/config",
                "crates/agent_api/.cargo/config.toml",
            ] {
                inputs.insert(path.into(), digest(&jail, path)?);
            }
            let paths = source
                .paths("crates/agent_api/src")
                .map_err(Error::Validation)?;
            inputs.insert(
                "directory:crates/agent_api/src".into(),
                Some(serde_json::to_string(&paths).map_err(|e| Error::Internal(e.to_string()))?),
            );
            for path in paths {
                if root.join(&path).is_file() {
                    inputs.insert(path.clone(), digest(&jail, &path)?);
                }
            }
        }
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "--show-toplevel"])
            .output()
            .map_err(|e| Error::Internal(e.to_string()))?;
        let index = if output.status.success() {
            let output = Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["--literal-pathspecs", "ls-files", "--stage", "-z", "--"])
                .args(
                    inputs
                        .keys()
                        .map(|p| p.strip_prefix("directory:").unwrap_or(p)),
                )
                .output()
                .map_err(|e| Error::Internal(e.to_string()))?;
            if !output.status.success() {
                return Err(Error::Validation(
                    String::from_utf8_lossy(&output.stderr).into_owned(),
                ));
            }
            Some(output.stdout)
        } else {
            None
        };
        Ok(Self {
            args: args.clone(),
            workspace,
            inputs,
            index,
            before: Vec::new(),
        })
    }

    pub fn bind_outputs(&mut self, root: &Path, files: &[PreparedFile]) -> Result<(), Error> {
        let jail = WorkspacePathJail::new(root)?;
        self.before = files
            .iter()
            .map(|file| {
                let path = jail.resolve(Path::new(&file.relative_path))?;
                match fs::read(&path) {
                    Ok(bytes) => Ok(Some(bytes)),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(Error::Validation(format!("{}: {e}", path.display()))),
                }
            })
            .collect::<Result<_, _>>()?;
        Ok(())
    }
}

pub(super) fn apply(
    root: &Path,
    plan: &PreparePlan,
    registry: &AgentRegistry,
    route: Option<&crate::isolated_maintenance::Route>,
) -> Result<ApplySummary, Error> {
    if fs::canonicalize(root).map_err(|e| Error::Internal(e.to_string()))? != plan.context.workspace
    {
        return Err(Error::Validation(
            "prepare plan belongs to another workspace".into(),
        ));
    }
    // Rebuild through the same pure path. Public fields never authorize output paths or bytes.
    let mut current = super::build_with_registry(root, &plan.context.args, registry)?;
    // The caller has already matched the route's binding against this plan's.
    current.isolated = plan.isolated.clone();
    if current != *plan {
        return Err(Error::Validation(
            "stale or modified prepare plan; rebuild before applying".into(),
        ));
    }
    let mutations = crate::freeze_transition::delivery::from_plan(&plan.transition)
        .map_err(Error::Validation)?;
    // Host, source and workspace may move while the plan is rebuilt: recheck right before writing.
    if let Some(route) = route {
        route.recheck(root).map_err(Error::Validation)?;
        if plan.isolated.as_ref() != Some(&route.binding()) {
            return Err(Error::Validation(
                "preparation plan was built under a different route binding".into(),
            ));
        }
    }
    #[cfg(test)]
    super::BEFORE_APPLY.with(|hook| {
        if let Some(hook) = hook.get() {
            hook(root);
        }
    });
    apply_mutations(root, &mutations).map_err(Into::into)
}

// Identities bind bytes. Only the semantic readers impose a text encoding on their own inputs.
fn digest(jail: &WorkspacePathJail, path: &str) -> Result<Option<String>, Error> {
    let full = jail.resolve(Path::new(path))?;
    match fs::symlink_metadata(&full) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => fs::read(&full)
            .map(|bytes| Some(hex::encode(Sha256::digest(&bytes))))
            .map_err(|e| Error::Validation(format!("{path}: {e}"))),
        Ok(_) => Err(Error::Validation(format!(
            "{path}: expected regular preparation input"
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::Validation(format!("{path}: {e}"))),
    }
}
