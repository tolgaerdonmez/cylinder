# Tasks

## 1. Host interpreter pin

- [x] 1.1 Add `crates/cylinder-plugin-host/src/interpreter.rs` (resolve, version, harden) with unit tests; verify `cargo test -p cylinder-plugin-host interpreter` passes
- [x] 1.2 Add `Installed.interpreter`, start the pinned path with the version check and hardened arguments, and `HostError::InterpreterChanged`; verify the host and conformance suites still pass

## 2. Archives and sources

- [x] 2.1 Add the root dependencies and `src/plugins/archive.rs` with traversal, link, size-cap and executable-bit unit tests; verify `cargo test --lib archive` passes
- [x] 2.2 Add `src/plugins/sources.rs`: source parsing with unit tests, `[sources]` hosts, fetching for path, GitHub release asset and tree, archive URL, npm and PyPI, plugin-root discovery and `resolved`; verify `cargo test --lib sources` passes

## 3. Approvals and trust

- [x] 3.1 Add `src/plugins/approvals.rs` and gate `trust::installed()` on matching approval records, passing the interpreter pin; record approvals (with the interpreter) in `trust::pin`; add `Pin.resolved`; verify `tests/plugin_cli.rs` still passes

## 4. CLI: sources, sync, doctor

- [x] 4.1 Change `cy plugin add` to take a source and `cy plugin upgrade` an optional source; delete the approval record on remove; report approvals and interpreters in `cy plugin doctor`
- [x] 4.2 Implement `cy plugin sync` (verify, approved-here split, one decision for the rest, exit codes)
- [x] 4.3 Add the fixture HTTP server, git mirror and archive builders to `tests/support`, and the source, refusal, interpreter and sync tests in `tests/plugin_sources.rs`; verify they pass

## 5. Indexes

- [x] 5.1 Add `src/plugins/index.rs`, `cy plugin index add|remove|list`, `cy plugin search` and name resolution in add/upgrade, with the index tests in `tests/plugin_sources.rs`; verify they pass

## 6. Packaging and checks

- [x] 6.1 Update `nix/package.nix` (git, cacert, `SSL_CERT_FILE`, loopback networking) and `README.md`
- [ ] 6.2 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`, `openspec validate plugin-sources --strict` and `nix build`; verify all pass
