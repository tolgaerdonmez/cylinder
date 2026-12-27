# nix-build Specification

## Purpose
Lets the cylinder workspace, including the proc-macro crate and the crypto and HTTP stack later phases need, be built reproducibly with nix on the developer's Mac and on a Linux box.

## Requirements

### Requirement: Nix package expression
The repository SHALL contain a nix package expression that builds the workspace with the toolchain version the repository pins and runs the test suite during the build.

#### Scenario: macOS build
- **WHEN** the package is built with `nix build` on aarch64-darwin
- **THEN** the build succeeds and produces the `cy` binary

#### Scenario: Linux build
- **WHEN** the package is built with `nix build` on x86_64-linux or aarch64-linux
- **THEN** the build succeeds and produces the `cy` binary

### Requirement: Crypto and HTTP stack build spike
A spike SHALL record whether the workspace with `reqwest` and `jsonwebtoken` using the `aws-lc-rs` backend builds with nix on macOS and Linux, and the result SHALL be recorded in this change's design.

#### Scenario: Spike recorded
- **WHEN** the spike has run
- **THEN** design.md records the command, platform and outcome of each build
