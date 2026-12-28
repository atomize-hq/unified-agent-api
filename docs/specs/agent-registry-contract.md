# Agent Registry Contract

Status: Normative  
Scope: schema and ownership rules for `crates/xtask/data/agent_registry.toml`

## Normative language

This document uses RFC 2119 requirement keywords (`MUST`, `MUST NOT`, `SHOULD`).

## Purpose and ownership

`crates/xtask/data/agent_registry.toml` is the one committed list of the agents this repo supports. It owns:

- each agent's id and the places of its crate, backend and manifest folder
- which capabilities it declares
- which of its tables are published
- where its releases come from

Generated files and documents MAY refer to the registry, but they MUST NOT redefine its schema.

## Entry shape

Each `[[agents]]` entry MUST declare the fields that `xtask` enforces (`crates/xtask/src/agent_registry.rs`).
An unknown field is refused. Ids, paths and package names MUST be unique.

### Runtime and non-runtime entries

`backend_module` is present exactly when the entry is an `agent_api` runtime backend. Its built-in
membership is the compiled inventory `BUILT_IN_AGENTS` in `xtask`, never a field of the entry:

- an entry whose `agent_id` is in the compiled inventory MUST declare `backend_module`
- runtime advertising projects exactly the entries that declare `backend_module`, and that set MUST
  equal the compiled inventory
- an entry without `backend_module` is a **non-runtime** entry, reachable only through its wrapper
  crate. Its `capability_declaration` MUST be empty (`always_on`, `target_gated`, `config_gated`
  and `backend_extensions`). Its `publication.capability_matrix_enabled` MUST be `false` and
  `publication.capability_matrix_target` MUST be absent.

A non-runtime entry therefore cannot claim a shared capability. Wrapper coverage and acquisition
apply to it unchanged.

### Crate path

Commands MUST use the entry's `crate_path` directly and MUST NOT derive a second location from `agent_id`.
Its last part, with `-` replaced by `_`, MUST consist of ASCII `[A-Za-z0-9_]` only, because it is the crate's
library name.

### Publication

If capability publication is enabled for an agent, its publication block also says for which target:

- `publication.capability_matrix_target` MAY be omitted when the agent's capabilities do not depend on a target.
- `publication.capability_matrix_target` MUST be present when
  `publication.capability_matrix_enabled = true` and what is published depends on a specific declared target.
- when present, it MUST equal one entry of `canonical_targets`
- the order of `canonical_targets` MUST NOT be treated as a choice of publication target

What is published about capabilities MUST be derived from the shared projection that the generators use.
Callers MUST NOT restate the meaning of config-gated capabilities on their own.

## Where releases come from

`maintenance.release_watch` says where an agent's releases are published and which of them this repo follows. It is
data only: no command or workflow in this repo watches for releases.

```toml
[agents.maintenance.release_watch]
enabled = true
version_policy = "latest_stable_minus_one" # or "upstream_stable_pointer"

[agents.maintenance.release_watch.upstream]
source_kind = "github_releases"      # or "gcs_object_listing" or "npm_dist_tag"
```

- `enabled` MUST be `true` when the block is present. An agent without the block has no release source; there is no
  second way to say so.
- `version_policy`:
  - `latest_stable_minus_one`: the next-to-latest stable release, after sorting and removing duplicates
  - `upstream_stable_pointer`: the one version that the upstream's stable channel names
- `source_kind = "github_releases"` requires `owner`, `repo` and `tag_prefix`. A stable release is a published GitHub
  release, neither draft nor prerelease, whose tag is `tag_prefix` followed by `MAJOR.MINOR.PATCH`.
- `source_kind = "gcs_object_listing"` requires `bucket`, `prefix` and `version_marker`.
- `source_kind = "npm_dist_tag"` requires `package` and `dist_tag`.
- Fields of another source kind MUST NOT be present.

## Acquisition

A version of an agent can be downloaded for each of its targets when **both** hold:

1. the agent carries `maintenance.release_watch` in this registry, and
2. the agent's `cli_manifests/<agent>/RULES.json` carries an `acquisition` block.

The registry MUST NOT gain a separate field for this, because it could disagree with the manifest it describes.
`xtask manifest-acquisition-plan` enforces the rule and gives a distinct error for each reason (`UnknownAgent`,
`NotEnrolled`, `NoAcquisitionBlock`). `agent update` uses the same plan.

The two sources are independent. `maintenance.release_watch.upstream.source_kind` says where releases are announced;
`acquisition.source_kind` in the manifest says where programs are downloaded from.
