# Tasks

## 1. FFI crate

- [x] 1.1 Add `crates/cylinder-sys` with suspended `posix_spawn`, code-signature reading (file, pid, self) and Keychain items; verify `cargo test -p cylinder-sys` passes

## 2. Secrets core

- [x] 2.1 Decrypt sops JSON inside `cy` (`secrets::sopsfile`) and use it for every age read; verify the sops-written fixture decrypts and tampering is refused
- [x] 2.2 Add bindings to the signed manifest (version 2) and carry them through owner writes; verify the manifest unit tests pass
- [x] 2.3 Add the Keychain root (`secrets::root`: marker, migrate, trust, status, pins) and make `box_identity`, the service and owner commands use it; verify the existing secrets suites pass

## 3. Commands

- [x] 3.1 Add `cy bind add|remove|list` with the signature display and refusals, and `cy exec` with the guest check, pipe delivery and audit; verify the `exec` unit tests pass
- [x] 3.2 Add `cy keychain migrate|trust|status` and the doctor separation line; verify clippy is clean

## 4. Tests

- [x] 4.1 Add `examples/exec_probe.rs` and `tests/codehash.rs` on throwaway keychains (approved, changed, other, unhardened, DYLD, updated `cy`); verify they pass without any Keychain dialog

## 5. Build and docs

- [x] 5.1 Sign `cy` with the hardened runtime in `nix/package.nix` after re-pointing libiconv; verify `nix build`, `codesign -dvvv` shows `runtime`, the signed `cy` runs and refuses DYLD injection
- [x] 5.2 Document bindings in `README.md` and write the owner runbook (`runbook.md`)

## 6. Integration checks

- [x] 6.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, the relevant test suites and `openspec validate codehash-exec --strict`; verify all pass

## 7. Open-source review of the Keychain limits

- [x] 7.1 Write the root only by creating items (pins included) and remove the in-place data write from `cylinder-sys`; verify `a_swapped_item_never_receives_the_root` passes
- [x] 7.2 Make `cy keychain migrate` refuse an existing item without `root/age.key` or the marker and rewrite a kept one; verify `migrate_never_adopts_a_planted_item` passes
- [x] 7.3 Check that `cy bind add` refuses a hardened program with `get-task-allow`; verify `a_changed_or_unhardened_program_is_refused` passes
- [x] 7.4 Align README, design, specs, code comments and the runbook with what was measured (replacement, debugger attach, the trust prompt); verify `openspec validate codehash-exec --strict` passes
