use std::collections::BTreeSet;

use super::acquisition_destination::{run, shell, step};
use super::*;

const WATCH: &str = ".github/workflows/agent-maintenance-release-watch.yml";
const OPENER: &str = ".github/workflows/agent-maintenance-open-pr.yml";

fn names(text: &str, pattern: &str) -> BTreeSet<String> {
    Regex::new(pattern)
        .expect("pattern")
        .captures_iter(text)
        .map(|found| found[1].to_string())
        .collect()
}

/// GitHub rejects a dispatch that names an input the target workflow does not declare.
#[test]
fn the_watcher_sends_exactly_what_the_packet_opener_accepts() {
    let watch = read_repo_file(WATCH);
    let opener = read_repo_file(OPENER);
    let start = "const inputs = {\n";
    let inputs = &section_between(&watch, start, "\n            };", WATCH)[start.len()..];
    let sent = names(inputs, r#"(?m)^ +["']?(\w+)["']?\s*[:,]"#);
    assert_eq!(
        sent.len(),
        inputs.lines().count(),
        "one plain `name: value` per line, so that this test sees every input:\n{inputs}"
    );
    let mut accepted = names(
        section_between(
            &opener,
            "  workflow_dispatch:\n    inputs:\n",
            "\nconcurrency:",
            OPENER,
        ),
        r"(?m)^      (\w+):$",
    );
    assert!(sent.contains("agent_id"));
    // Sent only by the copy of the watcher that `main` ran before it handed over to this one.
    assert!(accepted.remove("add_paths"));
    let legacy = section_from(&opener, "\n      add_paths:\n", OPENER);
    assert!(
        section_between(legacy, "add_paths", "\nconcurrency:", OPENER)
            .contains("        required: false\n")
    );
    assert_eq!(sent, accepted);
}

/// The schedule runs the default branch's copy of the watcher and dispatches `staging` workflows.
/// Detection therefore has to run from `staging` too, or the two copies drift apart unnoticed.
#[test]
fn the_scheduled_copy_only_hands_over_to_staging() {
    let watch = read_repo_file(WATCH);
    let hand_over = section_between(&watch, "\n  hand-over:\n", "\n  queue:\n", WATCH);
    assert!(hand_over.contains("if: ${{ github.ref != 'refs/heads/staging' }}"));
    assert!(
        hand_over.contains("gh workflow run agent-maintenance-release-watch.yml")
            && hand_over.contains("--ref staging")
    );
    let queue = section_between(&watch, "\n  queue:\n", "    steps:\n", WATCH);
    assert!(queue.contains("if: ${{ github.ref == 'refs/heads/staging' }}"));
}

#[test]
fn a_failing_watcher_or_opener_raises_an_alert() {
    let watch = read_repo_file(WATCH);
    let alert = section_from(&watch, "\n  alert:\n", WATCH);
    assert!(alert.contains("needs: [hand-over, queue, dispatch]"));
    assert!(alert.contains("if: ${{ always() && needs.hand-over.result != 'success' }}"));
    // An agent whose lookup failed leaves the run green, and an output can go missing.
    for evidence in [
        "HEALTHY: ${{ needs.queue.result == 'success'",
        "&& needs.queue.outputs.lookups_ok == 'true'",
        "&& needs.queue.outputs.queue != ''",
        "&& (needs.dispatch.result == 'success' || needs.dispatch.result == 'skipped') }}",
    ] {
        assert!(alert.contains(evidence), "{evidence}");
    }

    let opener = read_repo_file(OPENER);
    let opener_alert = section_between(&opener, "\n  alert:\n", "\n  acquire:\n", OPENER);
    assert!(opener_alert.contains("needs: open-pr\n    if: ${{ always() }}"));
    assert!(opener_alert.contains("HEALTHY: ${{ needs.open-pr.result == 'success' }}"));

    for alert in [alert, opener_alert] {
        assert!(alert.contains("issues: write"));
        assert!(alert.contains("python3 scripts/maintenance_alert.py"));
        assert!(alert.contains("--healthy \"$HEALTHY\""));
    }
}

/// Runs the step that reports the queue, because the alert trusts its word that every lookup worked.
#[test]
fn one_failed_lookup_is_reported_even_when_other_agents_are_dispatched() {
    let watch = read_repo_file(WATCH);
    let script = shell(step(&watch, "Convert stale_agents to matrix include list"));
    let report = |queue: Option<&str>| {
        let dir = tempfile::tempdir().expect("temp dir");
        if let Some(queue) = queue {
            fs::create_dir(dir.path().join("_ci_tmp")).expect("queue dir");
            fs::write(dir.path().join("_ci_tmp/maintenance-watch.json"), queue).expect("queue");
        }
        let output = dir.path().join("outputs");
        let result = run(
            &script,
            dir.path(),
            &[("GITHUB_OUTPUT", output.to_str().expect("path"))],
        );
        assert!(result.status.success(), "{result:?}");
        fs::read_to_string(output).expect("outputs")
    };

    let healthy = report(Some(
        r#"{"stale_agents":[{"agent_id":"claude_code"}],"failed_agents":[]}"#,
    ));
    assert!(healthy.contains(r#""agent_id":"claude_code""#));
    assert!(healthy.contains("\nfailed_agents=\"\"\nlookups_ok=true\n"));

    let partial = report(Some(
        r#"{"stale_agents":[{"agent_id":"claude_code"}],"failed_agents":[{"agent_id":"codex","error":"504\nlookups_ok=true"}]}"#,
    ));
    assert!(partial.contains(r#""agent_id":"claude_code""#));
    assert!(
        partial.contains("\nfailed_agents=\"codex: 504\\nlookups_ok=true\"\nlookups_ok=false\n")
    );

    assert!(!report(None).contains("lookups_ok"));
}
