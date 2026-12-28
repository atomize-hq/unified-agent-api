# Codex Streaming Exec Contract (v1)

Status: **Normative**  
Scope: live streaming via `codex::CodexClient::stream_exec*` / `stream_resume*` / `stream_fork*`

## Normative language

This document uses RFC 2119-style requirement keywords (`MUST`, `MUST NOT`, `SHOULD`).

## Purpose

Define a **zero-ambiguity** contract for the Codex crate’s *live streaming* APIs,
specifically around:

- when runtime driver tasks begin executing
- how `timeout` is interpreted for streaming handles
- how termination is requested and observed

This contract is intentionally scoped to the `codex` crate’s streaming runtime behavior. It does
not define cross-backend universal semantics; see `docs/specs/unified-agent-api/run-protocol-spec.md`
for the `agent_api` run lifecycle rules.

## `agent_api.config.model.v1` mapping (pinned)

The model-selection extension key is owned by:

- `docs/specs/unified-agent-api/extensions-spec.md`

When `extensions["agent_api.config.model.v1"]` is accepted for a Codex exec, resume or fork run, the
Codex streaming wrapper MUST:

- emit exactly one `--model <trimmed-id>` pair,
- use the effective trimmed model id from the universal extension contract, and
- omit `--model` entirely when the key is absent.

Placement rules (pinned):

- The pair MUST appear after any wrapper-owned CLI overrides have been applied.
- The pair MUST appear before capability-guarded `--add-dir` emission.
- Resume and fork runs MUST preserve the same effective model id that a fresh exec run would emit; the
  wrapper MUST NOT silently drop an accepted model id on `stream_resume` or `stream_fork`.

Verification linkage (pinned):

- The SEAM-3 Codex mapping verification plan MUST include an argv-layout assertion proving these
  placement rules end to end:
  wrapper-owned CLI overrides first, then exactly one `--model <trimmed-id>` pair, then any accepted
  capability-guarded `--add-dir` emission.
- That verification MUST cover both fresh exec and resume flows so a resume-specific reordering or
  omission cannot drift from the normative contract.

Exclusion rules (pinned):

- This key MUST NOT, by itself, authorize any additional Codex CLI override beyond `--model`.
- Runtime rejection of the accepted model id remains backend-owned and MUST follow the safe
  `AgentWrapperError::Backend` translation requirements from
  `docs/specs/unified-agent-api/extensions-spec.md`.

Runtime rejection parity (pinned):

- If an accepted `agent_api.config.model.v1` value is rejected after the Codex streaming wrapper
  has already returned a run handle and the consumer-visible events stream is still open, the
  driver MUST emit exactly one terminal `AgentWrapperEventKind::Error` event carrying the same
  safe/redacted `message` that later appears in
  `AgentWrapperError::Backend { message }`, then close the stream.
- The completion error payload and the terminal error event MUST therefore carry byte-for-byte
  identical safe/redacted text for the rejection so downstream orchestrators can compare them
  deterministically.
- This event/completion parity requirement is owned by
  `docs/specs/unified-agent-api/extensions-spec.md`
  (`agent_api.config.model.v1`, "Runtime rejection behavior (v1, normative)").

## Effort, safety level, project switch and custom settings (pinned)

- `agent_api.config.effort.v1` is passed as `--config model_reasoning_effort="<word>"`. Through the shared
  API the wrapper MUST NOT add an effort, reasoning summary or verbosity of its own.
- `agent_api.exec.safety_level.v1` sets the approval policy to `never`. `full_access` is passed as
  `--sandbox danger-full-access`. The other two are passed as a permission profile, see "Safety levels and
  saved rules".
- `docs/specs/codex-custom-settings-contract.md` owns the rest. The lookup of the last session MUST get the
  same settings as the run that follows it.

## Safety levels and saved rules (pinned)

Codex saves rules in `rules/*.rules` in its home, in a trusted project and in `/etc/codex`. With `--sandbox`, a
command whose every part an allow rule matches runs **outside** the sandbox, also with `read-only`.

