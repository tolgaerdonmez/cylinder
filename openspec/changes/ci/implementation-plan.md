# Implementation Plan

## Technical Decisions

### D1: Installing Nix

- **Options considered**:
  - `cachix/install-nix-action` - upstream Nix, no account, no secret.
  - `DeterminateSystems/nix-installer-action` - Determinate Nix, with FlakeHub caching that wants an account.
- **Choice**: `cachix/install-nix-action@v32`.
- **Rationale**: no secrets (proposal); `extra_nix_config` turns on the `kvm` and `nixos-test` features the VM test needs.

### D2: The Rust toolchain outside Nix

- **Options considered**:
  - A toolchain action (`dtolnay/rust-toolchain`) given the version.
  - The runner's rustup, which honours `rust-toolchain.toml`.
- **Choice**: `rustup toolchain install` reading `rust-toolchain.toml`, plus `Swatinem/rust-cache`.
- **Rationale**: the pinned version stays in one file.

### D3: The test tools for plain `cargo test`

- **Options considered**:
  - Homebrew / apt per runner.
  - `nix shell` with the packages `nix/package.nix` lists in `nativeCheckInputs`.
- **Choice**: `nix shell` (`TEST_TOOLS` in the workflow).
- **Rationale**: the same tools and versions as the Nix build on both systems.

### D4a: Runner limits found on the first run

- **Options considered**:
  - Larger runners (cost, and a setting outside the repository).
  - Work within the standard runners: free about 30 GB of preinstalled SDKs before the Linux Nix builds (the first run ran out of disk); skip the three codehash tests that need the hardened runtime enforced, because GitHub's macOS runners run with SIP disabled (`csrutil status` is printed in the job).
- **Choice**: standard runners.
- **Rationale**: no settings or secrets; the skipped tests still run in a developer's `cargo test` on a Mac with SIP on.

### D4: The Kubernetes binaries

- **Options considered**:
  - Download release tarballs.
  - `nixpkgs#etcd` and `nixpkgs#kubernetes`, linked into one directory for `CYLINDER_TEST_KUBE_BIN`.
- **Choice**: nixpkgs.
- **Rationale**: no checksums to maintain; the job greps the output and fails if the test says "skipped". Every step runs in `bash -eo pipefail`, so the `tee` cannot hide a failing test.

## File / Module Layout

- `.github/workflows/ci.yml` - new: the workflow.
- `openspec/changes/ci/` - new: this change.
- `src/secrets/root.rs` - modified: the `Read` enum allows dead code off macOS, where only the macOS platform module constructs its variants; clippy `-D warnings` on Linux failed on main.

## Data & Migrations

None - no data.

## Build Steps

1. Write `.github/workflows/ci.yml` with the jobs of design.md - Approach; done when it parses and a pull request run starts every job.
2. Iterate on the pull request until every job is green on GitHub's runners.

## Test Plan

`skip_specs` change: the workflow itself is the test. It protects the existing suite (`cargo test --workspace`), the macOS signing check in `nix/package.nix`, `tests/k8s_apiserver.rs`, `nix/tests/linux-priv.nix` and `nix/tests/worker-not-orchestrator.nix`. Manual check: the pull request's checks list shows every job green.

## Verification

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` locally: pass.
- `nix build .#default` on the Mac: pass.
- `openspec validate ci --strict`: valid.
- The pull request's CI run: every job passes.
