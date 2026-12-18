#!/usr/bin/env python3
"""Enforce the repository's machine-readable release constraint.

`release-constraint.json` at the workspace root records the last published version and the
lowest version the next publication may use. A release version passes when it equals the
published version (ordinary development and idempotent publish reruns) or when its
MAJOR.MINOR.PATCH core is at least the minimum. Anything else would publish an incompatible
change under a compatible version number. Without the file there is no constraint; a
malformed file (unknown, missing or duplicate keys, invalid semver) refuses every version.
`crates/xtask/src/release_constraint.rs` enforces the same rule for `xtask version-bump`.
"""

from __future__ import annotations

import json
from pathlib import Path
import re

FILE = "release-constraint.json"
SCHEMA = "release-constraint-v1"
KEYS = {"schema", "published_version", "minimum_next_version", "reason"}
_IDENT = r"(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
# Semantic Versioning 2.0.0, as accepted by the Rust `semver` crate.
SEMVER = re.compile(
    r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    rf"(?:-{_IDENT}(?:\.{_IDENT})*)?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?",
    re.ASCII,
)
U64_MAX = 2**64 - 1


def core(version: str) -> tuple[int, int, int]:
    match = SEMVER.fullmatch(version) if isinstance(version, str) else None
    if match is None or any(int(part) > U64_MAX for part in match.groups()):
        raise ValueError(f"invalid semver version {version!r}")
    return tuple(int(part) for part in match.groups())


def _unique(pairs):
    keys = [key for key, _ in pairs]
    if len(keys) != len(set(keys)):
        raise ValueError(f"{FILE} has duplicate keys")
    return dict(pairs)


def load(root: Path) -> dict | None:
    path = Path(root) / FILE
    try:
        text = path.read_text(encoding="utf-8")
    except FileNotFoundError:
        return None
    data = json.loads(text, object_pairs_hook=_unique)
    if not isinstance(data, dict) or set(data) != KEYS or data["schema"] != SCHEMA:
        raise ValueError(f"{FILE} must be a {SCHEMA} object with exactly {sorted(KEYS)}")
    if not isinstance(data["reason"], str) or not data["reason"].strip():
        raise ValueError(f"{FILE} reason must be a nonempty string")
    if core(data["published_version"]) >= core(data["minimum_next_version"]):
        raise ValueError(f"{FILE} minimum_next_version must exceed published_version")
    return data


def violation(root: Path, version: str) -> str | None:
    """Returns why `version` may not be released, or None when it may."""
    constraint = load(root)
    if constraint is None:
        return None
    core(version)
    if version == constraint["published_version"]:
        return None
    if core(version) >= core(constraint["minimum_next_version"]):
        return None
    return (
        f"release version {version} is not allowed by {FILE}: the next publication after "
        f"{constraint['published_version']} must be at least "
        f"{constraint['minimum_next_version']} ({constraint['reason']})"
    )
