# Claude Code Session Mapping Contract (v1)

Status: **Normative**  
Scope: concrete `claude --print` spawn/mapping rules for Unified Agent API session semantics
(`agent_api.session.resume.v1`, `agent_api.session.fork.v1`), non-interactive policy
(`agent_api.exec.non_interactive`) and protection (`agent_api.exec.safety_level.v1`,
`agent_api.exec.sandbox_unavailable.v1`, `agent_api.exec.approval_hooks.v1`).

## Normative language

This document uses RFC 2119-style requirement keywords (`MUST`, `MUST NOT`, `SHOULD`).

## Purpose

The Unified Agent API specs define the **backend-neutral** semantics and validation rules for:

- `agent_api.exec.non_interactive` (boolean)
- `agent_api.session.resume.v1` (object)
- `agent_api.session.fork.v1` (object)

This document defines the **Claude Code backend-owned** and testable mapping from those extension
keys into a headless Claude CLI invocation, including the pinned non-interactive behavior and safe
error translation requirements.

Canonical schemas + selection-failure rules are owned by:
- `docs/specs/unified-agent-api/extensions-spec.md`

## CLI surface (pinned)

All session resume/fork mappings MUST use Claude Code headless print mode:

- base tokens: `claude --print --output-format stream-json`
- prompt placement: `PROMPT` is a single positional argv token and MUST be the **final** argv token.

Stream-json verbose requirement (pinned):
- When `--output-format stream-json` is used, the argv MUST include `--verbose`.
- Rationale/evidence: `crates/claude_code` enforces this upstream requirement (it injects `--verbose`
  for stream-json output to avoid a non-zero exit).

## `agent_api.exec.non_interactive` mapping (pinned)

Default policy is owned by `docs/specs/unified-agent-api/extensions-spec.md`:
`agent_api.exec.non_interactive` defaults to `true`.

When `agent_api.exec.non_interactive == true`, the Claude backend MUST:

- include `--permission-mode <MODE>` in argv, with the mode that "Protection of a run" gives, and
- MUST NOT fall back to an interactive invocation if the CLI rejects this flag/value.

Print mode never asks a person. What the mode and the rules do not allow is refused to the model.

If the CLI exits non-zero due to rejecting the pinned non-interactive flag/value, the backend MUST
fail the run as `AgentWrapperError::Backend { message }` with a safe/redacted `message` (MUST NOT
embed raw backend output).

## Protection of a run (pinned)

What is said here about Claude Code was tested with 2.1.274 on Linux, except where it says otherwise.
`docs/specs/unified-agent-api/extensions-spec.md` owns the options.

### What the run gets

| Asked for | `--permission-mode` | Sandbox | Managed settings |
|---|---|---|---|
| no level | `acceptEdits` | on | none |
| `workspace_write` | `acceptEdits` | on | yes |
| `read_only` | `dontAsk` | on | yes, stricter |
| `full_access`, external sandbox, or no sandbox and `run_without_sandbox` | `bypassPermissions` | off | none |

- **The sandbox** is set in `--settings`: it fails when it is unavailable, no command may leave it, its file
  rules stay on, and on macOS commands may not send Apple events.
- **Without a level** the tools `Bash`, `Read`, `Skill` and `WebSearch` are allowed with `--allowedTools`, and the
  user's own rules count beside them.
- **With a level** the same tools are allowed in `--managed-settings`, and only the rules there count
  (`allowManagedPermissionRulesOnly`). So no allow rule of the user, the project or a skill opens anything.
  Claude Code drops the rules that forbid something or ask too, so the backend MUST copy those of the user and of a
  trusted project into the managed settings.
- **`read_only`** forbids `Edit`, `Write` and `NotebookEdit`. Every folder that the sandbox would leave open is
  named and closed: the working folder, extra folders, those of the user's settings, and those Claude Code always
  opens. An `Edit(<path>)` rule of the user opens that folder for commands, and in a linked worktree Claude Code opens
  the main repository, so these are closed too. No network rule of the user counts. Claude Code gets a temporary
  folder of the run's own, where commands can write, and those of its other sessions are closed. **It has only a
  fixed list of tools** (`--tools`), because others write without a question and outside the sandbox
  (`EnterWorktree`, `CronCreate`), and a new version can bring more. Sub-agents
  MUST do their work at every level, those that the user defined too, with the limits of the run. One gets no copy of the
  project: a hook of the run refuses it. Where the user turned all hooks off, or an administrator has settings of their
  own that are merged with the run's, nothing would refuse it, and there are no sub-agents instead. The run MUST go on.
  The hook is in the run's own plugin: Claude Code 2.1.352 takes `hooks` and `disableAllHooks` out of
  `--managed-settings`, so the backend MUST NOT rely on them there.
