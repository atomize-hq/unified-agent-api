import copy
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import check_staging_integration as gate


WORKFLOW = Path(gate.__file__).resolve().parents[1] / ".github/workflows/ci.yml"
CELLS = [(features, partition) for features in ("default", "all") for partition in range(1, gate.PARTITIONS + 1)]
PARTITIONS = list(range(1, gate.PARTITIONS + 1))
RUN_ID, RUN_ATTEMPT = "123", "2"


class IntegrationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        runtime = tempfile.TemporaryDirectory()
        self.addCleanup(runtime.cleanup)
        self.runtime = Path(runtime.name)
        self.git("init", "-q", "-b", "staging")
        self.git("config", "user.name", "Test")
        self.git("config", "user.email", "test@example.invalid")
        self.git("config", "commit.gpgsign", "false")
        self.git("config", "core.hooksPath", "/dev/null")
        for path, value in {
            "VERSION": "1.0.0", "CHANGELOG.md": "initial",
            "cli_manifests/codex/latest_validated.txt": "0.61.0",
            "cli_manifests/codex/min_supported.txt": "0.60.0",
            "cli_manifests/claude_code/latest_validated.txt": "2.1.29",
        }.items():
            self.write(path, value + "\n")
        self.write(".github/workflows/ci.yml", WORKFLOW.read_text())
        self.initial = self.save("initial")
        self.git("checkout", "-qb", "feature")
        self.write("feature", "new feature\n")
        self.head = self.save("feature")
        self.git("checkout", "-q", "staging")
        self.write("base", "base advance\n")
        self.base = self.save("base")
        self.git("merge", "-q", "--no-ff", "feature", "-m", "candidate")
        self.candidate = self.git("rev-parse", "HEAD")
        self.git("remote", "add", "origin", str(self.root))
        self.event = {"pull_request": {"base": {"ref": "staging", "sha": self.base},
                                       "head": {"sha": self.head}}}

    def git(self, *args):
        return subprocess.run(["git", "-C", str(self.root), *args], check=True,
                              capture_output=True, text=True).stdout.strip()

    def write(self, path, text):
        path = self.root / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def save(self, message):
        self.git("add", ".")
        self.git("commit", "-qm", message)
        return self.git("rev-parse", "HEAD")

    def context(self, event=None, name="pull_request", expected=None):
        return gate.context(self.root, name, self.event if event is None else event,
                            self.candidate if expected is None else expected)

    def group(self, base=None, candidate=None):
        return {"action": "checks_requested", "merge_group": {
            "base_ref": "refs/heads/staging", "base_sha": base or self.base,
            "head_sha": candidate or self.candidate,
        }}

    def test_pr_binds_exact_two_parents_and_expected_checkout(self):
        result = self.context()
        self.assertTrue(result["staging_candidate"])
        self.assertEqual(result["profile"], gate.PR_ADMISSION)
        self.assertEqual((result["candidate"], result["tip"], result["head"]),
                         (self.candidate, self.base, self.head))
        for path, value in [("base", self.initial), ("head", self.initial)]:
            event = copy.deepcopy(self.event)
            event["pull_request"][path]["sha"] = value
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.context(event)
        with self.assertRaises(ValueError):
            self.context(expected=self.head)
        self.git("checkout", "-q", self.head)
        with self.assertRaises(ValueError):
            self.context(expected=self.head)  # A head checkout cannot replace a merge.

    def test_queue_accepts_whole_group_without_assuming_parent_layout(self):
        for base, candidate in [(self.base, self.candidate), (self.initial, self.head)]:
            self.git("checkout", "-q", candidate)
            result = self.context(self.group(base, candidate), "merge_group", candidate)
            self.assertEqual(result["tip"], base)
            self.assertTrue(result["staging_candidate"])
            self.assertEqual(result["profile"], gate.STAGING_INTEGRATION)
            self.assertEqual(self.git("rev-parse", "FETCH_HEAD"), base)

    def test_queue_refuses_wrong_ref_action_objects_and_checkout(self):
        for field, value in [("base_ref", "refs/heads/main"), ("base_sha", ""),
                             ("base_sha", "0" * 40), ("base_sha", "1" * 40),
                             ("head_sha", self.head), ("head_sha", "HEAD")]:
            event = self.group()
            event["merge_group"][field] = value
            with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                self.context(event, "merge_group")
        event = self.group()
        event["action"] = "destroyed"
        with self.assertRaises(ValueError):
            self.context(event, "merge_group")
        for expected in ["", "HEAD", "1" * 40, self.head]:
            with self.subTest(expected=expected), self.assertRaises(ValueError):
                self.context(self.group(), "merge_group", expected)

    def test_queue_base_must_be_an_ancestor(self):
        self.git("checkout", "-qb", "other", self.initial)
        self.write("other", "unrelated advance\n")
        other = self.save("other")
        self.git("checkout", "-q", self.candidate)
        with self.assertRaises(ValueError):
            self.context(self.group(base=other), "merge_group")

    def test_non_staging_events_keep_no_tip_behavior(self):
        event = copy.deepcopy(self.event)
        event["pull_request"]["base"]["ref"] = "main"
        for name, payload in [("pull_request", event), ("push", {}), ("workflow_dispatch", {})]:
            result = self.context(payload, name)
            self.assertFalse(result["staging_candidate"])
            self.assertEqual(result["profile"], "")
            self.assertEqual(result["tip"], "")
        with self.assertRaises(ValueError):
            self.context({})  # Missing metadata is not a non-staging PR.

    def test_dirty_tracked_or_untracked_candidate_is_not_exact_result(self):
        for path in ("VERSION", "docs/uncommitted-proof.json"):
            with self.subTest(path=path):
                self.write(path, "uncommitted candidate input\n")
                with self.assertRaisesRegex(ValueError, "exactly the committed candidate"):
                    self.context()
                if path == "VERSION":
                    self.git("checkout", "--", path)
                else:
                    (self.root / path).unlink()

    def needs(self, candidate):
        result = {job: {"result": "success", "outputs": {}} for job in gate.JOBS}
        result["repo-version-guards"]["outputs"] = {
            key: candidate[key] for key in ("candidate", "tip")
        } | {"version_changed": "0"}
        result["publish-readiness"]["result"] = "skipped"
        if candidate["profile"] == gate.PR_ADMISSION:
            result["rust-workspace-shards"]["result"] = "skipped"
        for job, agent, names in [
            ("versions", "codex", ("latest_validated", "min_supported")),
            ("claude-versions", "claude_code", ("latest_validated",)),
        ]:
            result[job]["outputs"] = {
                name: self.git("show", f"{candidate['candidate']}:cli_manifests/{agent}/{name}.txt")
                for name in names
            }
        return result

    def evaluate(self, candidate, needs, changed):
        self.write_shard_artifacts()
        return gate.evaluate(self.root, candidate, needs, changed,
                             artifacts=self.runtime / "workspace-shards",
                             run_id=RUN_ID, run_attempt=RUN_ATTEMPT)

    def test_all_required_jobs_must_succeed_and_optional_jobs_cannot_fail(self):
        for candidate, expected in [
            (self.context(), {"publish-readiness": "VERSION unchanged in B->M",
                              "rust-workspace-shards": gate.ADMISSION_SKIP}),
            (self.context(self.group(), "merge_group"),
             {"publish-readiness": "VERSION unchanged in B->M"}),
        ]:
            needs = self.needs(candidate)
            self.assertEqual(self.evaluate(candidate, needs, "0"), expected)
            for job in gate.JOBS:
                for result in ["failure", "cancelled", "", None, "neutral", "SUCCESS", "skipped"]:
                    if result == "skipped" and job in expected:
                        continue
                    bad = copy.deepcopy(needs)
                    bad[job]["result"] = result
                    with self.subTest(event=candidate["event"], job=job, result=result), \
                         self.assertRaises(ValueError):
                        self.evaluate(candidate, bad, "0")

    def test_only_independently_justified_skips_are_accepted(self):
        self.write("cli_manifests/codex/min_supported.txt", "0.61.0\n")
        self.write("cli_manifests/claude_code/latest_validated.txt", "none\n")
        self.candidate = self.save("matching minimum and no Claude validation")
        candidate = self.context(self.group(), "merge_group")
        needs = self.needs(candidate)
        for job in ["linux-min-supported", "linux-claude-latest-validated"]:
            needs[job]["result"] = "skipped"
        self.assertEqual(set(self.evaluate(candidate, needs, "0")),
                         {"publish-readiness", "linux-min-supported", "linux-claude-latest-validated"})
        for job in list(needs):
            if needs[job]["result"] == "skipped":
                needs[job]["result"] = "success"
        self.assertEqual(self.evaluate(candidate, needs, "0"), {})

    def test_workspace_matrix_is_required_for_queue_and_skipped_for_pr_admission(self):
        job = "rust-workspace-shards"
        for candidate, refused in [
            (self.context(), ["success", "failure", "cancelled"]),
            (self.context(self.group(), "merge_group"), ["failure", "cancelled", "skipped"]),
        ]:
            needs = self.needs(candidate)
            self.assertIn(job, needs)
            for result in refused:
                needs[job]["result"] = result
                with self.subTest(event=candidate["event"], result=result):
                    with self.assertRaisesRegex(ValueError, job):
                        self.evaluate(candidate, needs, "0")
            del needs[job]
            with self.assertRaisesRegex(ValueError, "exactly the declared 18 CI jobs"):
                self.evaluate(candidate, needs, "0")

    def test_pr_admission_never_requires_or_credits_shard_evidence(self):
        # No shard records: admission still passes and is not integration evidence.
        result = self.cli("gate", needs=self.needs(self.context()))
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual((report["verdict"], report["verdict_scope"], report["integration_evidence"]),
                         ("success", gate.PR_ADMISSION, False))
        self.assertEqual(report["skip_reasons"]["rust-workspace-shards"], gate.ADMISSION_SKIP)
        # A full PR execution, complete records included, is not accepted in place of the queue run.
        self.write_shard_artifacts()
        needs = self.needs(self.context())
        needs["rust-workspace-shards"]["result"] = "success"
        result = self.cli("gate", needs=needs)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("must be skipped under the PR admission profile", result.stderr)
        self.assertFalse(json.loads(result.stdout)["integration_evidence"])

    def test_pr_admission_keeps_matrix_declaration_and_other_skip_rules(self):
        needs = self.needs(self.context())
        needs["linux-min-supported"]["result"] = "skipped"  # min differs from latest here
        with self.assertRaisesRegex(ValueError, "unexpected skipped job: linux-min-supported"):
            self.evaluate(self.context(), needs, "0")
        text = WORKFLOW.read_text()
        start = text.index("      matrix:", text.index("\n  rust-workspace-shards:\n"))
        end = text.index("    env:", start)
        self.write(".github/workflows/ci.yml", text[:start]
                   + f'      matrix: {{"features": ["default"], "partition": {PARTITIONS}}}\n' + text[end:])
        self.git("checkout", "-q", "feature")
        self.head = self.save("shrink the matrix")
        self.git("checkout", "-q", "staging")
        self.base = self.event["pull_request"]["base"]["sha"] = self.git("rev-parse", "HEAD")
        self.git("merge", "-q", "--no-ff", "feature", "-m", "candidate with a shrunken matrix")
        self.candidate = self.git("rev-parse", "HEAD")
        self.event["pull_request"]["head"]["sha"] = self.head
        candidate = self.context()
        with self.assertRaisesRegex(ValueError, "workflow matrix"):
            self.evaluate(candidate, self.needs(candidate), "0")

    def test_unknown_or_forged_profiles_are_refused(self):
        for change in [{"profile": ""}, {"profile": "light"}, {"staging_candidate": False}]:
            candidate = self.context() | change
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "profile"):
                self.evaluate(candidate, self.needs(self.context()), "0")

    def write_shard_artifacts(self, *, missing=(), altered=None, extra=()):
        artifacts = self.runtime / "workspace-shards"
        for features, partition in CELLS + list(extra):
            if (features, partition) in missing:
                continue
            record = dict(schema="workspace-shard-v1", head_sha=self.candidate, run_id=RUN_ID,
                          run_attempt=RUN_ATTEMPT, features=features, partition=partition,
                          selected_count=3, executed_count=3, selected_test_ids_sha256="e" * 64)
            if (features, partition) == ("default", 1):
                record.update(altered or {})
            directory = artifacts / f"workspace-shard-{features}-{partition}-{RUN_ID}-{RUN_ATTEMPT}"
            directory.mkdir(parents=True, exist_ok=True)
            (directory / "workspace-shard.json").write_text(json.dumps(record))

    def queue_gate(self):
        candidate = self.context(self.group(), "merge_group")
        return self.cli("gate", self.group(), "merge_group", needs=self.needs(candidate))

    def test_successful_aggregate_requires_every_shard(self):
        for missing in [(("default", gate.PARTITIONS),), (("default", gate.PARTITIONS), ("all", gate.PARTITIONS))]:
            with self.subTest(missing=missing):
                self.write_shard_artifacts(missing=missing)
                result = self.queue_gate()
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("missing workspace shard", result.stderr)

    def test_partial_rerun_requires_rerunning_all_jobs(self):
        # GitHub can report success for the earlier shards without downloading their evidence.
        result = self.queue_gate()
        self.assertNotEqual(result.returncode, 0, result.stdout)
        report = json.loads(result.stdout)
        self.assertEqual(report["verdict"], "failure")
        self.assertFalse(report["integration_evidence"])
        for diagnostic in (
            "missing workspace shard cells",
            "Shard evidence is bound to the run attempt",
            '"Re-run all jobs" is required',
            '"Re-run failed jobs" can reuse shard results',
        ):
            self.assertIn(diagnostic, result.stderr)
            self.assertIn(diagnostic, report["error"])

    def test_successful_aggregate_rejects_invalid_shard_evidence(self):
        for altered, error in [
            ({"executed_count": 2}, "executed_count"),
            ({"selected_count": 0, "executed_count": 0}, "selected_count"),
            ({"features": "all"}, "duplicate workspace shard"),
            ({"partition": gate.PARTITIONS + 1}, "unexpected workspace shard"),
            ({"run_id": "124"}, "run_id"),
            ({"run_attempt": "1"}, "run_attempt"),
            ({"head_sha": self.head}, "head_sha"),
            ({"selected_test_ids_sha256": "wrong"}, "digest"),
        ]:
            with self.subTest(altered=altered):
                self.write_shard_artifacts(altered=altered)
                result = self.queue_gate()
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn(error, result.stderr)
        self.write_shard_artifacts(extra=[("other", 1)])
        result = self.queue_gate()
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("unexpected workspace shard", result.stderr)

    def test_gate_checks_declared_matrix_even_with_every_shard_artifact(self):
        for matrix in [
            f'{{"features": ["default", "all"], "partition": {PARTITIONS[:-1]}}}',
            f'{{"features": ["default", "all"], "partition": {PARTITIONS + PARTITIONS[-1:]}}}',
            f'{{"features": ["default", "all"], "partition": {PARTITIONS}, "exclude": []}}',
        ]:
            with self.subTest(matrix=matrix):
                path = ".github/workflows/ci.yml"
                text = WORKFLOW.read_text()
                start = text.index("      matrix:", text.index("\n  rust-workspace-shards:\n"))
                end = text.index("    env:", start)
                self.write(path, text[:start] + f"      matrix: {matrix}\n" + text[end:])
                self.candidate = self.save("change the workflow matrix")
                self.write_shard_artifacts()
                candidate = self.context(self.group(), "merge_group")
                result = self.cli("gate", self.group(), "merge_group", needs=self.needs(candidate))
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("workflow matrix", result.stderr)

    def test_missing_or_unknown_inventory_and_results_are_refused(self):
        candidate = self.context()
        needs = self.needs(candidate)
        for bad in [{}, [], None, needs | {"new-job": {"result": "success"}},
                    {key: value for key, value in needs.items() if key != "preflight"},
                    needs | {"preflight": {}}, needs | {"preflight": None}]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.evaluate(candidate, bad, "0")

    def test_missing_stale_and_contradictory_outputs_are_refused_even_with_success(self):
        candidate = self.context()
        needs = self.needs(candidate)
        for job in ["repo-version-guards", "versions", "claude-versions"]:
            for key in needs[job]["outputs"]:
                for value in [None, "", "contradiction"]:
                    bad = copy.deepcopy(needs)
                    bad[job]["outputs"][key] = value
                    with self.subTest(job=job, key=key, value=value), self.assertRaises(ValueError):
                        self.evaluate(candidate, bad, "0")
        bad = copy.deepcopy(needs)
        bad["repo-version-guards"]["outputs"]["tip"] = self.initial
        with self.assertRaises(ValueError):
            self.evaluate(candidate, bad, "0")
        needs["publish-readiness"]["result"] = "success"
        needs["repo-version-guards"]["outputs"]["version_changed"] = "1"
        with self.assertRaises(ValueError):
            self.evaluate(candidate, needs, "0")

    def test_malformed_candidate_pointers_are_refused_even_with_successful_jobs(self):
        for agent, name, bad in [("codex", "min_supported", ""),
                                 ("codex", "latest_validated", "none"),
                                 ("claude_code", "latest_validated", " nonsense ")]:
            self.write("cli_manifests/codex/min_supported.txt", "0.60.0\n")
            self.write("cli_manifests/codex/latest_validated.txt", "0.61.0\n")
            self.write("cli_manifests/claude_code/latest_validated.txt", "2.1.29\n")
            self.write(f"cli_manifests/{agent}/{name}.txt", bad + "\n")
            self.candidate = self.save("bad pointer")
            candidate = self.context(self.group(), "merge_group")
            needs = self.needs(candidate)
            with self.subTest(agent=agent, name=name), self.assertRaises(ValueError):
                self.evaluate(candidate, needs, "0")

    def test_changed_version_requires_changelog_and_readiness_success(self):
        self.write("VERSION", "1.1.0\n")
        self.candidate = self.save("version without changelog")
        candidate = self.context(self.group(), "merge_group")
        with self.assertRaises(ValueError):
            gate.version_change(self.root, "merge_group", self.group(), candidate)
        self.write("CHANGELOG.md", "release notes\n")
        self.candidate = self.save("changelog")
        candidate = self.context(self.group(), "merge_group")
        changed = gate.version_change(self.root, "merge_group", self.group(), candidate)
        self.assertEqual(changed, "1")
        needs = self.needs(candidate)
        needs["repo-version-guards"]["outputs"]["version_changed"] = changed
        with self.assertRaises(ValueError):
            self.evaluate(candidate, needs, changed)
        needs["publish-readiness"]["result"] = "success"
        self.assertEqual(self.evaluate(candidate, needs, changed), {})

    def test_identical_independent_bumps_use_integration_range_and_preserve_main(self):
        for branch in ["new-base", "new-head"]:
            self.git("checkout", "-qb", branch, self.initial)
            self.write("VERSION", "1.1.0\n")
            self.write("CHANGELOG.md", "same release notes\n")
            if branch == "new-head":
                self.write("other-feature", "unrelated\n")
            revision = self.save("same bump")
            if branch == "new-base":
                self.base = revision
            else:
                self.head = revision
        self.git("checkout", "-q", "new-base")
        self.git("merge", "-q", "--no-ff", "new-head", "-m", "same bump merge")
        self.candidate = self.git("rev-parse", "HEAD")
        self.event["pull_request"]["base"]["sha"] = self.base
        self.event["pull_request"]["head"]["sha"] = self.head
        for name, event in [("pull_request", self.event), ("merge_group", self.group())]:
            candidate = self.context(event, name)
            changed = gate.version_change(self.root, name, event, candidate)
            self.assertEqual(changed, "0")
            self.assertIn("publish-readiness", self.evaluate(candidate, self.needs(candidate), changed))
        event = copy.deepcopy(self.event)
        event["pull_request"]["base"]["ref"] = "main"
        candidate = self.context(event)
        self.assertEqual(gate.version_change(self.root, "pull_request", event, candidate), "1")
        for before, changed in [(self.initial, "1"), (self.base, "0"), ("0" * 40, "0"), (None, "0")]:
            candidate = self.context({}, "push")
            self.assertEqual(gate.version_change(self.root, "push", {"before": before}, candidate), changed)
        candidate = self.context({}, "workflow_dispatch")
        self.assertEqual(gate.version_change(self.root, "workflow_dispatch", {}, candidate), "0")

    def cli(self, mode, event=None, name="pull_request", needs=None):
        event_file = self.runtime / "event.json"
        event_file.write_text(json.dumps(self.event if event is None else event))
        env = os.environ | {
            "GITHUB_EVENT_NAME": name, "GITHUB_EVENT_PATH": str(event_file),
            "GITHUB_SHA": self.candidate, "GITHUB_OUTPUT": str(self.runtime / "outputs"),
            "GITHUB_STEP_SUMMARY": str(self.runtime / "summary.md"),
            "GITHUB_REPOSITORY": "example/repo", "GITHUB_RUN_ID": "123", "GITHUB_RUN_ATTEMPT": "2",
            "RUNNER_TEMP": str(self.runtime),
            "CI_NEEDS": json.dumps(needs),
        }
        return subprocess.run([sys.executable, gate.__file__, mode], cwd=self.root,
                              env=env, capture_output=True, text=True)

    def test_cli_emits_bound_outputs_and_gate_summary_and_fails_on_errors(self):
        candidate = self.context()
        needs = self.needs(candidate)
        version = self.cli("version")
        self.assertEqual(version.returncode, 0, version.stderr)
        outputs = dict(line.split("=", 1) for line in (self.runtime / "outputs").read_text().splitlines())
        self.assertEqual(outputs, {"candidate": self.candidate, "tip": self.base, "version_changed": "0"})
        self.write_shard_artifacts()
        result = self.cli("gate", needs=needs)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual((report["verdict"], report["candidate"], report["tip"]),
                         ("success", self.candidate, self.base))
        self.assertEqual((report["verdict_scope"], report["integration_evidence"]),
                         (gate.PR_ADMISSION, False))
        self.assertEqual((report["repository"], report["run_id"], report["run_attempt"]),
                         ("example/repo", "123", "2"))
        self.assertEqual(report["tree"], self.git("rev-parse", "HEAD^{tree}"))
        self.assertEqual(len(report["evaluator_sha256"]), 64)
        self.assertIn('"verdict": "success"', (self.runtime / "summary.md").read_text())
        needs["preflight"]["result"] = "cancelled"
        result = self.cli("gate", needs=needs)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(json.loads(result.stdout)["verdict"], "failure")
        self.assertIn("preflight", result.stderr)
        self.assertNotIn("Traceback", result.stderr)
        result = self.queue_gate()
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual((report["verdict"], report["verdict_scope"], report["integration_evidence"]),
                         ("success", gate.STAGING_INTEGRATION, True))
        result = self.cli("tip", self.group(), "merge_group")
        self.assertEqual((result.returncode, result.stdout.strip()), (0, self.base), result.stderr)
        result = self.cli("gate", {}, "workflow_dispatch", needs=None)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Non-staging", result.stdout)


if __name__ == "__main__":
    unittest.main()
