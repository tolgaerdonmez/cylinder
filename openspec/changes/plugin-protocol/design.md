# Design

## Context

See proposal.md - Why.
V1 (`core-min`) gives a generic runtime: name-keyed service slots holding typed `Arc<T>`, plugins as fibers with dependency waiting, typed events whose mode is an associated type, in-memory effects, a TOML loader, and a SQLite journal whose compensators are registered per Rust type (`EffectKind`).
The kernel (capability parser, rule layers, `decide` = stricter of floor and the `policy/decide` waterfall, the `policy`/`approvals` provide guard) lives in the root crate.
V2 (grants, `github-app`, approvals factors, redaction) is being built in parallel and has not landed, so this phase must not depend on it and should touch V1 files as little as possible.
Spike §15.4 proved the transport: newline-delimited JSON-RPC, a task per incoming request, one serialized writer, stderr drained continuously, single-use `next` tokens.

## Goals / Non-Goals

**Goals:**

- One extension contract: everything a native plugin can do through `Ctx` a protocol plugin can do through messages, minus holding host pointers.
- Laziness by construction: registrations come from manifests, processes start on first use.
- The trust decision is explicit, pinned and re-checked before plugin code runs.
- `cylinder-core` stays free of cylinder types; the host is generic too and cylinder supplies its events, services and providers through adapters.

**Non-Goals:**

- Sandboxing or enforcing manifest intents (D12: plugins are fully trusted).
- Remote plugin sources, lockfile sync and indexes (V9); WASM (X-9).
- The `strong` owner factor (V2): this phase consumes an approval, it does not collect one.
- Reconciling with V2's grant command: the provider registry and `render/output` defined here are the contract V2's grant flow and output path call.

## Approach

```
cylinder (bin `cy`)
  src/plugins/  bridge: PolicyDecide, RenderOutput, the `state` adapter        ┐ cylinder-specific
                providers: `providers` registry + host extension (issue/journal)│
                trust: add/upgrade/disable/remove, store, pins, signatures     │
                cli: `cy plugin …`, plugin commands, output via render/output  ┘
        │
cylinder-plugin-host (generic)
  Host ── Installed { manifest, store dir, config }  ── per plugin: a runtime fiber
   │        fiber start = register stubs from the manifest (no process):
   │          services → proxy (typed via adapter, else JSON service)
   │          listeners → typed listener that forwards (wire events only)
   │          compensators → journal dynamic kind
   │          commands, extension registrations (providers)
   ├─ Conn (one process per plugin per `cy` run, started on first use)
   │     writer task ← mpsc, reader task → responses / incoming requests (task each),
   │     stderr task → log sink; crash fails all pending calls; per-call timeout
   ├─ Bridge: wire events (Emit/Parallel/Serial/Waterfall only), local events,
   │          service adapters (export typed → JSON, import JSON → typed)
   └─ ScriptConn: same request surface, runs scripts instead of a process
        │
cylinder-plugin-sdk (generic, no runtime)          cylinder-core (V1 + additions)
  protocol types, method names, error codes,         journal: dynamic kinds (intent/commit/
  manifest types + validation, Rust SDK serve()      compensator by name), live effects per kind
                                                     shared_state: namespaced KV + state/changed
sdk/ts, sdk/python: SDKs; *.gen.* constants generated from cylinder-plugin-sdk
plugins/samples: conformance (ts, py), deploy-box-ssh (script)
cylinder-plugin-conformance: suite + native twin + prebuilt Rust sample
```

Data flow of a call into a plugin: native code calls a proxy → `Host::conn(plugin)` starts the process if needed (verifying the pinned tree hash first, then `initialize` with the validated config) → request on stdin → the plugin may call back (`host/call`, `next/invoke`, `event/dispatch`) on the same pipe, each answered by a host task running with that plugin's `Ctx` (so attribution and namespacing are the plugin's) → response resolves the pending call or a timeout/crash error.

A security-event command calls `Host::prepare(fires)` before acting, which starts every plugin listening to those events and fails the command if any cannot start.

## Design Decisions

### Manifest is the source of registrations

- **Alternatives**: the plugin registers everything at `initialize` (Cordis-like, needs the process to know what exists); manifest-only.
- **Choice**: the manifest declares, the host registers stubs from it; runtime `register` requests are accepted only if declared (idempotent) and refused otherwise.
- **Why**: X-5 laziness needs the graph without spawning; X-4 "host refuses registrations the manifest does not declare" falls out.

### Typed contracts cross the boundary only through adapters

- **Alternatives**: expose name-keyed `Any` access to everything; require every service to be JSON-native.
- **Choice**: the host app registers per-service adapters (typed ↔ JSON) and per-event wire bridges; a service with no adapter is a JSON service visible only to the host and other plugins by name.
- **Why**: plugin-runtime §2.1 - name-keyed access only through a schema'd adapter; keeps native consumers typed (X-2 replacement of `github` keeps `Arc<dyn …>` consumers unchanged).

### Mode rules enforced twice

- **Choice**: a wire bridge exists only for modes with a `WireMode` impl (`bail` has none - compile error), and the registration step refuses manifests that listen to a local (non-wire) event, naming its mode.
- **Why**: X-4 acceptance "compile/registration check"; core `bail` is synchronous and cannot await a process.

### Host-side journaling for providers

- **Alternatives**: providers journal their own intents through the `journal` host service only.
- **Choice**: cylinder's provider extension journals the intent (declared compensator kind) before `provider/issue` and commits the returned handle; plugins may additionally journal declared kinds themselves.
- **Why**: intent-before-effect holds even if the plugin crashes mid-issue (X-12), and script providers get the same guarantee with no protocol at all (X-6).

### Hash check before code runs, manifest check at load

- **Choice**: at load the manifest file is verified against its pinned hash (registrations come from it); the whole tree is verified when the process or a script is about to start.
- **Why**: tamper refusal (X-7) without hashing every plugin on every `cy` call (N-1 budget).

### Pins live in the owner config

- **Choice**: `[plugins.<name>] source/version/hash/manifest/signed/publisher/enabled` in `cylinder.toml`, edited with formatting preserved; the store is content-addressed and read-only.
- **Why**: plugin-runtime §7.1d - the owner config is the lockfile and stays a plain dotfile; V9's `sync` reads the same pins.

## Risks / Trade-offs

- [V2 defines its own provider registry or `render/output`] → both are small, named after the design's service/event catalog (§6.1, §6.3); the later merge keeps one and points the other at it.
- [A plugin floods stderr or never exits] → stderr is drained continuously into a bounded log; shutdown waits a short grace period, then kills.
- [Emit to a plugin that is not running] → emit is fire-and-forget: the host starts it in a background task and the run waits for those tasks at shutdown; failures are recorded, never raised (emit is never security-relevant).
- [Same-UID tampering of the store on macOS] → the hash check detects accidental and naive changes; like the rest of macOS v1 it is advisory (K-4).
- [A plugin writes into its own directory (Python's bytecode cache) and so changes the tree its pin covers] → stored trees are sealed read-only, directories included, and the samples run Python with `-B`.
- [A plugin built for another cylinder version listens to an event this host does not have] → that listener is left unwired with a log note instead of refusing the plugin; a mode mismatch or a host-only `bail` event is still refused.
- [Interpreters missing on a box] → the plugin fails to start with the spawn error naming the command; tests require `bun` and `python3`, and the nix check inputs provide them.
