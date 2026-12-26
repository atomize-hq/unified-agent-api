use std::{collections::BTreeMap, fs, path::Path};

use agent_api::{list_runtime_support, resolve_runtime_support};

/// The versions of every agent are there without any backend feature, and are those of its pointer files.
#[test]
fn every_agent_has_its_validated_versions() {
    let manifests = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli_manifests");
    let mut agents = Vec::new();
    for folder in fs::read_dir(manifests).unwrap() {
        let folder = folder.unwrap();
        let Ok(pointers) = fs::read_dir(folder.path().join("pointers/latest_validated")) else {
            continue;
        };
        let agent = folder.file_name().into_string().unwrap();
        let committed: BTreeMap<_, _> = pointers
            .map(|pointer| {
                let path = pointer.unwrap().path();
                let target = path.file_stem().unwrap().to_str().unwrap().to_string();
                let version = fs::read_to_string(&path).unwrap().trim().to_string();
                (target, version)
            })
            .filter(|(_, version)| version != "none")
            .collect();
        let listed = list_runtime_support(&agent).unwrap();
        for record in &listed {
            assert_eq!(record.runtime_family, agent);
            let found = resolve_runtime_support(&agent, &record.target_triple).unwrap();
            assert_eq!(found, *record);
        }
        let listed: BTreeMap<_, _> = listed
            .into_iter()
            .map(|record| (record.target_triple, record.version))
            .collect();
        assert_eq!(listed, committed, "{agent}");
        agents.push(agent);
    }
    for agent in ["claude_code", "codex"] {
        assert!(agents.iter().any(|found| found == agent), "{agent}");
    }
}
