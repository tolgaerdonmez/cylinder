# Proposal

## Why

No branch has a `.github/` directory and no pull request shows check results, so every merge rests on an agent's local run (roadmap issue #25).
`tests/k8s_apiserver.rs` passes as "skipped" when `CYLINDER_TEST_KUBE_BIN` is unset, and the NixOS VM test only runs when someone finds a Linux builder.

## What Changes

- A GitHub Actions workflow, `.github/workflows/ci.yml`, on every pull request, every push to `main` and by hand. It uses no secrets and only reads the repository.
- Jobs: `cargo fmt --check` (Linux) and `cargo clippy --all-targets -- -D warnings` (Linux and macOS); `nix build` of the package on Linux and macOS, which runs the workspace test suite in the nix sandbox (and on macOS signs `cy` with the hardened runtime); a plain `cargo test --workspace` on macOS for the keychain and code-signing tests the sandbox skips; the real-API-server Kubernetes test with etcd and kube-apiserver from nixpkgs, failing if it reports "skipped"; the NixOS VM test `checks.x86_64-linux.linux-priv` and the `worker-not-orchestrator` evaluation check; `openspec validate --all --strict`.

## Capabilities

### New Capabilities

None - CI changes no behaviour of `cy` (`skip_specs: true`).

### Modified Capabilities

None.

## Impact

- New: `.github/workflows/ci.yml`, this change.
- Cost: Actions minutes on the private repository (macOS minutes count ten times).
- Out of scope, left on issue #25: gitleaks, `cargo deny`, and branch protection on `main` (a repository setting the owner turns on).
