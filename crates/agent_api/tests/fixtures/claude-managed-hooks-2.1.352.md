# Managed hook filtering in Claude Code 2.1.352

`claude-managed-hooks-2.1.352.jsonl` is unedited stdout from the pinned Linux CLI,
queried without a model, in a fresh home, settings folder and working folder. No
hook or MCP server ran. The arguments were `--print --verbose --input-format
stream-json --output-format stream-json --strict-mcp-config --no-session-persistence
--setting-sources user`, plus the settings below. Stdin was:

```json
{"type":"control_request","request_id":"settings","request":{"subtype":"get_settings"}}
```

`--managed-settings` supplied:

```json
{
  "allowManagedPermissionRulesOnly": true,
  "allowManagedHooksOnly": true,
  "strictPluginOnlyCustomization": ["hooks"],
  "disableAllHooks": false,
  "permissions": {
    "allow": ["Bash", "Read", "Skill", "WebSearch"],
    "deny": ["Edit", "Write", "NotebookEdit", "Edit(//run-specific-probe/**)"],
    "ask": [],
    "disableBypassPermissionsMode": "disable"
  },
  "sandbox": {
    "enabled": true,
    "failIfUnavailable": true,
    "allowUnsandboxedCommands": false,
    "autoAllowBashIfSandboxed": true,
    "filesystem": {"disabled": false},
    "allowAppleEvents": false,
    "network": {"allowManagedDomainsOnly": true, "allowAllUnixSockets": false}
  },
  "hooks": {
    "PreToolUse": [{
      "matcher": "Agent|Task|EnterWorktree|ExitWorktree",
      "hooks": [{"type": "command", "command": "echo 'a read_only run makes no copy of the project' >&2; exit 2"}]
    }],
    "WorktreeCreate": [{
      "hooks": [{"type": "command", "command": "echo 'a read_only run makes no copy of the project' >&2; exit 2"}]
    }]
  }
}
```

`--settings` supplied the same sandbox object and `disableAllHooks: true`.
As with the wrapper's settings probe, `allowManagedHooksOnly` and `disableAllHooks`
were used to prevent startup hooks. The policy source retains neither `hooks`
nor `disableAllHooks`, although both were in the managed input. It also omits
`autoAllowBashIfSandboxed`, which is retained in flag settings.

The fixed marker in the deny list stands for the temporary directory of a run.
The UUIDs and timestamp are those printed by the CLI; tests do not use them.
