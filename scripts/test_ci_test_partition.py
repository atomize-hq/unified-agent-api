import copy
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from xml.etree import ElementTree

import ci_test_partition as partition


LAST = partition.COMPLEMENT - 1


class TestGovernedPartitionCount(unittest.TestCase):
    def test_selector_and_gate_agree_on_ten_partitions(self):
        import check_staging_integration as gate

        self.assertEqual((partition.COMPLEMENT, gate.PARTITIONS), (10, 10))
        assignments = json.loads((partition.CONFIG / "ci-test-partitions.json").read_text())
        self.assertEqual(len(assignments), 9)


class TestPartitionFilter(unittest.TestCase):
    def setUp(self):
        matches = {"filter-match": {"status": "matches"}}
        self.assignments = [[["library", f"tests::case_{index}"]] for index in range(LAST)]
        self.inventory = {"rust-suites": {
            "library": {"testcases": {f"tests::case_{index}": matches for index in range(LAST)}},
            "library::integration": {"testcases": {"tests::case_0": matches}},
        }}

    def test_exact_binary_and_name_selection_with_complement(self):
        filters = []
        for number in range(1, partition.COMPLEMENT):
            with self.subTest(number=number):
                filterset, selected = partition.partition_selection(
                    number, self.assignments, self.inventory,
                )
                name = f"tests::case_{number - 1}"
                self.assertEqual(filterset, f"(binary_id(=library) & test(={name}))")
                self.assertEqual(selected, {("library", name)})
                filters.append(filterset)
        filterset, selected = partition.partition_selection(partition.COMPLEMENT, self.assignments, self.inventory)
        self.assertEqual(filterset, f"not ({' | '.join(filters)})")
        self.assertEqual(selected, {("library::integration", "tests::case_0")})

    def test_missing_or_ignored_assignment_fails_even_in_another_cell(self):
        tests = self.inventory["rust-suites"]["library"]["testcases"]
        tests[f"tests::case_{LAST - 1}"] = {"filter-match": {"status": "mismatch", "reason": "ignored"}}
        with self.assertRaisesRegex(ValueError, "assigned test missing or not runnable"):
            partition.partition_selection(1, self.assignments, self.inventory)
        del tests[f"tests::case_{LAST - 1}"]
        with self.assertRaisesRegex(ValueError, "assigned test missing or not runnable"):
            partition.partition_selection(partition.COMPLEMENT, self.assignments, self.inventory)

    def test_duplicate_assignments_fail_within_and_across_partitions(self):
        for number in (0, 1):
            with self.subTest(number=number):
                pair = self.assignments[0][0]
                self.assignments[number].append(pair)
                with self.assertRaisesRegex(ValueError, "test assigned twice"):
                    partition.partition_selection(partition.COMPLEMENT, self.assignments, self.inventory)
                self.assignments[number].pop()

    def test_empty_explicit_partition_and_empty_complement_fail(self):
        del self.inventory["rust-suites"]["library::integration"]
        with self.assertRaisesRegex(ValueError, f"partition {partition.COMPLEMENT} has no runnable tests"):
            partition.partition_selection(partition.COMPLEMENT, self.assignments, self.inventory)
        self.assignments[0].clear()
        with self.assertRaisesRegex(ValueError, "partition 1 has no runnable tests"):
            partition.partition_selection(1, self.assignments, self.inventory)


class TestRunnerConfiguration(unittest.TestCase):
    def setUp(self):
        self.config = {"profile": {"ci": {
            "fail-fast": False, "retries": 0, "slow-timeout": "60s",
            "junit": {"path": "junit.xml"},
        }}}

    def test_ci_profile_allows_the_reviewed_settings(self):
        partition.validate_runner(self.config, {"CI": "true", "CARGO_TARGET_DIR": "target"})

    def test_ci_profile_rejects_unreviewed_top_level_and_profile_settings(self):
        for key, value in [
            ("test-groups", {"limited": {"max-threads": 1}}),
            ("script", {"setup": {"wrapper": {"command": "wrapper"}}}),
            ("scripts", {
                "setup": {"fixture": {"command": "fixture"}},
                "wrapper": {"wrapper": {"command": "wrapper", "target-runner": "within-wrapper"}},
            }),
            ("target-runner", "wrapper"),
            ("store", {"dir": "different-target"}),
        ]:
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                partition.validate_runner(self.config | {key: value}, {})
        for name in ("default", "other"):
            config = copy.deepcopy(self.config)
            config["profile"][name] = {"run-extra-args": ["--skip", ""]}
            with self.subTest(name=name), self.assertRaises(ValueError):
                partition.validate_runner(config, {})

    def test_ci_profile_rejects_harness_selection_and_unsafe_settings(self):
        for key, value in [
            ("run-extra-args", ["--skip", ""]),
            ("default-filter", "none()"),
            ("overrides", [{"filter": "all()", "run-extra-args": ["--skip", ""]}]),
            ("scripts", [{"filter": "all()", "setup": "wrapper"}]),
            ("scripts", [{"filter": "all()", "run-wrapper": "wrapper"}]),
            ("retries", 1),
            ("retries", False),
            ("junit", {"path": "other.xml"}),
        ]:
            config = copy.deepcopy(self.config)
            config["profile"]["ci"][key] = value
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                partition.validate_runner(config, {})

    def test_runner_rejects_environment_overrides(self):
        for key, value in [
            ("NEXTEST_PROFILE", "other"),
            ("NEXTEST_RETRIES", "5"),
            ("NEXTEST_USER_CONFIG_FILE", "other.toml"),
            ("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER", "wrapper"),
        ]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                partition.validate_runner(self.config, {key: value})


