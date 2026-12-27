# Proposal

## Why

The `k8s` plugin only mints view tokens: its minter may create tokens for `agent-viewer` alone, and import refuses any credential that can do more.
An agent that runs a data pipeline also has to control runs: port-forward to a web UI, start and delete one-off pods and jobs, read their logs.
Today that means handing it a cluster-admin kubeconfig, which is exactly the root material the V7 design keeps off agent boxes.
Run control needs more than `view`, but each such permission set should be named, narrow, verified by the cluster, and decided by policy like every other capability.

## What Changes

- Named roles are declared in the owner config under `[plugins.k8s.config.roles.<name>]`: one namespace and explicit rules (API groups, resources, verbs, optional resource names). A declaration is refused when it uses `*`, names Secrets, service account tokens or RBAC objects, uses the `escalate`, `bind` or `impersonate` verbs, targets `kube-system`, or reuses the names `view`, `viewer` or `cluster-admin`.
- `cy k8s manifest` prints, for each declared role, a service account `agent-<role>` beside `agent-viewer`, a `Role` `cylinder-<role>` with exactly the declared rules in the role's namespace, and a `RoleBinding`; the minter's single rule may then create tokens for `agent-viewer` and every `agent-<role>`. With no roles declared the output is unchanged.
- `cy k8s import` and `cy k8s check` accept a minting rule only for `agent-viewer` and declared roles, and, for every declared role the minter can mint, mint a short token and run the cluster's `SelfSubjectRulesReview` with it: the role may do nothing beyond its declared rules in its namespace and the always-present baseline elsewhere. One broader role refuses the import, so the stored minter can never mint more than the owner declared.
- `cy k8s kubeconfig <cluster> --role <name> --out <file>` decides `k8s:<cluster>#<name>` through the kernel, so each role gets its own policy tier (no built-in rule: `strong` until the owner's policy says otherwise). On `auto` it mints an `agent-<role>` token, runs the rules review with it, and writes the kubeconfig (role namespace as default, mode `0600`) only when the review shows nothing beyond the declaration; otherwise it refuses and writes nothing. Each role mint is audited (`k8s.role.mint`).
- `cy k8s kubeconfig` without `--role` (or `--role view`) mints view kubeconfigs exactly as before.

## Capabilities

### New Capabilities

- `k8s-roles`: owner-declared named roles, their setup manifest, cluster-verified narrowness at import and at every mint, and a policy tier per role.

### Modified Capabilities

None in `openspec/specs/` (still empty; `k8s-minter` lives in the unarchived `k8s-ssh` change). Its requirements stay true when no role is declared; with roles, its minting-rule allowlist grows to the declared role service accounts.

## Impact

- Code: `src/k8s.rs` (role model, validation, manifest, minter and role reviews, role mint), `src/plugins/native.rs` (`roles` in `K8sConfig`), `src/commands/k8s.rs` and `src/cli.rs` (`--role`, review output, audit), `README.md`.
- State: none new; role mints add audit rows only.
- Tests: `tests/k8s.rs` (fake `kubectl`), unit tests in `src/k8s.rs`.
- Out of scope: delivering role kubeconfigs through `cy run` or grant workspaces, cluster-scoped roles, applying any manifest to a real cluster, and revoking individual tokens (Kubernetes has no per-token revoke; tokens are short).
