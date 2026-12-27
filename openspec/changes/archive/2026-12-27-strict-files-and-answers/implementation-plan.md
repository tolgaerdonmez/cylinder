# Implementation Plan

## Technical Decisions

### D1: Where the target check lives

- **Options considered**:
  - Build a full `grant::Request` from the answer.
  - A borrowed `grant::Targets { capabilities, repos }` that `Request` and `ShownGrant` both give.
- **Choice**: `grant::Targets`.
- **Rationale**: design - "No made-up `Request`".

### D2: Where the answer is parsed

- **Options considered**:
  - In the shim.
  - In `Client::show`, its only source.
- **Choice**: `Client::show`.
- **Rationale**: `Client::mint` already returns a typed value the same way.

## File / Module Layout

- `src/secrets/owner.rs`, `src/secrets/sops.rs` (modified) - `write_file` over `fsutil::write_atomic`.
- `src/privileged/server.rs` (modified) - `rotate_key` calls `key_accepted`.
- `src/privileged/client.rs` (modified) - `ShownGrant`, typed `show`.
- `src/grant/mod.rs` (modified) - `Targets`.
- `src/commands/gh.rs` (modified) - uses both; `request_from` is gone.

## Test Strategy

- Unit: `write_file` creates the directory, replaces a file, tightens its mode and leaves no temporary file; `Client::show` against a fake `cy-priv` with a complete answer and with each field missing.
- Integration: the shim on a privileged box runs `gh` with the grant's token (`tests/priv.rs`); the existing rotation tests cover the shared key check (`tests/headless_github.rs`).
