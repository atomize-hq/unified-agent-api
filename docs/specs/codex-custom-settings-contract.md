# Codex Custom Settings Contract (v1)

Status: **Normative**
Scope: `backend.codex.config.v1`, and how the Codex backend applies `agent_api.exec.project_settings.v1`,
on every way to start a run.

This document uses the RFC 2119 words `MUST`, `MUST NOT`, `SHOULD` and `MAY`. What it says about Codex was
tested with Codex CLI 0.156.1 on Linux, except where it says otherwise.

## `backend.codex.config.v1` (object)

Settings in Codex's own format for one run, for what no shared option covers. The names are those of
`config.toml`:

```json
{"model_verbosity": "high", "mcp_servers": {"notes": {"command": "notes-server"}}}
```

**An app MUST NOT pass on custom settings from a source it does not trust.** They can start programs that
no safety level holds back.

- Absent, or `{}`: nothing is added.
- A name at the top MUST have only `a`–`z`, `0`–`9` and `_`. Names inside a value MAY hold anything, dots
  too. Codex splits a name on its command line at dots and drops spaces around it.
- A value that TOML cannot hold, such as `null`, and an object larger than 32 KiB are refused.
- **No secrets.** The settings are on Codex's command line, where other users of the computer can read
  them. Put a secret in the run's environment and name the variable in the settings.
- A setting Codex does not know is ignored without a word.
- What Codex stored with a session stays: `developer_instructions`, for example, has no effect on a resumed
  or forked one.

Every refusal happens before any program starts, as `AgentWrapperError::InvalidRequest`. It names the
refused setting, and never repeats a value or a name that is not in the lists below.

### Order

From the strongest: the shared options, these settings, the project's settings when they are turned on,
the user's settings. A table is merged with the same table of the weaker ones. So an MCP server with the
name of one in the user's settings changes that one for the run.

### Refused settings

Each of these decides something that a shared option decides, or answers for the caller. They are refused
also when the run does not use that option. Refused names are matched without regard to case, spaces, `-`
and `_`.

| What it would decide | Refused |
|---|---|
| Model and effort | `model`, `model_reasoning_effort`, `plan_mode_reasoning_effort` |
| Safety level and extra folders | `sandbox_mode`, `sandbox_workspace_write`, `sandbox_permissions`, `default_permissions`, `permissions`, `windows`, `use_legacy_landlock`; under `features`: `use_legacy_landlock`, `network_proxy`, `windows_sandbox_service`, `enable_experimental_windows_sandbox`, `experimental_windows_sandbox` |
| Approvals | `approval_policy`, `approvals_reviewer`, `auto_review`, `browser_use`, `computer_use`; `default_tools_approval_mode` and `approval_mode` at any depth under `mcp_servers`, `apps` and `plugins`; under `features`: `exec_permission_approvals`, `request_permissions`, `guardian_approval`, `guardianv2`, `request_permissions_tool`, `write_stdin_approval` |
| Approvals, through a hook | See the next section |
| The project switch | `projects`, `project_root_markers` |
| Any of them, from another place | `profile`, `profiles`, and `config_file` at any depth under `agents` |
| Where sessions are | `sqlite_home`, `experimental_thread_store`, `experimental_thread_store_endpoint` |

What most of the `features` do was judged from their names, not tested. The same goes for `browser_use` and
`computer_use`, which hold approval settings of their own.

A new Codex version can add a name that belongs here and is not in the list. It would be passed on. So every
name that the pinned version knows is in `crates/xtask/src/agent_check/codex/setting_names.txt`, as allowed or
refused, and `agent check codex` fails for one that is not. Whoever updates the pinned version MUST sort the new
ones, and refuse those in doubt.

### Approval hooks

A `PermissionRequest` hook answers Codex's approval questions in place of the caller. No run asks for approval,
and Codex then calls the hook for the tools of MCP servers only, never for a command: **a tool that Codex would
refuse runs.** These are refused, unless `agent_api.exec.approval_hooks.v1` is `true`:

- `hooks.PermissionRequest`;
- an entry of `hooks.state` for such a hook, wherever the hook is from. The entry could trust it, or turn it
  on again. An entry whose event is not clearly one of the other events is refused too. They are
  `pre_tool_use`, `post_tool_use`, `pre_compact`, `post_compact`, `session_start`, `session_end`,
  `subagent_start`, `subagent_stop`, `user_prompt_submit`, `stop` and `interrupt`.

These are refused with that option too:

- `features.hooks` and its older name `features.codex_hooks`, which could turn on hooks that the user turned
  off;
- `hooks.managed_dir` and `hooks.windows_managed_dir`, which name a folder with more hooks. No effect was
  seen in the test.

**The user's own hooks keep working, except approval hooks at the safety levels `read_only` and `workspace_write`.**
Without `agent_api.exec.approval_hooks.v1` those are turned off for such a run, see "Approval hooks" in
`codex-streaming-exec-contract.md`. Without a safety level a trusted approval hook of the user can answer in the
caller's place. A run without such a hook asks nobody: what needs an approval is refused.

### Settings that start programs

These are allowed, and need no permission from the host. `agent_api.exec.safety_level.v1` covers only what
the model does with Codex's own tools:

| Program | Runs outside the sandbox |
|---|---|
| MCP servers (`mcp_servers`) | At every level, `read_only` included |
| `notify` | At every level, `read_only` included |
| Hooks (`hooks`) | At every level, once trusted. **Codex silently skips a hook it does not trust** |
| The command that signs in to a model provider (`auth.command` under `model_providers`) | Yes. Tested at `read_only` and `workspace_write` |

- Such a program can write anywhere the user can, and use the network.
- To make a hook run, add `hooks.state.<key>.trusted_hash`. Codex's `hooks/list` gives the key and the hash.
- An MCP server can start and still be of no use: no run asks for approval, so Codex refuses each of its tools
  that does not say `readOnlyHint`, except at full access and where an approval hook says yes.
- A `PreToolUse` hook that says "allow" does not replace an approval, and a command it changes stays in the
  sandbox.

## The project switch

The backend MUST hand Codex `projects` with a `trust_level` for the project's folders on every run and on
every lookup of a session. Without an entry Codex saves an unknown folder as trusted, and uses the project's
settings from the second run on.

- **Off** (`untrusted`): the working folder and every folder above it, and the main checkout's root when the
  folder is in a git worktree. A folder in between that the user trusts would otherwise still count.
- **On** (`trusted`): the working folder and those above it up to the repository's root, and the main
  checkout's root.
- Each folder is named as it was given and by its real path.
- These entries beat the user's own `trust_level` for the same folders, in both directions.

A launcher that allows only exact command lines can ask for this text. `agent_api::backends::codex::projects_setting`
MUST give the `projects={...}` that a run passes after `--config`, from its working folder as an absolute path and
the switch. **The text depends on the folders as they are at that moment.** When a link or a `.git` on the way up
changes before the run starts, the run passes another text, and such a launcher refuses it.

What a caller should know:

- **On means that the caller trusts the project.** Its settings can add writable folders and network access
  to `workspace_write`, and MCP servers.
- **Off does not stop the project's skills.** Codex still offers them to the model.
- The switch can change from one run of a session to the next. The project's instructions that an earlier run
  sent stay part of the session. Its settings do not.
- The switch does not trust the project's hooks. Codex asks for that separately, so a project's own approval
  hook does not answer for the caller.
- Turned off, the switch does not change what a command may do. Codex would ask before most commands in an
  untrusted folder, but a run always says that nobody is to be asked.
