#!/usr/bin/env python3
"""Validate a workspace nextest inventory from stdin and print one CI filterset."""

import argparse
import json
from pathlib import Path
import re
import sys


PARTITIONS = Path(__file__).resolve().parents[1] / ".config/ci-test-partitions.json"
COMPLEMENT = 6
# Keep the explicit entries literal nextest equality matchers.
NAME = re.compile(r"[A-Za-z0-9_:./-]+")


def partition_filter(partition, assignments, inventory):
    if not isinstance(assignments, list) or len(assignments) != COMPLEMENT - 1:
        raise ValueError("expected five ordered lists of explicit test assignments")

    runnable = {
        (binary, name)
        for binary, suite in inventory["rust-suites"].items()
        for name, test in suite["testcases"].items()
        if test["filter-match"]["status"] == "matches"
    }
    assigned = set()
    selected = []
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
            if partition in (number, COMPLEMENT):
                selected.append(f"(binary_id(={binary}) & test(={name}))")

    if not (runnable - assigned if partition == COMPLEMENT else selected):
        raise ValueError(f"partition {partition} has no runnable tests")
    filterset = " | ".join(selected)
    return f"not ({filterset})" if partition == COMPLEMENT else filterset


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("partition", type=int, choices=range(1, COMPLEMENT + 1))
    args = parser.parse_args()
    try:
        assignments = json.loads(PARTITIONS.read_text(encoding="utf-8"))
        print(partition_filter(args.partition, assignments, json.load(sys.stdin)))
    except (OSError, ValueError, KeyError, TypeError) as error:
        parser.exit(1, f"CI test partition {args.partition}: {error}\n")


if __name__ == "__main__":
    main()
