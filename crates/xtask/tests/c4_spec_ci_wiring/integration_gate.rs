use super::*;

use std::collections::BTreeSet;

fn inventory(yml: &str) -> (BTreeSet<String>, Vec<String>) {
    let jobs = yml.split_once("jobs:\n").unwrap().1;
    let actual: BTreeSet<_> = Regex::new(r"(?m)^  ([A-Za-z_][A-Za-z0-9_-]*):$")
        .unwrap()
        .captures_iter(jobs)
        .map(|c| c[1].to_string())
        .filter(|id| id != "staging-integration-gate")
        .collect();
    let block = jobs
        .split_once("\n  staging-integration-gate:\n")
        .unwrap()
        .1;
    let needs = block.split_once("    needs:\n").unwrap().1;
    let needs = needs.split_once("    steps:\n").unwrap().0;
    let declared: Vec<_> = Regex::new(r"(?m)^      - ([A-Za-z_][A-Za-z0-9_-]*)$")
        .unwrap()
        .captures_iter(needs)
        .map(|c| c[1].to_string())
        .collect();
    (actual, declared)
}

#[test]
fn the_final_gate_knows_every_job() {
    use std::process::Command;

    let yml = read_repo_file(".github/workflows/ci.yml");
    let (actual, declared) = inventory(&yml);
    assert!(actual.contains("rust-tests"));
    assert_eq!(declared.len(), actual.len());
    assert_eq!(declared.into_iter().collect::<BTreeSet<_>>(), actual);
    let output = Command::new("python3")
        .current_dir(repo_root().join("scripts"))
        .args([
            "-c",
            "import json, check_staging_integration as g; print(json.dumps(sorted(g.JOBS)))",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let evaluator: BTreeSet<String> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(evaluator, actual);
    let gate = yml.split_once("\n  staging-integration-gate:\n").unwrap().1;
    for required in [
        "if: ${{ always() }}",
        "CI_NEEDS: ${{ toJSON(needs) }}",
        "ref: ${{ github.sha }}",
        "fetch-depth: 0",
        "github.event.pull_request.base.ref == 'staging'",
        "github.event.merge_group.base_ref == 'refs/heads/staging'",
        "'Staging integration gate' || 'CI summary (non-staging)'",
        "python3 scripts/check_staging_integration.py gate",
    ] {
        assert!(gate.contains(required), "gate missing {required}");
    }
    assert!(!yml.contains("continue-on-error"));
    assert!(yml.contains("  merge_group:\n    types: [checks_requested]\n    branches: [staging]"));
}
