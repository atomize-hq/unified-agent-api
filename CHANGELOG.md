# Changelog

All notable changes to the repository-level Unified Agent API release are documented in this file.

This changelog tracks the root `VERSION` file and uses bare semantic versions (`MAJOR.MINOR.PATCH`).

## [Unreleased]

## [0.4.0] - 2026-12-29

### Breaking

This release breaks existing callers on purpose, and there is no compatibility layer. Everything here is relative to
the published 0.3.7 crates (commit `416c0949`). Entries for "users of intermediate Git revisions" concern only
code that was never published.

**Most callers of `unified-agent-api` will notice these first:**

1. Some matches and struct literals no longer compile, see "Code that no longer compiles".
2. A failed run ends in `Err`. A Codex run that exited badly used to end in `Ok` with a failing `status`.
3. A run ends after one hour unless you set another limit.
4. A run is stopped when you drop everything that belongs to it.
5. A project's own settings and instructions, such as `AGENTS.md` and `CLAUDE.md`, are not read unless you ask.
6. Claude Code runs in its sandbox, and needs `bwrap` and `socat` for that on Linux.
7. No run can ask for approval any more, on either agent.
8. **Update the agents together with these crates.** 0.4.0 is made for Codex 0.156.1, and for Claude Code 2.1.352 on
   Linux and 2.1.274 on macOS and Windows. Codex 0.125.0, which 0.3.7 was made for, does not work: on Linux and macOS
   every sandboxed run is refused because the test of the sandbox fails, and forks fail. An older Codex is the first
   thing to rule out when you see `the sandbox cannot start`. Do not answer it with `run_without_sandbox`: the command
   would then run unprotected.

#### Removed backends

- The OpenCode, Gemini CLI and Aider backends are gone, with their
  `opencode`, `gemini_cli` and `aider` features of `unified-agent-api`.
  `unified-agent-api-opencode`, `unified-agent-api-gemini-cli` and
  `unified-agent-api-aider` get no further releases; 0.3.7 stays on crates.io.
  This release publishes four packages instead of seven.

#### `unified-agent-api`

Code that no longer compiles:

- `AgentWrapperError` is `#[non_exhaustive]`. A `match` without a fallback arm fails with `E0004`. Add one, and treat an
  error that you do not know as a failure, with a fixed text. Building its variants works as before.
- `AgentWrapperError::Backend` has a new field, `reason: AgentWrapperErrorReason`. Add `..` to patterns, and a reason
  to errors you build, for example `AgentWrapperErrorReason::Other`.
- `AgentWrapperEventKind` is `#[non_exhaustive]` and has a new kind, `Reasoning`. Add a fallback arm to a `match`.
- `AgentWrapperCompletion` has two new fields, `usage` and `lost_events`. A backend of your own sets them to `None`
  and `0` when it knows neither.
- `CodexBackendConfig` and `ClaudeCodeBackendConfig` have a new field, `allow_approval_hooks`. Add
  `..Default::default()` to literals.

How a run ends, on both agents:

- **Every failed run is an `Err`**, with the reason as far as it is known: not started, sign-in, usage limit, rejected
  model, time limit, cancelled, crashed or other. That includes an exit code other than 0, and a failure that Claude
  Code reports with exit code 0. For Codex the exit code decides, so a launcher must pass it on. The exit status of a
  failed run is in `process_settlement()` of the handle that `run_control` gives. That is a list, because a run can
  start other programs first, such as the test of the sandbox. The run's own program is the last entry, if it was
  started at all.
- **A run without a time limit ends after one hour** (`DEFAULT_RUN_TIMEOUT`). There was no limit before. Set
  `timeout` in the request or `default_timeout` in the backend; zero means no limit. A limit covers everything a run
  starts, the questions before it included.
- **A run is stopped once its events, its completion and every clone of its cancel handle are dropped.** It used to go
  on in the background. Keep one of them for as long as the run shall last.
- A line of output that nobody can read is still an `Error` event, and is now counted in `lost_events` too. Above
  zero, a successful run is not a complete one. A line that is not valid UTF-8 is treated the same; it used to end the
  reading of the output.

