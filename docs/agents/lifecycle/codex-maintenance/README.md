<!-- generated-by: xtask agent-maintenance renderer; source-of-truth: governance/maintenance-request.toml -->

# codex maintenance

This packet tracks automated upstream-release maintenance for `codex`.

## Request

- request artifact: `docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml`
- trigger kind: `upstream_release_detected`
- basis ref: `cli_manifests/codex/latest_validated.txt`
- opened from: `.github/workflows/agent-maintenance-open-pr.yml`
- recorded at: `2026-12-23T09:56:41Z`
- request commit: `7671393b3bf4749263382f1653f044f4bb68df50`

## Trigger context

- detected_by: `.github/workflows/agent-maintenance-release-watch.yml`
- current_validated: `0.156.1`
- target_version: `0.179.0`
- latest_stable: `0.180.0`
- version_policy: `latest_stable_minus_one`
- source_kind: `github_releases`
- source_ref: `openai/codex`
- dispatch_kind: `packet_pr`
- dispatch_workflow: `agent-maintenance-open-pr.yml`
- branch_name: `automation/codex-maintenance-0.179.0`

## Support-surface audit

- required: `true`
- pre-run debt count: `2`
- expected post-run debt count: `2`
- discovered upstream surface rows: `49`
- preexisting unsupported rows: `2`
- required uplifts this run:
- `codex completion` `completion` via `unbaselined_gap`
- `codex migrate-nfs-db` `migrate-nfs-db` via `unbaselined_gap`
- `codex app-server` `--cloud-skills-snapshot` via `unbaselined_gap`
- `codex app-server` `--log-dir` via `unbaselined_gap`
- `codex app-server` `--print-startup-config` via `unbaselined_gap`
- `codex app-server` `--startup-client-info` via `unbaselined_gap`
- `codex app-server` `--startup-oauth` via `unbaselined_gap`
- `codex app-server` `--startup-sign-out` via `unbaselined_gap`
- `codex doctor` `--network-only` via `unbaselined_gap`
- `codex exec` `--cyber-access-program` via `unbaselined_gap`
- `codex exec` `--no-subagents` via `unbaselined_gap`
- `codex exec` `--subagents` via `unbaselined_gap`
- `codex exec` `--trust` via `unbaselined_gap`
- `codex exec fork` `--cyber-access-program` via `unbaselined_gap`
- `codex exec fork` `--trust` via `unbaselined_gap`
- `codex exec resume` `--cyber-access-program` via `unbaselined_gap`
- `codex exec resume` `--trust` via `unbaselined_gap`
- `codex exec review` `--cyber-access-program` via `unbaselined_gap`
- `codex exec review` `--trust` via `unbaselined_gap`
- `codex exec-server` `--chatgpt-account-id` via `unbaselined_gap`
- `codex exec-server` `--chatgpt-token-stdin` via `unbaselined_gap`
- `codex exec-server` `--executor-credential-stdin` via `unbaselined_gap`
- `codex exec-server` `--linux-sandbox-pid-namespace` via `unbaselined_gap`
- `codex exec-server` `--linux-sandbox-transparent-tcp` via `unbaselined_gap`
- `codex exec-server` `--proxy-private-ips-via-upstream` via `unbaselined_gap`
- `codex exec-server` `--registration-bearer-stdin` via `unbaselined_gap`
- `codex exec-server` `--tcp-upstream-proxy` via `unbaselined_gap`
- `codex exec-server` `--ws-audience` via `unbaselined_gap`
- `codex exec-server` `--ws-auth` via `unbaselined_gap`
- `codex exec-server` `--ws-issuer` via `unbaselined_gap`
- `codex exec-server` `--ws-max-clock-skew-seconds` via `unbaselined_gap`
- `codex exec-server` `--ws-shared-secret-file` via `unbaselined_gap`
- `codex exec-server` `--ws-token-file` via `unbaselined_gap`
- `codex exec-server` `--ws-token-sha256` via `unbaselined_gap`
- `codex exec-server forward` `--executor-credential-stdin` via `unbaselined_gap`
- `codex exec-server forward` `--linux-sandbox-pid-namespace` via `unbaselined_gap`
- `codex exec-server forward` `--linux-sandbox-transparent-tcp` via `unbaselined_gap`
- `codex exec-server forward` `--proxy-private-ips-via-upstream` via `unbaselined_gap`
- `codex exec-server forward` `--registration-bearer-stdin` via `unbaselined_gap`
- `codex exec-server forward` `--tcp-upstream-proxy` via `unbaselined_gap`
- `codex mcp add` `--oauth-client-secret` via `unbaselined_gap`
- `codex migrate-nfs-db` `--staging-dir` via `unbaselined_gap`
- `codex queue` `--resume` via `unbaselined_gap`
- `codex review` `--trust` via `unbaselined_gap`
- `codex sandbox` `--transparent-tcp` via `unbaselined_gap`
- `codex` `--cloud` via `unbaselined_gap`
- `codex` `--env` via `unbaselined_gap`
- `codex completion` `SHELL` via `unbaselined_gap`
- `codex sandbox uninstall` `uninstall` via `unbaselined_gap`
- deferred preexisting gaps:
- `codex completion` `completion` via `requires_new_architectural_seam` (TODOS.md#close-codex-completion-maintenance-gap)
- `codex completion` `SHELL` via `requires_new_architectural_seam` (TODOS.md#close-codex-completion-maintenance-gap)


## Canonical execution contract

Use `docs/agents/lifecycle/codex-maintenance/HANDOFF.md` as the exact contributor execution contract for this lane. The PR body summary under `docs/agents/lifecycle/codex-maintenance/governance/pr-summary.md` is derivative only.
