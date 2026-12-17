import copy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from xml.etree import ElementTree

import ci_test_partition as partition


class TestPartitionFilter(unittest.TestCase):
    def setUp(self):
        matches = {"filter-match": {"status": "matches"}}
        self.assignments = [[["library", f"tests::case_{index}"]] for index in range(5)]
        self.inventory = {"rust-suites": {
            "library": {"testcases": {f"tests::case_{index}": matches for index in range(5)}},
            "library::integration": {"testcases": {"tests::case_0": matches}},
        }}

    def test_exact_binary_and_name_selection_with_complement(self):
        filters = []
        for number in range(1, 6):
            with self.subTest(number=number):
                filterset, selected = partition.partition_selection(
                    number, self.assignments, self.inventory,
                )
                name = f"tests::case_{number - 1}"
                self.assertEqual(filterset, f"(binary_id(=library) & test(={name}))")
                self.assertEqual(selected, {("library", name)})
                filters.append(filterset)
        filterset, selected = partition.partition_selection(6, self.assignments, self.inventory)
        self.assertEqual(filterset, f"not ({' | '.join(filters)})")
        self.assertEqual(selected, {("library::integration", "tests::case_0")})

    def test_missing_or_ignored_assignment_fails_even_in_another_cell(self):
        tests = self.inventory["rust-suites"]["library"]["testcases"]
        tests["tests::case_4"] = {"filter-match": {"status": "mismatch", "reason": "ignored"}}
        with self.assertRaisesRegex(ValueError, "assigned test missing or not runnable"):
            partition.partition_selection(1, self.assignments, self.inventory)
        del tests["tests::case_4"]
        with self.assertRaisesRegex(ValueError, "assigned test missing or not runnable"):
            partition.partition_selection(6, self.assignments, self.inventory)

    def test_duplicate_assignments_fail_within_and_across_partitions(self):
        for number in (0, 1):
            with self.subTest(number=number):
                pair = self.assignments[0][0]
                self.assignments[number].append(pair)
                with self.assertRaisesRegex(ValueError, "test assigned twice"):
                    partition.partition_selection(6, self.assignments, self.inventory)
                self.assignments[number].pop()

    def test_empty_explicit_partition_and_empty_complement_fail(self):
        del self.inventory["rust-suites"]["library::integration"]
        with self.assertRaisesRegex(ValueError, "partition 6 has no runnable tests"):
            partition.partition_selection(6, self.assignments, self.inventory)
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
            ("store", {"dir": "different-target"}),
        ]:
            with self.subTest(key=key), self.assertRaises(ValueError):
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
                  patch.object(partition.sys, "argv", ["ci_test_partition.py", "record", "all", "6"])):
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
                            self.assertEqual((record["features"], record["partition"]), ("all", 6))
