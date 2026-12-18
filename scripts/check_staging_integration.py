#!/usr/bin/env python3
"""Check the candidate/base and existing CI results for staging integration."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys


JOBS = frozenset("""pr-purpose repo-version-guards publish-readiness preflight rust-tests
rust-workspace-shards
agent-api-all-features loc-check agent-api-backend-type-leak-guard capability-matrix
codex-validate-artifacts claude-validate-artifacts opencode-validate-artifacts
versions claude-versions linux-latest-validated linux-min-supported
linux-claude-latest-validated
""".split())
PARTITIONS = 10
WORKSPACE_CELLS = frozenset((features, partition)
                            for features in ("default", "all") for partition in range(1, PARTITIONS + 1))
SHARD_FIELDS = frozenset("""schema head_sha run_id run_attempt features partition
selected_count executed_count selected_test_ids_sha256""".split())
# A PR into staging runs the admission profile: every job except the workspace matrix. Its
# verdict admits the PR to the merge queue and is never staging integration evidence. Every
# staging merge group runs the full profile, which alone can establish that evidence.
PR_ADMISSION, STAGING_INTEGRATION = "pr_admission", "staging_integration"
ADMISSION_SKIP = ("PR admission profile: the workspace matrix runs only in the staging merge "
                  "group, whose full verdict is the integration evidence")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def git(root, *args):
    result = subprocess.run(
        ["git", "--no-replace-objects", "-C", str(root), *args], capture_output=True,
    )
    require(result.returncode == 0,
            f"git {' '.join(args)} failed: {result.stderr.decode(errors='replace').strip()}")
    return result.stdout.decode("utf-8").removesuffix("\n")


def sha(value):
    require(isinstance(value, str) and re.fullmatch(r"[0-9a-f]{40}", value)
            and value != "0" * 40, f"missing or malformed commit SHA: {value!r}")
    return value


def commit(root, value):
    value = sha(value)
    require(git(root, "rev-parse", "--verify", f"{value}^{{commit}}") == value,
            f"expected a commit, not a tag: {value}")
    return value


def context(root, event_name, event, expected_sha):
    """Bind staging checks to the actual checkout and the event's whole transition."""
    candidate = git(root, "rev-parse", "HEAD")
    require(isinstance(event, dict), "event payload must be an object")
    require(candidate == commit(root, expected_sha), "checkout differs from GITHUB_SHA")
    result = dict(event=event_name, staging_candidate=False, profile="", candidate=candidate,
                  tree=git(root, "rev-parse", "HEAD^{tree}"), tip="", head="")
    if event_name == "pull_request":
        pr = event.get("pull_request", {})
        require(isinstance(pr, dict) and isinstance(pr.get("base"), dict)
                and isinstance(pr["base"].get("ref"), str) and pr["base"]["ref"],
                "missing pull-request base ref")
        if pr["base"]["ref"] != "staging":
            return result
        base = commit(root, pr["base"].get("sha"))
        require(isinstance(pr.get("head"), dict), "missing pull-request head")
        head = commit(root, pr.get("head", {}).get("sha"))
        parents = git(root, "rev-list", "--parents", "-n", "1", candidate).split()
        require(parents == [candidate, base, head],
                "PR checkout must be the two-parent merge of the event base and head")
        result.update(staging_candidate=True, profile=PR_ADMISSION, tip=base, head=head)
    elif event_name == "merge_group":
        group = event.get("merge_group", {})
        require(isinstance(group, dict) and event.get("action") == "checks_requested"
                and group.get("base_ref") == "refs/heads/staging",
                "expected checks_requested for a staging merge group")
        base = sha(group.get("base_sha"))
        # Full-history checkout plus this explicit fetch makes the supplied base readable.
        # Never resolve a branch name in place of a missing base or continue without --tip.
        git(root, "fetch", "--no-tags", "origin", base)
        commit(root, base)
        require(candidate == commit(root, group.get("head_sha"))
                == commit(root, expected_sha), "checkout differs from the merge-group SHA")
        git(root, "merge-base", "--is-ancestor", base, candidate)
        result.update(staging_candidate=True, profile=STAGING_INTEGRATION, tip=base)
    if result["staging_candidate"]:
        require(not git(root, "status", "--porcelain=v1", "--untracked-files=all"),
                "integration checkout must contain exactly the committed candidate")
    return result


def version_change(root, event_name, event, candidate):
    """Use B->M for both staging events, preserving other release comparisons."""
    if candidate["staging_candidate"]:
        before, after = candidate["tip"], candidate["candidate"]
    elif event_name == "pull_request":
        pr = event["pull_request"]
        after = commit(root, pr["head"].get("sha"))
        before = git(root, "merge-base", commit(root, pr["base"].get("sha")), after)
    elif event_name == "push":
        before = event.get("before")
        if not before or before == "0" * 40:
            return "0"
        before, after = commit(root, before), candidate["candidate"]
    else:
        return "0"
    changed = set(git(root, "diff", "--name-only", before, after, "--", "VERSION", "CHANGELOG.md").splitlines())
    require("VERSION" not in changed or "CHANGELOG.md" in changed,
            "VERSION changed without a CHANGELOG.md change")
    return "1" if "VERSION" in changed else "0"