What a run may do, on both agents:

- **A project's own settings and instructions no longer count**, unless `agent_api.exec.project_settings.v1` is
  `true`. For Codex that is the project's `.codex` folder and `AGENTS.md`. For Claude Code it is its settings,
  `CLAUDE.md`, skills, agents, hooks and MCP servers. The user's own still apply.
- **`agent_api.exec.non_interactive=false` is refused**, and so is any `backend.codex.exec.approval_policy` other than
  `never`, before anything starts. No run can ask for approval. Absent still means `true`.
- **A run whose sandbox cannot start is refused**, with the reason. Until now a Codex run went on, and
  each of its commands failed. The new `agent_api.exec.sandbox_unavailable.v1` = `run_without_sandbox` lets it run
  without one, with a warning event. To find out, each sandboxed run starts the sandbox once first. Codex on Windows is
  not tested this way, and its runs go on as before.
- **Running without a sandbox needs the host's permission**, `allow_external_sandbox_exec`. That holds for the new
  safety level `full_access`, for `run_without_sandbox`, and now also for
  `backend.codex.exec.sandbox_mode` = `danger-full-access`.
- **A tool of an MCP server works in a sandboxed run only when its server says that it just reads**,
  or, without a safety level, when the user allowed it. To learn that, Claude Code is asked before the run, which
  starts the servers twice.
- Hooks that answer permission questions do not count next to the new safety levels `read_only` and
  `workspace_write`, unless `agent_api.exec.approval_hooks.v1` is `true`. That adds a warning event and needs
  the host's `allow_approval_hooks` or `allow_external_sandbox_exec`. A backend advertises the option only when the
  host permits it.

Events, on both agents:

- **The model's thinking has the kind `Reasoning`.** Codex's came as `TextOutput`, and Claude Code's as `Unknown`.
- Tool events carry the tool's name and id, and their `status` is the outcome that the agent reports. A command that
  failed used to be `completed`. It still is when Codex leaves the status out, so look at `exit_code` too when it is
  there. Plans and sub-agent calls are tool events of the kinds `todo_list` and `collab_tool_call`.
- An event that this version does not know has the kind `Unknown`, with its type in `message`. Codex's used to be
  `Error` events. It never means that a run succeeded or ended.
- An agent's own error text no longer reaches events or errors, because it can hold private data. For Codex, stream
  errors, error items and failed items of no known tool kind say `codex stream error (details redacted)`. Read
  the `reason` of the error to tell a usage limit from a refused sign-in.
- The event of a finished Codex message now has the answer in `data` as well, under `completed_agent_message`, with the
  ids of its thread, turn and item. `data` was empty before. If you log `data` but leave out `text`, leave out both. See
  the [event envelope](docs/specs/unified-agent-api/event-envelope-schema-spec.md).

Codex:

- **Every Codex run is `codex exec` now**, forks included. 0.3.7 forked through
  `codex app-server`. A fork gives text and thinking once per finished message,
  no longer in pieces, and says nothing while a command runs. It takes over
  what was said in the session and nothing else: not its extra folders, model
  or effort. It can have its own, which used to be refused. See the
  [streaming exec contract](docs/specs/codex-streaming-exec-contract.md).
- **The shared API no longer picks reasoning settings for `gpt-5` models.** 0.3.7 sent an effort of `medium`, a summary
  setting and a low verbosity. Now the user's settings and the model's defaults apply. Set
  `agent_api.config.effort.v1` for an effort of your own. `CodexClient` still picks them, as before.
- Every run gets the project's folders as `--config projects={...}`. A launcher that allows only exact commands can take
  that text from the new `backends::codex::projects_setting`. It must also allow `--config approval_policy="never"`, the
  start of the sandbox (`codex sandbox --config sandbox_mode="workspace-write" -- <program>`) and, for the safety levels
  `read_only` and `workspace_write`, a short `codex app-server` that reads the settings and hooks. At those levels the
  run names a permission profile in place of a sandbox mode.
