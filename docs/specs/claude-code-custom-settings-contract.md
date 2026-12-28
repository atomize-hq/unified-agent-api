# Claude Code Custom Settings Contract (v1)

Status: **Normative**
Scope: `backend.claude_code.config.v1`, and how the Claude Code backend applies
`agent_api.exec.project_settings.v1` and `agent_api.config.effort.v1`, on every way to start a run.

This document uses the RFC 2119 words `MUST`, `MUST NOT`, `SHOULD` and `MAY`. What it says about Claude Code was
tested with Claude Code 2.1.274 and 2.1.352 on Linux, except where it says otherwise.

## `backend.claude_code.config.v1` (object)

Settings in Claude Code's own format for one run, for what no shared option covers. The names are those of
`settings.json`:

```json
{"language": "German", "hooks": {"PostToolUse": [{"hooks": [{"type": "command", "command": "log-it"}]}]}}
```

**An app MUST NOT pass on custom settings from a source it does not trust.** They can start programs that
no safety level holds back.

- Absent, or `{}`: nothing is added.
- An object larger than 32 KiB is refused.
- **One wrong value makes Claude Code ignore all of these settings**, for example a number where it wants
  text. The backend MUST check which settings count before starting the model and refuse a dropped custom
  settings object as `NotStarted`, naming `backend.claude_code.config.v1` without repeating values.
  In 2.1.352, invalid settings that configure the sandbox instead produce a startup result with
  `startup_failure_reason: "sandbox_required_unavailable"` and a validation error; this MUST produce the
  same refusal. A name Claude Code does not know does no harm.
- **No secrets.** The settings are on Claude Code's command line, where other users of the computer can read
  them. Put a secret in the run's environment.
- MCP servers are not part of `settings.json`, so they cannot be given here.

Refusals for size, shape and forbidden names happen before any program starts, as
`AgentWrapperError::InvalidRequest`. They name the refused setting, and never repeat a value or a name
that is not in the lists below. CLI value validation uses the model-free settings query and fails as
`NotStarted` as described above.

### Order

From the strongest: an administrator's managed settings, the shared options, these settings, the project's
settings when they are turned on, the user's settings. Objects and lists are merged with those of the weaker
ones.

### Refused settings

Each of these decides something that a shared option decides, or answers for the caller. They are refused
also when the run does not use that option. Refused names are matched without regard to case, spaces, `-`
and `_`.

| What it would decide | Refused |
|---|---|
| Model and effort | `model`, `fallbackModel`, `modelOverrides`, `availableModels`, `availableModelsMatch`, `deniedModels`, `modelCatalogUrl`, `modelCatalogPublicKey`, `enforceAvailableModels`, `switchModelsOnFlag`, `fastMode`, `agent`, `effortLevel`, `lockedEffortLevel`, `maxEffortLevel`, `alwaysThinkingEnabled`, `modelSettings`, `ultracode` |
| All of it, through the environment | `env`. A run has an environment of its own |
| Safety level and extra folders | `permissions`, `sandbox`, `isolation`, `processWrapper` |
| Approvals | `autoMode`, `useAutoModeDuringPlan`, `skipAutoPermissionPrompt`, `skipDangerousModePermissionPrompt`, `askUserQuestionTimeout`, `dialogExpiry`, `isolatePeerMachines` |
| Approvals, through a hook | See the next section |
| Who else can prompt or answer | `crossSessionInbound`, `channelsEnabled`, `allowedChannelPlugins`, `remoteControlAtStartup`, `remoteControl`, `remoteTools`, `disableReplyCheck` |
| Model access or safety policy, also when honored only from managed settings | `allowedProviders`, `allowedAdminConsoleOrgUUIDs`, `allowNestedModelAccessUnderForceLogin`, `allowClaudeInChromeWithManagedMcp` |
| The project switch | `additionalDirectoryConfigRoots`, `enableAllProjectMcpServers`, `enabledMcpjsonServers` |
| Any of them, from another place | `policyHelper`, `policyHelpers`, `parentSettingsBehavior`, `managedSourcesBehavior`, `wslInheritsWindowsSettings`, `managedMcpServers` |
| How long sessions are kept | `cleanupPeriodDays` |

What most of them do was judged from their names and from the program's own descriptions, not tested.

