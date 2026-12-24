# Spec Delta

## Purpose

Makes cylinder's Rust packages publishable in dependency order while keeping crates.io explicitly secondary to signed prebuilt releases.

## ADDED Requirements

### Requirement: Published packages are complete and narrowly scoped
The root package SHALL be `cylinder-cli` with bins `cy` and `cy-bolt`; crate versions SHALL omit the tag's `v`. All ten crates SHALL enable publication and carry metadata and both licence notices. Every internal path dependency, including development/self-dependencies, SHALL have a compatible version. Packages SHALL include required files and exclude unrelated/private repository material.

#### Scenario: Inspect every package
- **WHEN** `cargo package --list` and normalized manifests are checked for all ten crates
- **THEN** every internal registry dependency has a version, required compile resources/licences are present, and no excluded or private file is packaged

### Requirement: Publication is serial and dependency ordered
Stages SHALL be: (1) `approval`, `core-macros`, `plugin-sdk`, `sys`; (2) `core`, `hub`, `axi`; (3) `plugin-host`; (4) `plugin-conformance`; (5) `cylinder-cli` (all prefixed `cylinder-`). Each crate SHALL dry-run after dependencies resolve; the serial run SHALL stop on failure or name/version conflict. `cylinder-axi` SHALL stay 1.0.0 while depending on SDK 0.1.0.

#### Scenario: Publish a release
- **WHEN** the approved publication run processes the stages against the live registry
- **THEN** each dry-run and publish succeeds only after its dependencies are resolvable, and no later stage runs after a failure

### Requirement: Crates publication needs explicit owner approval
Crates.io publication SHALL run only through a manually dispatched, protected-environment workflow using a scoped owner-created `CRATES_IO_TOKEN`. Tag creation and ordinary CI SHALL NOT publish crates. The workflow SHALL check name/version availability immediately before publication and SHALL NOT attempt to overwrite or delete an existing version; recovery from an accidental publication is limited to a new version or an owner-approved yank.

#### Scenario: A release tag is created
- **WHEN** the normal GitHub Release pipeline finishes
- **THEN** no crate is published until the separate manual workflow and its environment approval are completed

### Requirement: Cargo installation is honest about compilation and signing
The documentation SHALL present `cargo +1.99.1 install --locked cylinder-cli` as a source build, with `--bin cy` available to select only the CLI, and SHALL document separate `cylinder-hub` and `cylinder-axi` installs. It SHALL state that macOS Keychain/bound-secret features require the documented post-install hardened signing step and that crates.io does not provide Developer ID signing or a post-install hook.

#### Scenario: Install from the registry in a clean Cargo home
- **WHEN** each published binary crate is installed with the pinned toolchain into an empty `CARGO_HOME` and install root
- **THEN** its declared binaries compile and report their versions without referring back to the source checkout

#### Scenario: Use a cargo-installed CLI on macOS
- **WHEN** an unsigned cargo-installed `cy` attempts a hardening-dependent command and is then signed with the documented local script
- **THEN** the unsigned attempt refuses safely and the signed binary passes its hardening check; the instructions never call it notarized
