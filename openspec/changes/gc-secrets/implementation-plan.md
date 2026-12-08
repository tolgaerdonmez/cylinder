# Implementation Plan

## Technical Decisions

### D1: Where the scan lives

- **Options considered**:
  - In `grant::maintain` next to the reaping of `--end-on-exit` grants.
  - In `delivery`, called from `cli::gc` and `cli::doctor_report`.
- **Choice**: `delivery::leftovers` and `delivery::sweep`, called by `cy gc` and `cy doctor`.
- **Rationale**: design - "In `cy gc`, not in the backstop"; the secrets directory layout already belongs to `delivery`.

### D2: How liveness is probed

- **Options considered**:
  - `fsutil::try_lock` (creates the lock file).
  - `fsutil::try_lock_existing` (read only; a missing file means no holder).
- **Choice**: `try_lock_existing`, keeping the lock while removing.
- **Rationale**: the backstop probes the same way and never creates lock files (on a privileged box their directory's mode matters).

### D3: Report shape

- **Options considered**:
  - A count only.
  - `secrets: { removed: [{grant, path}], failed: [{grant, path, error}] }` in gc, `leftover_secrets: [{grant, path}]` in doctor.
- **Choice**: the lists.
- **Rationale**: agents and the owner can see which grant was affected; failures make gc not `clean`, as other gc failures do.

## File / Module Layout

- `src/delivery.rs` (modified) - `Leftover`, `NotRemoved`, `Swept`, `leftovers`, `sweep`, unit tests.
- `src/cli.rs` (modified) - `cy gc` sweeps and reports; `cy doctor` lists and warns.
- `tests/secret_delivery.rs` (modified) - killed wrapper then doctor and gc; gc during a live run.

## Test Strategy

- Unit: a temporary workspace root with a held lock, a free lock, no lock, a plain workspace and a `secrets` link; `leftovers` lists the free and missing ones and removes nothing; `sweep` removes exactly those, releases the locks, and removes the live one only after its lock is dropped.
- Integration (real `cy`, real sops): a killed wrapper leaves the files; doctor names the grant and warns; gc removes them, keeps the grant and workspace, and the next run delivers again. A job that runs `cy gc` during its own run still finds its files.