The safety levels `read_only` and `workspace_write` MUST keep such a command inside, on new, resumed and forked
runs. In the codex crate `CodexClientBuilder::enforce_sandbox(true)` does this for `stream_exec*`,
`stream_resume*` and `stream_fork*`, the custody methods included. Other methods of a client with this option
that could run the model MUST fail.

**What the run gets**, in place of `--sandbox`, as the last two `--config`:

```text
--config default_permissions="unified_agent_api"
--config permissions.unified_agent_api={ extends = ":read-only", filesystem = { "/unified-agent-api/no-such-path" = "deny" } }
```

- `workspace_write` extends `:workspace`. Codex keeps a command inside when the profile denies some path. That
  path does not exist, so nothing else changes. Codex does not document this effect.
- Extra folders stay `--add-dir`. With `read_only` they are not writable, as before.
- For `workspace_write` a `sandbox_workspace_write` that the run would read still counts, the user's own above
  all. Its `writable_roots`, `network_access`, `exclude_slash_tmp` and `exclude_tmpdir_env_var` go into the
  profile, as Codex reads them only for `--sandbox`.
- With the crate's `ignore_user_config` the run gets nothing from the user's settings, and what they hid of the
  computer's settings counts again. The user's rules are still read, and still do not open the sandbox.
- Commands see `CODEX_PERMISSION_PROFILE` in their environment. Access is otherwise the same as with
  `--sandbox`: working folder, `.git`, `.codex`, `.agents`, `/tmp`, `$TMPDIR`, home and network.

**The question before the run.** One `codex app-server`, a process of the run with the same settings, folder and
environment, is sent `config/read` (with `includeLayers`), `configRequirements/read` and `hooks/list`. It opens no
session.
`codex app-server` has no option to ignore the user's settings, so for `ignore_user_config` the wrapper MUST leave
the layer of type `user` out of the answer and join the others itself. The run MUST fail with
`the sandbox cannot be enforced: <reason>` (`NotStarted`), and MUST NOT fall back to `--sandbox`, when:

- an administrator's `allowed_sandbox_modes` lacks the mode, or `allowed_permission_profiles` is set and does not
  allow `unified_agent_api`. Codex would put a profile that rules can open in its place. An administrator can
  allow the profile by that name;
- the effective profile is not exactly the one above, because a managed setting sets `default_permissions`, or
  a managed setting, the user or a trusted project sets a profile of the same name;
- a project sets a profile of the same name, or for `workspace-write` `sandbox_workspace_write`, and it cannot be
  told whether the run would read it. That is so when nobody has decided about trust in the project: a run that
  may write then trusts it by itself, after the question. It is always so with `ignore_user_config`, as the run
  does not know whom the user trusts. Setting `projects` decides it, except with `ignore_user_config`;
- `sandbox_workspace_write` has a setting that is not named above, or Codex does not answer, or not in time.

The crate also refuses, before any program: a sandbox mode other than these two, an approval policy other than
`never`, `approve_for_me`, `full_auto`, the bypass option, `--profile`, `--remote`, `--worktree`, and a caller's
own `default_permissions`, `permissions`, `profile`, `sandbox_mode` or `sandbox_workspace_write`. The shared API
refuses these settings already, see `codex-custom-settings-contract.md`. It has no `ignore_user_config`, and it
always says whether the project is trusted.

**Approval hooks.** Codex asks a trusted `PermissionRequest` hook about the tools of MCP servers, also with the
approval policy `never`, and runs a tool that it would refuse. So the wrapper MUST turn off each such hook that is on,
with `--config hooks.state={...}`. It repeats the other entries of the user's `hooks.state`, because Codex takes only
the last one. The run MUST fail as above when an administrator set the hook, as it cannot be turned off. With
`CodexClientBuilder::approval_hooks(true)`, which is `agent_api.exec.approval_hooks.v1`, all of them stay on.

