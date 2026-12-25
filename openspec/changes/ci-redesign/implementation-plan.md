# Implementation Plan

## Technical Decisions

- Use full checkout history and Git for path detection. Workflow-level path filters can leave required checks pending, and a Git diff also avoids API file-list limits. Disable rename detection so moves evaluate both paths.
- Install ordinary Rust tools with the runner's rustup and cache Cargo dependencies with Swatinem where already configured. Use mise to install the pinned prebuilt XcodeGen and SwiftLint versions for app CI. The app scripts prefer tools on PATH and keep the flake-backed fallback for local use.
- Use mise for the weekly cargo-deny, cargo-llvm-cov, cargo-mutants, Bun and SOPS binaries. Use the runner's Git, OpenSSH, OpenSSL and Python and install the matching LLVM tools with rustup. Keep the existing coverage arguments, mutation shards and reports.
- Use official Kubernetes binaries with upstream checksums and a compatible pinned etcd release. Cache the Kubernetes binaries by the installer script and runner architecture.
- Keep the standard Nix binary cache. Build the Linux package and its VM test on one runner so they share the package build and its sandbox tests. The macOS package and the NixOS module assertion can run in parallel. A writable external cache would need credentials and a GitHub runner cache of the whole Nix store would compete with Cargo caches.

## File Layout

- `.github/workflows/ci.yml` runs normal CI, including the former Apps job.
- `.github/workflows/release-validation.yml` runs tag and manual release validation.
- `.github/scripts/` holds path classification and CI tool installation.

## Data and Migration

The branch-protection owner replaces the old job names with the stable CI check on the rollout PR. The workflow continues to run on main and PRs.

## Build Steps

1. Implement path classification and Linux CI with regular quality, Rust and control-plane checks.
2. Route apps and Nix evaluation, and move full validation to the release workflow.
3. Validate syntax, diff routing, the OpenSpec change and the local quality checks before opening the PR.
4. Move app and weekly tools to the native runners and limit flake routing to Nix evaluation.

## Test Plan and Verification

Exercise docs, Rust, apps, Nix, flake and workflow changes, mixed changes, renames, manual dispatch and an unavailable push base against the classifier. Run `cargo xtask check`, strict OpenSpec validation and applicable local Cargo tests. GitHub-hosted runs verify KVM, Apple SDK and SIP behavior, cache performance and the required check roll-up.

On a Mac, run the app checks, Swift package tests and unsigned builds with the pinned binaries on PATH. Check the weekly release assets and run the jobs or representative commands where the tools and platform are available.
