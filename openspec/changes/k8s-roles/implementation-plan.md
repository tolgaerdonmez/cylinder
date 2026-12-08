# Implementation Plan

## Technical Decisions

### D1: Declaration shape

- **Options considered**:
  - A separate roles file - one more file to locate and lock.
  - A table in the `k8s` plugin config.
- **Choice**:
  ```toml
  [plugins.k8s.config.roles.dagster-operator]
  namespace = "dagster"
  rules = [
    { api_groups = [""], resources = ["pods"], verbs = ["get", "list", "watch", "create", "delete"] },
    { api_groups = [""], resources = ["pods/log"], verbs = ["get"] },
    { api_groups = [""], resources = ["pods/portforward"], verbs = ["create"] },
    { api_groups = ["batch"], resources = ["jobs"], verbs = ["get", "list", "watch", "create", "delete"] },
  ]
  ```
  `K8sConfig.roles: BTreeMap<String, Role>` deserialized through a validating function (`#[serde(deserialize_with)]`), so a bad declaration is a located `ConfigError`. `Role { namespace, rules: Vec<RoleRule> }`, `RoleRule { api_groups, resources, verbs, resource_names }` (`resource_names` defaults to empty), all `deny_unknown_fields`. `api_groups` is required (no silent core-group default).
- **Rationale**: Role declarations; Narrow declarations only.

### D2: Validation

- **Choice**: role name: DNS label, ≤ 57 characters, not `view`/`viewer`/`cluster-admin`. Namespace: DNS label, not `kube-system`. Each list non-empty except `resource_names`; strings: group `[a-z0-9.-]*`, resource `[a-z0-9.-]+(/[a-z0-9.-]+)?`, verb `[a-z]+`, resource name `[a-z0-9.-]+`; no `*`. Forbidden resources: `secrets`, `secrets/*`, `serviceaccounts/token`, `roles`, `rolebindings`, `clusterroles`, `clusterrolebindings` (any group). Forbidden verbs: `escalate`, `bind`, `impersonate`. The minter-namespace check (`role.namespace != ns`) happens where the minter namespace is known (manifest, import, check, mint) as `K8sError::Usage`.
- **Rationale**: the character sets keep the printed manifest free of YAML injection; the denials keep the declaration itself narrow.

### D3: Minting rule

- **Choice**: `is_minting_rule` becomes "group `""`, resource `serviceaccounts/token`, verb `create`, resource names non-empty and each in `allowed`", where `allowed` is `agent-viewer` plus `agent-<role>` for declared roles. `NamespaceReview` gains `mintable: Vec<String>` (the names those rules allow); `can_mint` stays "includes `agent-viewer`".
- **Rationale**: Minter limited to declared roles; V7 behaviour unchanged with no roles.

### D4: Role review

- **Choice**: `judge_role(ns, review, role)`: resource rules pass when baseline, or when `ns == role.namespace` and every `(g, r, v)` of the rule is covered by one declared rule whose groups, resources and verbs contain them and whose `resource_names` is empty or contains every name of the returned rule (a returned rule without names needs a declared rule without names). Non-resource rules use V7's check. `RoleReview { role, namespace, status: "verified" | "not-set-up", namespaces }`; `Review` gains `roles: Vec<RoleReview>` and `problem()` includes their extras and incompleteness.
- **Rationale**: Roles verified by the cluster.

### D5: Minting tokens for reviews and kubeconfigs

- **Choice**: one helper `mint_token(minter_path, ns, sa, secs)` running `kubectl --namespace=<minter ns> create token <sa> --duration=<secs>s -o json`. Import and check use 600 s tokens written into a scratch kubeconfig (`0600`, removed on drop) in the root directory for the review. `mint_role` writes the role kubeconfig to a scratch file next to `--out`, reviews with it, and renames it into place only on success.
- **Rationale**: Role kubeconfig (no file holds an unverified credential).

### D6: Service surface

- **Choice**: `Kube` gains `fn roles(&self) -> Vec<(String, Role)>` and `fn mint_role(&self, cluster, role, duration_secs, out) -> Result<Minted, K8sError>`, both with defaults (no roles; "this provider has no named roles"), so other providers keep compiling. `Minted` gains `role: String` (`view` for view mints). `manifest(ns, roles)` takes the declared roles; the command reads them from `K8sConfig` without booting a host.
- **Rationale**: View unchanged; the trait stays replaceable.

### D7: Command and audit