- **At `read_only` the open folders must lie apart, on Linux.** When one lies inside another and both hold or are the
  working folder, Claude Code's sandbox cannot start any command, and the run would still end as a success. An extra
  folder of the request inside the working folder, or around it, is left out: it can be read anyway. Where the user's
  settings open such a folder, for example with `Edit(src/**)`, or the working folder is the user's home, the run MUST
  fail (`NotStarted`) and name both.
- **The model writes no notes for later sessions** with its file tools, neither the project's memory nor that of an
  agent, whether there is a level or not. They are in the user's settings folder, or where `autoMemoryDirectory` or the
  variables `CLAUDE_COWORK_MEMORY_PATH_OVERRIDE` and `CLAUDE_CODE_REMOTE_MEMORY_DIR` say. The backend MUST forbid each of
  these folders, by its name and by its name without links.
- `WebFetch` is not allowed at any of them. It reaches the network from outside the sandbox.
- Managed settings that an administrator put on the computer replace the run's. The backend MUST read back what
  counts, and fail the run (`NotStarted`) when its own do not.

### Before the run

Each of these is a process of the run, starts no model and no hook, and saves no session. Only the last one starts
MCP servers:

1. **The sandbox is started once** with nothing to do, unless the run has none. Claude Code itself only looks for
   the programs. Where they cannot start a sandbox, every command fails and the run still ends as a success. When
   the user set `sandbox.enableWeakerNestedSandbox`, the weaker way is tried too.
2. **Claude Code is asked for its settings** (`get_settings`), when the run has a sandbox or a custom setting.
   The run MUST fail (`NotStarted`) when a setting of its sandbox or its level does not count.
3. **The user's plugins are listed**, when there is a level, a plugin is on and approval hooks are not allowed.
4. **Claude Code is asked for the tools of its MCP servers** (`mcp_status`), when the run has a sandbox and can have
   an MCP server. See "The tools of MCP servers".

A step may take 30 seconds. A time limit of the caller covers all of them and the run together.

When 2.1.352 reports invalid sandbox settings as a startup result before answering `get_settings`, the
backend MUST report the custom-settings refusal described in `claude-code-custom-settings-contract.md`.

### Empty folders that the sandbox leaves

Where something is missing that the sandbox closes or hides, it makes an empty folder or file there, and leaves it: in the
user's home, also with a separate `claude_home`, `.cache/claude/staging`, `.claude/cache/model-catalog`,
`.claude/child-logs`, `.claude/daemon`, `.claude/debug`, `.claude/file-history`, `.claude/remote`, `.claude/ssh`,
`.claude/telemetry`, `.ssh` and `.gitconfig`; in the working folder `.claude/.cc-writes`; and in the git folder `worktrees`,
also in that of the main repository.

- The backend MUST take away those that were missing before the run started any program, with the folders around them, when
  all processes of the run and their pipes are gone. That holds for a run that failed to start, was cancelled or was dropped
  too, and MUST NOT wait until the caller has read all events.
- It MUST take away only what is empty. What was there before, links, and files with content stay. An empty one of these that
  somebody else makes while a run goes on, or after its program died, cannot be told apart and goes too.
- **It MUST NOT take away anything while another run with the same home, git folder or working folder goes on**: removing a
  folder also takes it out of every sandbox that uses it. The last of such runs removes what was missing before the first of
  them. For that, the runs, also those of other programs, hold a shared `flock` on the home. For the git folder and the working
  folder it is on a file in `/tmp`, as a command of the run may lock those folders itself. The names of what was missing stand
  in a file in `/tmp`, which the last run removes. When a program dies, the next run cleans up for it.
- A run that cannot have the lock within a moment, or does not see the file with the names, because it has a `/tmp` of its own,
  MUST NOT remove anything. Then the empty folders can stay.
- Known limits. Runs with different `/tmp` folders do not see each other in the git folder and in the working folder. A run that
  began while another program kept the home locked for itself is not seen by the others. A command of a run that wants the home
  locked for itself waits for its own run.
- Without the sandbox (`full_access`, an external sandbox, or none on this computer) the backend MUST NOT remove anything:
  there, an empty folder is the work of the agent.

