# Tasks

## 1. Finding and removing leftovers

- [x] 1.1 Add `leftovers` and `sweep` to `src/delivery.rs` with unit tests; verify `cargo test --lib delivery` passes

## 2. Commands

- [x] 2.1 `cy gc` sweeps and reports `secrets`; `cy doctor` reports `leftover_secrets` and warns; verify `cargo test --test secret_delivery` passes

## 3. Checks

- [x] 3.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`, `openspec validate gc-secrets --strict` and the darwin nix build
