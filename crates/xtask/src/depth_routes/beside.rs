//! Commands that run while another agent, or another version, has support depth.
//!
//! Enabled depth belongs to one agent and the versions it holds records for. It is never a reason
//! to stop a command that works on something else, so a command that has depth beside it checks what
//! it is about to write or remove instead. Depth that no enabled production agent owns keeps the
//! plain refusal: nothing says whose it is.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

const RECORD: &str = "depth-record.json";

/// The workspace's enabled depth, as it was when the command decided to run.
pub struct Beside {
    pub(super) root: PathBuf,
    pub(super) registry: AgentRegistry,
    /// The registry and every depth record, by path.
    authority: BTreeMap<String, Vec<u8>>,
}

/// `None` is a workspace without depth, where the caller keeps its ordinary delivery.
pub fn beside(start: &Path, route: &str) -> Result<Option<Beside>, String> {
    let Err(refusal) = refuse_workspace(start, route) else {
        return Ok(None);
    };
    match enabled(start, route) {
        Ok(Some(beside)) => Ok(Some(beside)),
        // The specific refusal stays the reported one; this path only ever narrows it.
        Ok(None) | Err(_) => Err(refusal),
    }
}

/// For a command that takes one agent through a lane which has no depth steps in production yet.
/// Another agent's depth does not concern it.
pub fn refuse_agent(start: &Path, route: &str, agent: Option<&str>) -> Result<(), String> {
    match (beside(start, route)?, agent) {
        (Some(beside), Some(agent)) if beside.enrolls(agent) => Err(format!(
            "{route}: unsupported depth write (`{agent}` has support depth, and this command has no \
             depth steps for an agent that has it)"
        )),
        _ => Ok(()),
    }
}

/// The registry and every depth record, as they are now. A record is only bytes here: one that is not
/// even text must not stop another agent's work.
fn authority(root: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let source = Source::workspace(root)?;
    let mut files = BTreeMap::from([(
        REGISTRY_RELATIVE_PATH.to_owned(),
        source.read(REGISTRY_RELATIVE_PATH)?.into_bytes(),
    )]);
    for prefix in ["cli_manifests", "reports"] {
        for path in source.paths(prefix)? {
            if path.ends_with("/depth-record.json") {
                let raw = source
                    .optional_bytes(&path)?
                    .ok_or("missing depth record")?;
                files.insert(path, raw);
            }
        }
    }
    Ok(files)
}

fn enabled(start: &Path, route: &str) -> Result<Option<Beside>, String> {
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
        std::str::from_utf8(&authority[REGISTRY_RELATIVE_PATH]).map_err(|e| e.to_string())?;
    let registry = AgentRegistry::parse(registry).map_err(|e| e.to_string())?;
    let beside = Beside {
        root: root.to_owned(),
        registry,
        authority,
    };
    let owned: Vec<_> = beside
        .manifest_roots()
        .map(|root| format!("{root}/reports/"))
        .collect();
    if owned.is_empty()
        || beside
            .records()
            .any(|(path, _)| !owned.iter().any(|o| path.starts_with(o)))
    {
        return Ok(None);
    }
    // Scopes between the workspace root and where the command starts that belong to nobody here.
    for inner in start.ancestors().take_while(|p| *p != root) {
        beside.refuse_scope(inner, route)?;
    }
    Ok(Some(beside))
}

