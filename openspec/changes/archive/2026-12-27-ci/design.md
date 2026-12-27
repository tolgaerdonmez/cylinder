# Design

## Context

See proposal.md - Why.
The flake's package already runs `cargo test --workspace` in its build (`nix/package.nix`), with every tool the tests drive, and exposes the NixOS VM checks for `x86_64-linux`.

## Goals / Non-Goals

**Goals:**

- Every pull request and push to `main` shows whether formatting, lints, tests, the Nix package, the NixOS VM test and the specs pass, on Linux and macOS.
- No test can pass by skipping itself in CI without failing the job.

**Non-Goals:**

- Deploying or releasing anything; caching to a binary cache (it would need a secret).
- Secret scanning and dependency audits (follow-up on issue #25).

## Approach

One workflow with independent jobs, so one failing check does not hide the others:

```
pull_request / push main
  ├─ lint (ubuntu, macos)       fmt (ubuntu), clippy -D warnings
  ├─ nix-build (ubuntu, macos)  nix build .#default  → tests in the sandbox, macOS signing
  ├─ macos-test                 cargo test --workspace (keychain + codesign tests)
  ├─ k8s-apiserver (ubuntu)     cargo test --test k8s_apiserver with etcd/kube-apiserver
  ├─ nixos-vm (ubuntu + KVM)    checks.x86_64-linux.{linux-priv, worker-not-orchestrator}
  └─ specs (ubuntu)             openspec validate --all --strict
```

## Design Decisions

- **The Nix build is the Linux test run.** Alternatives: a plain `cargo test` on Linux too. The Nix build already runs the suite with pinned tools and is what boxes install, so a second Linux test run only costs minutes.
- **A plain `cargo test` on macOS as well.** The sandbox skips the codehash keychain tests (`CYLINDER_SKIP_MACOS_SECURITY_TESTS`), which only a normal user session runs.
- **The Kubernetes test runs in its own job and fails on "skipped".** Alternatives: `#[ignore]` the test. A job keeps the developer workflow unchanged and makes the skip impossible in CI.

## Risks / Trade-offs

- [macOS runner minutes cost ten times Linux minutes on a private repository] → only two macOS jobs, cached cargo builds.
- [GitHub's macOS runners run with SIP disabled, so the hardened runtime is not enforced there] → the three codehash tests that need it are skipped in CI and stay in the developer's `cargo test` on a Mac.
- [The VM test depends on KVM on GitHub's runners] → the job opens `/dev/kvm`; if the runner image drops KVM the job fails visibly rather than skipping.
