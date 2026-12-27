# Tasks

## 1. Role model

- [x] 1.1 Add `Role`/`RoleRule` with validation to `src/k8s.rs` and `roles` to `K8sConfig`; verify the declaration unit tests and `secrets_in_a_role_is_a_config_error` pass

## 2. Manifest and minter allowlist

- [x] 2.1 Print role objects in the manifest, refuse a role in the minter namespace, and accept minting rules only for declared accounts; verify `manifest_lists_declared_roles`, `role_in_the_minter_namespace_is_refused`, `minter_for_an_undeclared_account_is_refused` and the V7 manifest tests pass

## 3. Role reviews

- [x] 3.1 Mint review tokens and judge each mintable role in import and check; verify `broad_role_refuses_the_import`, `check_reports_a_widened_role`, `undeployed_role_is_reported_not_set_up` and the `judge_role` unit tests pass

## 4. Role kubeconfig

- [x] 4.1 Add `--role`, the verified `mint_role`, pending/deny handling and the `k8s.role.mint` audit; verify `auto_role_writes_a_verified_kubeconfig`, `widened_role_writes_nothing`, `unknown_role_is_a_usage_error`, `role_without_a_rule_is_pending` and `view_is_unchanged_with_roles_declared` pass

## 5. Docs

- [x] 5.1 Document roles and the pod-creation caveat in `README.md`

## 6. Real API server

- [x] 6.1 Add `roles_against_a_real_api_server` to `tests/k8s_apiserver.rs` (controller manager optional); verify it passes with the envtest `etcd` and `kube-apiserver`

## 7. Integration checks

- [x] 7.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and `openspec validate k8s-roles --strict`; verify all pass
