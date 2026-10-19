# Implementation Plan

## Technical Decisions

### D1: Workspace shape

- **Options considered**:
  - Virtual workspace with `crates/cylinder` - clean tree, but moves the existing package and changes how `cargo run` resolves the binary.
  - Root package `cylinder` plus `crates/cylinder-core` and `crates/cylinder-core-macros` as members, with `default-members` listing all three - no move, documented commands keep working.
- **Choice**: root package plus members, shared `[workspace.lints]`.
- **Rationale**: design.md - "Workspace keeps the root package"; AGENTS.md commands stay correct.

### D2: Async model and futures

- **Options considered**:
  - `async-trait` for dyn-compatible async methods - extra macro dependency.
  - Native `async fn` / RPITIT for the typed `Plugin` trait and `BoxFuture` (from `futures`) wherever a trait object or stored closure is needed.
- **Choice**: native async in `Plugin::apply`; `BoxFuture<'static, _>` for listeners, disposers and compensators; `tokio` current-thread runtime in `cy`.
- **Rationale**: the pinned toolchain (1.99) has stable RPITIT; stored callbacks must be type-erased anyway.

### D3: Registry storage

- **Options considered**:
  - `HashMap<&'static str, Box<dyn Any>>` per scope with a typed `ServiceKey<T>` - matches plugin-runtime §2.1.
  - `TypeId`-keyed map - cannot hold two services of the same trait under different names.
- **Choice**: name-keyed slots holding `Arc<T>` boxed as `Any`; `ServiceKey<T: ?Sized>` constants plus a `Service` trait (`const NAME`) so `#[derive(Inject)]` can resolve `Arc<dyn Trait>` fields by type, with `#[inject(key = PATH)]` to override.
- **Rationale**: X-1 "typed service registry"; derive needs a type-to-name mapping.

### D4: Event mode encoding

- **Options considered**:
  - One trait per mode - a type could implement two mode traits.
  - `Event` with an associated `type Mode`, dispatchers bounded on `Event<Mode = mode::X>`.
- **Choice**: associated `Mode` type (sealed marker types `Emit`, `Parallel`, `Serial`, `Bail`, `Waterfall`) and an associated `Out`.
- **Rationale**: a type has one `Event` impl, so one mode; mismatches are type errors (X-1 compile-fail tests via `trybuild`).

### D5: Configuration parsing and error location

- **Options considered**:
  - `toml_edit` for spans - second TOML implementation in the tree.
  - `toml` 1.x: `toml::Table` for merging plus `toml::de::DeTable::parse` (span-preserving) for locating errors; `serde_path_to_error` for the failing key path.
- **Choice**: `toml` 1.x with `DeTable` spans, `serde_path_to_error`, `schemars` for each plugin's JSON Schema.
- **Rationale**: N-7 "fails closed with file and line"; one TOML dependency.

### D6: Storage engine and connection handling

- **Options considered**:
  - A file-per-row journal - no transactions shared with audit.
  - SQLite through `rusqlite` with the `bundled` feature - one file, transactions, WAL.
- **Choice**: `rusqlite` bundled; WAL; `busy_timeout` 5 s; `BEGIN IMMEDIATE` for every write; schema version in `PRAGMA user_version`.
- **Rationale**: A-1 requires audit inside the operation's transaction; L-10 asks for WAL and busy timeout; bundled SQLite avoids a system library in nix.

### D7: Journal states, claims and leases

- **Options considered**:
  - Writer pid liveness - pid reuse, no meaning across boxes.
  - Lease timestamps in the row, claimed with conditional `UPDATE`.
- **Choice**: effect states `intent | open | disposing | disposed | failed | refused`; fiber states `active | disposing | disposed`; `lease_until` (unix ms) plus a random `owner` tag per process; default intent lease 15 min, claim lease 5 min, both configurable; a fiber-level claim serializes disposal of one fiber.
- **Rationale**: design.md - "Garbage collection uses claim leases"; the fiber claim keeps reverse order even with concurrent disposers.

### D8: Payload validation and row authentication

- **Options considered**:
  - Per-kind validation only.
  - Typed payloads (`serde`, kinds should use `deny_unknown_fields`) plus a generic string check (absolute path, `~`, `$`, `..`, NUL) on every payload, handle and fiber record; optional HMAC-SHA256 tag per row.
- **Choice**: both layers; `RowAuthenticator` trait with an `HmacSha256` implementation over a canonical row encoding; kinds declare `VERSION` and an `upgrade(from, value)` step.
- **Rationale**: L-5 "never free-form payload", "payloads schema-validated and versioned", "rows authenticated with a cylinder-only key".