**Tools of MCP servers.** With the approval policy `never`, Codex runs a tool only when its server says that it just
reads, or says that it is neither destructive nor open to the world. A `default_tools_approval_mode` or
`approval_mode` of `approve`, below `mcp_servers`, `apps` or `plugins`, lets every tool run. At a chosen level the
wrapper MUST set each such saved value back to `auto` for the run, with `--config`. It leaves out layers that do not
count, and fails the run as above when it cannot tell for a project, or when an administrator set the value, as that
cannot be taken back. Values that the host gave the crate itself stay. Without a level the saved ones count.

**A plugin can approve the tools of its own servers**, in a file that Codex does not show with its settings. At a chosen
level the wrapper MUST turn off each such plugin for the run, with its skills. It reads the JSON files of every plugin in
`plugins/cache` of the folder that Codex names as its home, and in doubt it turns the plugin off.

**Time limits.** The question may take 30 seconds. In the crate the client's own limit counts for it when that is
shorter and not zero, and the run then gets the client's own in full. A question that takes longer is stopped, and
the run MUST fail as above and not with `Timeout`, so that the caller knows that no run was started. A time limit
of the shared API covers the question and the run together. When it ends during the question, the run is `TimedOut`
as always.

**What is covered:** commands the model runs with Codex's `exec_command` tool, those of its sub-agents
included. `apply_patch` never took an allow rule into account, and stays inside too.

**What is not:**

- MCP servers, `notify`, hooks and sign-in commands. They run outside the sandbox at every level.
- Runs without a safety level, with `backend.codex.exec.sandbox_mode`, with `full_access` or with external
  sandbox. They ask nothing and are started as before, so allow rules count for the first two.
- A setting that changes between the question and the run.

Rules that forbid a command hold everywhere. `agent check codex` tests allow and forbid rules on all three kinds
of run, and the access, with and without the user's settings.

What an administrator sets was tested by hand with 0.156.1 on Linux, from `config.toml`, `managed_config.toml` and
`requirements.toml` in `/etc/codex`, at both levels and with an allow rule. Codex turns a `sandbox_mode` in
`managed_config.toml` into a limit, also next to a `requirements.toml` that allows every mode, so
`allowedSandboxModes` tells of it. Settings from a cloud account or from macOS device management were not tested.

## The sandbox is started once before a run (pinned)

Without `bwrap`, or where it is not allowed to work, every command of the model fails and Codex still ends as a
success. So the shared API MUST start the sandbox before every run that has one, on Linux and macOS, with
`codex --version` in it:

```text
codex sandbox --config sandbox_mode="workspace-write" -- <codex> --version
```

On macOS it is `/usr/bin/true` in place of `<codex> --version`: a caller's `codex` can be a script that writes
something, and the sandbox would refuse that.

- It is a process of the run, in the run's folder and environment. It may take 30 seconds. A time limit of the
  caller covers it and the run together.
- When it fails, the run fails with `codex backend error: the sandbox cannot start: <reason>` (`NotStarted`). The
  reason says that `bwrap` is missing (package `bubblewrap`) or that macOS refused to start it, or it has the first
  line that `bwrap` itself printed.
  Codex's other words can hold a setting, so they are not passed on.
- With `agent_api.exec.sandbox_unavailable.v1` = `run_without_sandbox` the run then gets `--sandbox danger-full-access`,
  and a warning event.
- On Windows nothing is started and the run goes on as before. Nobody tested Codex's sandbox there.

## Failures Codex reports itself (pinned)

- A stream `error`, an error item (started, updated or completed) and a failed item of no known tool
  kind each become one `AgentWrapperEventKind::Error` event on channel `error` with the fixed
  `message` `"codex stream error (details redacted)"`. Codex's own message and code MUST NOT be
  passed on.
- What the backend concludes from such a failure (a missing session, a rejected model or folder) MUST
  be decided from the original before it is redacted.
