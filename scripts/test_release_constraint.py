from __future__ import annotations

import argparse
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import publish_crates
import release_constraint
import validate_publish_versions

REPO = Path(__file__).resolve().parents[1]
CONSTRAINT = {
    "schema": "release-constraint-v1",
    "published_version": "0.3.7",
    "minimum_next_version": "0.4.0",
    "reason": "breaking changes since 0.3.7",
}


class ReleaseConstraintTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)

    def tearDown(self):
        self.temp.cleanup()

    def write(self, value):
        text = value if isinstance(value, str) else json.dumps(value)
        (self.root / release_constraint.FILE).write_text(text, encoding="utf-8")

    def test_published_version_and_versions_at_or_above_the_minimum_pass(self):
        self.write(CONSTRAINT)
        for version in ["0.3.7", "0.4.0", "0.4.0-rc.1", "0.4.1", "1.0.0"]:
            with self.subTest(version=version):
                self.assertIsNone(release_constraint.violation(self.root, version))

    def test_other_versions_below_the_minimum_are_refused(self):
        self.write(CONSTRAINT)
        for version in ["0.3.8", "0.3.6", "0.2.0", "0.3.7-rc.1", "0.3.7+build", "0.3.99"]:
            with self.subTest(version=version):
                refused = release_constraint.violation(self.root, version)
                self.assertIn("must be at least 0.4.0", refused)

    def test_missing_constraint_allows_any_version(self):
        self.assertIsNone(release_constraint.violation(self.root, "0.3.8"))

    def test_malformed_constraints_and_versions_are_refused(self):
        cases = [
            "not json",
            [],
            {**CONSTRAINT, "schema": "release-constraint-v2"},
            {key: value for key, value in CONSTRAINT.items() if key != "reason"},
            {**CONSTRAINT, "extra": 1},
            {**CONSTRAINT, "reason": " "},
            {**CONSTRAINT, "published_version": "0.3"},
            {**CONSTRAINT, "minimum_next_version": "v0.4.0"},
            {**CONSTRAINT, "published_version": "0.4.0"},
            {**CONSTRAINT, "minimum_next_version": "0.4.0-01"},
            {**CONSTRAINT, "minimum_next_version": "0.4.0-rc..1"},
            {**CONSTRAINT, "minimum_next_version": "0.4.0+build."},
            {**CONSTRAINT, "minimum_next_version": f"{2**64}.0.0"},
            '["release-constraint-v1", "0.3.7", "0.4.0", "x"]',
        ]
        for value in cases:
            with self.subTest(value=value):
                self.write(value)
                with self.assertRaises(ValueError):
                    release_constraint.violation(self.root, "0.4.0")
        self.write(CONSTRAINT)
        for version in ["0.4", "0.4.0-01", "0.4.0-rc..1", "0.4.0+build.", "v0.4.0"]:
            with self.subTest(version=version), self.assertRaises(ValueError):
                release_constraint.violation(self.root, version)

    def test_duplicate_keys_are_refused_even_when_last_wins_would_pass(self):
        self.write('{"schema": "release-constraint-v1", "published_version": "0.3.6", '
                   '"published_version": "0.3.7", "minimum_next_version": "0.4.0", "reason": "x"}')
        with self.assertRaisesRegex(ValueError, "duplicate keys"):
            release_constraint.violation(self.root, "0.3.7")

    def test_committed_constraint_if_any_is_valid_and_allows_the_current_version(self):
        # Retiring the constraint removes the file; the repository then has no constraint.
        version = (REPO / "VERSION").read_text(encoding="utf-8").strip()
        release_constraint.load(REPO)
        self.assertIsNone(release_constraint.violation(REPO, version))


class EnforcementTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        (self.root / release_constraint.FILE).write_text(json.dumps(CONSTRAINT), encoding="utf-8")

    def tearDown(self):
        self.temp.cleanup()

    def validate(self, version):
        argv = ["validate_publish_versions.py", "--root", str(self.root)]
        empty = {"workspace_members": [], "packages": []}
        with (patch.object(validate_publish_versions.sys, "argv", argv),
              patch.object(validate_publish_versions, "load_root_version", return_value=version),
              patch.object(validate_publish_versions, "load_metadata", return_value=empty),
              patch.object(validate_publish_versions.sys, "stderr") as stderr):
            return validate_publish_versions.main(), "".join(
                call.args[0] for call in stderr.write.call_args_list)

    def test_version_validation_refuses_a_constrained_version(self):
        status, stderr = self.validate("0.3.8")
        self.assertEqual(status, 1)
        self.assertIn("must be at least 0.4.0", stderr)
        self.assertEqual(self.validate("0.3.7")[0], 0)
        self.assertEqual(self.validate("0.4.0")[0], 0)

    def args(self, version, mode):
        return argparse.Namespace(
            root=str(self.root), release_version=version, plan=mode == "plan",
            execute=mode == "execute", registry_url="https://crates.invalid",
            poll_attempts=1, poll_interval_seconds=0,
        )

    def test_planned_and_executed_publication_refuse_before_registry_access(self):
        for mode in ["plan", "execute"]:
            with self.subTest(mode=mode), \
                 patch.object(publish_crates, "workspace_root", side_effect=lambda root: root), \
                 patch.object(publish_crates, "load_publishable_packages",
                              side_effect=AssertionError("planned a refused release")), \
                 patch.object(publish_crates, "RegistryClient",
                              side_effect=AssertionError("contacted the registry")):
                with self.assertRaisesRegex(ValueError, "must be at least 0.4.0"):
                    publish_crates.execute(self.args("0.3.8", mode))

    def test_allowed_versions_proceed_to_planning(self):
        for version in ["0.3.7", "0.4.0"]:
            with self.subTest(version=version), \
                 patch.object(publish_crates, "workspace_root", side_effect=lambda root: root), \
                 patch.object(publish_crates, "load_publishable_packages",
                              side_effect=LookupError("reached planning")):
                with self.assertRaisesRegex(LookupError, "reached planning"):
                    publish_crates.execute(self.args(version, "execute"))

    def test_member_directory_resolves_the_workspace_constraint(self):
        member = self.root / "crates" / "member"
        member.mkdir(parents=True)
        metadata = {"workspace_root": str(self.root)}
        with patch.object(publish_crates, "load_metadata", return_value=metadata), \
             patch.object(publish_crates, "RegistryClient",
                          side_effect=AssertionError("contacted the registry")):
            args = self.args("0.3.8", "plan")
            args.root = str(member)
            with self.assertRaisesRegex(ValueError, "must be at least 0.4.0"):
                publish_crates.execute(args)

    def planned(self, *strategies):
        return [
            publish_crates.PlannedPublish(
                package=publish_crates.WorkspacePackage(
                    name=f"crate-{index}", version="0.3.7", manifest_path=self.root,
                    workspace_order=index, internal_dependencies=()),
                strategy=strategy)
            for index, strategy in enumerate(strategies)
        ]

    def test_published_version_only_reruns_its_existing_release(self):
        skip, publish = publish_crates.PublishStrategy.SKIP, publish_crates.PublishStrategy.PUBLISH_WITH_TOKEN
        for mode in ["plan", "execute"]:
            with self.subTest(mode=mode), \
                 patch.object(publish_crates, "workspace_root", side_effect=lambda root: root), \
                 patch.object(publish_crates, "load_publishable_packages", return_value=[]), \
                 patch.object(publish_crates, "RegistryClient"), \
                 patch.object(publish_crates, "plan_publish_actions",
                              return_value=self.planned(skip, publish)), \
                 patch.object(publish_crates, "publish_package",
                              side_effect=AssertionError("published a new package")):
                with self.assertRaisesRegex(ValueError, "crate-1 would be newly published"):
                    publish_crates.execute(self.args("0.3.7", mode))
        with patch.object(publish_crates, "workspace_root", side_effect=lambda root: root), \
             patch.object(publish_crates, "load_publishable_packages", return_value=[]), \
             patch.object(publish_crates, "RegistryClient"), \
             patch.object(publish_crates, "plan_publish_actions",
                          return_value=self.planned(skip, skip)), \
             patch("builtins.print"):
            self.assertEqual(publish_crates.execute(self.args("0.3.7", "execute")), 0)


if __name__ == "__main__":
    unittest.main()
