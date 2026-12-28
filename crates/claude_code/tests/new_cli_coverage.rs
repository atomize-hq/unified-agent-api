use claude_code::wrapper_coverage_manifest::{wrapper_coverage_manifest, CoverageLevel};
use serde_json::Value;

#[test]
fn every_new_surface_in_the_recorded_snapshot_is_covered() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../cli_manifests/claude_code/snapshots");
    let snapshot = |version: &str| -> Value {
        serde_json::from_str(
            &std::fs::read_to_string(root.join(version).join("linux-x64.json")).unwrap(),
        )
        .unwrap()
    };
    let old = snapshot("2.1.274");
    let new = snapshot("2.1.352");
    let coverage = wrapper_coverage_manifest();
    for command in new["commands"].as_array().unwrap() {
        let prior = old["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|it| it["path"] == command["path"]);
        let path: Vec<String> = serde_json::from_value(command["path"].clone()).unwrap();
        let entry = coverage
            .coverage
            .iter()
            .find(|it| it.path == path)
            .unwrap_or_else(|| panic!("missing {path:?}"));
        assert!(!matches!(
            entry.level,
            CoverageLevel::Unknown | CoverageLevel::Unsupported
        ));
        if entry.level == CoverageLevel::IntentionallyUnsupported {
            assert!(entry.note.as_deref().is_some_and(|note| !note.is_empty()));
            continue;
        }
        for flag in command["flags"].as_array().into_iter().flatten() {
            let Some(key) = flag["long"].as_str() else {
                continue;
            };
            if key == "--help"
                || prior.is_some_and(|old| {
                    old["flags"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|it| it["long"] == key)
                })
            {
                continue;
            }
            let flag = entry
                .flags
                .as_ref()
                .and_then(|flags| flags.iter().find(|it| it.key == key))
                .unwrap_or_else(|| panic!("missing {path:?} {key}"));
            assert!(!matches!(
                flag.level,
                CoverageLevel::Unknown | CoverageLevel::Unsupported
            ));
            assert!(flag.note.as_deref().is_some_and(|note| !note.is_empty()));
        }
        if prior.is_none() {
            for arg in command["args"].as_array().into_iter().flatten() {
                let name = arg["name"].as_str().unwrap();
                assert!(
                    entry
                        .args
                        .as_ref()
                        .is_some_and(|args| args.iter().any(|it| it.name == name)),
                    "{path:?} {name}"
                );
            }
        }
    }
}
