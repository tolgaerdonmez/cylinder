# Tasks

## 1. Normal CI

- [x] 1.1 Route changed files through the CI classifier and verify the paths in the design table.
- [x] 1.2 Run plain Linux Cargo and real Kubernetes tests alongside always-on quality and OpenSpec jobs.

## 2. Apps and Release Validation

- [x] 2.1 Route the existing apps checks and add Nix evaluation on packaging changes.
- [x] 2.2 Move full Nix and macOS Rust validation to release tags and manual runs.

## 3. Integration

- [x] 3.1 Run workflow, shell, quality and OpenSpec checks and report what requires hosted runners.

## 4. Native Tools

- [x] 4.1 Install pinned app tools on macOS, keep local fallbacks, and route flake changes only to Nix evaluation.
- [x] 4.2 Install pinned weekly tools on Linux and preserve advisories, coverage and mutation sharding.
- [x] 4.3 Verify the classifier, workflow and shell syntax, OpenSpec, local quality checks, and reachable app and weekly commands.