- When Codex exits badly, the backend MUST first read everything it printed, and then fail the run. The
  last `error` or `turn.failed` decides the reason. An earlier one is a failure Codex got over:

  | Reason | What Codex 0.156.1 says | `message` |
  |---|---|---|
  | `SignIn` | `401 Unauthorized`, or that the user has to sign in again | `"codex backend error: sign-in refused (details redacted)"` |
  | `UsageLimit` | `hit your usage limit`, or `Quota exceeded` | `"codex backend error: usage limit reached (details redacted)"` |
  | `RejectedModel` | `model_not_found` | `"model rejected by runtime"` |
  | `Crashed` | Nothing: it was killed, or reported no failure and every line could be read | `"codex exited non-zero: <status> (stderr redacted)"` |
  | `Other` | Anything else | the same |

  Codex sends no code here, so the text decides. `agent check codex` compares it with the real program.

## A line nobody can read (pinned)

A line that is no text, no JSON or has no `type` becomes one Error event and adds one to `lost_events`.
Reading goes on with the next line, and the final answer and usage are kept. If the lost line was
`thread.started` or `turn.started`, later events do not say what they belong to: they arrive as `Unknown`,
and `usage` is `None`.

## Token usage (pinned)

`turn.completed` carries `usage` with `input_tokens`, `cached_input_tokens`, `output_tokens` and
`reasoning_output_tokens`. They become `AgentWrapperCompletion.usage`, and it is `None` when one is missing.
Codex counts the whole session here and says nothing of what it held before. A new session therefore covers
`Run`, and a resumed or forked one covers `Session`: the counts of a fork include those of the session it
began with. The tokens of sub-agents are not included.

## `agent_api.exec.add_dirs.v1` mapping (pinned)

The add-dir extension key is owned by:

- `docs/specs/unified-agent-api/extensions-spec.md`

When `extensions["agent_api.exec.add_dirs.v1"]` is accepted for a Codex exec, resume or fork run, the
Codex streaming wrapper MUST:

- emit one repeated `--add-dir <dir>` pair per normalized unique directory,
- preserve the normalized unique directory order from the universal extension contract, and
- omit `--add-dir` entirely when the key is absent.

Placement rules (pinned):

- For `stream_exec*`, `stream_resume*` and `stream_fork*`, the effective argv layout for accepted model/add-dir
  inputs MUST remain: wrapper-owned CLI overrides first, then exactly one `--model <trimmed-id>`
  pair when present, then repeated `--add-dir <dir>` pairs when present.
- Any accepted `--model <trimmed-id>` pair MUST appear before the first emitted `--add-dir`.
- The wrapper MUST NOT reorder the normalized directory list while emitting the repeated pairs.
- Fresh exec, resume and fork runs MUST emit the same effective repeated `--add-dir <dir>` sequence for
  the same normalized directory list; the wrapper MUST NOT silently drop accepted directories on
  `stream_resume` or `stream_fork`.

Exclusion rules (pinned):

- This key MUST NOT, by itself, authorize any additional Codex CLI override beyond the repeated
  `--add-dir` pairs.
- Runtime rejection of the accepted directory list remains backend-owned and MUST follow the safe
  `AgentWrapperError::Backend` translation requirements from
  `docs/specs/unified-agent-api/extensions-spec.md`.

## Forks (pinned)

A fork is one `codex exec`, like a new or a resumed run. `CodexClient::stream_fork_with_env_overrides_custody`
starts it with the same process owner as `stream_exec_with_env_overrides_custody` and
`stream_resume_with_env_overrides_custody`. The shared API adds the lookup for the last session, and nothing else.

**The command.** `exec fork` itself takes neither `--sandbox` nor `--add-dir`, so every option comes before the
word `fork`:

```text
codex [--config <name>=<value>]... <safety> exec --color never --skip-git-repo-check --json
      [--model <id>] [--add-dir <folder>]... --output-last-message <file> fork <session id> -
```

| What was asked for | `<safety>` |
|---|---|
| nothing | `--ask-for-approval never --sandbox workspace-write` |
| `read_only`, `workspace_write` | `--ask-for-approval never`, and two more `--config`, see "Safety levels and saved rules" |
| `full_access` | `--ask-for-approval never --sandbox danger-full-access` |
| external sandbox | `--dangerously-bypass-approvals-and-sandbox` |