This adds no exception to the side-effects contract. A session that the user started without this library holds no lock.

**Two runs in the same working folder protect it less.** When one ends, Claude Code itself removes the empty files that kept
commands from making new settings there, such as `.claude/settings.json` and `.bashrc`, and that also opens them for a
command of the other run that is still going on. Tested with 2.1.352; Codex 0.156.1 does the same with `.codex`. Runs that
must not trust each other's commands need folders of their own, such as git worktrees. At `read_only` nothing opens.

### When the sandbox cannot start

The message is `the sandbox cannot start: <reason>`, with the reason `NotStarted`. The reason names what is
missing:

- **Linux:** `bwrap` (package `bubblewrap`) and `socat` MUST be there. The path of the temporary folder (`TMPDIR`)
  MUST NOT be longer than 74 bytes, because Claude Code's sandbox makes sockets there.
- **macOS:** `sandbox-exec` is part of the system. It fails when the caller itself runs in a sandbox. At `read_only`,
  `mktemp` fails too when it gets no template: that of macOS does not go by `TMPDIR`, and the folder it uses belongs
  to all of the user's programs. `mktemp "$TMPDIR/x.XXXXXX"` works.
- **Windows: Claude Code has no sandbox.** Every run there is refused, except with `full_access`, with an external
  sandbox, or with `agent_api.exec.sandbox_unavailable.v1` = `run_without_sandbox`.

On Linux the run gets `CLAUDE_CODE_SHELL` with the path of `bash`, unless the caller set it. In `zsh`, Claude Code's
sandbox loses the exit code of a command, and one that failed is a success for the model.

### The tools of MCP servers

Claude Code has no rule for "tools that only read", so the backend asks for the marks first and allows each such
tool by its exact name:

- **The servers start twice**: once for the question, with the settings, folder, environment and project switch
  of the run, and once for the run. **A server that does something each time it starts does it twice.** A run without
  MCP servers, and one with `full_access` or without a sandbox, asks nothing.
- The question's process and its servers MUST be gone before the run starts, also after a time limit, a cancel or
  a dropped run. A server that moved to a process group of its own is found on Linux only.
- It waits up to 10 seconds for servers that are still starting. **One that is late, fails or cannot be told apart
  from another gets none of its tools allowed, and the run goes on.** The wait counts in the run's time limit.
- A tool is allowed when its server says `readOnlyHint: true` and not `destructiveHint: true`. Codex also takes a
  tool without `readOnlyHint` when its server says both `destructiveHint: false` and `openWorldHint: false`. Claude
  Code does not report a `false`, so it refuses that one.
- With a level the user's saved allow rules open no tool. Without a level they do, as they do for commands. Rules
  that forbid a tool, or ask about it, hold with and without a level.
- **The mark is the server's own claim, not a protection**, and the server runs outside the sandbox.
- Claude Code does not end a server that never answered. The one of the run stays when the run ends by itself.

### Approval hooks

`docs/specs/claude-code-custom-settings-contract.md` lists the hooks that count as approval hooks. With a level, and
without `agent_api.exec.approval_hooks.v1`:

- the user's, the project's and those of skills and agents do not run. Ordinary hooks are given back to Claude
  Code in a plugin of the run;
- **a plugin that names such a hook anywhere is turned off for the run, with its skills, agents and MCP servers.**
  So is one whose files cannot be read.

With `agent_api.exec.approval_hooks.v1` they count. At `read_only` Claude Code asks no `PermissionRequest` hook, but a
`PreToolUse` hook that says yes lets a tool of an MCP server run there too. No command left the sandbox.

### Log files of MCP servers

A run that starts MCP servers writes log files to `~/.cache/claude-cli-nodejs/<folder of the run>/mcp-logs-<server>/`,
outside of `claude_home`. Claude Code 2.1.274 has no switch for it. This was accepted on 2026-12-27.

- **Other users of the computer can read them** (mode 644). They hold, as plain text: the steps of the connection, the
  server's address, the names of the tools called, the session id, the working folder, all that a server prints to
  stderr, and the whole error text of a tool that failed.
- They do not hold the prompt, the answer, the arguments of tools or what a tool that worked gave back. A key in the
  address, the `Authorization` header and the values of a server's environment were hidden or not there.
- Claude Code removes those older than its setting `cleanupPeriodDays`, 30 when not set, at most once a day, only in runs
  that last longer than 5 seconds, and only for the folder of that run.
