# Tasks

## 1. Policy tier

- [x] 1.1 Replace the agent secret pattern with `secret:*/*/agent/*#read` and add the nested `word` rule in `src/policy.rs`; verify the tier cases in `tests/policy.rs` pass

## 2. Profile and grant

- [x] 2.1 Add `secret_env` to profiles and grant requests, validate names and keys at request time, and call GitHub only for grants with repositories; verify a secrets-only grant issues without an App and bad entries exit 2

## 3. Delivery in `cy run`

- [x] 3.1 Implement `src/delivery.rs` (refs, directory with the Linux `tmpfs` check, `0400` files, removal guard) and wire reading, variables, audit and cleanup into `cy run`; verify the env name unit tests pass

## 4. Tests and docs

- [x] 4.1 Add `tests/secret_delivery.rs` with the planted-secret grep over every output channel, the refused mapping, the failed read and the killed wrapper; verify they pass
- [x] 4.2 Document delivery in `README.md`

## 5. Integration checks

- [x] 5.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and `openspec validate secret-delivery --strict`; verify all pass
