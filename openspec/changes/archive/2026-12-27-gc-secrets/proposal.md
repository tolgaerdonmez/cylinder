# Proposal

## Why

A grant's secret files are written to `<workspace>/secrets` while its `cy run` command runs, and the wrapper removes them when the command exits. If the wrapper itself is killed (SIGKILL, a crash, a closed machine), nothing removes them until the grant ends or the next `cy run` of that grant; with `--end-on-exit` the backstop ends the grant, but without it the directory stays. On Linux it is on tmpfs; on macOS it is on disk under `$TMPDIR`. Roadmap issue #26 asked to keep delivered secret files off disk on macOS; the owner narrowed it (2026-12-08): the files stay on the normal file system, and cylinder removes the leftovers.

## What Changes

- **`cy gc` removes leftover secrets directories.** Every `<workspace>/secrets` whose grant has no live `cy run` (its run lock is free or missing) is removed, while holding that run lock. A directory a live `cy run` holds is never touched. The report lists what was removed (`secrets.removed`) and what could not be (`secrets.failed`, which makes gc not clean).
- **`cy doctor` suggests `cy gc`.** When such directories exist, doctor lists them (`leftover_secrets`) and warns: run `cy gc` to remove them. Doctor removes nothing.
- **Tests.** Unit tests for finding and removing leftovers (live lock, free lock, missing lock, a link that must not be followed) and integration tests with a killed wrapper and with `cy gc` run during a live run.

## Capabilities

### New Capabilities

- `secret-leftovers`: how `cy gc` removes the secrets directories a killed `cy run` left and how `cy doctor` reports them.

### Modified Capabilities

None - `openspec/specs/` is still empty (`secret-delivery` is not archived). Archiving both changes should fold this into `secret-delivery`.

## Impact

- Code: `src/delivery.rs` (`leftovers`, `sweep`), `src/cli.rs` (`cy gc` and `cy doctor`).
- Tests: unit tests in `src/delivery.rs`, `tests/secret_delivery.rs`.
- Out of scope: a RAM disk, file-descriptor delivery or overwriting files before removal on macOS (the owner chose to keep files on the normal file system); running the cleanup automatically at every `cy` start; the README line about this limit (a separate README task).
