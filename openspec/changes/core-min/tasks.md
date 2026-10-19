# Tasks

## 1. Workspace

- [x] 1.1 Turn the root manifest into a workspace with `crates/cylinder-core` and `crates/cylinder-core-macros`, shared lints and `default-members`; verify `cargo build` succeeds and `cargo run -- --help` still prints help
- [x] 1.2 Add `generic.rs` asserting the core has no cylinder dependency or domain types; verify it passes

## 2. Registry, plugins and effects

- [x] 2.1 Implement `ServiceKey`, `Service`, scopes with `isolate`, provide/get and the provide guard hook; verify `registry.rs` passes
- [x] 2.2 Implement fibers, `Plugin`, `PluginSpec`, `Inject`, the settle loop, unload-on-removal, readiness errors and cycle diagnostics; verify `lifecycle.rs` passes
- [x] 2.3 Implement `#[derive(Inject)]` with required, optional and keyed fields; verify the derive cases in `lifecycle.rs` pass
- [x] 2.4 Implement in-memory effects and disposal (reverse, sequential, once, failures and panics recorded); verify `effects.rs` passes

## 3. Events

- [x] 3.1 Implement `Event` with mode markers and the five dispatchers, `prepend`, snapshots and reversible registration; verify `events.rs` passes
- [x] 3.2 Add trybuild compile-fail cases for wrong dispatcher, wrong listener mode and two modes on one event; verify `compile_fail.rs` passes

## 4. Configuration

- [x] 4.1 Implement `ConfigSet` (layer parse, merge, sections, located errors) and `Catalog` (register, schema, validate-all-then-load, unknown plugin refusal); verify `config.rs` passes

## 5. Store and audit

- [x] 5.1 Implement `Store` (WAL, busy timeout, immediate transactions, schema version) and the audit chain with triggers and verification; verify `audit.rs` passes

## 6. Durable journal

- [x] 6.1 Implement `Roots`, `Name` and the payload string check; verify the forged-row cases in `journal.rs` pass
- [x] 6.2 Implement durable fibers, two-phase effects, compensator registry (as plugin effects), disposal with claims, gc, row authentication, version upgrade and the report; verify `journal.rs` passes
- [x] 6.3 Add the self re-exec two-process harness; verify `journal_process.rs` passes

## 7. Kernel skeleton

- [x] 7.1 Implement `Verdict`, capability parsing, rule layers and the floor; verify the parsing and layering cases in `tests/kernel.rs` pass
- [x] 7.2 Implement `Kernel::decide` (floor, `policy/decide` waterfall, `policy` service, max), the account allowlist, the approval check and the replacement guard; verify the remaining `tests/kernel.rs` cases pass

## 8. Kernel commands

- [x] 8.1 Implement state-dir resolution and `cy gc` / `cy doctor` with text and `--json` output; verify `tests/cli.rs` passes, including the planted fake secret check

## 9. Nix build

- [x] 9.1 Add `flake.nix`, `flake.lock` and `nix/package.nix` building with the pinned toolchain; verify `nix build` succeeds on aarch64-darwin and `result/bin/cy --version` works
- [x] 9.2 Build the same tree on Linux and run the `reqwest` + `jsonwebtoken` (aws-lc-rs) spike on both platforms in a scratch copy; verify the results are recorded in design.md

## 10. Integration checks

- [x] 10.1 Update README status; run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and `openspec validate core-min --strict`; verify all pass