- Runs that resume the `last` session now fail with
  `no session found` when the working directory has none, as forks did already. Codex itself starts a
  new session on a resume, and 0.3.7 reported it as a success. A resume now
  lists the sessions through a short-lived `codex app-server`, as a fork did before, and resumes
  the one it finds by id. This adds one process to such a run and to
  its process observations, and it needs a Codex whose app-server supports
  `thread/list`; the run fails if the list cannot be read.
- Resuming and forking take session ids only. An id that Codex does not know, or a session's name, fails with
  `session not found`. A resumed run fails with `codex resumed a different session` when Codex opens another. An id
  counts as the same in any case, without hyphens, in braces or as `urn:uuid:`.
- A fork reports its new session before the model answers, as its first event after any warnings. Look for the event
  whose `data` has the schema `agent_api.session.handle.v1`.
  0.3.7 waited for a later notification. Do not read it as a started turn.
- A tool that the user approved in Codex's settings does not run at the safety levels `read_only` and
  `workspace_write`, and a Codex plugin that approves its own tools is turned off there.
- The refusal of an unknown sandbox mode lists what is allowed and no longer
  repeats the value.
- Users of intermediate Git revisions: `CodexBackend::with_interaction_handler`
  and the `CodexInteraction*` types are gone, and so are Codex runs through the
  app-server.

Claude Code:

- **A run is protected now.** Its commands run in Claude Code's sandbox, and it may write in the working
  folder, the extra folders and the temporary folder. Folders that the user's own settings open count too, except at
  `read_only`, and in a linked worktree the main repository's `.git` can be written. Until now every run had
  `--permission-mode bypassPermissions`, unless `non_interactive` was `false`.
  On Linux this needs `bwrap` and `socat`, and a `TMPDIR` of at most 74 bytes.
  On Windows Claude Code has no sandbox, so a run needs one of the options above. See the
  [run contract](docs/specs/claude-code-session-mapping-contract.md).
- **`claude_home` is Claude Code's settings folder (`CLAUDE_CONFIG_DIR`) now**, and `HOME` and the `XDG_*` folders stay
  as they are. It was the home folder before, so move the sessions and settings that are in its `.claude` folder.
- **The variable `CLAUDE_HOME` is no longer read.** A program that relied on it now silently uses the account's own
  `~/.claude`. Set `claude_home`, or `CLAUDE_CONFIG_DIR` in the environment, to the settings folder itself.
- Text comes once. 0.3.7 gave it in pieces and then again as a whole.
- **A run needs the `result` line that Claude Code ends with.** Without one it is an `Err`,
  `claude_code ended without a result`, also at exit code 0. `final_text` is the answer in that line; it used to be the
  last message. A launcher that filters the output must let the line through.
- Tool events have the kinds they have for Codex, such as `command_execution` for `Bash`, in place of `tool_use` and
  `tool_result`. A call comes once, when it is complete. The words of a sub-agent are `Status` events without text.
- Runs that resume or fork the `last` session fail with `no session found` when the working directory has none. Claude
  Code itself would start a new one. A session id must be a UUID, as Claude Code gives it.
- MCP servers are added and removed for the user, no longer for the working folder only. A server that 0.3.7 added
  for a folder stays there; remove it with `claude mcp remove --scope local <name>` in that folder.
- Claude Code writes logs of its MCP servers to `~/.cache/claude-cli-nodejs`, which other users of the computer can
  read. The [run contract](docs/specs/claude-code-session-mapping-contract.md) says what they hold.
- **A sandboxed run also adds one line, `**/.claude/.cc-writes/`, to the user's global git ignore file**, when
  its first command starts in a git repository. It writes npm's logs to `~/.npm/_logs` and makes the empty folders
  `~/.config/anthropic` and `~/.claude/bridge-spawn` too. Claude Code has no switch for any of these. See the same
  contract.

#### `unified-agent-api-codex`

- `CodexError`, `ThreadEvent`, `ItemPayload`, `ItemDeltaPayload` and `ItemStatus` are now `#[non_exhaustive]` and have
  new variants. Matches need a fallback arm (otherwise `E0004`). Treat an unfamiliar error as a failure, with
  a fixed text such as `_ => "Codex failed"`, because messages can include arguments and output. An unfamiliar
  event never settles a turn.