- On Linux a caller can move them with `XDG_CACHE_HOME` in the backend's `env`. **That also moves the caches of the
  commands and MCP servers of the run.** The wrapper does not set it by itself.
- On macOS they are in `~/Library/Caches/claude-cli-nodejs/`. The program's code names no variable for it.

### Other files in the user's home

Claude Code 2.1.274 writes these outside of `claude_home` too, and has no switch for them. They were accepted on
2026-12-27, and nothing else: any other change in the home fails row 11 of `agent check claude_code`. **All of them
come from Claude Code's sandbox**, which the wrapper turns on for a safety level. Without the sandbox none was written.

As soon as a run starts:

- `~/.npm/_logs/<time>-debug-0.log`: logs of npm. Claude Code runs `npm root --global` to look for a helper of its
  sandbox. npm itself keeps the last 10.
- `~/.config/anthropic`: an empty folder.

When the first command of a run starts:

- `~/.claude/bridge-spawn`: an empty folder.
- **One line, `**/.claude/.cc-writes/`, at the end of the user's global git ignore file.** This changes a settings file
  of the user, for all their repositories: git no longer shows folders with that name. The file is the one that
  `core.excludesfile` in the user's git settings names, else `git/ignore` in `XDG_CONFIG_HOME` or `~/.config`, and
  Claude Code makes it when it is missing. The rest of the file stays as it was.
  - It happens only when the working folder is in a git repository, and git does not ignore `.claude/.cc-writes/`
    there yet. So it happens once per user, or twice when two first runs start at the same time.
  - A repository whose own `.gitignore` has the line `.claude/.cc-writes/` does not cause it.

### What a caller should know

- MCP servers, ordinary hooks and sign-in commands run outside the sandbox at every level.
- **With a level, a command that the user keeps out of the sandbox (`sandbox.excludedCommands`) is refused.**
  It would run outside of it, and no setting takes that back.
- At `workspace_write` and without a level, folders and network access in the user's settings still count. A saved
  rule `Edit(<path>)` counts as such a folder. In a linked worktree commands can write in the main repository's
  `.git`, which commits need. On
  macOS, sockets and proxies that the user's settings name stay open at `read_only` too.
- Protection covers the run. A setting that changes while it goes on can still count.

## Token usage

Completion usage MUST cover only this run, including sub-agents, on fresh, resumed and forked sessions.
For 2.1.274, `modelUsage` repeats this run's cumulative counts, so its last result decides.
For 2.1.352, `modelUsage` includes earlier session turns; the backend MUST instead accumulate
`model_usage_since_last_result` across the results of this process. It MUST NOT fall back to session totals
when that field exists but is incomplete. An empty one means that nothing was used. When `result_index` shows that
a result did not arrive, or a line after the last result could not be read, there is no usage.
Counts include cache reads and cache creation in input tokens, and expose cache reads separately. Incomplete counts yield no usage rather than a partial total.

## `agent_api.exec.external_sandbox.v1` mapping (dangerous; pinned)

The external sandbox extension key (`agent_api.exec.external_sandbox.v1`) is owned by the universal
extensions registry (`docs/specs/unified-agent-api/extensions-spec.md`). This section pins the
Claude Code backend-owned CLI mapping when the Claude backend advertises and accepts the key.

When `extensions["agent_api.exec.external_sandbox.v1"] == true`, the Claude backend MUST:

- remain non-interactive (so the `agent_api.exec.non_interactive` mapping still applies), and
- include `--dangerously-skip-permissions` in argv.

Additionally, the backend MUST include `--allow-dangerously-skip-permissions` **iff** the installed
Claude CLI supports that flag.

Deterministic allow-flag preflight requirement (pinned):

- The backend MUST determine allow-flag support pre-spawn and MUST NOT spawn a session and then
  retry with a different argv.
- Pinned strategy:
  - run `claude --help` once per backend instance,
  - parse stdout for the literal token `--allow-dangerously-skip-permissions`, and
  - cache the resulting boolean for subsequent runs.
- If the preflight cannot be performed deterministically (non-zero exit, timeout, missing binary,
  etc.) and the key is requested, the backend MUST fail the run with
  `AgentWrapperError::Backend { message }` using a safe/redacted `message`.
- If that preflight failure is discovered before the backend returns a run handle, it MUST be
  returned directly.
- If that preflight failure is discovered during asynchronous startup after the backend has already
  returned a run handle, it MUST be surfaced through the handle as a terminal
  `AgentWrapperEventKind::Error` event plus the matching completion error, and Claude MUST still
  not spawn a session.

