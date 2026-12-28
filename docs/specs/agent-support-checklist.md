# Agent support checklist

Status: **Draft**. It binds nothing until a maintainer approves it.

One list of what "supported" means for every agent. An agent is supported at a version when its real
CLI passes every row, seen from the shared API. `cargo run -p xtask -- agent check <agent>` runs the
pinned CLI against a fake model server on this computer and reports each row. A row that needs a
shared API feature that does not exist yet fails with the reason "missing".

Everything the check reads is what the real CLI printed, with two exceptions. For the unknown events
of row 2 it adds one line of a made-up type to a real run, and for the lost events of row 5 one line
that is no valid JSON, because no CLI can be made to print either. Those lines are never part of a
recording.

A row, or one check of it, may be left out only when the CLI has no such feature, or a maintainer agreed.
Say which. The check still runs and lists it under "Not claimed" with the reason, and never as passed. Its row
says "pass, with an exception".

| # | Area | What must be true |
|---|---|---|
| 1 | Requests | Prompt, folder, model, effort, environment and extra folders reach the CLI, on every way to start a run. Unknown, empty and conflicting requests are refused before launch. The CLI is sent only commands and flags that its version has. |
| 2 | Events | Every event the CLI prints is read, while the run is under way. An unknown event is kept and never breaks a run. In an ordinary run no event is unknown: the check fails and names its type, so that a new CLI version cannot add one unseen. |
| 3 | Tools | The caller always gets every tool call's name and outcome, with call and result paired by id. Inputs and results are off by default. A caller can turn them on for a run, and then gets them with size limits. A message is not a tool. |
| 4 | Text | The final answer appears once, and the completion holds it. Reasoning is kept separate. Events have a size limit. |
| 5 | Result | A run is a plain success only when it succeeded and nothing was lost. A run that finished but lost something says so in its result, and keeps the rest. The completion comes after the last event. |
| 6 | Errors | The caller can tell apart sign-in, usage limit, rejected model, timeout, cancel and crash, by a reason and not by the wording. |
| 7 | Usage | Input and output token counts reach the caller, and say whether earlier runs of the session are in them. |
| 8 | Sessions | Resume by id, resume last and fork work, and return the session's id. A missing session gives a clear error, never a new session. |
| 9 | Safety level | The same request gives the same protection on every agent. The default is protected and never waits for a person. Running unprotected needs the host's opt-in. |
| 10 | Process | Time limits, cancel and cleanup work. No process is left behind. A run has a time limit when the caller sets none. |
| 11 | Side effects | An agent can run without touching the user's normal settings, and neither a project's settings nor its instructions change the run unless the caller turns them on. No secret appears in events or errors. |
| 12 | MCP | List, get, add and remove work where the CLI has them. Changes need the host's opt-in. |
| 13 | Shared API only | All of the above works by naming the agent, without code for that agent. |

## Where the rows come from

| Source | What it asks for | Row |
|---|---|---|
| `feature_rich` profile, in `crates/xtask/src/agent_lifecycle.rs` | Extra folders; external sandbox; MCP; resume and fork; structured tools | 1; 9; 12; 8; 3 |
| Onboarding tiers, in `docs/backlog/uaa-0022-runtime-follow-on-codex-runner.md` | Sessions and a run through the shared API as the least; the richer features as optional | 8, 13; now required where the CLI has them |
| [Onboarding charter](cli-agent-onboarding-charter.md) | Unknown keys refused before launch; no prompts by default; limited sizes; no secrets or raw lines in errors; completion last; unmapped events kept | 1; 9; 4; 11; 5; 2 |
| [Support-depth contract](support-depth-contract.md), dimensions | `R1`, `V1`, `G1`; `E1`; `X1`, `X3`; `X2`; `X4`; `A1` | 1; 6; 11 (sizes: 4); 9, 11; 9; the pinned version and checksum of each run |
| Support-depth contract, templates | `OUT3`; `LC2`; `S1`; `MCP1` | 2, 5; 5, 10; 8; 12 |

## Left out, and why

- **Evidence, receipts, approvals and qualification states.** The check is run again instead.
- **Obligations for commands other than running an agent** (`OUT1`, `OUT2`, `OUT4`, `LC1`, `LC3`,
  `LC4`, `FX1`, `B1`, `N1`, `EX1`). No caller of the shared API can reach those commands. The
  exception is MCP, which has its own row.
- **Backend types stay out of the public API; supported keys are advertised.** The type-leak guard,
  the capability matrix and the `agent_api` tests already check these.
- **Wrapper crate layout, offline parser and test-double rules** of the charter. They describe how a
  wrapper is built, not what a caller gets.
- **Tool contents in an ordinary run.** A maintainer decided that inputs and results are opt-in for
  each run. The request is
  [`agent_api.tools.contents.v1`](unified-agent-api/extensions-spec.md). Row 3 looks for contents with
  the request and checks that they are absent without it.

## Not claimed

| Agent | System | Check | Why |
|---|---|---|---|
| Codex | macOS | Row 10: a crash leaves no process behind | macOS does not end a command when the Codex that started it is gone. The run ends as crashed, and whoever started it has to look for what is left. Time limits, cancel and dropped runs do clean up. On Linux the check has to pass |
| Claude Code | All | Row 11: nothing is added to the user's home | Claude Code writes these with no switch for them: logs of its MCP servers in `~/.cache/claude-cli-nodejs/<folder>/mcp-logs-<server>/` (on macOS below `~/Library/Caches`), logs of npm in `~/.npm/_logs`, the empty folders `~/.config/anthropic` and `~/.claude/bridge-spawn`, and the line `**/.claude/.cc-writes/` in the user's global git ignore file. The user accepted them on 2026-12-27, and nothing else: any other change in the home fails the row, any other change to the git ignore file too. See "Log files of MCP servers" and "Other files in the user's home" in `claude-code-session-mapping-contract.md` |
| Claude Code | macOS | Row 10: a crash leaves no process behind | As for Codex |
| Claude Code | macOS | Row 9: an administrator's settings | On Linux the check gives the real CLI a view of the computer with another `/etc`. On macOS these settings have fixed places that only an administrator can change. Tests with a stand-in cover it |
| Both | macOS | Row 9: a sandbox that cannot start stops the run | A Mac's sandbox is part of the system, and only inside another sandbox does it not start. To try it by hand, put `sandbox-exec -p '(version 1)(allow default)'` before a program that starts a run: the run has to fail with `the sandbox cannot start` |
| Claude Code | macOS | Row 6: a sandbox that cannot start says what is missing | Not run. `socat` and a short `TMPDIR` are needed on Linux only |

## Known traps when fixing

- **Codex 0.156.1 prints two `id` keys in a web search item**, such as `"id":"item_0"` and then
  `"id":"ws_uaa_0_0"`. The started and the completed line hold the same two, on Linux and on a Mac. A
  parser that keeps the last one therefore still pairs them, though its id has another form than that of
  other items. A strict parser refuses the line. See
  `crates/xtask/tests/recordings/codex/0.156.1/run-web-search.jsonl`.

- **Codex promises nothing about the log of a session**, where the text of a file edit comes from. The check
  "file edits: every one has what it wrote" fails when a new version changes it.

- **Two runs in the same working folder open it to each other's commands.** When one ends, Codex takes away the empty
  `.codex` and `.agents`, and Claude Code the empty files below `.claude` and others such as `.bashrc`, which kept commands
  from making new settings there. That also takes them out of the sandbox of the other run. The check "a run that ends
  takes nothing from another one with the same home" therefore gives each run a folder of its own.

## Not checked yet

- Only the computer that runs the check is covered. Its first line names the system.
