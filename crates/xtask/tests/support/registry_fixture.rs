//! Fixed ordinary registries for production-parser and ordinary behavior controls.
//! Candidate invariants must read their actual workspace through the authenticated route.

/// The committed agents, before any of them enabled support depth.
#[allow(dead_code)]
pub const fn undeclared_registry() -> &'static str {
    include_str!("../fixtures/undeclared_registry.toml")
}

/// The committed agents and three made-up ones, `orchid`, `hazel_cli` and `acorn`, which keep the
/// tools honest about agents they were never written for. They have no compiled backend, so the
/// runtime advertising projection refuses this registry.
#[allow(dead_code)]
pub const fn stand_in_registry() -> &'static str {
    concat!(
        include_str!("../fixtures/undeclared_registry.toml"),
        include_str!("../fixtures/stand_in_agents.toml")
    )
}

/// `registry` with the reviewed Codex declaration, exactly as enabling depth maintenance installs
/// it. A registry that already declares Codex is returned unchanged.
#[allow(dead_code)]
pub fn with_codex_depth(registry: &str) -> String {
    let (before, codex) = registry
        .split_once("\nagent_id = \"codex\"\n")
        .expect("the registry names Codex");
    let (own, after) = codex.split_once("\n[[agents]]\n").unwrap_or((codex, ""));
    if own.contains("\n[agents.support_depth]\n") {
        return registry.to_owned();
    }
    let declaration = include_str!("../fixtures/codex_support_depth.toml");
    let after = if after.is_empty() {
        String::new()
    } else {
        format!("\n[[agents]]\n{after}")
    };
    format!("{before}\nagent_id = \"codex\"\n{own}\n{declaration}{after}")
}

/// Make a copied manifest root match the undeclared registry: an enrolled agent's retained depth
/// record belongs to this checkout, not to a fixture that declares its own enrollment.
#[allow(dead_code)]
pub fn drop_retained_records(manifest_root: &std::path::Path) {
    let Ok(versions) = std::fs::read_dir(manifest_root.join("reports")) else {
        return;
    };
    for version in versions {
        let record = version.unwrap().path().join("depth-record.json");
        if record.is_file() {
            std::fs::remove_file(record).unwrap();
        }
    }
}

/// One ordinary capability workspace per test process, shared by immutable readers.
#[allow(dead_code)]
pub fn ordinary_workspace() -> &'static std::path::Path {
    static WORKSPACE: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    WORKSPACE
        .get_or_init(|| {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let registry_path = root.join("crates/xtask/data/agent_registry.toml");
            std::fs::create_dir_all(registry_path.parent().unwrap()).unwrap();
            std::fs::write(registry_path, stand_in_registry()).unwrap();
            std::fs::write(root.join("Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
            let package = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
            let registry =
                xtask::agent_registry::AgentRegistry::parse(stand_in_registry()).unwrap();
            for entry in &registry.agents {
                let relative = format!("{}/current.json", entry.manifest_root);
                let destination = root.join(&relative);
                std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
                let stand_in = package
                    .join("tests/fixtures/stand-in")
                    .join(&entry.agent_id)
                    .join("current.json");
                let source = if stand_in.is_file() {
                    stand_in
                } else {
                    package.join("../..").join(relative)
                };
                std::fs::copy(source, destination).unwrap();
            }
            let states: Vec<serde_json::Value> =
                serde_json::from_str(include_str!("../fixtures/undeclared_lifecycle_states.json"))
                    .unwrap();
            for state in states {
                let prefix = state["onboarding_pack_prefix"].as_str().unwrap();
                let destination = root.join(xtask::agent_lifecycle::lifecycle_state_path(prefix));
                std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
                std::fs::write(destination, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
            }
            directory
        })
        .path()
}

/// Execute a control whose production entry resolves its workspace from the process cwd.
/// A child isolates cwd from concurrently running tests and keeps every original assertion.
#[allow(dead_code)]
pub fn run_in_ordinary_workspace(test: &str) -> bool {
    if std::env::var("S10_ORDINARY_TEST").as_deref() == Ok(test) {
        return false;
    }
    #[cfg(target_os = "linux")]
    let executable = std::path::PathBuf::from("/proc/self/exe");
    #[cfg(not(target_os = "linux"))]
    let executable = std::env::current_exe().unwrap();
    let output = std::process::Command::new(executable)
        .args(["--exact", test, "--nocapture"])
        .env("S10_ORDINARY_TEST", test)
        .current_dir(ordinary_workspace())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed;"),
        "{output:?}"
    );
    true
}

#[allow(dead_code)]
pub fn ordinary_lifecycle_state(agent_id: &str) -> xtask::agent_lifecycle::LifecycleState {
    let states: Vec<xtask::agent_lifecycle::LifecycleState> =
        serde_json::from_str(include_str!("../fixtures/undeclared_lifecycle_states.json")).unwrap();
    states
        .into_iter()
        .find(|state| state.agent_id == agent_id)
        .expect("ordinary lifecycle fixture")
}
