//! Production's Codex profile, read from reviewed source and fixed constants.
//!
//! A hash of `xtask` cannot be compiled into `xtask`, so the profile is derived from this checkout
//! instead. That approves nothing by itself: `bundle::approve_inputs` requires every input and
//! inventory below to equal protected staging, which is where a maintainer's review lands.
use super::*;
use crate::agent_registry::{AgentRegistry, REGISTRY_RELATIVE_PATH};
use serde::{Deserialize, Serialize};

const REPOSITORY: (&str, u64, u64) = ("atomize-hq/unified-agent-api", 1_109_485_968, 215_087_006);
/// Staging immediately before production maintenance was enabled for Codex.
const BASELINE: &str = "e76e1acc81fa3676009e94b1476f34ac7085cba7";
const COLLECTOR: &str = "crates/xtask/examples/codex_native_results.rs";
const DEFINITION: &str = "docs/specs/support-depth-contract.md";
/// The pinned upstream acquisition that names the exact native executable.
pub(super) const ACQUISITION: &str =
    "cli_manifests/codex/reports/0.156.1/pilot-protocol-facts.json";

/// The reviewed context intent: what the live run must observe, and the toolchain that builds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Intent {
    pub schema_version: u64,
    pub native: form::Runtime,
    pub toolchain: FileRef,
    pub expectations: form::context::Expectations,
}

/// Whether every reviewed data file exists. A partial installation is an error, not absence.
pub(super) fn present(view: &mut GitInputs) -> Result<bool, String> {
    let mut present = Vec::new();
    for path in [
        producer::INTENT,
        producer::MAPPINGS,
        crate::depth_ci::native::UNITS,
    ] {
        present.push(view.optional(path)?.is_some());
    }
    match present.iter().filter(|p| **p).count() {
        0 => Ok(false),
        n if n == present.len() => Ok(true),
        _ => Err("native evidence profile is only partly installed".into()),
    }
}

/// `None` until every reviewed data file exists.
pub(super) fn profile(root: &Path, view: &mut GitInputs) -> Result<Option<Profile>, String> {
    if !present(view)? {
        return Ok(None);
    }
    let mut graph = crate::depth_ci::native::measure(root, view)?;
    for path in crate::depth_ci::native::extra_inputs().chain([
        ACQUISITION,
        REGISTRY_RELATIVE_PATH,
        DEFINITION,
    ]) {
        view.required(path)?;
        graph.inputs.push(view.reference(path)?);
    }
    graph.inputs.sort();
    graph.inputs.dedup();
    assembled(view, graph).map(Some)
}

fn assembled(view: &mut GitInputs, graph: DependencyGraph) -> Result<Profile, String> {
    let intent_raw = view.required(producer::INTENT)?;
    let intent: Intent =
        serde_json::from_slice(&intent_raw).map_err(|_| "invalid native context intent")?;
    let acquired: serde_json::Value = serde_json::from_slice(&view.required(ACQUISITION)?)
        .map_err(|_| "invalid native acquisition")?;
    let acquisition = view.reference(ACQUISITION)?;
    if intent.schema_version != 1
        || intent.native.acquisition != acquisition
        || acquired["version"] != intent.native.version
        || acquired["target"] != intent.native.target
        || acquired["binary_sha256"] != intent.native.executable_sha256
    {
        return Err("native intent differs from the pinned acquisition".into());
    }
    let registry = AgentRegistry::parse(text(&view.required(REGISTRY_RELATIVE_PATH)?)?)
        .map_err(|e| e.to_string())?;
    let codex = registry
        .find("codex")
        .filter(|entry| entry.depth_maintenance_enabled())
        .ok_or("Codex depth maintenance is not enabled")?;
    let selection = codex
        .support_depth
        .iter()
        .filter_map(|table| table.enrollments.as_ref())
        .flatten()
        .find(|d| d.version == intent.native.version)
        .ok_or("the registry does not enroll the native version")?
        .clone();
    let mappings: Vec<AdequacyMapping> =
        serde_json::from_slice(&view.required(producer::MAPPINGS)?)
            .map_err(|_| "invalid fixed native mappings")?;
    let mut specs = BTreeMap::new();
    let mut people = BTreeMap::new();
    for mapping in mappings {
        people.insert(
            mapping.obligation.clone(),
            (mapping.reviewer_identity, mapping.executor_identity),
        );
        if specs
            .insert(mapping.obligation, mapping.assertions)
            .is_some()
        {
            return Err("native mapping repeats an obligation".into());
        }
    }
    view.required(COLLECTOR)?;
    view.required(DEFINITION)?;
    let (name, id, owner_id) = REPOSITORY;
    let repository = form::Repository {
        name: name.into(),
        id,
        owner_id,
    };
    Ok(Profile {
        origin: EnrollmentOrigin::Production,
        canonical: repository.clone(),
        repository,
        baseline: BASELINE.into(),
        registry: view.reference(REGISTRY_RELATIVE_PATH)?,
        record_path: format!(
            "{}/reports/{}/depth-record.json",
            codex.manifest_root, intent.native.version
        ),
        selection,
        collector: view.reference(COLLECTOR)?,
        native: intent.native,
        graph,
        environment: crate::depth_ci::native::environment(),
        toolchain: intent.toolchain,
        context: intent.expectations,
        context_intent_sha256: crate::depth_ci::reference("", &intent_raw).sha256,
        definition_sha256: view.reference(DEFINITION)?.sha256,
        specs,
        people,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half an installation read as "not installed" would hide why nothing verifies.
    #[test]
    fn a_partly_installed_profile_is_an_error_and_an_absent_one_is_not() {
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(root.path())
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "{args:?}");
        };
        git(&["init", "-q"]);
        let installed = || present(&mut GitInputs::new(root.path()).unwrap());
        assert_eq!(installed(), Ok(false));
        let files = [
            producer::INTENT,
            producer::MAPPINGS,
            crate::depth_ci::native::UNITS,
        ];
        for (n, path) in files.iter().enumerate() {
            let full = root.path().join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, "{}").unwrap();
            git(&["add", "."]);
            if n + 1 < files.len() {
                assert!(installed().unwrap_err().contains("partly"), "{path}");
            }
        }
        assert_eq!(installed(), Ok(true));
    }
}