### D9: Audit hash chain

- **Options considered**:
  - Audit as an event listener - can be skipped (AR-10).
  - Audit append inside the store transaction, SHA-256 over a JSON array `[seq, at, plugin, action, subject, data, prev]`, `BEFORE UPDATE/DELETE` triggers raising `ABORT`.
- **Choice**: the second.
- **Rationale**: A-1.

### D10: Kernel decision and guard

- **Options considered**:
  - Clamp in an outermost waterfall listener - pre-emptable by `prepend`.
  - Host code computing the floor and taking `max(floor, result)` after dispatch; a runtime provide guard registered by the host before plugins load.
- **Choice**: the second; rule matching picks the most specific pattern in a layer (most literal characters), ties go to the stricter verdict; a parse error or listener error yields `deny`.
- **Rationale**: P-11; design.md - "Kernel invariants are host code".

### D11: Nix packaging

- **Options considered**:
  - `nix/package.nix` with nixpkgs `rustPlatform` - nixpkgs ships rustc 1.98.1, below the pinned 1.99.
  - `flake.nix` with `rust-overlay` reading `rust-toolchain.toml` and `makeRustPlatform`.
- **Choice**: `flake.nix` + `flake.lock` + `nix/package.nix` (callPackage-able, takes `rustPlatform`).
- **Rationale**: N-6 requires building with the pinned toolchain; a system configuration (nix-darwin or NixOS) can consume the flake or the package file (N-5).

### D12: Two-process tests

- **Options considered**:
  - A separate fixture binary in `cylinder-core` - ships an extra binary.
  - Re-running the integration test binary itself with an environment variable that selects a harness command.
- **Choice**: self re-exec harness in `crates/cylinder-core/tests/journal_process.rs`.
- **Rationale**: real separate processes (L-5 acceptance) without adding a binary to the package.

## File / Module Layout

```
Cargo.toml                                  (modified) workspace + root package
flake.nix, flake.lock                       (new) nix build with the pinned toolchain
nix/package.nix                             (new) package expression
src/main.rs                                 (modified) clap: `gc`, `doctor`
src/lib.rs                                  (new) library root of the cylinder crate
src/kernel/mod.rs                           (new) Kernel: floor, decide, approval check, install guard
src/kernel/capability.rs                    (new) capability parser
src/kernel/verdict.rs                       (new) Verdict ordering
src/kernel/rules.rs                         (new) rule layers from TOML
src/state.rs                                (new) state dir resolution, open store + journal, doctor/gc reports
tests/cli.rs                                (modified) `cy gc`, `cy doctor`, planted-secret output test
tests/kernel.rs                             (new) kernel invariants
crates/cylinder-core/src/lib.rs             (new) re-exports
crates/cylinder-core/src/error.rs           (new) core error type
crates/cylinder-core/src/runtime.rs         (new) Runtime, Ctx, scopes, registry, fibers, settle loop, diagnostics
crates/cylinder-core/src/plugin.rs          (new) Plugin, Inject, Requirement, PluginSpec, Service, ServiceKey
crates/cylinder-core/src/effect.rs          (new) Disposer
crates/cylinder-core/src/event.rs           (new) Event, modes, Next, listener entries, dispatch
crates/cylinder-core/src/config.rs          (new) ConfigSet, Catalog, ConfigError
crates/cylinder-core/src/store.rs           (new) Store, Tx, schema
crates/cylinder-core/src/audit.rs           (new) append, verify
crates/cylinder-core/src/journal.rs         (new) Journal, EffectKind, compensators, dispose, gc, report
crates/cylinder-core/src/path.rs            (new) Roots, Name, payload string check
crates/cylinder-core/tests/*.rs             (new) see Test Plan
crates/cylinder-core/tests/ui/*.rs          (new) trybuild compile-fail cases
crates/cylinder-core-macros/src/lib.rs      (new) #[derive(Inject)]
README.md                                   (modified) status line and workspace note
```

## Data & Migrations

New SQLite database `cylinder.db` in the state directory, `PRAGMA user_version = 1`:

- `fibers(id TEXT PK, kind TEXT, record TEXT, state TEXT, expires_at INTEGER NULL, owner TEXT NULL, lease_until INTEGER NULL, created_at INTEGER, tag BLOB NULL)`
- `effects(id INTEGER PK, fiber_id TEXT, kind TEXT, version INTEGER, payload TEXT NULL, handle TEXT NULL, state TEXT, owner TEXT NULL, lease_until INTEGER NULL, attempts INTEGER, last_error TEXT NULL, label TEXT, created_at INTEGER, tag BLOB NULL)`, index on `(fiber_id, id)`
- `audit(seq INTEGER PK, at INTEGER, plugin TEXT, action TEXT, subject TEXT, data TEXT, prev_hash TEXT, hash TEXT)` with update/delete triggers