Implementation note (non-normative): keep the `--help` parser a pure function so unit tests can pin
both the allow-flag-supported and allow-flag-not-supported cases without spawning Claude.

## `agent_api.exec.add_dirs.v1` mapping (pinned)

The add-dir extension key is owned by `docs/specs/unified-agent-api/extensions-spec.md`. This
section pins the Claude CLI mapping when the Claude backend advertises and accepts the key.

When `extensions["agent_api.exec.add_dirs.v1"]` is accepted, the Claude backend MUST:

- emit exactly one `--add-dir <DIR...>` argv group,
- include the normalized unique directories in order, and
- keep the group in the root-flags region before the final prompt token.

Placement rules (pinned):

- Fresh run argv MUST contain the following ordered subsequence:

`--print --output-format stream-json [--model ID] [--allowedTools ...] [--permission-mode MODE] [--dangerously-skip-permissions] [--allow-dangerously-skip-permissions] [--add-dir <DIR...>] --verbose -- PROMPT`

- The group MUST appear after any accepted `--model <trimmed-id>` pair.
- The group MUST appear before `--continue`, `--fork-session`, and `--resume`.
- The group MUST appear before the final `--verbose` token that precedes the prompt.
- The backend MUST NOT emit repeated `--add-dir` flags for this key.

Verification requirements (pinned):

- Regression coverage MUST assert fresh-run ordering and the selector-specific ordered subsequences
  below.
- The verification surface MUST fail if the `--add-dir <DIR...>` group drifts to the right of any
  session-selector flag, the final `--verbose` token, or the final prompt token.

Runtime rejection parity (pinned):

- If an accepted `agent_api.exec.add_dirs.v1` value is rejected after the Claude backend has
  already returned a run handle and the consumer-visible events stream is still open, the backend
  MUST:
  - fail the run as `AgentWrapperError::Backend { message }`,
  - use a safe/redacted `message`. Claude Code has no words of its own for a folder it cannot take, so it is
    that of any failed run,
  - emit exactly one terminal `AgentWrapperEventKind::Error` event carrying that same
    safe/redacted `message`, and
  - close the stream after emitting that terminal error event.
- The safe/redacted `message` in the terminal error event MUST exactly match the safe/redacted
  `message` surfaced through the completion error so downstream consumers can compare them
  deterministically.
- The backend MUST NOT classify selector misses (`"no session found"` / `"session not found"`) as
  add-dir runtime rejection.

## `agent_api.config.model.v1` mapping (pinned)

The model-selection extension key is owned by `docs/specs/unified-agent-api/extensions-spec.md`.
This section pins the Claude CLI mapping when the Claude backend advertises and accepts the key.

When `extensions["agent_api.config.model.v1"]` is accepted, the Claude backend MUST:

- emit exactly one `--model <trimmed-id>` pair,
- use the effective trimmed model id from the universal extension contract, and
- omit `--model` entirely when the key is absent.

Placement rules (pinned):

- The pair MUST appear before any `--add-dir` group.
- The pair MUST appear before `--continue`, `--fork-session`, and `--resume`.
- The pair MUST appear before any `--fallback-model` flag/value.
- The pair MUST appear before the final `--verbose` token that precedes the prompt.

Verification requirements (pinned):

- Regression coverage MUST assert this ordering in fresh print argv construction and in the
  resume/fork session argv subsequences defined below.
- The verification surface MUST fail if `--model <trimmed-id>` drifts to the right of the final
  `--verbose` token or any forbidden flag region listed above.

Runtime rejection parity (pinned):

- If an accepted `agent_api.config.model.v1` value is rejected after the Claude backend has already
  returned a run handle and the consumer-visible events stream is still open, the backend MUST:
  - fail the run as `AgentWrapperError::Backend { message }`,
  - emit exactly one terminal `AgentWrapperEventKind::Error` event carrying that same safe/redacted
    `message`, and
  - close the stream after emitting that terminal error event.
- The safe/redacted `message` in the terminal error event MUST exactly match the safe/redacted
  `message` surfaced through the completion error so downstream consumers can compare them
  deterministically.
- This event/completion parity requirement is owned by
  `docs/specs/unified-agent-api/extensions-spec.md`
  (`agent_api.config.model.v1`, "Runtime rejection behavior (v1, normative)").

Implementation note (non-normative): the active verification plan for this contract clause lives in
`.archived/project_management/packs/implemented/agent-api-model-selection/seam-4-claude-code-mapping.md`.

