# Implementation Plan

## Technical Decisions

### D1: Crate split

- **Options considered**:
  - Put protocol types and the host inside `cylinder-core` - one crate, but the Rust SDK would then pull the whole runtime and SQLite into every plugin binary.
  - `cylinder-plugin-sdk` (protocol + manifest + Rust SDK, no runtime) and `cylinder-plugin-host` (host on `cylinder-core` + sdk), plus `cylinder-plugin-conformance` (suite, native twin, prebuilt sample binary).
- **Choice**: the three new crates; `cylinder-core` gains only additive modules.
- **Rationale**: plugin-runtime §8 names `cylinder-plugin-sdk`; the conformance crate is where `CARGO_BIN_EXE_*` of the sample binary is visible to the suite; small V1 diff keeps the V2/V4 merges easy.

### D2: Dynamic names in a `&'static str` registry

- **Options considered**:
  - Change `ServiceKey`/`Requirement` to owned names - touches every V1 call site and the derive macro.
  - Intern manifest names once per process (`Box::leak` behind a set) and use the existing APIs.
- **Choice**: interning in the host (`intern(&str) -> &'static str`).
- **Rationale**: bounded by the number of installed manifests per short-lived process; no V1 API change.

### D3: Transport implementation

- **Options considered**:
  - LSP `Content-Length` framing - robust for binary payloads, more SDK code.
  - Newline-delimited JSON (spike §15.4) - trivial in every language, messages never contain raw newlines once serialized.
- **Choice**: newline-delimited JSON; host side `tokio::process` with a writer task fed by an `mpsc` channel, a reader task that resolves `oneshot`s for responses and spawns a task per incoming request, and a stderr task feeding a bounded log; `kill_on_drop`.
- **Rationale**: spike rules (never await in the read loop, one writer, drain stderr).

### D4: Mini schema for payloads and config

- **Options considered**:
  - A JSON Schema validator crate - large dependency tree for a few flat records.
  - Manifest-declared field maps (`name = "string" | "integer" | "boolean" | "array" | "object"`, optional with a `?` suffix), unknown fields refused.
- **Choice**: the field maps, validated in `cylinder-plugin-sdk::manifest::Fields`, used for config and compensator payloads.
- **Rationale**: L-5 "payloads schema-validated and versioned per kind"; X-1 config validation, without code in config.

### D5: Tree hash and store

- **Options considered**:
  - Hash an archive of the plugin - depends on archive determinism.
  - sha256 over a sorted list of `(relative path, executable bit, sha256(content))`, symlinks refused, `cylinder-plugin.sig` excluded.
- **Choice**: the sorted list; store at `<state>/plugins/store/<hex>/`, files made read-only (`0444`/`0555`).
- **Rationale**: deterministic across machines (V9 `sync`), signature lives beside the tree it signs.

### D6: Signatures

- **Options considered**:
  - minisign / an ed25519 crate - new key format for owners to manage.
  - SSH signatures (`ssh-keygen -Y sign/verify`, namespace `cylinder-plugin`) over the line `sha256:<hex>`.
- **Choice**: SSH signatures through the system `ssh-keygen`; trusted publishers in the owner config as `[trust.publishers] <name> = "<ssh public key>"`.
- **Rationale**: plugin-runtime §7.2.4 allows SSH signatures; owners already have SSH keys; no crypto in our crate.

### D7: Pin edits

- **Options considered**:
  - Rewrite `cylinder.toml` from `toml::Table` - loses the owner's comments and order.
  - `toml_edit` document edits of `[plugins.<name>]` only.
- **Choice**: `toml_edit`.
- **Rationale**: the owner config is a hand-kept dotfile (plugin-runtime §7.1d).

### D8: SDK constants generation

- **Options considered**:
  - Full code generation of SDKs from the schema - large generator for three tiny SDKs.
  - Generate the shared constants (protocol version, method names, error codes, modes) from the Rust protocol module into `sdk/ts/protocol.gen.ts` and `sdk/python/cylinder_plugin_protocol.py`; a test fails when they drift; samples vendor the SDK files (a test checks the copies are identical).
