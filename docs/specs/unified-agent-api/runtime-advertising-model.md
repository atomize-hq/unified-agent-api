# Built-in runtime capability advertising model

Status: Approved, revision 1 (2026-10-20).

This contract governs the restricted advertising implementation for the registry-owned
built-ins, `claude_code` and `codex`. It uses RFC 2119 keywords.
The [capability schema](capabilities-schema-spec.md) owns capability semantics.

## Authored inputs and runtime semantics

`crates/xtask/data/agent_registry.toml` MUST remain the only authored capability inventory.
`runtime-advertising-model` projects its declarations into the private generated Rust table
`crates/agent_api/src/runtime_advertising/data.rs`. Every built-in MUST be represented,
independently of its publication settings and enabled features. Generation MUST NOT
import manifest command filters or publication targets into runtime advertising.

The runtime and tooling MUST compile the same private, standard-library-only
`crates/agent_api/src/runtime_advertising/evaluator.rs` source. Runtime evaluation MUST NOT read
a repository, parse manifests, invoke tooling or perform I/O. The public backend trait,
configuration APIs, defaults, registration and capability meanings are unchanged.

The result is the sorted set union of `always_on`, `backend_extensions`, matching `target_gated`
ids and matching `config_gated` ids. A gate without a host restriction matches every host.
A restricted host list is an OR of exact `(OS, architecture)` pairs; each pair requires both
values. A configuration condition is ANDed with the host condition. Alternative gates for the
same id MUST be unioned rather than overwritten. Empty restricted host lists and unsupported
configuration keys or target labels MUST fail validation.

Revision 1 interprets target labels as follows:

| Upstream label | Runtime OS | Runtime architecture |
| --- | --- | --- |
| `x86_64-unknown-linux-musl` | `linux` | `x86_64` |
| `linux-x64` | `linux` | `x86_64` |
| `aarch64-apple-darwin` | `macos` | `aarch64` |
| `darwin-arm64` | `macos` | `aarch64` |
| `win32-x64` | `windows` | `x86_64` |

Linux GNU and musl deliberately occupy the same runtime cell. The current implementation has
no environment/libc predicate. The host adapter MUST return `std::env::consts::OS` and `ARCH`
directly. Unconditional ids remain available on other hosts.

Codex and Claude MUST pass their actual `allow_mcp_write`, `allow_external_sandbox_exec` and
`allow_approval_hooks` fields directly. The supported default is derived `Default` on plain bool fields, all false.
The condition `allow_approval_hooks` also matches when `allow_external_sandbox_exec` is set, which permits more.
Constructors MUST store the supplied configuration unchanged. A backend with none of these fields MUST
pass the inactive configuration. A declaration requiring an absent
configuration input MUST fail rather than inventing an input or default.

## Generation and checks

```bash
cargo run -p xtask -- runtime-advertising-model
cargo run -p xtask -- runtime-advertising-model --check
```

The first command regenerates only `data.rs`, deterministically. `--check` MUST write nothing and MUST fail when
the committed data differ from the registry's projection. Exit status is 0 for success, 2 for a mismatch
and 1 for an operational failure.

`--check` compares data, not behaviour. What the real backends advertise is tested by
`crates/agent_api/tests/runtime_advertising_bridge.rs`: it builds each backend with each combination of its
settings and compares its answer with a list kept by hand, on the host that runs the test.

Both run in `make preflight` and in CI.
