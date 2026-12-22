# Implementation Plan

## Technical Decisions

### D1: Where the project's rules live

- **Options considered**:
  - `clippy.toml` (`disallowed-methods`) - typed, but one list for tests and code and no ratchet.
  - A test in `tests/source.rs` - runs only with the test suite, after a full build.
  - A small workspace crate on `syn`, run as `cargo xtask`.
- **Choice**: `crates/xtask`.
- **Rationale**: about a second for the whole tree, and every rule has a unit test that shows it bites.

### D2: The other tools

- **Options considered**: installed on each machine; GitHub actions per tool; `nix shell` from the flake's nixpkgs.
- **Choice**: the caller's `PATH`, else `nix shell --inputs-from .`.
- **Rationale**: the same versions here and in CI, nothing installed, updated with `flake.lock`.

### D3: CI

- **Options considered**: the whole check in the lint job; an own job without clippy.
- **Choice**: an own Linux job, `cargo xtask check --no-clippy`; SwiftLint runs in the Apps workflow through `apps/scripts/test.sh`.
- **Rationale**: it runs next to the longer jobs, so a pull request does not wait for it; clippy already runs on both systems.

### D4: Unwrap in tests

- **Choice**: `allow-unwrap-in-tests` and its siblings in `clippy.toml`, the lints themselves in each crate root.
- **Rationale**: tests may fail by panicking; shipped code may not.

## File / Module Layout

- `crates/xtask/src/source.rs` - parses a file and marks its test code; `imports.rs` - the paths it names; `layers.rs`, `rules.rs` - the rules; `baseline.rs` - the ratchet; `steps.rs` - the other programs; `main.rs` - the commands.
- `quality/rules.toml` - layers, crate dependencies, pure parts, exceptions; `quality/baseline.toml` - the old places, written by `cargo xtask lower`.

## Data & Migrations

None - no data.

## Build Steps

1. Dependency updates and removals.
2. Clippy settings, reasons for the existing exceptions, `overflow-checks`.
3. `crates/xtask` with rules and baseline.
4. deny, gitleaks and SwiftLint settings; the CI job and the weekly workflow; AGENTS.md.

## Test Plan

Each project rule has a unit test with code that breaks it and code that does not; the SwiftLint script has a self-test. Beyond that every rule was broken once by hand in the real tree and taken back.

## Verification

- `cargo xtask check`: all good.
- `cargo test --workspace`: pass.
- `openspec validate quality-gates --strict`: valid.
