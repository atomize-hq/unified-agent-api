<!-- generated-by: xtask agent-maintenance renderer; source-of-truth: governance/maintenance-request.toml -->

# PR summary

Automated maintenance packet for `codex` target `0.179.0`.

- canonical execution contract: `docs/agents/lifecycle/codex-maintenance/HANDOFF.md`
- request artifact: `docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml`
- branch: `automation/codex-maintenance-0.179.0`
- opened from: `.github/workflows/agent-maintenance-open-pr.yml`
- prompt sha256: `e9cdf014a20840b779bb74c2d1386edd613305ae0e54c39a34ea46650c0ff9e0`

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


## Next step

Follow `docs/agents/lifecycle/codex-maintenance/HANDOFF.md` exactly. This PR summary is derivative from the same execution-packet renderer.

## Exact maintained-agent prompt

```md
# Packet PR Maintenance Prompt (`0.179.0`)

This template renders the exact maintained-agent prompt for `codex` packet execution.
`docs/agents/lifecycle/codex-maintenance/HANDOFF.md` remains canonical and `governance/pr-summary.md` is derivative.

@codex

## Goal

Execute the automated maintenance packet for `codex` target `0.179.0`.

## Frozen request contract

- Read `docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml` before changing code or docs.
- Read the packet-owned `support_surface_audit` block before deciding whether the run can succeed.
- Treat `docs/agents/lifecycle/codex-maintenance/HANDOFF.md` as canonical for writable surfaces, read-only inputs, ordered commands, green gates, and recovery.
- Treat `.github/workflows/agent-maintenance-open-pr.yml` as the opening workflow source.
- Never invoke `execute-agent-maintenance`, `prepare-agent-maintenance`, or `refresh-agent`. If this prompt was delivered by `execute-agent-maintenance`, that process is the executor and is already running; lifecycle queries remain available. `HANDOFF.md` is the agent's contract for writable surfaces, read-only inputs, ordered commands, green gates, and the freeze step; its relay and recovery sections describe maintainer actions that start or recreate a run, and its closeout section identifies the closeout actor.
- Do not write outside the execution contract frozen in the request packet.

## Manifest inputs

- `cli_manifests/codex/README.md`
- `cli_manifests/codex/VALIDATOR_SPEC.md`
- `cli_manifests/codex/RULES.json`
- `cli_manifests/codex/SCHEMA.json`
- `cli_manifests/codex/current.json`
- `cli_manifests/codex/latest_validated.txt`
- `cli_manifests/codex/wrapper_coverage.json`

## Required workflow

1. Compare the current validated baseline from `cli_manifests/codex/latest_validated.txt` against the target `0.179.0` artifacts.
2. Use `support_surface_audit` to classify newly discovered non-TUI surface, preexisting non-TUI debt, required uplifts, and allowed deferrals.
3. For each `deferred_preexisting_gaps` row that also appears in `required_uplifts_this_run`, decide whether its `defer_reason` still holds at `0.179.0`. If it does, re-authorize that identity's existing debt row or rows in `docs/specs/unified-agent-api/non-tui-support-debt.md` in place:
   - set `authorized_at_version` to `0.179.0`;
   - set `scope_target_triples` so the rows together cover exactly the targets whose `cli_manifests/codex/reports/0.179.0/coverage.<target>.json` lists the surface, with no target in two rows;
   - set `authorization_evidence_ref` to `cli_manifests/codex/reports/0.179.0/coverage.any.json`.

   Change no other field and add no row. If the blocker no longer holds, treat the row as an uplift.
4. Land bounded wrapper/backend/manifest/publication updates for every remaining row in `required_uplifts_this_run`. Newly discovered surface is never deferred (maintenance-request contract field invariant 3), and no debt row may be added.
5. Refresh or create version-scoped manifest artifacts under `cli_manifests/codex/snapshots/0.179.0/`, `cli_manifests/codex/reports/0.179.0/`, and `cli_manifests/codex/versions/0.179.0.json` as required by the packet.
6. An agent executing this packet inside a relay session does not run `close-agent-maintenance` or `prepare-agent-closeout`; after the declared green gates pass, the actor handed the packet PR records the closeout.

## Support depth

This section applies when the request has a `[support_depth]` table. Where it conflicts with the workflow above, follow this section.

- `cli_manifests/codex/reports/0.179.0/depth-record.json` is the frozen record this packet must satisfy. Its `policy` states what each operation promises. Its `obligations` states what each promise must prove.
- Do not change the record's `event`, `policy`, `obligations` or `acceptance_entries`. Promises, selected operations and classifications are maintainer decisions.
- Every file in `obligations.acquired_inputs` is frozen, wrapper and backend source included, and so is `docs/specs/unified-agent-api/non-tui-support-debt.md`. The host refuses the whole run if one of them changes. If an uplift or a debt row needs such a change, do not make it. Record the row and the change it needs in `docs/agents/lifecycle/codex-maintenance/governance/maintainer-follow-up.md`. A maintainer lands the change and prepares the packet again.
- Before the green gates, run `cargo run -p xtask -- depth-evidence-assemble`. It writes the record's `execution` part and its receipt files from evidence the host already authenticated. Never write or edit those yourself.
- If that command refuses, leave `execution` unchanged, copy the printed reason into `maintainer-follow-up.md` and continue. The obligations then stay `unverified`, which is a valid result for this run.
- Do not run `depth-native-collect` or `depth-native-prepare-finish`. Live runs and their sign-off are maintainer actions.

## Done criteria

- Changes stay within the writable surfaces frozen in `docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml`.
- Every row in `required_uplifts_this_run` is uplifted, or is a preexisting debt row re-authorized at `0.179.0`; newly discovered surface is never deferred.
- `cargo run -p xtask -- codex-validate --root cli_manifests/codex` passes.
- `cargo run -p xtask -- maintenance-audit-status --request docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml` exits 0.
- The remaining ordered commands and green gates from `docs/agents/lifecycle/codex-maintenance/HANDOFF.md` pass or are captured in maintainer follow-up notes.

```
