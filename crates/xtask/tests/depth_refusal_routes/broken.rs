//! A file of the enrolled agent, or one everybody shares, can be broken for a while. Whoever works on
//! another agent then gets as far as without depth, and no further.
use super::support::{changed, published_about_others, snapshot, write, Workspace, MATRIX};
use std::path::{Path, PathBuf};
use xtask::agent_maintenance::prepare;

const CODEX: &str = "cli_manifests/codex";
const CLAUDE: &str = "cli_manifests/claude_code";
const BROKEN: &[u8] = b"{ not what it was\n";
const NOT_TEXT: &[u8] = b"\xff\xfe not even text\n";
const REQUEST: &str =
    "docs/agents/lifecycle/claude_code-maintenance/governance/maintenance-request.toml";

/// The command itself writes to the checkout it was built in, so this names the workspace.
fn prepare_claude_code(root: &Path) -> Result<(), String> {
    let args = prepare::Args {
        agent: "claude_code".into(),
        current_version: "2.1.274".into(),
        latest_stable: "2.1.276".into(),
        target_version: "2.1.275".into(),
        opened_from: ".github/workflows/agent-maintenance-open-pr.yml".into(),
        detected_by: ".github/workflows/agent-maintenance-release-watch.yml".into(),
        dispatch_kind: "packet_pr".into(),
        dispatch_workflow: None,
        branch_name: "automation/claude_code-maintenance-2.1.275".into(),
        request_recorded_at: "2026-12-19T00:00:00Z".into(),
        request_commit: "e76e1acc81fa3676009e94b1476f34ac7085cba7".into(),
        dry_run: false,
        write: true,
    };
    prepare::run_in_workspace(root, args, &mut std::io::sink()).map_err(|e| e.to_string())
}

/// What one step did: how it ended, what it said, and which files it changed.
type Step = (&'static str, Result<(), String>, Vec<PathBuf>);

fn work_beside_broken(ws: &Workspace, broken: &str, with: &[u8]) -> Vec<Step> {
    assert!(ws.root().join(broken).is_file(), "{broken}");
    ws.commit();
    write(ws.root(), broken, with);
    work_on_claude_code(ws)
}
fn work_on_claude_code(ws: &Workspace) -> Vec<Step> {
    ws.commit();
    let run = |args: &[&str]| {
        let out = ws.xtask(args);
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        out.status.success().then_some(()).ok_or(said)
    };
    let mut steps = vec![];
    let mut before = snapshot(ws.root());
    let mut step = |name, act: &dyn Fn() -> Result<(), String>| {
        let end = act().map_err(|e| e.replace(&ws.root().display().to_string(), "<root>"));
        let after = snapshot(ws.root());
        let mut paths = changed(&before, &after);
        before = after;
        paths.retain(|path| !path.starts_with(".git"));
        steps.push((name, end, paths));
    };
    // The current request is refreshed before the next one replaces it, and the two publications
    // come last, as they repair themselves.
    step("refresh", &|| {
        run(&["refresh-agent", "--request", REQUEST, "--write"])
    });
    step("prepare", &|| prepare_claude_code(ws.root()));
    step("validate", &|| {
        run(&["manifest-validate", "--root", CLAUDE, "--mode", "fix"])
    });
    step("retain", &|| {
        run(&["manifest-retain", "--root", CLAUDE, "--apply"])
    });
    step("advertise", &|| run(&["runtime-advertising-model"]));
    step("capabilities", &|| run(&["capability-matrix"]));
    step("support", &|| run(&["support-matrix"]));
    steps
}

#[test]
fn a_broken_file_of_the_enrolled_agent_stops_nobody_else() {
    let governance = "docs/agents/lifecycle/codex-maintenance/governance";
    let breakable = [
        format!("{CODEX}/pointers/latest_validated/x86_64-unknown-linux-musl.txt"),
        format!("{CODEX}/current.json"),
        format!("{CODEX}/versions/0.156.1.json"),
        format!("{CODEX}/wrapper_coverage.json"),
        format!("{governance}/maintenance-request.toml"),
        format!("{governance}/maintenance-closeout.json"),
        MATRIX.into(),
        "docs/specs/unified-agent-api/support-matrix.md".into(),
        "docs/specs/unified-agent-api/capability-matrix.md".into(),
        "docs/specs/unified-agent-api/non-tui-support-debt.md".into(),
    ];
    let mut finished = std::collections::BTreeMap::<_, usize>::new();
    for broken in &breakable {
        let (beside, plain) = std::thread::scope(|scope| {
            let plain = scope.spawn(|| {
                let ws = Workspace::plain();
                (work_beside_broken(&ws, broken, BROKEN), published(&ws))
            });
            let ws = Workspace::enrolled();
            let beside = (work_beside_broken(&ws, broken, BROKEN), published(&ws));
            (beside, plain.join().unwrap())
        });
        for (beside, plain) in beside.0.iter().zip(&plain.0) {
            assert_eq!(beside, plain, "{broken}");
            *finished.entry(beside.0).or_default() += usize::from(beside.1.is_ok());
        }
        assert_eq!(beside.1, plain.1, "{broken}");
    }
    // Comparing two failures proves nothing: each step gets to its end beside most of these.
    assert!(finished.values().all(|count| *count >= 5), "{finished:?}");
}
fn published(ws: &Workspace) -> Option<Vec<serde_json::Value>> {
    let text = std::fs::read_to_string(ws.root().join(MATRIX)).unwrap();
    (!text.starts_with("{ not")).then(|| published_about_others(ws.root()))
}

/// Only an enrolled agent has a depth record, so nothing without depth breaks exactly like it. What
/// comes closest is a version file of the same agent: both hold up the shared support matrix and the
/// check that compares it, as it describes every agent, and nothing else.
#[test]
fn a_broken_depth_record_holds_up_no_more_than_a_broken_version_file() {
    std::thread::scope(|scope| {
        for with in [BROKEN, NOT_TEXT] {
            scope.spawn(move || beside_a_broken_record(with));
        }
    });
}
fn beside_a_broken_record(with: &[u8]) {
    let record = format!("{CODEX}/reports/0.156.1/depth-record.json");
    let version = format!("{CODEX}/versions/0.156.1.json");
    let plain = work_beside_broken(&Workspace::plain(), &version, with);
    let ws = Workspace::enrolled();
    write(ws.root(), &record, with);
    let beside = work_on_claude_code(&ws);
    let mut held_up = vec![];
    for ((name, end, written), plain) in beside.iter().zip(&plain) {
        assert_eq!(
            (name, end.is_ok(), written),
            (&plain.0, plain.1.is_ok(), &plain.2)
        );
        if let Err(said) = end {
            assert!(said.contains(&record), "{name}: {said}");
            held_up.push(*name);
        }
    }
    assert_eq!(held_up, ["validate", "support"]);

    // Work on the agent itself waits for the repair.
    let before = snapshot(ws.root());
    for args in [
        ["manifest-validate", "--root", CODEX, "--mode", "fix"].as_slice(),
        &["manifest-retain", "--root", CODEX, "--apply"],
    ] {
        assert!(!ws.xtask(args).status.success(), "{args:?}");
    }
    let written = changed(&before, &snapshot(ws.root()));
    assert!(written.is_empty(), "{written:?}");
}
