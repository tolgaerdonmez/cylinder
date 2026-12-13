# Tasks

## 1. Self check and refusal

- [x] 1.1 Split `exec::check_hardened` out of `check_guest`; add `src/hardening.rs`; verify `cargo test --lib hardening exec::` passes
- [x] 1.2 Refuse `cy keychain init|migrate|trust`, `cy bind add|remove` and `cy exec` on an unhardened `cy`; set the debug-only override in the test fixtures; verify `an_unhardened_cy_refuses_and_doctor_reports_it` passes

## 2. Doctor

- [x] 2.1 Add doctor's `cy` field, `cy:` line, warning and health rule; verify `doctor_on_fresh_state_is_healthy_and_creates_nothing` and `a_hardened_cy_passes_its_own_check` pass

## 3. Script and nix

- [x] 3.1 Add `scripts/sign-macos.sh`; verify shellcheck is clean and the script signs a release build and a given path on this Mac
- [x] 3.2 Check in `nix/package.nix` that the built `cy` sees itself hardened; verify `nix build` on aarch64-darwin
- [x] 3.3 Document the script and the refusal in `README.md`

## 4. Checks

- [x] 4.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` and `openspec validate hardened-cargo-cy --strict`