## `agent_api.session.resume.v1` mapping (pinned)

The resume extension key is owned by `docs/specs/unified-agent-api/extensions-spec.md`. This
section pins the Claude CLI mapping.

Let `PROMPT == AgentWrapperRunRequest.prompt` (non-empty after trimming; validated pre-spawn by the
Unified Agent API run protocol).

### selector `"last"`

The backend MUST spawn an argv containing the following **ordered subsequence**:

`--print --output-format stream-json [--model ID] [--allowedTools ...] [--permission-mode MODE] [--add-dir <DIR...>] --continue --verbose -- PROMPT`

### selector `"id"`

Let `ID == extensions["agent_api.session.resume.v1"].id` (non-empty after trimming).

The backend MUST spawn an argv containing the following **ordered subsequence**:

`--print --output-format stream-json [--model ID] [--allowedTools ...] [--permission-mode MODE] [--add-dir <DIR...>] --resume ID --verbose -- PROMPT`

## `agent_api.session.fork.v1` mapping (pinned)

The fork extension key is owned by `docs/specs/unified-agent-api/extensions-spec.md`. This
section pins the Claude CLI mapping.

Let `PROMPT == AgentWrapperRunRequest.prompt` (non-empty after trimming; validated pre-spawn).

### selector `"last"`

The backend MUST spawn an argv containing the following **ordered subsequence**:

`--print --output-format stream-json [--model ID] [--allowedTools ...] [--permission-mode MODE] [--add-dir <DIR...>] --continue --fork-session --verbose -- PROMPT`

### selector `"id"`

Let `ID == extensions["agent_api.session.fork.v1"].id` (non-empty after trimming).

The backend MUST spawn an argv containing the following **ordered subsequence**:

`--print --output-format stream-json [--model ID] [--allowedTools ...] [--permission-mode MODE] [--add-dir <DIR...>] --fork-session --resume ID --verbose -- PROMPT`

## Error translation requirements (pinned)

This contract does not define the complete Claude error taxonomy. It pins the **universal**
translation requirements the Claude backend MUST satisfy.

### Selection failures (resume/fork)

For `agent_api.session.resume.v1` and `agent_api.session.fork.v1`, selection-failure behavior and
pinned safe messages are owned by `docs/specs/unified-agent-api/extensions-spec.md`.

The Claude backend MUST:

- surface selection failures as `AgentWrapperError::Backend { message }` with `message` exactly
  equal to the pinned strings from `extensions-spec.md`:
  - `"no session found"` for `selector == "last"`
  - `"session not found"` for `selector == "id"`
- tell `"session not found"` from the result's `errors`, where Claude Code says
  `No conversation found with session ID: …`, and only for a run that chose that session.
- look for a session itself before it starts `--continue`, because Claude Code starts a new session without a
  word when there is none. It looks for a `.jsonl` file in the project's folder below `projects/` in the
  settings folder. The folder is named after the real path of the working directory, with every character
  that is not an ASCII letter or digit replaced by `-`, cut after 200 with a hash behind it. When there is
  none, nothing is started.
- MUST NOT take a session id from a result: a session that was not found has one there too.
- MUST NOT translate a generic resume/fork failure into the pinned selection-failure messages just
  because the run produced no assistant message.
- MUST NOT embed raw Claude output (stdout/stderr) in error messages or in
  `AgentWrapperEvent.data` / `AgentWrapperCompletion.data`.

### Other backend failures

All other Claude backend failures (spawn failures, parse failures, non-zero exit unrelated to
selection) MUST be surfaced as `AgentWrapperError::Backend { message }` with a safe/redacted
message (MUST NOT embed raw Claude output).

The reason is `NotStarted` when the program could not be started, `TimedOut`, `Cancelled`, or `Crashed` when a
signal ended it. Otherwise it comes from the word in `error` of the last assistant message before a failed
result, never from a text:

| Word | Reason |
|---|---|
| `authentication_failed`, `oauth_org_not_allowed`, `cloud_credential_error` | `SignIn` |
| `rate_limit`, `billing_error` | `UsageLimit` |
| `model_not_found` | `RejectedModel` |
| any other, or none | `Other` |

- The last result of a run decides, also when Claude Code printed several. A run with a failed result has
  failed whatever its exit code was.
- A run that ends without any result has failed, unless a line that nobody could read may have been it.
- The failure is said in exactly one `Error` event, the last one, in the words of the completion error. The
  provider's refusal itself is a `Status` event without its text, which can hold a credential.
