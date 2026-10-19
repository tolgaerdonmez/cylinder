# Proposal

## Why

Every later cylinder phase (GitHub slice, secrets, boxes, protocol plugins) is written as plugins on a Cordis-style runtime, and a grant outlives the process that issued it.
Before any of that can be built, the project needs the generic runtime, a durable journal that lets a later `cy` process undo what an earlier one did, an audit log that cannot be skipped, and the kernel rules that no plugin can bypass.
This is phase V1 `core-min` of the build order (requirements v3 §17) and covers requirements X-1, L-5, A-1, P-11 and the N-6 build spike.

## What Changes

- The single `cylinder` crate becomes a Cargo workspace: the root package `cylinder` (binary `cy`) plus two new crates, `cylinder-core` (generic runtime, no cylinder types) and `cylinder-core-macros` (`#[derive(Inject)]`).
- `cylinder-core` provides a typed service registry with isolated scopes, plugins loaded as fibers with dependency waiting, reversible in-memory effects torn down in reverse order one at a time, typed events whose dispatch mode (emit, waterfall, parallel, serial, bail) is checked at compile time, and a TOML configuration loader that validates against each plugin's config type and never executes or interpolates anything.
- `cylinder-core` provides a durable effect journal on SQLite: two-phase journaling (intent, then commit handle), per-kind versioned and schema-validated payloads, compensators that receive only the validated payload, the durable fiber's record and fixed roots, optional row authentication with a host-held key, disposal in reverse order by any later process, garbage collection of crashed intents and interrupted disposals, and a diagnostics report that names missing compensators.
- `cylinder-core` provides an append-only, hash-chained audit log written inside the same SQLite transaction as the operation it records, so a failed append fails the operation; every record names the plugin that caused it.
- The `cylinder` crate gains a kernel skeleton: verdicts, a capability parser, layered rule sets (built-in, owner, project) with locked rules, a policy decision whose final verdict plugins can only make stricter, a factor-record check for `strong`, an account allowlist, and a guard that refuses a replacement `policy` or `approvals` provider unless the owner config allows it and a `strong` factor record backs it.
- `cy` gains two kernel commands that the journal needs: `cy gc` (retry crashed intents and interrupted disposals, dispose expired fibers) and `cy doctor` (report journal and audit health, including open effects with no compensator).
- A nix package expression (`nix/package.nix`) builds the workspace; the N-6 spike records `nix build` results for macOS and Linux with `reqwest` and `jsonwebtoken` (aws-lc-rs) added.

## Capabilities

### New Capabilities

- `plugin-runtime`: the generic `cylinder-core` runtime - service registry and scopes, plugins and dependency waiting, in-memory effects, compile-time event modes, and the TOML configuration loader (X-1).
- `durable-effects`: the durable effect journal, compensators, garbage collection and diagnostics, including `cy gc` and `cy doctor` (L-5).
- `audit-log`: the in-transaction, hash-chained, attributed audit log (A-1).
- `kernel-invariants`: the policy and approval rules no plugin can bypass (P-11).
- `nix-build`: building the workspace with nix on macOS and Linux (N-6).

### Modified Capabilities

None - `openspec/specs/` is empty; this is the first change.

## Impact

- Code: new `crates/cylinder-core`, `crates/cylinder-core-macros`; new `src/lib.rs` and kernel modules in the root crate; `src/main.rs` gains `gc` and `doctor`; new `nix/package.nix`.
- Dependencies: `tokio` (current-thread), `futures`, `serde`, `serde_json`, `toml`, `schemars`, `rusqlite` (bundled SQLite), `sha2`, `hmac`, `thiserror`, `serde_path_to_error`, `syn`/`quote`/`proc-macro2`; dev: `trybuild`, `tempfile`.
- State on disk: one SQLite database in the cylinder state directory (`CYLINDER_STATE_DIR`, default `$XDG_STATE_HOME/cylinder` or `~/.local/state/cylinder`).
- Out of scope (V2+): GitHub, sops, keys, policy tiers beyond the skeleton, grants and every other CLI command.
