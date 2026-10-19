# Tasks

## 1. Protocol SDK crate

- [x] 1.1 Add `crates/cylinder-plugin-sdk` with protocol versions, method names, error codes and message types; verify `cargo build -p cylinder-plugin-sdk`
- [x] 1.2 Implement the manifest types, `Fields` validation, located errors and manifest diff; verify `tests/manifest.rs` passes
- [x] 1.3 Implement the JSON Schema output and the TS/Python constants generator; verify `tests/generated.rs` passes

## 2. Core additions

- [x] 2.1 Add dynamic durable-effect kinds and live effects per kind to the journal; verify the new `journal.rs` cases pass
- [x] 2.2 Add the shared `state` service with namespaces, versions, transactions and `state/changed`; verify `tests/shared_state.rs` passes

## 3. Protocol host

- [x] 3.1 Implement the bridge (wire events per mode, local events, service adapters, JSON services) and the bail compile-fail case; verify `compile_fail.rs` passes
- [x] 3.2 Implement the process connection (framing, writer, reader, stderr log, timeouts, crash) and the script connection
- [x] 3.3 Implement the host: installed plugins as fibers, stubs from manifests, lazy start, eager security start, commands, compensators, undeclared refusals, tree verification, shutdown

## 4. SDKs, samples and conformance

- [x] 4.1 Implement the Rust SDK `serve()` and the prebuilt conformance sample binary
- [x] 4.2 Implement the TypeScript and Python SDKs and the conformance samples (vendored SDK copies)
- [x] 4.3 Write the conformance suite with the native twin; verify it passes for native, TypeScript, Python and Rust samples
- [x] 4.4 Write the process tests (version, logs, laziness, eager start, crash, hang, bail refusal, undeclared registration, durable effects across hosts); verify they pass

## 5. cylinder integration

- [x] 5.1 Add serde wire forms for capabilities and decide args, the cylinder bridge and `render/output`; verify `tests/plugin_kernel.rs` passes
- [x] 5.2 Add the `providers` registry and host extension; verify `tests/plugin_replace.rs` passes
- [x] 5.3 Add the `deploy-box-ssh` script sample; verify `tests/plugin_script.rs` passes
- [x] 5.4 Implement the trust model (store, pins, signatures, diff, tiers, disable/remove, requires) and `cy plugin …` plus plugin commands; verify `tests/plugin_cli.rs` passes
- [x] 5.5 Load compensator stubs in `cy gc` and `cy doctor`; verify `tests/cli.rs` still passes

## 6. Packaging and checks

- [x] 6.1 Update `nix/package.nix` (fileset, check inputs); verify `nix build` succeeds on aarch64-darwin
- [x] 6.2 Update README status; run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` and `openspec validate plugin-protocol --strict`; verify all pass