- `--config` comes in this order: `approval_policy="never"` (not with external sandbox), then
  `model_reasoning_effort`, `projects` and the caller's own settings, sorted by name, then the two of the safety
  level. `projects` is always there, and `projects_setting` gives its text, see `codex-custom-settings-contract.md`.
- The prompt goes to stdin with one line break after it.
- A new run is the same command without `fork <session id> -`. A resumed one has `resume` for `fork`.

**Before the run.** The sandbox is started once, unless the run has none. Extra folders make the wrapper ask what this Codex can do: `--version`,
`features list --json`, `features list` and `--help`, each a process of the run. For the last session one
`codex app-server` lists the sessions, as described below for resume. The safety levels `read_only` and
`workspace_write` make it ask one `codex app-server` what applies. Nothing else is started.

**Environment and files.** The process gets the environment of the caller's process, the host's and the
request's values, `CODEX_HOME` when the host set one, and `CODEX_BINARY`. Its working folder is the request's.
`<file>` is a new name in the temporary folder of the caller's process, not of the request. Codex writes the
last answer there and the wrapper does not delete it.

**The new session.**

- `thread.started` is the first event. It names the new session, and the caller gets the session handle with
  it, before the model answers. If Codex reports the session that was to be forked, the run MUST be stopped and
  fail with `codex continued the session instead of forking it`.
- The forked session is not changed and can still be resumed or forked, and so can the new one.
- The fork takes over what was said and nothing else. Folder, safety level and extra folders are those of the
  request. Model and effort are those of the request, then of the host's configuration, then of Codex's
  settings, never those of the forked session.
- An id that names no session fails with `session not found`.
- The shared API takes session ids and nothing else, as they are in the session handle: a UUID in either case,
  as `8-4-4-4-12`, as 32 digits, as `{8-4-4-4-12}` or as `urn:uuid:8-4-4-4-12`. Anything else MUST fail with
  `session not found` before any program starts. Codex takes it for a name a user gave, and `codex exec resume`
  opens a new session and reports success when no session has that name. `codex exec fork` fails then.
- The codex crate passes on what it is given.
- When there is no last session the run fails with `no session found`, and no new one is started.

**The end.** Time limit, cancellation, settlement and process observations are those of a new run. With a
lookup, its process is reported before the run's own.

`agent check codex` runs all its checks of a new run with forks too.

## Runtime semantics (v1, pinned)

### Spawn + driver start (pinned)

When a `codex::CodexClient` streaming method (e.g. `stream_exec`, `stream_resume`,
`stream_exec_with_env_overrides`) returns `Ok(...)`, the wrapper MUST:

- have already spawned the underlying `codex exec --json ...` process (or equivalent), and
- have started the internal driver tasks responsible for:
  - reading stdout (JSONL) and producing the typed event stream, and
  - waiting for process exit and producing the completion outcome.

Critically: starting and driving those tasks MUST NOT depend on the consumer polling/awaiting the
returned `completion` future.

Rationale: downstream orchestrators (e.g. Substrate) commonly drain `events` first and only await
`completion` later. Streaming timeouts and explicit termination must still take effect in that
pattern.

### Internal handoff backpressure (pinned)

If the streaming wrapper inserts an internal task or channel between the Codex event source and the
returned `events` stream, that handoff MUST preserve downstream backpressure.

Concretely:

- the wrapper MUST NOT eagerly drain Codex events into an unbounded in-memory queue ahead of
  consumer polling, and
- slow or absent polling of the returned `events` stream MUST eventually stall upstream event
  forwarding once the bounded handoff is full.

Rationale: live-driver startup is required, but it must remain compatible with the repo’s
bounded-memory posture and the pull-sensitive semantics expected by downstream consumers.

### Timeout semantics (pinned)

`CodexClientBuilder::timeout(...)` MUST be interpreted as a wall-clock bound on the streaming run
starting at handle creation time.

Concretely:

- The timeout countdown MUST start no later than the moment the streaming method returns `Ok(...)`.
- The timeout MUST NOT be delayed until the consumer first polls/awaits `completion`.