Migration steps: opening a database with `user_version = 0` creates the schema in one transaction and sets version 1; a version newer than the binary knows is refused (fail closed). Rollback: none needed - the database is new; deleting it is safe while it holds no open effects (`cy doctor` shows them).

## Build Steps

1. Workspace and crates: manifests, empty modules, lints - `cargo build` passes.
2. Registry, scopes, plugins, fibers, settle loop, diagnostics, `#[derive(Inject)]` - `runtime.rs`, `plugin.rs`, `effect.rs`, macros crate; registry, lifecycle, effects and inject tests pass.
3. Events - `event.rs`; event tests and trybuild compile-fail tests pass.
4. Config loader and catalog - `config.rs`; config tests pass.
5. Store and audit - `store.rs`, `audit.rs`; audit tests pass.
6. Journal - `journal.rs`, `path.rs`; journal in-process and two-process tests pass.
7. Kernel skeleton - `src/kernel/*`; kernel tests pass.
8. `cy gc` / `cy doctor` - `src/main.rs`, `src/state.rs`; CLI tests pass.
9. Nix - `flake.nix`, `nix/package.nix`; `nix build` on macOS (and Linux via the devbox); N-6 spike with `reqwest` + `jsonwebtoken` in a scratch copy; results into design.md.
10. Docs - README status line; fmt, clippy, tests green.

## Test Plan

`crates/cylinder-core/tests/`:

- `generic.rs` - plugin-runtime "Core has no cylinder types" (manifest has no `cylinder` dependency; sources have no grant/verdict/policy/GitHub/secret types).
- `registry.rs` - "Provide and get", "Duplicate provide is refused", "Isolated name stays local", "Non-isolated name is shared".
- `lifecycle.rs` - "Pending until the dependency appears", "Unload and wait again", "Failed start is torn down", "Missing service is named", "Cycle is reported"; `#[derive(Inject)]` with required, optional and keyed fields.
- `effects.rs` - "Reverse order, one at a time", "Failure and panic are contained", "Disposal runs once".
- `events.rs` - "Waterfall short-circuit and delegation", "Serial and bail stop at the first result", "Emit isolates errors", "Snapshot during dispatch", parallel runs concurrently and propagates errors, `prepend`, listener removal on dispose.
- `compile_fail.rs` + `ui/` - "Wrong mode fails to compile" (three cases).
- `config.rs` - "Later layer overrides", "Values are literal", "Invalid config is located", "Unknown plugin is refused", TOML syntax error with line, JSON Schema available.
- `audit.rs` - "Audit failure fails the operation", "Full disk fails the operation", "Record names the plugin", "Tamper breaks the chain", "Update is refused".
- `journal.rs` - "Intent before effect", "Commit attaches the handle", "Plugin unload leaves effects live", "Payload erased", "Concurrent disposal compensates once" (two journals on one file), "Failure is retryable", "Forged row with a home path", "Forged row under row authentication", "Old payload version upgraded", "Newer payload version refused", "Expired fiber", report lists missing compensators.
- `journal_process.rs` - "A issues, B ends", "Exit leaves effects live", "Crash between intent and commit", "Crash during disposal" (real child processes).

Root crate `tests/`:

- `kernel.rs` - "Hostile resource rejected", "Owner replaces built-in", "Unmatched capability", "Looser project rule ignored", "Stricter project rule applies", "Locked rule wins", "Plugin returns auto for a strong capability", "Plugin tightens", "Unlisted account denied", "Strong without factor refused", "Replacement without owner flag refused", "Replacement with flag and factor allowed".
- `cli.rs` - "Missing compensator reported" through `cy doctor --json`, `cy gc` on fresh and populated state, planted fake secret absent from `cy doctor`/`cy gc` stdout and stderr (N-4).

Manual checks:

- nix-build "macOS build", "Linux build", "Spike recorded": `nix build` runs recorded in design.md.

## Verification

- `cargo fmt --check` - no diff.
- `cargo clippy --all-targets -- -D warnings` - no warnings (covers all default members).
- `cargo test` - all tests pass, including trybuild.
- `npx -y @fission-ai/openspec@1.14.3 validate core-min --strict` - valid.
- `nix build .#default` on aarch64-darwin - succeeds; `./result/bin/cy --version` prints the version.
- `nix build` on the Linux devbox from a copy of the tree - succeeds (recorded, scratch copy removed afterwards).
