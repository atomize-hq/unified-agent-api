# Codex native interaction contract

Status: **Removed.** This described `CodexBackend::with_interaction_handler`, which let a host answer Codex's
approval questions during a run through the shared API. The handler and its types are gone, together with the
app-server way to run Codex.

- Every Codex run is `codex exec`, and no run asks anybody. See
  [the streaming exec contract](codex-streaming-exec-contract.md).
- `agent_api.exec.non_interactive=false` and any approval policy other than `never` are refused before anything
  starts.
- A host that wants to answer such questions can drive an app server itself with the codex crate. See
  [the app-server contract](codex-app-server-jsonrpc-contract.md), "The client API of the codex crate".

This page stays because older documents link to it.