- **Choice**: constants generation plus drift and vendoring tests; `CYLINDER_REGENERATE=1` rewrites them.
- **Rationale**: X-9 "schema is the single source"; plugin trees must be self-contained to be content-addressed.

### D9: Approval source in the CLI

- **Options considered**:
  - Implement the TTY passphrase factor here - duplicates V2 (P-9).
  - Decide through the kernel; `word` takes `--quote`; `strong` returns pending (exit 3) until a factor provider exists, unless the owner lowered the tier in `policy.toml`.
- **Choice**: the latter; the library API takes an `Approval` so V2 plugs its factor in.
- **Rationale**: fail closed without inventing a second factor.

### D10: Unknown events and sealed stores (found while building)

- **Options considered**:
  - Refuse a plugin whose manifest names an event the host does not know - catches typos, but a plugin written for a later cylinder (or for another host) cannot load at all.
  - Leave such a listener unwired and log it; keep refusing mode mismatches and host-only `bail` events.
- **Choice**: leave it unwired; and seal stored trees read-only (directories too), because Python wrote `__pycache__` into a stored plugin and its next start was refused as tampered.
- **Rationale**: X-4 refuses what the manifest does not declare, not what the host lacks; X-7's pin must keep matching an honest plugin.

## File / Module Layout

- `Cargo.toml` (modified): workspace members, `toml_edit`, host/sdk dependencies.
- `crates/cylinder-plugin-sdk/` (new): `protocol.rs` (versions, methods, error codes, message params/results with `JsonSchema`), `manifest.rs` (manifest types, `Fields`, validation, diff), `rpc.rs` (line framing), `serve.rs` (Rust SDK), `codegen.rs` (TS/Python constants), `schema.rs`; `tests/generated.rs`.
- `crates/cylinder-plugin-host/` (new): `bridge.rs` (wire events, `WireMode`, service adapters, `JsonService`), `conn.rs` (process connection), `script.rs` (script connection), `host.rs` (installed plugins, fibers, stubs, lazy/eager start, commands, accounting, shutdown), `intern.rs`, `tree.rs` (tree hash, verification); `tests/` + `tests/ui/` (bail compile-fail).
- `crates/cylinder-plugin-conformance/` (new): `src/lib.rs` (scenarios, bridge, native twin), `src/bin/conformance-plugin.rs` (prebuilt Rust sample), `tests/conformance.rs`, `tests/process.rs` (laziness, crash, hang, version, logs).
- `crates/cylinder-core/src/journal.rs` (modified): dynamic kinds (`intent_dynamic`, `commit_dynamic`, `compensator_dynamic`), `live_by_kind`.
- `crates/cylinder-core/src/shared_state.rs` (new): `SharedState`, `StateChanged` event.
- `src/plugins/mod.rs` (new): cylinder bridge (PolicyDecide, RenderOutput, `state`), security event list, host construction from config.
- `src/plugins/providers.rs` (new): `CapabilityProvider`, `Providers` registry, host extension with intent/issue/commit.
- `src/plugins/trust.rs` (new): pins, store, install/upgrade/disable/enable/remove, signatures, diff, project requires.
- `src/plugins/cli.rs` (new): `cy plugin add|upgrade|disable|enable|remove|list|show|schema|hash|doctor`, plugin command dispatch with exit codes and `--json`, and the plugin session `cy gc` / `cy doctor` use.
- `src/kernel/capability.rs`, `src/kernel/mod.rs` (modified): serde for `Capability`/`DecideArgs` (wire form re-parses).
- `src/main.rs` (modified): `plugin` subcommand, external plugin commands, compensator stubs for `gc`/`doctor`.
- `sdk/ts/` (new): `cylinder-plugin.ts`, `protocol.gen.ts`; `sdk/python/` (new): `cylinder_plugin.py`, `cylinder_plugin_protocol.py`.
- `plugins/samples/conformance-ts/`, `plugins/samples/conformance-py/`, `plugins/samples/deploy-box-ssh/` (new).
- `tests/fixtures/plugins/` (new): small Python plugins for kernel, replacement, redaction and crash cases.
- `nix/package.nix` (modified): fileset includes `sdk`, `plugins`; check inputs `python3`, `bun`, `openssh`.

## Data & Migrations

