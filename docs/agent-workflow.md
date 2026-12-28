# How an agent is checked, updated and published

This page is the whole workflow. It runs on one computer, and a person only approves. Two commands do the work:

| Command | What it does |
|---|---|
| `agent check` | Runs the agent's real CLI against a fake model server and reports the 13 rows of the [support checklist](specs/agent-support-checklist.md) |
| `agent update` | Gets a version of the CLI, records it, runs all checks, and starts Codex to repair what fails |

Neither talks to a model provider for the agent under test, and neither pushes anything. Only the Codex that repairs
our code uses a real model.

## 1. Check

```sh
cargo run -p xtask -- agent check codex
cargo run -p xtask -- agent check claude_code
```

This downloads the pinned version once, compares it with its pinned checksum, and runs it. Each row passes, passes
with an exception, or fails. An exception has a reason and is listed in the checklist under "Not claimed"; only a
maintainer can add one. The check covers the system it runs on, so run it on Linux and on a Mac.

## 2. Update

```sh
cargo run -p xtask -- agent update codex --version <version>
```

A new version is recorded on Linux first. The command works in a copy of the repo on a new local branch. It pins the
version's checksums, records its commands and output, writes the reports and support tables, and runs the checks. When
one fails, it starts `codex exec` with the instructions in
[`.claude/skills/update-agent/SKILL.md`](../.claude/skills/update-agent/SKILL.md), then checks again.

It ends with a one-page summary. If the run changed anything, that is on a local branch
`agent-update/<agent>-<version>`. If the checks do not pass, the version is not marked as supported there, and
`--continue` goes on from that branch. `--help` lists the limits you can set.

To find a new version, look at the CLI's own releases: `openai/codex` on GitHub, and the `stable` tag of
`@anthropic-ai/claude-code` on npm. Nothing in this repo watches for them.

## 3. Approve

Read the summary, which is also the commit's text. Look first at changes to existing tests, at new settings, and at
what no longer works as before. Run `agent check` on a Mac from the same branch. Then open a pull request to
`staging`. CI runs all tests on Linux. It runs the Codex wrapper's tests with the
pinned Codex too, but only checks that the pinned Claude Code starts.

## 4. Publish

A release goes from `staging` to `main`. See the [release guide](crates-io-release.md).

## What is committed for a version

Below `cli_manifests/<agent>/`:

| File | What it holds |
|---|---|
| `artifacts.lock.json` | The checksums of each version's downloads |
| `snapshots/<version>/` | The commands and flags the CLI has, per system |
| `reports/<version>/` | Which of them our wrapper covers |
| `versions/<version>.json`, `pointers/`, `latest_validated.txt` | Which version is validated, and where |

What the CLI printed is in `crates/xtask/tests/recordings/<agent>/<version>/`. The
[support table](specs/unified-agent-api/support-matrix.md) and the
[capability table](specs/unified-agent-api/capability-matrix.md) are generated:

```sh
cargo run -p xtask -- support-matrix
cargo run -p xtask -- capability-matrix
```

`make preflight` checks that they are up to date and runs all tests. CI also checks each manifest folder, which you
can do with `cargo run -p xtask -- manifest-validate --root cli_manifests/<agent>`.

## A new agent

There is no command for this yet. The [onboarding charter](specs/cli-agent-onboarding-charter.md) says what a new
agent needs, and it is supported when `agent check` passes for it.