- `FileChangeState.path` is an `Option<PathBuf>`, and the new list `changes` has every changed file. Codex 0.156.1
  fills only the list.
- `TodoItem.title` is now `text`, as Codex names it. It serializes as `text`, and still reads `title`.
- `CliOverrides` has five new public fields: `approve_for_me`, `no_daemon`, `worktree`, `enforce_sandbox` and
  `approval_hooks`. `CliOverridesPatch` has the first three. Complete struct literals fail
  with `E0063`. Both types implement `Default`, as they did in 0.3.7, so use
  `..Default::default()`. Patterns that destructure them need `..`.
- **The parser keeps what it does not know.** An event with an unknown type, or a known one in an unexpected shape or
  without a turn to belong to, is now `ThreadEvent::Unknown`. An item of an unknown type or in an unexpected shape is
  `ItemPayload::Unknown` or `ItemDeltaPayload::Unknown`, as long as its type, its id and its turn are known.
  These used to be errors. Only a line that is not JSON or has no `type` is one now. The raw value in
  `Unknown` can hold private data.
- An item without a status follows its event. A completed one used to be in progress. `declined` is a status of its own.
- Codex's model-metadata fallback notice, when it is the first nonblank record
  after a successfully parsed thread-open event, now parses as
  `ThreadEvent::ModelMetadataFallback`. Handle it as an advisory status. It used to be an error.
  A repeat of it outside of a turn is `ThreadEvent::Unknown`.
- `ModelMetadataFallback` serializes as `{"type":"model_metadata_fallback"}`,
  which deliberately does not deserialize as `ThreadEvent`. Do not persist it as
  a native event, and never accept a raw marker as evidence of one. Keep the
  original JSONL under appropriate data controls (it can contain private MCP
  bodies), or store a separate application status record.
- Native flat MCP tool-call completions now parse as typed items with arguments
  and results; they used to fail for missing content. These bodies can hold
  private data, so keep them out of general events and logs.
- `Display` text for `ExecStreamError` parse and normalize errors no longer
  includes the raw line; it reports the category and byte count. Match the
  structured error category instead of the text. Error fields can still hold
  private data, and `RolloutJsonlError` still includes the raw line in its
  `Display` text.
- `SandboxCommandRequest` follows Codex 0.156.1. `full_auto` is gone; pass a `sandbox_mode` config override instead.
  The method `allow_unix_socket` takes the path of a socket, and may be given more than once; the field is the list
  `allow_unix_sockets`. The platform is no longer
  sent, and a permission profile goes out as `--permission-profile`.
- `CodexClientBuilder::full_auto` sends `--sandbox workspace-write`, because Codex 0.156.1 has no `--full-auto`.
- `check_execpolicy()` passes `--rules` instead of `--policy`, following Codex
  0.156.1; binaries that accept only `--policy` fail. Its output parsing also
  changed: a flat `decision` with `matchedRules` now yields that decision, and
  an empty `matchedRules` alone yields no match. Legacy nested output still
  parses.
- `CodexAppServer` loses `start_experimental`, `thread_fork`, `turn_start_v2` and
  `select_last_thread_id`, with `ThreadForkParams`, `ThreadForkResponse`,
  `ForkedThread`, `TurnStartParamsV2`, `UserInputV2` and `METHOD_THREAD_FORK`.
  `with_capabilities` with
  `{"experimentalApi": true}` replaces the first, and `CodexClient::stream_fork` forks a
  session.
- App-server transport: the JSON-RPC reader stops at malformed JSON and rejects
  app-server frames over 1 MiB, and raw app-server stdio is no longer mirrored. A request from the server, such as one
  for approval, is refused, and the pending calls fail with `McpError::Server`.
- `CodexAppServer` shutdown closes stdin and waits for the process to exit,
  forcing cleanup after a two-second grace period.
- Ordinary MCP server shutdown still sends the shutdown request and queues the
  exit notification, but then requests termination and waits for checked
  settlement; termination can stop the writer before the exit notification is
  delivered. It used to return as soon as the exit notification was queued, so
  shutdown can now take longer and report cleanup errors.