- **Choice**: `cy k8s kubeconfig <cluster> [--role <name>]`. `view` or no flag → V7 path. Otherwise: undeclared → `k8s.usage` exit 2 before deciding; decide `k8s:<cluster>#<name>`; non-`auto` → V7's pending/denied report; `auto` → `mint_role`, then audit `k8s.role.mint` (subject the cluster, data `{ role, namespace, expires }`) through the journal.
- **Rationale**: Policy tier per role; audited mints.

## File / Module Layout

- `src/k8s.rs` (modified): `Role`, `RoleRule`, validation, `manifest(ns, roles)`, minting-rule allowlist, `judge_role`, `RoleReview`, role reviews in import/check, `mint_role`.
- `src/plugins/native.rs` (modified): `K8sConfig.roles`, passed to `KubectlProvider::new`.
- `src/commands/k8s.rs` (modified): `--role`, manifest from config, review output for roles, audit.
- `src/cli.rs` (modified): `--role` on `cy k8s kubeconfig`.
- `tests/fake/mod.rs` (modified): the fake `kubectl` prints `token.<sa>` for `create token <sa>` when that fixture exists.
- `tests/k8s.rs` (modified): role scenarios.
- `README.md` (modified): roles paragraph and the pod-creation caveat.

## Data & Migrations

None - no table changes; role mints add audit rows.

## Build Steps

1. Role model and validation - `src/k8s.rs`, `src/plugins/native.rs` - declarations parse; bad ones are config errors.
2. Manifest and minter allowlist - `src/k8s.rs`, `src/commands/k8s.rs` - manifest lists roles; V7 manifest tests unchanged.
3. Role reviews in import and check - `src/k8s.rs`, `src/commands/k8s.rs` - broad roles refuse import; check reports roles.
4. Role kubeconfig - `src/k8s.rs`, `src/commands/k8s.rs`, `src/cli.rs` - verified mint, pending/deny, audit.
5. Tests and docs - `tests/k8s.rs`, `tests/fake/mod.rs`, `README.md`.

## Test Plan

- Unit (`src/k8s.rs`): declaration validation (each forbidden shape) → Narrow declarations only, Role declarations; `judge_role` coverage (declared passes, extra verb/resource/name fails, rule outside the role namespace fails) → Roles verified by the cluster; manifest with a role (minter names, role rules) → Role manifest; manifest refuses a role in the minter namespace → Role namespace apart from the minter.
- `tests/k8s.rs` (fake `kubectl`):
  - `manifest_lists_declared_roles` → Role manifest, Valid declaration.
  - `role_in_the_minter_namespace_is_refused` → Role namespace apart from the minter.
  - `secrets_in_a_role_is_a_config_error` → Narrow declarations only.
  - `minter_for_an_undeclared_account_is_refused` → Minter limited to declared roles.
  - `broad_role_refuses_the_import` → Role broader than declared, Broad roles refuse the minter.
  - `check_reports_a_widened_role` → Role widened after import.
  - `undeployed_role_is_reported_not_set_up` → Role not applied yet.
  - `auto_role_writes_a_verified_kubeconfig` → Auto role (namespace, user, mode, audit, no token in output).
  - `widened_role_writes_nothing` → Minted token broader than declared (Minted role tokens verified before writing).
  - `unknown_role_is_a_usage_error` → Unknown role.
  - `role_without_a_rule_is_pending` → No rule for the role.
  - `view_is_unchanged_with_roles_declared` → View with roles declared.
  - The existing V7 tests stay green → View unchanged.
- `tests/k8s_apiserver.rs` `roles_against_a_real_api_server` (real etcd and `kube-apiserver`, skipped without `CYLINDER_TEST_KUBE_BIN`; needs no controller manager, so the kubebuilder envtest binaries work on macOS): the applied manifest lets the minter mint exactly `agent-viewer` and the role's account, import verifies the role, the role kubeconfig can create and delete pods, read logs, port-forward and create jobs in its namespace but cannot read Secrets, exec, create deployments or act in other namespaces, and after the role's account is bound to more, `cy k8s check` and the next mint refuse → Role manifest, Roles verified by the cluster, Role kubeconfig, Minted role tokens verified before writing.

## Verification

- `cargo fmt --check` → no diff.
- `cargo clippy --all-targets -- -D warnings` → no warnings.
- `cargo test` → all pass; `tests/k8s_apiserver.rs` still skipped without `CYLINDER_TEST_KUBE_BIN`.
- `CYLINDER_TEST_KUBE_BIN=$(setup-envtest use -p path) cargo test --test k8s_apiserver roles_against_a_real_api_server` → passes against a real API server.
- `npx -y @fission-ai/openspec@1.14.3 validate k8s-roles --strict` → valid.