- New table `shared_state(key TEXT PRIMARY KEY, value TEXT NOT NULL, version INTEGER NOT NULL, writer TEXT NOT NULL, updated_at INTEGER NOT NULL)`, created with `CREATE TABLE IF NOT EXISTS` when the service opens; no change to `SCHEMA_VERSION` (additive, older binaries ignore it).
- Journal rows for dynamic kinds use the existing `effects` columns (`kind`, `version`, `payload`, `handle`).
- Plugin store directory `<state>/plugins/store/`; pins in `<config>/cylinder.toml`.
- Rollback: deleting the store directory and the `[plugins.<name>]` pins returns to V1 behaviour; the extra table is inert.

## Build Steps

1. SDK crate: protocol types, manifest + `Fields` + validation + diff, framing; schema; unit tests - `cargo test -p cylinder-plugin-sdk` green.
2. Core additions: dynamic journal kinds and live-by-kind, shared state - existing core tests plus new cases green.
3. Host crate: bridge, connection, script connection, host fibers and stubs, lazy/eager start, timeouts, crash handling, tree verification - host tests green.
4. SDKs (Rust serve, TypeScript, Python) and generated constants; samples; conformance crate with native twin and prebuilt sample - conformance suite green for native, TS, Python and Rust samples.
5. cylinder side: kernel serde, bridge, providers extension, trust model, CLI wiring, `gc`/`doctor` compensator stubs - root tests green.
6. Nix package update; `nix build` on aarch64-darwin.
7. fmt, clippy pedantic, full test run, `openspec validate plugin-protocol --strict`.

## Test Plan

- `crates/cylinder-plugin-sdk/tests/manifest.rs` (unit): manifest parse/validation errors located, `Fields` validation, diff - "Invalid manifest located", "Wrong config type refused".
- `crates/cylinder-plugin-sdk/tests/generated.rs` (unit): generated constants and vendored SDK copies match - "Generated constants are current".
- `crates/cylinder-core/tests/journal.rs`, `tests/shared_state.rs` (unit): dynamic kinds, undeclared kind refusal at host level, namespaces, CAS transaction, `state/changed` - "Namespaces enforced", "Transaction is all or nothing".
- `crates/cylinder-plugin-host/tests/compile_fail.rs` + `tests/ui/bail_bridge.rs` (compile-fail) - "Bail listener refused" (compile half).
- `crates/cylinder-plugin-conformance/tests/conformance.rs` (integration, real processes): every scenario for native twin, TypeScript, Python and Rust samples - "TypeScript and Python samples pass", "Native twin passes the same scenarios", services/events/dispatch/state/commands/providers/compensators scenarios.
- `crates/cylinder-plugin-conformance/tests/process.rs` (integration): version negotiation, stderr flood, lazy start accounting, eager security start, crash then fresh process, hang timeout, bail registration refusal, undeclared registration, unload keeps durable effects, compensator from a second host.
- `tests/plugin_kernel.rs` (integration, cylinder): looser protocol verdict overridden, replacement `policy` refused, hung `policy/decide` denies.
- `tests/plugin_replace.rs` (integration): disable native `github-app` stand-in, Python plugin provides `github` + provider, grant issues and ends end to end; crash during issue rolls back both effects.
- `tests/plugin_script.rs` (integration): `deploy-box-ssh` sample with a fake `ssh`; failing issue script; observer; script command.
- `tests/plugin_cli.rs` (integration, `cy` binary): add pending without factor, add with lowered tier, pin written, tampered store refuses, upgrade diff, signatures (trusted, untrusted, unsigned flag), disable/enable, remove with open effects refused, `requires` reported never installed, `cy plugin schema`, plugin command, crashing redaction plugin fails output closed, planted fake secret not printed.

## Verification

- `cargo fmt --check` - no diff.
- `cargo clippy --all-targets -- -D warnings` (workspace) - no warnings.
- `cargo test --workspace` - all pass (needs `bun`, `python3`, `ssh-keygen` on PATH).
- `npx -y @fission-ai/openspec@1.14.3 validate plugin-protocol --strict` - valid.
- `nix build` - succeeds; `result/bin/cy plugin schema` prints the schema.