- Users of intermediate Git revisions: `NonTuiCommand` is `#[non_exhaustive]`. The interactive app-server connection is
  gone, with `AppServerMessage`, `AppServerMessageStream`, `codex::mcp::AppServerRequest`
  and what belongs to them, and so are the `spawn_*` constructors, the
  `config_read*` calls and the `*_v2` and `*_v3` thread and turn calls.
  `initialize` is private, because every constructor calls it.

#### `unified-agent-api-claude-code`

- `ClaudeCodeError` is `#[non_exhaustive]` and has three new variants: `SettingsRejected`, `SandboxUnavailable` and
  `SandboxNotEnforced`. A `match` without a fallback arm fails with `E0004`, even if it names all of them. Add one, and
  treat an error that you do not know as a failure, with a fixed text, because its details can hold private data.
- `ClaudeClientBuilder::claude_home` sets `CLAUDE_CONFIG_DIR` only, no longer `HOME`, `CLAUDE_HOME` and the `XDG_*`
  folders. Without it, `CLAUDE_HOME` in the environment used to count and is now ignored.
  `ClaudeHomeLayout` loses the methods for those folders.
- `seed_profile_from`, `seed_profile_from_current_user_home` and `ClaudeHomeLayout::seed_from_user_home` lose their
  second argument, and `ClaudeHomeSeedLevel` and `ClaudeHomeSeedRequest` are gone. They copy the user's settings and
  plugins, as the level `MinimalAuth` did, now directly into the folder. They do not copy `.credentials.json`,
  so sign in there again. What `FullProfile` copied on top is no longer copied.
- `ClaudeStreamJsonErrorCode::Normalize` is gone; nothing gives it any more. A `result` line with a subtype
  other than `success`, or with `is_error`, is a `ResultError` event. An unfamiliar subtype used to be a parse error.
- Streaming runs read Claude Code's output as fast as it writes, whatever the consumer does, and keep it in
  memory until it is read. Claude Code does not wait for its reader, and used to lose the end of a long run.
- Users of intermediate Git revisions: `ClaudeNonTuiCommand` is `#[non_exhaustive]`.

#### `unified-agent-api-wrapper-events`

- Codex event mapping and parser diagnostics changed with the parser changes
  above. Events of an unknown type are `NormalizedEventKind::Unknown` instead of an error. Error summaries,
  `ClassifiedParserError::full_details()` and the
  opt-in `ErrorDetailSink` report a category and byte count instead of the
  original parse diagnostic and raw line.

#### All crates

- A run of the shared API and a streaming run that is cancelled, dropped or out of time asks the agent to end (`SIGINT`)
  and kills it after five seconds, on Linux and macOS. It used to be killed at once, and Claude Code's commands went on
  without it. So stopping can take that long, and the exit status can show another signal than 9. Other calls, such as
  `CodexClient::send_prompt`, still kill at once. On Linux, what an agent leaves behind when it crashes is ended too.
- The numbers behind the variants of `AgentWrapperEventKind`, `ItemStatus` and `ClaudeStreamJsonErrorCode` moved. A
  program that stores them with `as` reads old values wrongly. Store names of your own.
- The `tokio` requirement rose from `1.38` to `1.51.6` wherever `tokio` is
  enabled. Re-resolve older lockfiles and check exact pins.
- Codex support metadata moved from `0.125.0` to `0.156.1` for all four
  published targets.

### Added

- **Both agents through the same code.** `AgentWrapperGateway::register_by_name` creates an agent by its name.
  `crates/agent_api/examples/any_agent.rs` runs both without code for either.
- New options that mean the same for both agents:
  - `agent_api.exec.safety_level.v1`: `read_only`, `workspace_write` or `full_access`. A chosen level beats the
    rules and tool approvals that the user saved.
  - `agent_api.exec.project_settings.v1`, `agent_api.exec.sandbox_unavailable.v1` and
    `agent_api.exec.approval_hooks.v1`, described above.
  - `agent_api.config.effort.v1`: how hard the model should think.
  - `agent_api.tools.contents.v1`: what went into each tool call and what came out. Off by default, because it can hold
    secrets. For Codex it includes the text or the diff of a file edit, read from the log that Codex keeps of the
    session. An edit that the log does not have shows its paths and kinds only.