/// `path` is `base` or lies inside it.
fn within(path: &str, base: &str) -> bool {
    path.strip_prefix(base)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

impl Beside {
    fn records(&self) -> impl Iterator<Item = (&String, &Vec<u8>)> {
        self.authority
            .iter()
            .filter(|(path, _)| *path != REGISTRY_RELATIVE_PATH)
    }
    fn manifest_roots(&self) -> impl Iterator<Item = &str> {
        self.registry
            .agents
            .iter()
            .filter(|entry| entry.depth_maintenance_enabled())
            .map(|entry| entry.manifest_root.as_str())
    }
    pub fn enrolls(&self, agent: &str) -> bool {
        self.registry
            .find(agent)
            .is_some_and(|entry| entry.depth_maintenance_enabled())
    }
    /// A nested workspace or standalone manifest with depth of its own. An enabled agent's own
    /// manifest root is not one.
    fn refuse_scope(&self, directory: &Path, route: &str) -> Result<(), String> {
        if self
            .manifest_roots()
            .any(|root| self.root.join(root) == directory)
        {
            return Ok(());
        }
        match std::fs::symlink_metadata(directory) {
            Ok(metadata) if metadata.is_dir() => refuse_here(directory, route),
            Ok(_) => Err("unsupported output ancestor type".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
    /// The output's path from the workspace root. Its enclosing scopes are checked on the way.
    fn relative(&self, path: &Path, route: &str) -> Result<String, String> {
        let full = self.root.join(path);
        let relative: PathBuf = full
            .strip_prefix(&self.root)
            .map_err(|_| format!("{route}: output is outside the workspace"))?
            .components()
            .collect();
        let resolved = crate::workspace_mutation::WorkspacePathJail::new(&self.root)
            .map_err(|e| e.to_string())?
            .resolve(&relative)
            .map_err(|e| e.to_string())?;
        for ancestor in resolved.ancestors().skip(1) {
            if ancestor == self.root {
                break;
            }
            self.refuse_scope(ancestor, route)?;
        }
        Ok(relative
            .to_str()
            .ok_or_else(|| format!("{route}: non-UTF8 output path"))?
            .replace('\\', "/"))
    }
    /// Check everything a command is about to do, before its first write. `written` holds complete
    /// files and `removed` files or whole directories.
    pub fn check(
        &self,
        route: &str,
        written: &[(PathBuf, &[u8])],
        removed: &[PathBuf],
    ) -> Result<(), String> {
        let refuse = |reason: String| Err(format!("{route}: unsupported depth write ({reason})"));
        let mut names = Vec::new();
        for path in written.iter().map(|(path, _)| path).chain(removed) {
            names.push(self.relative(path, route)?);
        }
        let bound = self.bound(&names)?;
        let mut proposed = BTreeMap::new();
        for ((_, bytes), name) in written.iter().zip(&names) {
            let name = name.clone();
            if name == RECORD || name.ends_with("/depth-record.json") {
                return refuse(format!("proposed depth record {name}"));
            }
            let Ok(text) = std::str::from_utf8(bytes) else {
                if self.manifest_roots().any(|root| within(&name, root)) {
                    return refuse(format!("non-UTF8 output {name}"));
                }
                continue;
            };
            if name == REGISTRY_RELATIVE_PATH {
                self.same_enrollment(text).or_else(refuse)?;
            } else if name.ends_with(REGISTRY_RELATIVE_PATH) {
                refuse_registry(text, route)?;
            }
            if bound.contains(&name)
                && std::fs::read(self.root.join(&name)).ok().as_deref() != Some(*bytes)
            {
                return refuse(format!("a depth record relies on {name}"));
            }
            if proposed.insert(name.clone(), text.to_owned()).is_some() {
                return Err(format!("{route}: duplicate output {name}"));
            }
        }
        for name in &names[written.len()..] {
            let declared = self.declared_directories();
            let mut kept = self.authority.keys().chain(&bound).chain(&declared);
            if let Some(kept) = kept.find(|kept| within(kept, name)) {
                return refuse(format!("removal of {kept}, which support depth relies on"));
            }
        }
        crate::depth_acceptance::check_neutral_reporting(
            &self.root,
            &self.registry,
            proposed,
            || Ok(crate::support_matrix::generate_publication_artifacts(&self.root)?.json),
        )
        .or_else(refuse)
    }
    /// Enrollment is neither given nor taken away by a command that does not own it.
    fn same_enrollment(&self, proposed: &str) -> Result<(), String> {
        let proposed = AgentRegistry::parse(proposed).map_err(|e| e.to_string())?;
        let enrolled = |registry: &AgentRegistry| -> Vec<_> {
            let declared = registry.agents.iter().filter(|a| a.support_depth.is_some());
            declared.cloned().collect()
        };
        if enrolled(&proposed) != enrolled(&self.registry) {
            return Err("declared enrollment".into());
        }
        Ok(())
    }
    /// The agent's own files whose exact bytes a retained depth record names: what it acquired and
    /// its evidence. A record also names shared sources, such as the workspace manifest and the
    /// adapter crate. They belong to everyone, and changing them is an ordinary source change that
    /// puts results out of date. Nobody else has to wait for that. So only the records of an agent
    /// whose files are among `outputs` matter, and one that does not read stops nobody else.
    fn bound(&self, outputs: &[String]) -> Result<BTreeSet<String>, String> {
        fn collect(value: &serde_json::Value, bound: &mut BTreeSet<String>) {
            match value {
                serde_json::Value::Object(members) => {
                    if let (Some(path), Some(_)) = (
                        members.get("path").and_then(|v| v.as_str()),
                        members.get("sha256"),
                    ) {
                        bound.insert(path.into());
                    }
                    members.values().for_each(|v| collect(v, bound));
                }
                serde_json::Value::Array(items) => items.iter().for_each(|v| collect(v, bound)),
                _ => {}
            }
        }
        let mut bound = BTreeSet::new();
        for (path, raw) in self.records() {
            let (root, _) = path.split_once("/reports/").unwrap_or((path, ""));
            if !outputs.iter().any(|output| within(output, root)) {
                continue;
            }
            let mut named = BTreeSet::new();
            collect(
                &serde_json::from_slice(raw).map_err(|e| format!("{path}: {e}"))?,
                &mut named,
            );
            bound.extend(named.into_iter().filter(|name| within(name, root)));
        }
        Ok(bound)
    }
    /// Between writes: the enrollment and records the decision was made on must not have moved.
    /// `registry` is the checked registry the command writes itself, in the same batch.
    pub fn unchanged(&self, route: &str, registry: Option<&[u8]>) -> Result<(), String> {
        let now = authority(&self.root)?;
        let same = |(path, bytes): (&String, &Vec<u8>)| {
            self.authority.get(path) == Some(bytes)
                || path == REGISTRY_RELATIVE_PATH && registry == Some(bytes.as_slice())
        };
        if now.len() == self.authority.len() && now.iter().all(same) {
            return Ok(());
        }
        Err(format!(
            "{route}: unsupported depth write (depth authority changed during delivery)"
        ))
    }
    /// The file or folder an output lands in, for a command that writes before it knows every byte.
    pub fn check_location(&self, path: &Path, route: &str) -> Result<(), String> {
        let name = self.relative(path, route)?;
        let bound = self.bound(std::slice::from_ref(&name))?;
        let mut kept = self.authority.keys().chain(&bound);
        match kept.find(|kept| within(kept, &name)) {
            Some(kept) => Err(format!(
                "{route}: unsupported depth write (a depth record relies on {kept})"
            )),
            None => Ok(()),
        }
    }
    /// Versions with support depth under a manifest root: the recorded and the declared ones.
    pub fn versions(&self, manifest_root: &Path) -> BTreeSet<String> {
        let Ok(root) = manifest_root.strip_prefix(&self.root) else {
            return BTreeSet::new();
        };
        let reports = root.join("reports");
        let recorded = self.records().filter_map(|(path, _)| {
            let version = Path::new(path).strip_prefix(&reports).ok()?.parent()?;
            Some(version.to_str()?.to_owned())
        });
        let declared = (self.declared())
            .filter(|(declared_root, _)| Path::new(declared_root) == root)
            .map(|(_, version)| version.to_owned());
        recorded.chain(declared).collect()
    }
    fn declared(&self) -> impl Iterator<Item = (&str, &str)> {
        self.registry.agents.iter().flat_map(|entry| {
            let depth = entry.support_depth.as_ref();
            let enrollments = depth.and_then(|depth| depth.enrollments.as_deref());
            enrollments
                .unwrap_or_default()
                .iter()
                .map(|e| (entry.manifest_root.as_str(), e.version.as_str()))
        })
    }
    /// A declared version's acquired inputs, which its first record will name.
    fn declared_directories(&self) -> BTreeSet<String> {
        self.declared()
            .flat_map(|(root, version)| {
                ["snapshots", "reports"].map(|dir| format!("{root}/{dir}/{version}"))
            })
            .collect()
    }
}
