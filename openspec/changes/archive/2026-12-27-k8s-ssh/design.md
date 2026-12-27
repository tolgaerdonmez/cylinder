# Design

## Context

See proposal.md - Why.
V1 and V4 give `cy` a plugin catalog with host intercepts, a kernel that decides capabilities (no P-2 default table yet, so an unmatched capability falls back to `strong`), owner config layering, a store with in-transaction audit, and the convention that a `strong` action returns pending (exit 3) while no owner factor exists on the box.
V2 (grants, workspace, root store, owner factor) is built in parallel on another branch, so this phase adds new modules and touches shared files only to register plugins and commands.

## Goals / Non-Goals

**Goals:**

- The k8s root material on a box can mint `agent-viewer` tokens and nothing else, and `cy` proves that with the cluster's own authorizer before storing it.
- Box SSH keys are created where they are used, and their registration on the owner's GitHub is a one-time, owner-approved step.

**Non-Goals:**

- Workspace materialization and the `cy grant` lease path for k8s (V2 grants); `cy k8s kubeconfig` is the provider's issue step exposed directly.
- Revoking a single minted k8s token (Kubernetes has no per-token revoke; tokens are short and the emergency stop is deleting the service account).
- Deleting registered keys on GitHub at `box remove` (V6 uses the stored registration ids).

## Approach

```
cy k8s manifest  ──> k8s::manifest(ns)                       (pure; no cluster)
cy k8s import    ──> stdin kubeconfig ─> kubectl config view --raw -o json (staging 0600)
                     ─> shape check (static token, https, CA) ─> SelfSubjectRulesReview × {ns, kube-system, default}
                     ─> allowlist check ─> <state>/root/k8s/<cluster>.json (0600) + k8s_minter row + audit
cy k8s check     ──> same review against the stored file
cy k8s kubeconfig──> Kernel::decide(k8s:<cluster>#view) ─auto─> kubectl create token agent-viewer
                     ─> view kubeconfig (server, CA, ns, token) ─> --out (0600)

cy ssh-keys generate ──> <dir>/cylinder_<box>_{auth,signing}[.pub] (ed25519, generated in-process)
cy ssh-keys register ──> Kernel::decide(ssh-keys:<box>#register) raised to strong ─> owner factor?
                         ─no─> pending (exit 3), gh never runs
                         ─yes─> gh api user/keys, user/ssh_signing_keys (list) ─> POST missing
                                ─> ssh_key_registration rows + audit (one transaction per key)
```

- **Plugins.** `k8s` provides the `k8s` service and `ssh-keys` provides the `ssh-keys` service; both are in the built-in config and in the catalog like `project-git`. The host intercepts `k8s` with its root directory under the state directory, as it does for `project-git`.
- **Minter verification.** The kernel never sees cluster rules; the `k8s` plugin owns the allowlist: the always-present rules every authenticated user has (self reviews, cluster trust bundle reads, `get` on discovery and health URLs) plus the single minting rule. Anything else, and an incomplete review, fails.
- **Hermetic tools.** `kubectl` and `gh` are configured program paths run with a cleared environment (`PATH` only, plus `HOME` pointing at a private directory for `kubectl`); `gh` keeps the owner's environment because registration uses the owner's own login on purpose.

## Design Decisions

- **Verify at import, not trust the manifest.** Alternatives: trust the owner to apply the printed manifest, or parse the credential's RBAC bindings ourselves. The rules review asks the cluster's authorizer what the credential can actually do, so a cluster-admin kubeconfig, a mistakenly broad binding or a later change (`cy k8s check`) is caught whatever produced it.
- **Static token only.** Alternatives: accept any kubeconfig `kubectl` accepts. Exec and auth-provider plugins run programs (possibly the owner's password manager) on every call and client certificates cannot be narrowed per call; a static service-account token is self-contained and its reach is fully described by the rules review.
- **Registration stays `strong` in the plugin.** Alternatives: rely on policy defaults. Requirement K-5 makes key registration an owner action; the plugin raises the kernel verdict to at least `strong`, which matches the kernel invariant that plugins only tighten.
- **Keys generated in-process.** Alternatives: shell out to `ssh-keygen`. In-process generation needs no external program, writes files with the right modes from the start, and gives fingerprints and key parsing for the "already registered" comparison.

## Risks / Trade-offs

- [The rules review covers the namespaces checked, not every namespace] → it checks the minter namespace, `kube-system` and `default`; cluster-wide bindings show in all of them, and the manifest only creates namespaced rules. A role granted in some other namespace would be missed; documented.
- [The minter token in the root file is long-lived] → it can only mint `agent-viewer` tokens; rotation is creating a new token and re-importing; deleting the service account stops everything.
- [macOS: the root file is readable by any process of the owner's user (K-4)] → same advisory status as the rest of the Mac root material; the narrowness of the minter is what limits damage.
- [Registration uses the owner's broad `gh` login] → only on the `strong` path, only `gh api` calls for the two key endpoints, only public keys sent.