A new version can add a name that belongs here and is not in the list. It would be passed on. So every name
that the pinned version knows, and every hook event, is in
`crates/xtask/src/agent_check/claude_code/setting_names.txt`, as allowed or refused, and
`agent check claude_code` fails for one that is not. Most names come from `claude --settings-schema`. It leaves out
settings that Claude Code keeps for itself, such as `remoteControl`, and those count all the same. So the check also
gives the program every name of the list and every word that stands alone in it, and sees which ones it knows. That
found `isolation`, `additionalDirectoryConfigRoots`, `allowedAdminConsoleOrgUUIDs`, `modelCatalogUrl` and
`modelCatalogPublicKey`. **A new one whose name does not stand alone in the program is not found.**
Whoever updates the pinned version MUST sort the new ones,
and refuse those in doubt.

### Approval hooks

Every hook event of 2.1.274 was tried with a hook that says yes to everything. `PreToolUse` and
`PermissionRequest` answered Claude Code's permission question in place of the caller. So these are refused, unless
`agent_api.exec.approval_hooks.v1` is `true`:

- `hooks.PreToolUse` and `hooks.PermissionRequest`;
- `hooks.PermissionDenied`, `hooks.Elicitation` and `hooks.ElicitationResult`, which are about questions too. No
  effect was seen in the test.
- `hooks.PreSkillShellCommand` (2.1.352), which can decide whether a skill's command runs.

These are refused with that option too:

- `disableAllHooks`, which could turn on hooks that the user turned off;
- `enabledPlugins`, `prependPlugins`, `appendPlugins`, `extraKnownMarketplaces`, `additionalMarketplaces` and
  `pluginRedirects`. A plugin can hold such a hook.

Every other hook is allowed. **Claude Code runs a hook without asking whether it is trusted.**

The six hook events above are the approval hooks of `agent_api.exec.approval_hooks.v1`. What happens to those that
the user, the project or a plugin has is in `docs/specs/claude-code-session-mapping-contract.md`, "Approval hooks".

### Settings that start programs

These are allowed, and need no permission from the host. `agent_api.exec.safety_level.v1` covers only what
the model does with Claude Code's own tools. Such a program can write anywhere the user can, and use the
network:

- hooks;
- `apiKeyHelper` and the other settings that name a program for a sign-in, and `otelHeadersHelper`.

### Other new settings in 2.1.352

These do not replace a shared option and are allowed: `attributionProject`, `attributionProjectPolicy`
(usage attribution, not the local project switch); `customHeadersHelper`, `inferenceIdpOidc` (authentication);
`desktopMcpServersListScope`, `disableDirectMcpSkills`, `disableMcpEvents`, `disableWindowsBashCommandSplit`,
`downloadsMirrorUrl`, `sshHostCommands` (desktop or managed configuration); `idleCompaction`, `maxProseWidth`
(conversation maintenance and display); and `hooks.Interrupt` (an ordinary lifecycle hook).
The CLI may honor a setting only from its managed or desktop sources; allowing it here does not change that.
`xaaIdp` is gone.

## The project switch

The backend MUST pass `--setting-sources` on every run.

- **Off** (`user`): the project's settings, instructions (`CLAUDE.md`), skills, agents, hooks and MCP servers
  (`.mcp.json`) have no part in the run.
- **On** (`user,project,local`): all of them count.

What a caller should know:

- **On means that the caller trusts the project.** Its hooks run and its MCP servers start without a question,
  outside any sandbox, also when the user never opened the folder with Claude Code.
- Claude Code ignores the project's own `permissions.allow` until the user trusted the folder in Claude Code
  itself.
- The switch can change from one run of a session to the next.

## Effort

- Claude Code knows `low`, `medium`, `high`, `xhigh` and `max`. For any other word it uses its default and says so
  only on stderr, so the backend MUST refuse such a word before spawn.
- The backend MUST pass the word as `CLAUDE_CODE_EFFORT_LEVEL`, in the environment and in the `env` of
  `--settings`. The first alone loses against the `env` of the user's settings file, and `--effort` against both.
- Claude Code lowers a level that the model does not have (`xhigh` is `high` for `claude-sonnet-4-6`), and sends
  none to a model without levels.
