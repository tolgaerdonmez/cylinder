# Tasks

## 1. Plugins

- [ ] 1.1 Add `ssh-key` and `rand_core`, the `k8s` and `ssh-keys` plugins in the catalog and built-in config, and the `k8s` root intercept; verify `cy doctor` lists both as active and the existing suites pass

## 2. k8s verification

- [ ] 2.1 Implement the manifest, hermetic kubectl runner, kubeconfig normalization and the rules allowlist in `src/k8s.rs`; verify the allowlist and manifest unit tests pass

## 3. k8s commands

- [ ] 3.1 Implement import, check and kubeconfig with storage and audit, and the `cy k8s` commands; verify `tests/k8s.rs` passes, including the planted-token checks

## 4. Real API server

- [ ] 4.1 Add `tests/k8s_apiserver.rs`; verify it passes against nix-built `etcd` and `kube-apiserver` and is skipped without `CYLINDER_TEST_KUBE_BIN`

## 5. ssh-keys

- [ ] 5.1 Implement key generation and reuse, the strong gate, registration through gh with storage and audit, and the `cy ssh-keys` commands; verify `tests/ssh_keys.rs` passes

## 6. Integration checks

- [ ] 6.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and `openspec validate k8s-ssh --strict`; verify all pass