def pointer(root, candidate, agent, name, allow_none=False):
    value = git(root, "show", f"{candidate}:cli_manifests/{agent}/{name}.txt")
    part = r"(?:0|[1-9][0-9]*)"
    require((allow_none and value == "none") or re.fullmatch(rf"{part}\.{part}\.{part}", value),
            f"invalid {agent}/{name} pointer: {value!r}")
    return value


def unique_json_object(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate JSON key")
    return result


def check_workflow_matrix(root):
    # Parse the shard job's strategy with its matrix in YAML's JSON-compatible flow syntax.
    # Require the complete strategy so include/exclude or another matrix declaration fails.
    workflow = (root / ".github/workflows/ci.yml").read_text(encoding="utf-8")
    jobs = re.split(r"(?m)^jobs:$", workflow)
    require(len(jobs) == 2, "cannot locate jobs for the workflow matrix")
    shards = [job for job in re.split(r"(?m)^  (?=\S)", jobs[1])
              if job.startswith("rust-workspace-shards:\n")]
    require(len(shards) == 1, "expected one workspace shard job in the workflow matrix")
    sections = re.split(r"(?m)^    strategy:\n", shards[0])
    require(len(sections) == 2, "expected one strategy for the workflow matrix")
    strategy = re.split(r"(?m)^    \S", sections[1], maxsplit=1)[0]
    declaration = re.fullmatch(
        rf"      fail-fast: false\n      max-parallel: {len(WORKSPACE_CELLS)}\n      matrix: (\{{[^\n]+\}})\n",
        strategy.rstrip("\n") + "\n",
    )
    require(declaration is not None, "workflow matrix must declare the governed shard strategy")
    matrix = json.loads(declaration[1], object_pairs_hook=unique_json_object)
    require(set(matrix) == {"features", "partition"}, "unexpected workflow matrix axes or modifiers")
    features, partitions = matrix["features"], matrix["partition"]
    require(isinstance(features, list) and all(isinstance(value, str) for value in features)
            and isinstance(partitions, list) and all(type(value) is int for value in partitions)
            and len(features) * len(partitions) == len(WORKSPACE_CELLS)
            and {(feature, partition) for feature in features for partition in partitions} == WORKSPACE_CELLS,
            "workflow matrix does not declare exactly the expected workspace shard cells")


def check_workspace_shards(artifacts, head_sha, run_id, run_attempt):
    require(all(re.fullmatch(r"[1-9][0-9]*", value) for value in (run_id, run_attempt)),
            "missing or malformed workflow run identity")
    seen = set()
    directories = sorted(artifacts.iterdir()) if artifacts.is_dir() else []
    for directory in directories:
        record = directory / "workspace-shard.json"
        require(directory.is_dir() and not directory.is_symlink()
                and list(directory.iterdir()) == [record] and record.is_file() and not record.is_symlink(),
                f"invalid workspace shard artifact: {directory.name}")
        data = json.loads(record.read_text(encoding="utf-8"), object_pairs_hook=unique_json_object)
        require(isinstance(data, dict) and set(data) == SHARD_FIELDS, f"invalid workspace shard record: {directory.name}")
        for key, expected in (("schema", "workspace-shard-v1"), ("head_sha", head_sha),
                              ("run_id", run_id), ("run_attempt", run_attempt)):
            require(data[key] == expected, f"{directory.name}: workspace shard {key} mismatch")
        features, partition = cell = data["features"], data["partition"]
        require(isinstance(features, str) and type(partition) is int and cell in WORKSPACE_CELLS,
                f"unexpected workspace shard cell: {cell!r}")
        require(cell not in seen, f"duplicate workspace shard cell: {cell!r}")
        require(directory.name == f"workspace-shard-{features}-{partition}-{run_id}-{run_attempt}",
                f"workspace shard artifact name does not match its record: {directory.name}")
        count, executed = data["selected_count"], data["executed_count"]
        require(type(count) is int and count > 0, f"{directory.name}: invalid selected_count")
        require(type(executed) is int and executed == count,
                f"{directory.name}: executed_count must equal selected_count")
        digest = data["selected_test_ids_sha256"]
        require(isinstance(digest, str) and re.fullmatch(r"[0-9a-f]{64}", digest),
                f"{directory.name}: malformed workspace shard selection digest")
        seen.add(cell)
    require(seen == WORKSPACE_CELLS,
            f"missing workspace shard cells for run attempt {run_attempt}: "
            f"{sorted(WORKSPACE_CELLS - seen)}. Shard evidence is bound to the run attempt. "
            '"Re-run all jobs" is required to regenerate evidence for every shard. '
            '"Re-run failed jobs" can reuse shard results from an earlier attempt.')


def evaluate(root, candidate, needs, changed, *, artifacts, run_id, run_attempt):
    profile = candidate.get("profile")
    require(candidate.get("staging_candidate") is True
            and profile in (PR_ADMISSION, STAGING_INTEGRATION),
            f"unknown staging verdict profile: {profile!r}")
    require(isinstance(needs, dict) and set(needs) == JOBS,
            f"dependency inventory must contain exactly the declared {len(JOBS)} CI jobs")
    require(changed in ("0", "1"), "unknown version-change predicate")
    for job in sorted(JOBS):
        require(isinstance(needs[job], dict), f"missing result for {job}")
        result = needs[job].get("result")
        require(result in ("success", "failure", "cancelled", "skipped"),
                f"invalid result for {job}: {result!r}")
        require(result in ("success", "skipped"), f"{job}: {result}")

    def output(job, key, expected):
        values = needs[job].get("outputs", {})
        require(isinstance(values, dict) and values.get(key) == expected,
                f"{job}.{key} does not match the checked candidate")

    for key, value in {"candidate": candidate["candidate"], "tip": candidate["tip"],
                       "version_changed": changed}.items():
        output("repo-version-guards", key, value)
    latest = pointer(root, candidate["candidate"], "codex", "latest_validated")
    minimum = pointer(root, candidate["candidate"], "codex", "min_supported")
    claude = pointer(root, candidate["candidate"], "claude_code", "latest_validated", True)
    output("versions", "latest_validated", latest)
    output("versions", "min_supported", minimum)
    output("claude-versions", "latest_validated", claude)

    allowed_skips = {}
    if changed == "0":
        allowed_skips["publish-readiness"] = "VERSION unchanged in B->M"
    if minimum == latest:
        allowed_skips["linux-min-supported"] = "min_supported equals latest_validated"
    if claude == "none":
        allowed_skips["linux-claude-latest-validated"] = "Claude latest_validated is none"
    if profile == PR_ADMISSION:
        # Exactly skipped: a full PR execution is never offered as admission or integration evidence.
        require(needs["rust-workspace-shards"]["result"] == "skipped",
                "rust-workspace-shards must be skipped under the PR admission profile; "
                "the staging merge group runs the full workspace matrix")
        allowed_skips["rust-workspace-shards"] = ADMISSION_SKIP
    skipped = {}
    for job in sorted(JOBS):
        if needs[job]["result"] == "skipped":
            require(job in allowed_skips, f"unexpected skipped job: {job}")
            skipped[job] = allowed_skips[job]
    check_workflow_matrix(root)
    if profile == STAGING_INTEGRATION:
        check_workspace_shards(artifacts, candidate["candidate"], run_id, run_attempt)
    return skipped


def report_summary(report):
    text = json.dumps(report, indent=2, sort_keys=True)
    print(text)
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
            summary.write(f"### Staging integration verdict\n\n```json\n{text}\n```\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("tip", "version", "gate"))
    args = parser.parse_args()
    root = Path.cwd()
    event_name = os.environ["GITHUB_EVENT_NAME"]
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
    candidate = context(root, event_name, event, os.environ.get("GITHUB_SHA", ""))
    if args.mode == "tip":
        print(candidate["tip"])
        return
    changed = version_change(root, event_name, event, candidate)
    if args.mode == "version":
        outputs = {"candidate": candidate["candidate"], "tip": candidate["tip"],
                   "version_changed": changed}
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
            output.write("".join(f"{key}={value}\n" for key, value in outputs.items()))
        print(f"VERSION changed: {changed}")
        return
    if not candidate["staging_candidate"]:
        print("Non-staging event; the staging integration context is not emitted.")
        return
    needs = json.loads(os.environ["CI_NEEDS"])
    report = candidate | {
        "repository": os.environ.get("GITHUB_REPOSITORY", ""),
        "run_id": os.environ.get("GITHUB_RUN_ID", ""),
        "run_attempt": os.environ.get("GITHUB_RUN_ATTEMPT", ""),
        "evaluator_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "version_changed": changed,
        "verdict_scope": candidate["profile"],
        "integration_evidence": False,
        "dependency_results": {job: data.get("result") if isinstance(data, dict) else None
                               for job, data in needs.items()} if isinstance(needs, dict) else None,
    }
    try:
        report["skip_reasons"] = evaluate(
            root, candidate, needs, changed,
            artifacts=Path(os.environ["RUNNER_TEMP"]) / "workspace-shards",
            run_id=report["run_id"], run_attempt=report["run_attempt"],
        )
        report["verdict"] = "success"
        report["integration_evidence"] = candidate["profile"] == STAGING_INTEGRATION
    except (OSError, ValueError) as error:
        report.update(verdict="failure", error=str(error))
        raise
    finally:
        report_summary(report)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"staging integration: {error}", file=sys.stderr)
        sys.exit(1)