- Settings in an agent's own format for one run: `backend.codex.config.v1`
  ([contract](docs/specs/codex-custom-settings-contract.md)) and `backend.claude_code.config.v1`
  ([contract](docs/specs/claude-code-custom-settings-contract.md)).
- Token counts in `AgentWrapperCompletion.usage`, for runs of which the agent tells them.
- On the cancel handle, `settlement()` tells when the processes of a run are gone, and `process_settlement()` how they
  ended. `disposal_requested()` only tells that the run is over or was asked to end; its processes can still be there.
- Claude Code: support for 2.1.352 on Linux and 2.1.274 on macOS and Windows, in the data that
  `resolve_runtime_support` reads. Its MCP commands `get`, `add` and `remove` work on Linux and macOS too, a server
  can take its token from a variable, and an `add` with environment values no longer fails.
- Codex: MCP commands on macOS (Apple silicon) too. `run_control_with_mcp_observations` gives a trusted host the
  arguments and results of one MCP server's calls.
- `unified-agent-api-codex`: `CodexClient::stream_fork`, `enforce_sandbox`, `run_non_tui_command` with `NonTuiCommand`,
  and `ExecProcessCustody` and `McpProcessCustody`, which own the processes of a run until they are gone.
- `unified-agent-api-claude-code`: `run_non_tui_command` with `ClaudeNonTuiCommand`, and `ClaudeProcessCustody`.
- `NonTuiCommand` and `ClaudeNonTuiCommand` are `#[non_exhaustive]`, and the sets that `all()` returns can grow. Deny
  unfamiliar commands in policy checks.

### Compatibility with 0.3.7

- `CodexBackend` retains `UnwindSafe` and `RefUnwindSafe`.
- `AgentWrapperRunHandle`, `AgentWrapperRunControl` and
  `DynAgentWrapperEventStream` keep their original event type. Users of the
  intermediate Git API for private Codex observations should switch to
  `CodexObservedRunHandle` and `CodexObservedRunControl`.
- Direct `ClaudeClient::print_stream_json` and `print_stream_json_control`
  callers can discard `completion` while reading `events`. Retain and await
  it after draining the stream to check the exit status. The new
  `print_stream_json_control_with_custody` method requests termination when
  callers drop a pending completion, even if they retain the stream.

## [0.3.7] - 2026-06-17

### Changed

- Expanded committed Codex runtime-support publication truth to include `aarch64-unknown-linux-musl`, `aarch64-apple-darwin`, and `x86_64-pc-windows-msvc` alongside `x86_64-unknown-linux-musl`, and regenerated the embedded `agent_api` runtime-support projection from committed manifest pointers.
- Promoted Codex support publication to use complete multi-target union snapshots and per-target reports for `0.125.0`, including explicit parity exclusions for the desktop-only `codex app` surface so macOS/Windows support truth matches the wrapper contract we actually ship.
- Hardened Codex maintenance automation so snapshot refresh and promotion flows no longer silently collapse multi-target truth back to Linux x64 only, and added regression coverage for support-matrix omission handling plus explicit validation-target metadata wiring.

## [0.3.6] - 2026-06-17

## [0.3.5] - 2026-05-07

## [0.3.0] - 2026-04-22

### Added

- Added the first Gemini CLI proving-run surfaces across the workspace: `crates/gemini_cli/` for canonical headless `stream-json` execution, `cli_manifests/gemini_cli/` for committed manifest-root evidence, and the `crates/agent_api` Gemini backend with bounded event/completion redaction coverage.
- Added registry-backed agent enrollment and governed scaffold generation for approved agents, including `xtask onboard-agent --write`, transactional workspace mutation planning, and generated Gemini onboarding packet outputs.
- Added the M4 post-onboarding maintenance lane in `xtask`: `check-agent-drift`, `refresh-agent`, and `close-agent-maintenance`, plus the dedicated `docs/agents/lifecycle/<agent>-maintenance/` packet shape and the first OpenCode maintenance proving run.

