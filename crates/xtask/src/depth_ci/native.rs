//! Build-only reuse for the local native producer: no Actions header, no native execution.
use super::{
    collector::{identity, required, toolchain, BuildEnv},
    *,
};
use crate::git_inputs::GitInputs;
use crate::runtime_advertising::source::Source;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};
/// Workspace packages whose own targets the native build compiles: the live collector, and the
/// existing backend and wrapper tests a native attempt runs beside it.
const ROOTS: [&str; 3] = ["xtask", "unified-agent-api", "unified-agent-api-codex"];
const COLLECTOR: &str = "codex_native_results";
/// A cold build of every target above at the closed build's two jobs.
const BUILD_SECONDS: u32 = 1800;
pub(crate) struct Program {
    pub path: PathBuf,
    pub sha256: String,
}
pub(crate) struct Built {
    // Owns the fresh closed build home/target for the lifetime of the native child.
    closed: Option<BuildEnv>,
    pub executable: PathBuf,
    pub executable_sha256: String,
    /// Reviewed test programs by target name.
    pub programs: BTreeMap<String, Program>,
    pub build: Build,
    pub payloads: Vec<(FileRef, Vec<u8>)>,
}
/// Run `names` from one reviewed program in the closed environment, one process per test. An
/// interruption keeps the outcomes already reached, in order.
fn run_tests(
    env: &BuildEnv,
    programs: &BTreeMap<String, Program>,
    program: &str,
    names: &[String],
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Vec<crate::depth_evidence::CaseOutcome>, String> {
    let built = programs
        .get(program)
        .ok_or("unreviewed native test program")?;
    let (cases, _, _) =
        super::collector::execute(env, &built.path, names, false, || active(cancel).is_err())?;
    if cases
        .executed
        .iter()
        .any(|r| r.case.executable_sha256 != built.sha256)
    {
        return Err("native test program changed after its build".into());
    }
    Ok(cases.executed.into_iter().map(|r| r.outcome).collect())
}
impl Built {
    pub fn run_tests(
        &self,
        program: &str,
        names: &[String],
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<crate::depth_evidence::CaseOutcome>, String> {
        let env = self.closed.as_ref().ok_or("closed build unavailable")?;
        run_tests(env, &self.programs, program, names, cancel)
    }
    #[cfg(test)]
    pub(crate) fn fixture(
        executable: PathBuf,
        executable_sha256: String,
        build: Build,
        payloads: Vec<(FileRef, Vec<u8>)>,
    ) -> Self {
        Self {
            closed: None,
            executable,
            executable_sha256,
            programs: crate::depth_evidence::native::cases::programs()
                .into_iter()
                .map(|name| {
                    let program = Program {
                        path: PathBuf::from("/never-run"),
                        sha256: "b".repeat(64),
                    };
                    (name.to_owned(), program)
                })
                .collect(),
            build,
            payloads,
        }
    }
}
#[derive(Debug, PartialEq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Units {
    /// Every feature set each package was compiled with. Cargo compiles a package once for the
    /// build host and once for the target when the two need different features.
    features: BTreeMap<String, BTreeSet<Vec<String>>>,
    build_scripts: Vec<Value>,
}
pub(crate) const UNITS: &str = "crates/xtask/data/depth-native-build-units-v1.json";
/// Inputs the collector build reads beside its own Cargo closure.
pub(crate) fn extra_inputs() -> impl Iterator<Item = &'static str> {
    ["Cargo.toml", "Cargo.lock", UNITS, ARCHIVE]
        .into_iter()
        .chain(crate::depth_evidence::native::context::INPUTS)
}
/// The approved closed build environment for the native collector.
pub(crate) fn environment() -> Environment {
    let mut environment = super::collector::environment(profile::Profile::Core);
    environment.features.clear();
    environment
}
/// Measure the collector's complete source closure in this checkout. It approves nothing: the
/// caller compares every input and inventory with protected source.
pub(crate) fn measure(root: &Path, view: &mut GitInputs) -> Result<DependencyGraph, String> {
    let env = BuildEnv::new(root, profile::Profile::Core)?;
    closure(root, view, &env, &std::sync::atomic::AtomicBool::new(false)).map(|(graph, _)| graph)
}
fn closure(
    root: &Path,
    view: &mut GitInputs,
    env: &BuildEnv,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(DependencyGraph, BTreeSet<String>), String> {
    let metadata: Value = serde_json::from_str(&required(
        env.command(&env.cargo).args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--offline",
            "--no-default-features",
            "--filter-platform",
            TARGET,
        ]),
        16_777_216,
    )?)
    .map_err(|_| "invalid native build metadata")?;
    active(cancel)?;
    let tree = required(
        env.command(&env.cargo)
            .args(["tree", "--locked", "--offline", "--no-default-features"])
            .args(ROOTS.iter().flat_map(|root| ["-p", root]))
            .args([
                "--target",
                TARGET,
                "--prefix",
                "none",
                "--format",
                "{p}",
                "--edges",
                "normal,build,dev",
            ]),
        16_777_216,
    )?;
    let metadata = super::graph::selected(metadata, &tree)?;
    // Validate locked registry bytes and exact reviewed topology before build-time code runs.
    let expected = super::graph::expected_for(&metadata, &ROOTS)?;
    let observed = super::graph::resolve_for(root, view, &metadata, &expected, &ROOTS)?;
    Ok((observed, expected))
}
pub(crate) fn build(
    root: &Path,
    prefix: &str,
    graph: &DependencyGraph,
    environment: &Environment,
    expected_toolchain: &FileRef,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Built, String> {
    active(cancel)?;
    if *environment != self::environment() {
        return Err("unsupported native wrapper build target/features".into());
    }
    let mut view = GitInputs::new(root)?;
    for required in extra_inputs() {
        if !graph.inputs.iter().any(|f| f.path == required) {
            return Err("native build helper/input lacks approved source coverage".into());
        }
    }

    DependencyGraph::parse(&serde_json::to_string(graph).map_err(|_| "invalid graph")?)?;
    let commit = String::from_utf8(output(
        Command::new("git")
            .arg("--no-replace-objects")
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "HEAD"]),
    )?)
    .map_err(|_| "invalid build source")?
    .trim()
    .to_owned();
    let source = Source::tip(root, &commit)?;
    for file in &graph.inputs {
        view.required(&file.path)?;
        if view.reference(&file.path)? != *file
            || source.optional_bytes(&file.path)?.as_deref()
                != Some(view.required(&file.path)?.as_slice())
            || source.executable(&file.path)? != view.executable(&file.path)?
        {
            return Err("native build inputs differ from frozen source".into());
        }
    }
    for scope in &graph.scopes {
        let expected: BTreeSet<_> = graph
            .inputs
            .iter()
            .filter(|f| f.path.starts_with(&format!("{scope}/")))
            .map(|f| f.path.clone())
            .collect();
        if view
            .files_under(scope)?
            .into_iter()
            .collect::<BTreeSet<_>>()
            != expected
        {
            return Err("native build source inventory differs".into());
        }
    }
    if !graph.inputs.iter().any(|f| f.path == UNITS) {
        return Err("native build units lack approved source coverage".into());
    }
    let units: Units = serde_json::from_slice(&view.required(UNITS)?)
        .map_err(|_| "invalid reviewed native build units")?;
    let absent = graph.absent_inputs();
    for path in &absent {
        if view.optional(path)?.is_some() || source.optional_bytes(path)?.is_some() {
            return Err("unsupported native Cargo configuration".into());
        }
    }
    for parent in root.ancestors().skip(1) {
        for path in [".cargo/config", ".cargo/config.toml"] {
            if std::fs::symlink_metadata(parent.join(path)).is_ok() {
                return Err("unsupported ancestor Cargo configuration".into());
            }
        }
    }
    active(cancel)?;
    let env = BuildEnv::fixed(root, profile::Profile::Core)?;
    let (observed, expected) = closure(root, &mut view, &env, cancel)?;
    if observed.packages != graph.packages
        || observed.roots != graph.roots
        || observed.inputs.iter().any(|f| !graph.inputs.contains(f))
        || observed.scopes.iter().any(|s| !graph.scopes.contains(s))
    {
        return Err("native Cargo closure differs from reviewed graph".into());
    }
    active(cancel)?;
    let compiled = compile(env, &expected, cancel)?;
    if compiled.units != units {
        return Err("native compiled units differ from reviewed build".into());
    }
    let report = compiled.toolchain;
    if reference(&expected_toolchain.path, &report) != *expected_toolchain {
        return Err("native build toolchain differs from approved toolchain".into());
    }
    let graph_bytes = serde_json::to_vec(graph).map_err(|_| "invalid build graph")?;
    let env_bytes = serde_json::to_vec(environment).map_err(|_| "invalid build environment")?;
    let graph_ref = reference(format!("{prefix}/graph.json"), &graph_bytes);
    let env_ref = reference(format!("{prefix}/environment.json"), &env_bytes);
    view.verify()?;
    Ok(Built {
        executable_sha256: compiled.collector.sha256,
        executable: compiled.collector.path,
        programs: compiled.programs,
        build: Build {
            source_commit: commit,
            source_tree: source.tree()?,
            host_target: TARGET.into(),
            toolchain: expected_toolchain.clone(),
            features: vec![],
            environment: env_ref.clone(),
            dependency_graph: graph_ref.clone(),
            covered_inputs: graph.inputs.clone(),
            absent_inputs: absent,
        },
        payloads: vec![
            (graph_ref, graph_bytes),
            (env_ref, env_bytes),
            (expected_toolchain.clone(), report),
        ],
        closed: Some(compiled.env),
    })
}
struct Compiled {
    env: BuildEnv,
    collector: Program,
    programs: BTreeMap<String, Program>,
    units: Units,
    toolchain: Vec<u8>,
}
/// Build every reviewed target in one Cargo invocation, so each package has one feature set.
fn compile(
    env: BuildEnv,
    expected: &BTreeSet<String>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Compiled, String> {
    let tests = crate::depth_evidence::native::cases::programs();
    let output = required(
        env.command_within(&env.cargo, BUILD_SECONDS)
            .args(["build", "--locked", "--offline", "--no-default-features"])
            .args(ROOTS.iter().flat_map(|root| ["-p", root]))
            .args(["--target", TARGET, "--example", COLLECTOR])
            .args(tests.iter().flat_map(|test| ["--test", test]))
            .arg("--message-format=json"),
        16_777_216,
    )?;
    active(cancel)?;
    let mut compiled = BTreeSet::new();
    let mut features = BTreeMap::<String, BTreeSet<Vec<String>>>::new();
    let mut scripts = vec![];
    let mut collector = None;
    let mut programs = BTreeMap::new();
    for line in output.lines() {
        let v: Value = serde_json::from_str(line).map_err(|_| "invalid Cargo artifact record")?;
        if v["reason"] == "compiler-artifact" {
            let id = v["package_id"].as_str().ok_or("missing compiled package")?;
            compiled.insert(id.into());
            features
                .entry(super::graph::normalize(id))
                .or_default()
                .insert(
                    serde_json::from_value(v["features"].clone())
                        .map_err(|_| "invalid compiled features")?,
                );
            let name = v["target"]["name"].as_str().unwrap_or_default();
            let program = || -> Result<Program, String> {
                let path = PathBuf::from(
                    v["executable"]
                        .as_str()
                        .ok_or("missing native build executable")?,
                );
                Ok(Program {
                    sha256: identity(&path)?,
                    path,
                })
            };
            if name == COLLECTOR && v["target"]["kind"] == serde_json::json!(["example"]) {
                collector = Some(program()?);
            } else if v["target"]["kind"] == serde_json::json!(["test"])
                && (!tests.contains(&name)
                    || programs.insert(name.to_owned(), program()?).is_some())
            {
                return Err("unreviewed or repeated native test program".into());
            }
        }
        if v["reason"] == "build-script-executed" {
            scripts.push(v);
        }
    }
    if compiled != *expected || programs.len() != tests.len() {
        return Err("native compiled packages differ from their resolved closure".into());
    }
    let collector = collector.ok_or("missing built native collector")?;
    let mut build_scripts: Vec<_> = scripts.iter().map(|s| s["package_id"].clone()).collect();
    build_scripts.sort_by_key(Value::to_string);
    let executables: Vec<&Path> = std::iter::once(&collector)
        .chain(programs.values())
        .map(|p| p.path.as_path())
        .collect();
    let toolchain = toolchain(&env, &executables, &scripts)?.into_bytes();
    Ok(Compiled {
        env,
        collector,
        programs,
        units: Units {
            features,
            build_scripts,
        },
        toolchain,
    })
}
/// What this checkout builds, for a maintainer to review before any attempt. It approves nothing.
pub(crate) struct Proposal {
    env: BuildEnv,
    programs: BTreeMap<String, Program>,
    pub units: Units,
    pub toolchain: Vec<u8>,
    pub collector: String,
}
impl Proposal {
    pub fn programs(&self) -> BTreeMap<String, String> {
        self.programs
            .iter()
            .map(|(name, program)| (name.clone(), program.sha256.clone()))
            .collect()
    }
    pub fn run_tests(
        &self,
        program: &str,
        names: &[String],
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<crate::depth_evidence::CaseOutcome>, String> {
        run_tests(&self.env, &self.programs, program, names, cancel)
    }
}
pub(crate) fn propose(root: &Path) -> Result<Proposal, String> {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut view = GitInputs::new(root)?;
    let env = BuildEnv::fixed(root, profile::Profile::Core)?;
    let (_, expected) = closure(root, &mut view, &env, &cancel)?;
    let compiled = compile(env, &expected, &cancel)?;
    Ok(Proposal {
        env: compiled.env,
        programs: compiled.programs,
        units: compiled.units,
        toolchain: compiled.toolchain,
        collector: compiled.collector.sha256,
    })
}

fn active(cancel: &std::sync::atomic::AtomicBool) -> Result<(), String> {
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        Err("foreground native build interrupted".into())
    } else {
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_native_build_refuses_before_workspace_or_build_dispatch() {
        let graph = DependencyGraph {
            schema_version: 1,
            roots: vec![],
            packages: vec![],
            inputs: vec![],
            scopes: vec![],
        };
        let env = super::super::collector::environment(profile::Profile::Core);
        let toolchain = reference("toolchain", b"not read");
        let flag = std::sync::atomic::AtomicBool::new(true);
        let error = match build(
            Path::new("/never-read"),
            "not-created",
            &graph,
            &env,
            &toolchain,
            &flag,
        ) {
            Ok(_) => panic!("interrupted build executed"),
            Err(error) => error,
        };
        assert!(error.contains("interrupted"));
    }
}
