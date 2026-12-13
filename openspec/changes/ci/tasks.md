# Tasks

## 1. Workflow

- [x] 1.1 Write `.github/workflows/ci.yml` (lint, nix-build, macos-test, k8s-apiserver, nixos-vm, specs); verify a pull request run starts every job

- [x] 1.2 Allow `Read`'s unused variants off macOS in `src/secrets/root.rs`; verify the Linux clippy job passes

## 2. Checks

- [x] 2.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`, `nix build .#default` and `openspec validate ci --strict` locally; verify all pass
- [x] 2.2 Verify every job of the pull request's CI run passes on GitHub's runners