### Changed

- Rebased control-plane enrollment onto `crates/xtask/data/agent_registry.toml`, including package-name conflict validation, canonical-target parity enforcement, capability-matrix projection checks against runtime backend truth, and registry-ordered release-doc generation.
- Recorded the first real approved-agent proving run in the generated Gemini onboarding packet, including closeout metrics, release touchpoints, and regenerated support/capability publication artifacts.
- Refactored the unified agent API contract, adapter wiring, and event-handling surfaces so Codex, Claude Code, OpenCode, and Gemini all flow through the same hardened backend harness boundaries.

### Fixed

- Hardened approval and closeout governance by rejecting cross-pack approval artifacts, duplicate package names, non-canonical request or closeout linkages, and symlink/path-escape writes during onboarding and proving-run closeout.
- Fixed agent-scoped maintenance drift so unrelated broken manifest roots no longer block the selected agent, and fixed maintenance refresh ordering so `docs/crates-io-release.md` follows registry publish order instead of Cargo workspace member order.

## [0.2.3] - 2026-04-18

### Added

- Added the first OpenCode integration surfaces across the workspace: `crates/opencode/` for canonical `opencode run --format json` flows, `cli_manifests/opencode/` for committed manifest-root evidence, and the `crates/agent_api` OpenCode backend with resume, fork, model, and redaction coverage.
- Added `cargo run -p xtask -- support-matrix` plus committed support-matrix publication artifacts so maintainers can see manifest support, backend support, unified support, and passthrough visibility without inferring it from scattered reports.
- Added dedicated regression coverage for OpenCode wrapper parsing/streaming behavior, backend mapping and fail-closed boundaries, support-matrix derivation/publication, and agent-api backend type leak detection.

### Changed

- Aligned the manifest docs, validator specs, runbooks, execution packs, and UAA spec text around one target-first support contract that keeps manifest support, backend support, unified support, and passthrough visibility separate while keeping OpenCode promotion out of scope by default.
- Extracted wrapper-coverage normalization and root-intake logic into shared `xtask` modules so Codex, Claude Code, and OpenCode intake and publication checks use the same layout and drift rules.
- Hardened CI and release wiring so `make preflight`, the artifact validation jobs, and the publish workflow all understand the new OpenCode root and crate alongside the existing Codex and Claude Code release surfaces.

## [0.2.2] - 2026-04-15

## [0.2.1] - 2026-04-14

### Added

- Added `cargo run -p xtask -- version-bump <new-version>` to update the root `VERSION`, workspace package version, and exact inter-crate publish pins in one pass.
- Added `xtask` integration coverage for the new version bump flow so invalid semver input and release-surface rewrites are tested directly.

### Changed

- Aligned `xtask` itself with the workspace version source of truth to avoid a separate tool-only version drift surface.
- Synced the publishable workspace crates and exact sibling dependency pins to the `0.2.1` release line.
- Hardened publish readiness bootstrap handling so dependent crates do not fail local readiness checks before newly bumped leaf crate versions are visible on crates.io.
- Restricted manual crates.io publish workflow dispatches to `main` so maintainers cannot publish unmerged branch content by mistake.

## [0.2.0] - 2026-04-14

### Added

- Established the repository-level Unified Agent API surface in `crates/agent_api/`, spanning Codex and Claude Code backends behind one shared contract.
- Added core orchestration features now present on `staging`, including session resume and fork flows, explicit cancellation, MCP management, `add_dirs`, and backend model selection.
- Added contract-first documentation under `docs/specs/unified-agent-api/` plus ADR coverage for the backend harness, session extensions, external sandbox policy, model selection, and terminal automation surfaces.

### Changed

- Aligned the repo identity and entrypoint docs around the Unified Agent API naming instead of the older wrapper-only framing.
- Hardened parity and regression coverage for backend capability publication, runtime rejection handling, and CLI drift detection across the workspace.

### Notes

- This is the first root-level changelog entry. It captures the current `staging` baseline at the point the repository-level `VERSION` and `CHANGELOG.md` files were introduced.
