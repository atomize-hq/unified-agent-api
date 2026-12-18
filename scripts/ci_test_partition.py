#!/usr/bin/env python3
"""Validate the CI runner, select one partition, and record its verified run."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import sys
from xml.etree import ElementTree

try:
    import tomllib
except ModuleNotFoundError:  # Match the repository's Python 3.10 fallback.
    import tomli as tomllib


CONFIG = Path(__file__).resolve().parents[1] / ".config"
JUNIT = Path("target/nextest/ci/junit.xml")
COMPLEMENT = 10
# Keep the explicit entries literal nextest equality matchers.
NAME = re.compile(r"[A-Za-z0-9_:./-]+")


def validate_runner(config, environ):
    profiles = config.get("profile")
    profile = profiles.get("ci") if isinstance(profiles, dict) else None
    if not isinstance(profile, dict) or config != {"profile": {"ci": profile}} or set(profile) != {
        "fail-fast", "retries", "slow-timeout", "junit",
    }:
        raise ValueError("unsupported nextest config; only the allowlisted CI profile is permitted")
    if (profile["fail-fast"] is not False
            or type(profile["retries"]) is not int or profile["retries"] != 0
            or not isinstance(profile["slow-timeout"], str)
            or profile["junit"] != {"path": "junit.xml"}):
        raise ValueError("invalid nextest CI profile settings")
    overrides = sorted(name for name in environ if name.startswith("NEXTEST_")
                       or re.fullmatch(r"CARGO_TARGET_.+_RUNNER", name))
    if overrides:
        raise ValueError(f"unsupported runner environment: {', '.join(overrides)}")


def validate_cargo_runners(root, environ):
    config_dirs = [directory / ".cargo" for directory in (root, *root.parents)]
    cargo_home = environ.get("CARGO_HOME")
    config_dirs.append(root / cargo_home if cargo_home else Path.home() / ".cargo")
    for directory in config_dirs:
        # Cargo and nextest prefer the extensionless file when both names exist.
        for filename in ("config", "config.toml"):
            path = directory / filename
            try:
                with path.open("rb") as file:
                    config = tomllib.load(file)
            except FileNotFoundError:
                continue
            targets = config.get("target", {})
            if not isinstance(targets, dict):
                raise ValueError(f"{path}: Cargo target settings must be a table")
            for target, settings in targets.items():
                if isinstance(settings, dict) and "runner" in settings:
                    raise ValueError(f"{path}: unsupported Cargo target runner in target.{target}")
            break


def partition_selection(partition, assignments, inventory):
    if not isinstance(assignments, list) or len(assignments) != COMPLEMENT - 1:
        raise ValueError(f"expected {COMPLEMENT - 1} ordered lists of explicit test assignments")

    runnable = {
        (binary, name)
        for binary, suite in inventory["rust-suites"].items()
        for name, test in suite["testcases"].items()
        if test["filter-match"]["status"] == "matches"
    }
    assigned = set()
    explicit = set()
    matchers = []
    for number, tests in enumerate(assignments, 1):
        if not isinstance(tests, list):
            raise ValueError(f"partition {number} must be a list of test assignments")
        for pair in tests:
            if not isinstance(pair, list) or len(pair) != 2 or not all(
                isinstance(value, str) and NAME.fullmatch(value) for value in pair
            ):
                raise ValueError(f"invalid binary-id/test-name pair in partition {number}: {pair!r}")
            binary, name = pair
            test = (binary, name)
            if test in assigned:
                raise ValueError(f"test assigned twice: {binary} {name}")
            if test not in runnable:
                raise ValueError(f"assigned test missing or not runnable: {binary} {name}")
            assigned.add(test)
            if partition == number:
                explicit.add(test)
            if partition in (number, COMPLEMENT):
                matchers.append(f"(binary_id(={binary}) & test(={name}))")

    selected = runnable - assigned if partition == COMPLEMENT else explicit
    if not selected:
        raise ValueError(f"partition {partition} has no runnable tests")
    filterset = " | ".join(matchers)
    if partition == COMPLEMENT:
        filterset = f"not ({filterset})"
    return filterset, selected


def junit_inventory(root):
    if root.tag != "testsuites":
        raise ValueError("expected a nextest JUnit testsuites report")
    passed = set()
    for suite in root.findall("testsuite"):
        for case in suite.findall("testcase"):
            binary, name = case.get("classname"), case.get("name")
            if not binary or not name or binary != suite.get("name"):
                raise ValueError("invalid JUnit test identity")
            if any(child.tag not in ("system-out", "system-err") for child in case):
                raise ValueError(f"JUnit test did not pass: {binary} {name}")
            if (binary, name) in passed:
                raise ValueError(f"duplicate JUnit test: {binary} {name}")
            passed.add((binary, name))
    if not passed:
        raise ValueError("JUnit report contains no passed tests")
    return passed


def selection_summary(test_ids):
    encoded = json.dumps(sorted(test_ids), separators=(",", ":")).encode("utf-8")
    return {"selected_count": len(test_ids), "selected_test_ids_sha256": hashlib.sha256(encoded).hexdigest()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("validate")
    select = commands.add_parser("select")
    select.add_argument("partition", type=int, choices=range(1, COMPLEMENT + 1))
    record = commands.add_parser("record")
    record.add_argument("features", choices=("default", "all"))
    record.add_argument("partition", type=int, choices=range(1, COMPLEMENT + 1))
    args = parser.parse_args()
    try:
        if args.command == "validate":
            validate_runner(tomllib.loads((CONFIG / "nextest.toml").read_text(encoding="utf-8")), os.environ)
            validate_cargo_runners(Path.cwd(), os.environ)
            return
        runtime = Path(os.environ["RUNNER_TEMP"])
        selection_path = runtime / "workspace-shard-selection.json"
        if args.command == "select":
            assignments = json.loads((CONFIG / "ci-test-partitions.json").read_text(encoding="utf-8"))
            filterset, selected = partition_selection(args.partition, assignments, json.load(sys.stdin))
            selection_path.write_text(json.dumps(selection_summary(selected)), encoding="utf-8")
            print(filterset)
            return
        selection = json.loads(selection_path.read_text(encoding="utf-8"))
        executed = junit_inventory(ElementTree.parse(JUNIT).getroot())
        if len(executed) != selection["selected_count"]:
            raise ValueError(f"JUnit passed {len(executed)} tests, expected {selection['selected_count']}")
        if selection_summary(executed) != selection:
            raise ValueError("JUnit test identities differ from the selected partition")
        payload = selection | {
            "schema": "workspace-shard-v1",
            "head_sha": os.environ["GITHUB_SHA"],
            "run_id": os.environ["GITHUB_RUN_ID"],
            "run_attempt": os.environ["GITHUB_RUN_ATTEMPT"],
            "features": args.features,
            "partition": args.partition,
            "executed_count": len(executed),
        }
        (runtime / "workspace-shard.json").write_text(json.dumps(payload) + "\n", encoding="utf-8")
    except (OSError, ValueError, KeyError, TypeError, ElementTree.ParseError) as error:
        parser.exit(1, f"CI test partition {args.command}: {error}\n")


if __name__ == "__main__":
    main()
