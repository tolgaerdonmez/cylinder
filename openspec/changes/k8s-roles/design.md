# Design

## Context

See proposal.md - Why.
V7 (`k8s-ssh`) made the `k8s` plugin: a minter service account whose only right is `create` on `serviceaccounts/token` for `agent-viewer`, verified with the cluster's `SelfSubjectRulesReview` at import and by `cy k8s check`, stored as `0600` root material, and `cy k8s kubeconfig` minting short `agent-viewer` tokens when the kernel decides `k8s:<cluster>#view` is `auto`.
Every `kubectl` call is hermetic. This change keeps all of that and widens only what the minter may mint, to owner-declared roles.

## Goals / Non-Goals

**Goals:**

- Run control (pods, jobs, logs, port-forward) for agents without cluster-admin on the box.
- The cluster's own authorizer, not the manifest cylinder printed, decides whether a role is as narrow as declared - at import and on every mint.
- One policy tier per role, so `view` can stay `auto` while run control is decided separately.

**Non-Goals:**

- Cluster-scoped roles (`ClusterRole` bindings); a role is one namespace.
- Handing role kubeconfigs to jobs through `cy run`; agents call `cy k8s kubeconfig` (a follow-up can put it into the grant workspace).
- Revoking a single minted token.

## Approach

```
owner config: [plugins.k8s.config.roles.dagster-operator]  namespace = "dagster", rules = [...]
                 │ validated at load (no *, no secrets, no RBAC, no escalate/bind/impersonate)
cy k8s manifest ─┴─> minter Role: create serviceaccounts/token [agent-viewer, agent-dagster-operator]
                     SA agent-dagster-operator (minter ns), Role + RoleBinding cylinder-dagster-operator (dagster)

cy k8s import / check
  minter review ──> minting rule names ⊆ {agent-viewer} ∪ declared
  per declared role the minter can mint:
     kubectl create token agent-<role> (600 s) ─> review in {dagster, minter ns, kube-system, default}
     ─> every rule ⊆ declared (in dagster) or baseline ─ no ─> refuse import, store nothing

cy k8s kubeconfig <c> --role dagster-operator --out f
  Kernel::decide(k8s:<c>#dagster-operator) ─ not auto ─> pending 3 / deny 4
  ─auto─> create token ─> kubeconfig (ns dagster) to a 0600 scratch next to f
          ─> review with it ─ broader ─> refuse, scratch removed
          ─> rename to f, audit k8s.role.mint
```

- **Where roles live.** The `k8s` plugin's own config section, read through its `K8sConfig`, so the provider, `manifest` and the review all see the same declarations and a malformed one is a located config error.
- **Where role service accounts live.** In the minter namespace beside `agent-viewer`, so the minter needs one namespaced rule; the `RoleBinding` in the role namespace grants the declared rules across namespaces.
- **Review shape.** In the role namespace a returned rule passes when every (group, resource, verb) it names is covered by one declared rule (and its resource names, if any, are within that rule's names); in the other namespaces only the V7 baseline passes. Non-resource rules keep V7's allowlist (`get` on discovery and health URLs).

## Design Decisions

- **Verify every mint, not only at import.** Alternatives: trust the import-time review. Bindings can change at any time on the cluster; reviewing the freshly minted token before its kubeconfig is written means no file ever holds a credential broader than declared. The cost is four review requests per mint.
- **Refuse the whole import for one broad role.** Alternatives: store the minter and mark the role unusable. The minter's real reach is everything it can mint; if it can mint a broader identity it is broader than declared, which V7 never stores.
- **No built-in tier for roles.** Alternatives: a `tier` field in the declaration; a built-in `word` default. The owner's `policy.toml` already decides every capability and can lock rules; `k8s:<cluster>#<role>` falls to the kernel's `strong` fallback until a rule says otherwise, which is the safe default for run control.
- **Forbid the obvious escalations in the declaration.** Alternatives: allow anything and rely on the review. The review only proves the cluster matches the declaration; the declaration itself must not ask for Secrets, token creation, RBAC edits or `*`.

## Risks / Trade-offs

- [Creating pods in a namespace lets the pod mount any Secret and run as any service account of that namespace] → roles are per namespace, `kube-system` is refused, the role namespace must differ from the minter namespace, each role has its own policy tier, and the README says so. "No access to Secrets" is true of the role's own API rights, not of what a pod it starts can mount.
- [Every import, check and role mint creates a token that lives at least ten minutes] → the review tokens are never written to disk and carry only the role's rights; Kubernetes cannot revoke them individually.
- [The review covers the namespaces checked] → role namespace, minter namespace, `kube-system` and `default`; cluster-wide bindings show in all of them, as in V7.
