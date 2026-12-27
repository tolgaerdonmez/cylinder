# Implementation Plan

## Technical Decisions

### D1: What "hardened" means for cy itself

- **Options considered**:
  - The static `CS_RUNTIME` flag, as `cy keychain status` reports it.
  - The dynamic checks `cy exec` makes of a bound program, without the cdhash.
- **Choice**: the dynamic checks, through `exec::check_hardened`.
- **Rationale**: spec - "Unhardened cy refuses …" lists the same bits; one function keeps `cy` and bound programs on the same bar.

### D2: Where the test override lives

- **Options considered**:
  - An environment variable honored by every build.
  - A variable honored by debug builds only (`#[cfg(debug_assertions)]`).
  - Sign the test `cy` in every test.
- **Choice**: `CYLINDER_TEST_ALLOW_UNHARDENED`, debug builds only; one test also signs a copy to prove the real path.
- **Rationale**: spec - "Release builds SHALL offer no way around the refusal"; signing in every test would hide failures when the toolchain cannot produce a hardened `cy`.

### D3: Doctor's shape

- **Options considered**:
  - Change `separation` again.
  - A new `cy` field and `cy:` line, plus a warning.
- **Choice**: the new field; `separation` keeps its meaning.
- **Rationale**: `cy axi` and tests read `separation`; hardening is a fact about the binary.

## File / Module Layout

- `src/hardening.rs` (new) - `SelfCheck`, `check`, `require`, `SIGN_SCRIPT`, `ALLOW_VAR`.
- `src/exec.rs` (modified) - `check_hardened` split out of `check_guest`.
- `src/bind_cli.rs` (modified) - `require` first in `keychain init|migrate|trust`, `bind add|remove`, `exec`.
- `src/cli.rs` (modified) - doctor's `cy` field, line, warning and health.
- `src/lib.rs` (modified) - the module.
- `scripts/sign-macos.sh` (new) - build, link check, sign, verify.
- `nix/package.nix` (modified) - install check: `cy doctor` says `cy: hardened`.
- `tests/codehash.rs`, `tests/secret_fixture/mod.rs` (modified) - the override, the refusal and hardened-copy tests.
- `README.md` (modified) - "Build", "Programs bound to secrets".

## Data & Migrations

None - no state change. A box migrated earlier with an unhardened `cy` keeps its root; doctor now reports it as unhealthy, and the fix is to install a hardened `cy` and run `cy keychain trust`.

## Build Steps

1. `exec::check_hardened` and `src/hardening.rs` with unit tests.
2. The refusals in `src/bind_cli.rs`; the override in the test fixtures.
3. Doctor in `src/cli.rs`.
4. `scripts/sign-macos.sh`; run it on this Mac; shellcheck.
5. Integration tests in `tests/codehash.rs`; README; nix install check.
6. fmt, clippy, `cargo test --workspace`, `openspec validate --strict`, `nix build` on aarch64-darwin.

## Test Plan

Unit (`cargo test`):

- `exec::tests::hardened_checks_ignore_the_cdhash` - Cargo-linked cy (what makes it unhardened).
- `hardening::tests::only_an_unhardened_cy_is_refused` - Cargo-linked cy (message), Hardened cy.
- `hardening::tests::a_cargo_linked_binary_is_not_hardened` - Cargo-linked cy.

Integration (`tests/codehash.rs`, macOS, throwaway keychain):

- `an_unhardened_cy_refuses_and_doctor_reports_it` - Cargo-linked cy (all five commands, nothing touched); Unhardened cy on a box with a Keychain root.
- `a_hardened_cy_passes_its_own_check` - Hardened cy (a copy signed with `codesign -o runtime`).
- `tests/cli.rs` `doctor_on_fresh_state_is_healthy_and_creates_nothing` - Unhardened cy on a box without a Keychain root.

Manual (this Mac):

- `scripts/sign-macos.sh` and `scripts/sign-macos.sh <copy of target/debug/cy>` - Signing a cargo build.
- `DYLD_INSERT_LIBRARIES` with a test dylib against an unhardened copy and the signed `cy` - Injection into the signed cy.
- An unhardened release copy with `CYLINDER_TEST_ALLOW_UNHARDENED=1` running `cy exec` and `cy keychain trust` - Release build with the test variable.

Nix:

- `nix build` on aarch64-darwin - Nix build.

## Verification

- `cargo fmt --check` - clean.
- `cargo clippy --all-targets -- -D warnings` - clean.
- `cargo test --workspace` - all pass.
- `npx -y @fission-ai/openspec@1.14.3 validate hardened-cargo-cy --strict` - valid.
- `nix run nixpkgs#shellcheck -- scripts/sign-macos.sh` - clean.
- `scripts/sign-macos.sh` - exits 0 and prints the signed path and cdhash.
- `nix build` (aarch64-darwin) - passes, including the new install check.
