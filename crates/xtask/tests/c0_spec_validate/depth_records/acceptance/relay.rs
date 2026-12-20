use super::*;
fn relay(workspace: &Path, baseline: &str) -> Result<(), String> {
    xtask::depth_acceptance::check_reporting_relay(workspace, baseline, "codex")
}
fn other_relay(workspace: &Path, baseline: &str) -> Result<(), String> {
    xtask::depth_acceptance::check_reporting_relay(workspace, baseline, "claude_code")
}
#[test]
fn relay_allows_reporting_execution_part_and_preserves_p_o() {
    let rec = record_with_obligations();
    let (temp, root, tip) = baseline(Some(&rec));
    let mut next = rec.clone();
    next["execution"] = json!({"identity":"", "policy_identity": rec["policy"]["identity"],
        "obligations_identity": rec["obligations"]["identity"], "results":[], "reuse_bindings":[], "debt_grants":[], "debt_retired":[]});
    seal(&mut next);
    write_record(&root, &next);
    republish(&root);
    assert!(
        relay(temp.path(), &tip).is_ok(),
        "{:?}",
        relay(temp.path(), &tip)
    );
    git(temp.path(), &["add", "."]);
    assert!(relay(temp.path(), &tip).is_ok());
    next["policy"]["selection"]["revision"] = json!("forged");
    seal(&mut next);
    write_record(&root, &next);
    assert!(relay(temp.path(), &tip).is_err());
}
#[test]
fn relay_rejects_retained_acceptance_even_when_request_is_for_a_later_version() {
    let (temp, root, _) = baseline(Some(&record()));
    let pointer = root.join(format!("pointers/latest_supported/{REQUIRED_TARGET}.txt"));
    write_text(&pointer, "none\n");
    republish(&root);
    let tip = commit_all(temp.path());
    edit_request(temp.path(), |s| s.replace(VERSION, "9.9.9"));
    fs::write(pointer, format!("{VERSION}\n")).unwrap();
    republish(&root);
    let error = relay(temp.path(), &tip).unwrap_err();
    assert!(error.contains("acceptance effects forbidden"), "{error}");
}
#[test]
fn relay_refuses_forged_matching_entry_and_debt_projection_changes() {
    let (temp, root, tip) = baseline(Some(&record()));
    let mut next = record();
    matching(&mut next);
    write_record(&root, &next);
    assert!(relay(temp.path(), &tip)
        .unwrap_err()
        .contains("preserve Event/P/O"));
    write_record(&root, &record());
    let path = temp
        .path()
        .join("docs/specs/unified-agent-api/non-tui-support-debt.md");
    fs::write(path, "forged debt inventory").unwrap();
    assert!(relay(temp.path(), &tip)
        .unwrap_err()
        .contains("corroborated transition"));
}

const DEBT: &str = "docs/specs/unified-agent-api/non-tui-support-debt.md";
const SHARED: &str = "crates/agent_api/src/lib.rs";

/// A record that froze shared source, beside the real debt inventory.
fn frozen_shared_source() -> (tempfile::TempDir, PathBuf, Value, String) {
    use sha2::{Digest, Sha256};
    let (temp, root, _) = baseline(None);
    let shared = fs::read(temp.path().join(SHARED)).unwrap();
    let mut rec = record_with_obligations();
    rec["obligations"]["acquired_inputs"] =
        json!([{ "path": SHARED, "sha256": hex::encode(Sha256::digest(shared)) }]);
    seal(&mut rec);
    write_record(&root, &rec);
    freeze(temp.path(), &rec);
    let debt = fs::read_to_string(workspace_root().join(DEBT)).unwrap();
    write_text(&temp.path().join(DEBT), &debt);
    republish(&root);
    let tip = commit_all(temp.path());
    for relay in [relay, other_relay] {
        relay(temp.path(), &tip).unwrap();
    }
    (temp, root, rec, tip)
}

/// Codex's record freezes the adapter crate for Codex's own run. Claude Code's maintenance changes
/// that crate as a matter of course.
#[test]
fn a_relay_is_held_to_its_own_agents_frozen_inputs() {
    let (temp, root, _, tip) = frozen_shared_source();
    let shared = temp.path().join(SHARED);
    let text = fs::read_to_string(&shared).unwrap();
    fs::write(&shared, format!("{text}\n// changed\n")).unwrap();
    republish(&root);
    other_relay(temp.path(), &tip).unwrap();
    let error = relay(temp.path(), &tip).unwrap_err();
    assert!(error.contains("changed frozen acquisition"), "{error}");
}

#[test]
fn a_relay_may_change_its_own_agents_debt_beside_depth() {
    let (temp, _, _, tip) = frozen_shared_source();
    let path = temp.path().join(DEBT);
    let debt = fs::read_to_string(&path).unwrap();
    let grant = |agent: &str| {
        let from = debt.find(&format!("- `agent_id`: `{agent}`")).unwrap();
        let (before, after) = debt.split_at(from);
        let changed = after.replacen("`owner`: `wrappers team`", "`owner`: `someone`", 1);
        assert_ne!(after, changed);
        fs::write(&path, format!("{before}{changed}")).unwrap();
    };
    grant("claude_code");
    other_relay(temp.path(), &tip).unwrap();
    let refused = |relay: fn(&Path, &str) -> Result<(), String>| {
        let error = relay(temp.path(), &tip).unwrap_err();
        assert!(error.contains("corroborated transition"), "{error}");
    };
    refused(relay);
    grant("codex");
    refused(relay);
    refused(other_relay);
}

#[test]
fn a_relay_cannot_write_another_agents_execution() {
    let (temp, root, rec, tip) = frozen_shared_source();
    let mut next = rec.clone();
    next["execution"] = json!({"identity":"", "policy_identity": rec["policy"]["identity"],
        "obligations_identity": rec["obligations"]["identity"], "results":[], "reuse_bindings":[],
        "debt_grants":[], "debt_retired":[]});
    seal(&mut next);
    write_record(&root, &next);
    republish(&root);
    relay(temp.path(), &tip).unwrap();
    let error = other_relay(temp.path(), &tip).unwrap_err();
    assert!(error.contains("another agent's depth record"), "{error}");
}