If the timeout triggers, the wrapper MUST request best-effort termination of the underlying child
process (e.g., via kill-on-drop and/or an explicit kill request).

### Output held open by others (pinned)

A process that Codex started and left behind can keep Codex's stdout or stderr open. Once Codex has exited,
the wrapper MUST read what is in the pipes and then wait at most one second for their end. It MUST NOT cut
off anything Codex wrote, however slowly the consumer reads.

### Explicit termination semantics (pinned)

For streaming entrypoints that expose a termination handle (e.g., `ExecStreamControl`):

- `ExecTerminationHandle::request_termination()` MUST be idempotent and best-effort.
- A termination request MUST be observed by the streaming driver regardless of whether the consumer
  is polling/awaiting `completion`.
- Once termination is requested, the wrapper MUST request best-effort termination of the underlying
  child process.
- On Linux and macOS the wrapper MUST interrupt Codex first (`SIGINT`), and kill it when it has not ended five
  seconds later. This holds for a time limit and a dropped run too. Commands that Codex runs end with it on
  Linux. On macOS they go on without it, and Codex 0.156.1 ends them itself only when it is interrupted. When
  Codex crashes or is killed by others there, they are left behind.
- If the consumer continues polling `events`, the `events` stream SHOULD reach finality (`None`)
  once the underlying process has been terminated and stdout has been fully observed/closed.

## Notes / non-goals

- This contract does not require that `completion` implies the `events` stream has been fully
  drained by the consumer.
- This contract does not supersede the universal `agent_api` completion gating rules (DR-0012);
  `agent_api` is responsible for enforcing those semantics at the universal boundary.


## Unified adapter approval intent on pinned Codex 0.156.1

**Every run of the shared API is one `codex exec`**, whether it starts, resumes or forks a session. No other way
to run Codex exists there, and no run waits for a person. Before anything starts, the adapter MUST refuse with
`InvalidRequest`:

- `agent_api.exec.non_interactive=false`: `agent_api.exec.non_interactive must be true: a codex run cannot ask
  for approval`. Absent means `true`;
- `backend.codex.exec.approval_policy` with any value but `"never"`: `backend.codex.exec.approval_policy must be
  "never": a codex run cannot ask for approval`. What was sent is not repeated.

Exec gets the root option `--ask-for-approval never` and the explicit `--config 'approval_policy="never"'`. The
latter preserves Never even when native AutoReview configuration removes exec's headless default. The
configured reviewer is unchanged. An external sandbox run keeps its own validation, opt-in and warning, and
MUST NOT receive conflicting approval overrides.

A resume or fork always names a session id. Codex 0.156.1 answers `exec resume --last`
with a new session, and reports success, when no session matches. So for selector `last` the adapter
first runs one owned `codex app-server` with the run's binary, home, environment and working
directory, selects the last session of that directory as
[the app-server contract](codex-app-server-jsonrpc-contract.md) says, ends that process, and then starts
`codex exec --json resume <id> -`, or the same with `fork`. A listed session whose own `cwd` is another
directory, or missing, is never selected. If a resuming exec then reports another session, the run is
stopped and fails with `codex resumed a different session`. Codex names a session by a UUID, takes it in any
case, without hyphens, in braces or as `urn:uuid:`, and reports one spelling; those are the same session. The lookup starts no session and changes
no setting. Without a match the run fails with `no session found` and exec is never started. If the
lookup itself fails, which includes exiting badly, so does the run; it MUST NOT fall back to `--last`.
An id that is blank or starts with `-`, from the lookup or from the caller, MUST NOT reach exec,
which could read it as an option. A Codex without `thread/list`
therefore cannot resume `last`. One time limit covers every run as a whole, counted from the caller's
request: the test of the sandbox, the checks that extra folders need, the lookup, the start of exec and exec
itself. Nothing begins once it has passed, and whatever was running is gone before the timeout is reported.
Cancellation stops the
lookup, and process observations report its process before the one that starts the sandbox, and that one before the run's own. An id that names no
session, including one that disappears after the lookup, is recognised by Codex's `no rollout found`
as well as by its earlier wording.