class TestCargoRunnerConfiguration(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.directory = Path(temporary.name)
        self.workspace = self.directory / "workspace"
        self.workspace.mkdir()
        self.cargo_home = self.directory / "cargo-home"

    def write(self, path, contents):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents, encoding="utf-8")

    def validate(self):
        return subprocess.run(
            [sys.executable, partition.__file__, "validate"], cwd=self.workspace,
            env=os.environ | {"CARGO_HOME": str(self.cargo_home)},
            capture_output=True, text=True,
        )

    def test_rejects_runners_in_both_cargo_config_formats(self):
        for filename in ("config.toml", "config"):
            path = self.workspace / ".cargo" / filename
            for target, runner in [
                ("x86_64-unknown-linux-gnu", '"wrapper"'),
                ("'cfg(unix)'", '["wrapper", "--arg"]'),
            ]:
                with self.subTest(filename=filename, target=target):
                    self.write(path, f"[target.{target}]\nrunner = {runner}\n")
                    result = self.validate()
                    self.assertEqual(result.returncode, 1, result.stderr)
                    self.assertIn("unsupported Cargo target runner", result.stderr)
                    self.assertIn(str(path), result.stderr)
            path.unlink()

    def test_rejects_inherited_cargo_runners(self):
        for directory in (self.directory / ".cargo", self.cargo_home):
            with self.subTest(directory=directory):
                path = directory / "config.toml"
                self.write(path, 'target.aarch64-unknown-linux-gnu.runner = "wrapper"\n')
                result = self.validate()
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn(str(path), result.stderr)
                path.unlink()

    def test_allows_benign_settings_and_uses_cargo_filename_precedence(self):
        cargo = self.workspace / ".cargo"
        self.write(cargo / "config.toml", """
            [build]
            target-dir = "target"
            [target.'cfg(unix)']
            rustflags = ["-C", "debuginfo=1"]
            [env]
            CI_FIXTURE = "runner"
        """)
        result = self.validate()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.write(cargo / "config.toml", 'target."cfg(unix)".runner = "wrapper"\n')
        self.write(cargo / "config", '[target."cfg(unix)"]\nlinker = "cc"\n')
        result = self.validate()
        self.assertEqual(result.returncode, 0, result.stderr)


class TestJUnitInventory(unittest.TestCase):
    def test_passed_testcases_are_identified_by_suite_and_name(self):
        report = ElementTree.fromstring("""
            <testsuites tests="2">
              <testsuite name="library">
                <testcase classname="library" name="tests::case">
                  <system-out>ok</system-out>
                </testcase>
              </testsuite>
              <testsuite name="library::integration">
                <testcase classname="library::integration" name="tests::case"/>
              </testsuite>
            </testsuites>
        """)
        self.assertEqual(partition.junit_inventory(report), {
            ("library", "tests::case"), ("library::integration", "tests::case"),
        })

    def test_skips_failures_and_other_non_success_statuses_are_rejected(self):
        for status in ("skipped", "failure", "error", "rerunFailure"):
            report = ElementTree.fromstring(f"""
                <testsuites><testsuite name="library">
                  <testcase classname="library" name="tests::case"><{status}/></testcase>
                </testsuite></testsuites>
            """)
            with self.subTest(status=status), self.assertRaises(ValueError):
                partition.junit_inventory(report)

    def test_duplicate_malformed_and_empty_reports_are_rejected(self):
        good_case = '<testcase classname="library" name="tests::case"/>'
        for cases in (
            "", good_case * 2, '<testcase classname="other" name="tests::case"/>',
            '<testcase classname="library"/>', '<testcase name="tests::case"/>',
        ):
            report = ElementTree.fromstring(
                f'<testsuites><testsuite name="library">{cases}</testsuite></testsuites>',
            )
            with self.subTest(cases=cases), self.assertRaises(ValueError):
                partition.junit_inventory(report)
        with self.assertRaises(ValueError):
            partition.junit_inventory(ElementTree.fromstring(
                f'<testsuite name="library">{good_case}</testsuite>',
            ))

    def test_record_requires_the_same_count_and_test_ids_as_the_selection(self):
        with tempfile.TemporaryDirectory() as directory:
            runtime = Path(directory)
            junit = runtime / "junit.xml"
            record_path = runtime / "workspace-shard.json"
            (runtime / "workspace-shard-selection.json").write_text(json.dumps(
                partition.selection_summary({("library", "first"), ("library", "second")}),
            ))
            env = {
                "RUNNER_TEMP": directory, "GITHUB_SHA": "a" * 40,
                "GITHUB_RUN_ID": "123", "GITHUB_RUN_ATTEMPT": "2",
            }
            with (patch.object(partition, "JUNIT", junit), patch.dict(partition.os.environ, env),
                  patch.object(partition.sys, "argv", ["ci_test_partition.py", "record", "all", str(partition.COMPLEMENT)])):
                for names, error in [
                    (["first"], "JUnit passed 1 tests, expected 2"),
                    (["first", "different"], "JUnit test identities differ"),
                    (["second", "first"], None),
                ]:
                    with self.subTest(names=names):
                        cases = "".join(f'<testcase classname="library" name="{name}"/>' for name in names)
                        junit.write_text(
                            f'<testsuites><testsuite name="library">{cases}</testsuite></testsuites>',
                        )
                        if error:
                            with patch.object(partition.sys, "stderr") as stderr, self.assertRaises(SystemExit):
                                partition.main()
                            self.assertIn(error, stderr.write.call_args.args[0])
                            self.assertFalse(record_path.exists())
                        else:
                            partition.main()
                            record = json.loads(record_path.read_text())
                            self.assertEqual((record["selected_count"], record["executed_count"]), (2, 2))
                            self.assertEqual((record["features"], record["partition"]), ("all", partition.COMPLEMENT))
