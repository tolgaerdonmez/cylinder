# Proposal

## Why

Agents need read access to the owner's Kubernetes clusters and each box needs its own SSH keys on the owner's GitHub, but the earlier design kept a cluster-admin kubeconfig as root material on every minting box, and SSH keys were set up by hand.
A cluster-admin credential on a box that agents share can delete everything in the cluster (adversarial review AR-8), and hand-made keys are neither generated where they are used nor registered through an owner-approved step.
This is phase V7 `k8s-ssh` of the build order (requirements v3 §17) and covers K-5 and K-6.

## What Changes

- New first-party `k8s` plugin, providing the `k8s` service:
  - `cy k8s manifest <cluster>` prints the RBAC objects the owner applies once with their own admin access: an `agent-viewer` service account bound to the built-in `view` cluster role, and a `cylinder-minter` service account whose only permission is `create` on `serviceaccounts/token` for `agent-viewer`.
  - `cy k8s import <cluster>` reads the minter kubeconfig from stdin, keeps only a static-token credential, verifies with the cluster's own rules review that it can do nothing beyond minting `agent-viewer` tokens, and only then stores it as root material (a 0600 file in the state directory). Anything broader, such as cluster-admin, is refused and nothing is stored (K-6).
  - `cy k8s check <cluster>` re-runs that verification against the stored minter.
  - `cy k8s kubeconfig <cluster> --out <file>` decides `k8s:<cluster>#view` through the kernel and, when the verdict is `auto`, mints a short-lived `agent-viewer` token and writes a view-only kubeconfig (0600). `word`/`strong` return pending (exit 3), `deny` exits 4.
- New first-party `ssh-keys` plugin, providing the `ssh-keys` service:
  - `cy ssh-keys generate` creates the box's ed25519 authentication and signing keys on the box itself (private 0600, never printed, never sent anywhere) or reports the existing ones.
  - `cy ssh-keys register` registers the two public keys on the owner's GitHub account through the owner's `gh` login, as an authentication and a signing key. It is a `strong` action whatever the policy says; without an owner factor it returns pending (exit 3) and calls nothing. It registers each key once: keys already on the account are recorded, not added again. Each registration is recorded with an audit row in the same transaction (K-5).
- The built-in owner config enables both plugins; either can be disabled and its service provided by another plugin.

## Capabilities

### New Capabilities

- `k8s-minter`: the minter credential as the only k8s root material, its verification, and view-only kubeconfigs minted from it (K-6).
- `box-ssh-keys`: per-box SSH authentication and signing keys generated on the box and registered once on the owner's GitHub as a `strong` action (K-5).

### Modified Capabilities

None - `openspec/specs/` is still empty because V1 and V4 are not archived yet.

## Impact

- Code: new `src/k8s.rs`, `src/sshkeys.rs`; `src/plugins.rs` (catalog, host intercepts), `src/policy.rs` (built-in config), `src/main.rs` (commands), `src/lib.rs`.
- Dependencies: `ssh-key` (ed25519 generation, OpenSSH encoding, fingerprints) and `rand_core` (OS randomness).
- State: two host tables created on first write, `k8s_minter` and `ssh_key_registration`; root files under `<state>/root/k8s/`. No core schema change.
- External tools: `kubectl` (k8s commands only) and `gh` (registration only), both configurable per plugin.
- Out of scope: grant integration (the workspace kubeconfig and the `cy grant` lease path arrive when V2's grants land), cluster-admin access at `strong` from 1Password, deleting keys on GitHub at `box remove` (V6), the owner factor itself (V2, P-9), and creating any service account or credential on a real cluster.
