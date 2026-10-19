# Proposal

## Why

cylinder must let people add and replace any part of it without rebuilding `cy`: a prebuilt binary, a TypeScript or a Python program, or a few shell scripts (requirements v3 §10, plugin-runtime §7.1-7.1c).
The V1 runtime only knows in-process Rust plugins, so today nothing outside the `cy` binary can provide a service, wrap a policy decision, add a command or undo a durable effect.
This is phase V8 `plugin-protocol` of the build order (requirements v3 §17) and covers requirements X-2, X-3, X-4, X-5, X-6, X-7 and X-12.

## What Changes

- A versioned plugin protocol, `cylinder-plugin/1`: JSON-RPC 2.0 over a plugin's stdin and stdout, one JSON message per line, bidirectional, with a negotiated version at `initialize`.
- A plugin manifest, `cylinder-plugin.toml`, read without starting the plugin: command line, protocol version, services provided and injected, events listened to (with their mode) and dispatched, commands, capability providers, compensator kinds with their payload fields, config fields, and informative intents.
- A protocol host on top of the V1 runtime: every installed plugin becomes a runtime plugin whose services, listeners, commands, providers and compensators are registered from its manifest, while its process starts only when something on the current command's path calls into it; listeners on security events start eagerly and fail closed.
- Services cross the boundary both ways: a protocol plugin can provide (and so replace) a service that native code consumes through a typed adapter, and can call the host services it injected. All five event modes are typed at compile time; protocol listeners are allowed for `emit` (fire-and-forget), `parallel`, `serial` and `waterfall` (with a single-use `next` token), and refused for the synchronous `bail` mode.
- A shared `state` service (namespaced, transactional key-value documents in the cylinder database with a `state/changed` event) that native and protocol plugins use the same way.
- Durable effects from plugins: compensator kinds declared in a manifest are registered with the journal without starting the plugin; whichever later `cy` process disposes a grant starts the plugin and calls its compensator.
- Plugin crash or hang mid-call: pending calls fail with a structured error, rollback runs, and a hung call times out with deny semantics.
- Script plugins (`kind = "script"`): a manifest maps provider issue/revoke, observer listeners and commands to scripts, and the host speaks the protocol on the scripts' behalf.
- SDKs: a Rust crate, a TypeScript module and a Python module, each "implement handlers, call `serve()`"; the protocol constants they share are generated from the Rust protocol types, and `cy plugin schema` prints the protocol's JSON Schema.
- A conformance suite that runs the same scenarios against a native Rust plugin, a TypeScript sample, a Python sample and a prebuilt Rust binary sample.
- The trust model: `cy plugin add <path>` shows the manifest, needs the `strong` tier by default, copies the plugin into a read-only content-addressed store and pins version, tree hash and signature state in the owner config; a changed tree refuses to start; `cy plugin upgrade` shows the manifest diff; optional SSH signatures from owner-trusted publishers; `cy plugin disable` is the kill switch; `cy plugin remove`/`disable` refuse while the plugin's durable effects are open unless `--abandon` (`strong`); a project's `requires` is only reported, never installed.
- A first cylinder capability-provider registry (`providers`) so a protocol or script plugin can provide a capability (for example the `github` provider) that the grant flow issues through, plus the `render/output` waterfall that plugin command output passes through.

## Capabilities

### New Capabilities

- `plugin-protocol`: the protocol, manifests, the host (lazy and eager start, service and event bridging, commands, providers, compensators, shared state), crash and hang handling, SDKs, schema and conformance (X-2, X-3, X-4, X-5, X-12).
- `script-plugins`: script-backed providers, compensators, observers and commands (X-6).
- `plugin-trust`: installation, pinning, tamper refusal, upgrade diffs, signatures, approval tiers, kill switch, removal with open effects, project requests (X-7).

### Modified Capabilities

None - `openspec/specs/` is still empty (V1's change is not archived); this change only adds capabilities.

## Impact

- Code: new crates `crates/cylinder-plugin-sdk` (protocol types, manifest, Rust SDK), `crates/cylinder-plugin-host` (the host) and `crates/cylinder-plugin-conformance` (suite and the prebuilt sample); `cylinder-core` gains dynamic compensator kinds in the journal and the shared `state` service; the root crate gains `src/plugins/` (cylinder's event and service bridge, providers, trust model, CLI) and `cy plugin ...` plus plugin-defined commands; new `sdk/ts`, `sdk/python` and `plugins/samples/`.
- Dependencies: `tokio` gains the `process` and `io-util` features; new `toml_edit` (pin writing that keeps the owner's formatting). SSH signature checks use the system `ssh-keygen`.
- Test tools: the TypeScript sample runs with `bun`, the Python sample with `python3`; the nix package adds both and `openssh` to the check inputs.
- State on disk: a plugin store under the state directory, pins in the owner config (`cylinder.toml`), a `shared_state` table in the cylinder database.
- Out of scope: remote sources (`github:`, URL, `npm:`, `pypi:`), lockfile `sync`, indexes and presets (V9); the `strong` owner factor itself and `cy panic` (V2); the real `github-app` plugin (V2) - this change proves replacement with a native stand-in.
