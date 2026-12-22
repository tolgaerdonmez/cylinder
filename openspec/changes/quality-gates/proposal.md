# Proposal

## Why

Nearly all of this code is written by agents, many at a time.
`cargo fmt` and clippy's `pedantic` group keep each line tidy, but they do not know this project: that output has to pass the scrubber, that time comes from an injected clock, that the kernel does no I/O, which module may use which.
They also do not see what agents leave behind: copied functions, public functions nobody calls, results dropped without a word, files that only grow.
And a rule can be silenced today without saying why.

## What Changes

- One command before a commit, `cargo xtask check`: formatting, clippy, the project's own rules, dependencies (licenses, sources, banned and unused crates, advisories when the lockfile changes), keys in the history, scripts, workflows and SwiftLint.
- The project's own rules (`crates/xtask`, `quality/rules.toml`): layers between modules and crates, no I/O in the kernel and the approval checks, output only through the scrubber, child programs with a chosen environment, the injected clock, private file writes, no `Debug` on types with secrets, dropped results with a comment, no copies, no unused public functions, files under 1000 lines.
- Old places are counted in `quality/baseline.toml`. The numbers only go down: a new place fails, and CI compares the totals with `main`.
- More clippy: no `unwrap`, `panic` or HashMap order in shipped code; in `cylinder-approval` also no unchecked arithmetic, indexing, casts or catch-all arms. Every `allow` becomes an `expect` with a reason.
- Release builds check for integer overflow.
- A weekly workflow for what is slow: mutants and coverage of `cylinder-approval` and the grant logic, and new advisories.
- Dependency updates for the advisories the first run found; three stay, each with its reason in `deny.toml`.

## Capabilities

### New Capabilities

None - the checks change no behaviour of `cy` (`skip_specs: true`).

### Modified Capabilities

None.

## Impact

- New: `crates/xtask`, `.cargo/config.toml`, `quality/`, `deny.toml`, `.gitleaks.toml`, `apps/.swiftlint.yml`, `apps/scripts/check-swiftlint.sh`, `.github/workflows/quality-weekly.yml`.
- Changed: `Cargo.toml`, `clippy.toml`, one job in `ci.yml`, AGENTS.md; in the source only attributes, plus three lines in `cylinder-approval`.
- Out of scope: cleaning up the old places, formatting the Swift code (after the open app branches are merged).
