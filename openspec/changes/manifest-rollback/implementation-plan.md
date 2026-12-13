# Implementation Plan

## Technical Decisions

### D1: Manifest encoding

- **Options considered**:
  - Always write `serial`, keep `version = 1|2` and add the field.
  - A new `version = 3` that requires `serial`; versions 1 and 2 keep their exact old form for serial 0.
- **Choice**: `version = 3` with `serial` after `project`; `Manifest::serial == 0` encodes as before.
- **Rationale**: the parser of older `cy` uses `deny_unknown_fields` and rejects unknown versions, so a new version is refused rather than misread; serial-0 round trips keep existing tests and fixtures byte-identical.

### D2: Where the record lives

- **Options considered**:
  - Only the state file.
  - The Keychain root when present (payload version 3, `serials` map), the state file otherwise; read both, take the higher.
- **Choice**: the second.
- **Rationale**: spec - "Each box remembers the highest serial it accepted"; the root item is only writable by the trusted `cy`; taking the higher of both keeps a box's history when it migrates to the Keychain.

### D3: Root payload versioning

- **Options considered**:
  - Always write version 2.
  - Version 1 (or 2, which the Keychain default uses for a root holding the owner signing key) while `serials` is empty, version 3 once it holds a serial.
- **Choice**: the second; version 1 or 2 with serials is refused.
- **Rationale**: a root without serials stays readable by an older `cy` (after `cy keychain trust`), so updating `cy` alone changes nothing on disk.

### D4: Failure on the record

- **Options considered**:
  - Ignore record errors and read anyway.
  - Fail the read.
- **Choice**: fail the read; a damaged state file is an error naming the file and how to reset it.
- **Rationale**: spec - "A record that cannot be read or written SHALL fail the read rather than reset the box to first use".

### D5: Stale handling placement

- **Options considered**:
  - In the `secrets` service (refuse or warn there).
  - The service returns `stale` on `SecretSet`; `cy run` warns and audits, `cy exec` refuses in its own default-branch read.
- **Choice**: the second; `cy-priv`'s decrypt reply also carries `stale` and `serial`.
- **Rationale**: the service has no output channel and different callers need different rules.

## File / Module Layout

- `src/secrets/manifest.rs` (modified): `serial` field, version 3 encoding and parsing.
- `src/secrets/serials.rs` (new): `highest`, `admit`, `rollback`; the state file and lock.
- `src/secrets/root.rs` (modified): `serials` in the root and payload version 3.
- `src/secrets/service.rs` (modified): `admit` on read; `SecretSet::stale` and `serial`; `verify` reports serial and the record.
- `src/secrets/owner.rs` (modified): next serial, out-of-date checkout refusal, `Checkout::sign`, `Report::serial`.
- `src/secret_cli.rs` (modified): `cy secret sign`, serial in reports and audit, `verify` output.
- `src/bind_cli.rs` (modified): `cy exec` refuses stale inputs, admits the serial, audits it.
- `src/commands/run.rs` (modified): stale warning and `stale`/`serial` in `grant.secrets.delivered`.
- `src/privileged/server.rs` (modified): `stale` and `serial` in the decrypt reply.
- `README.md` (modified): rollback protection, migration, stale rules, limits.

## Data & Migrations

- Manifests: no forced migration. Version 1/2 manifests read as serial 0 until a box has recorded a serial; the owner's next write (or `cy secret sign`) produces version 3. Boxes must run a `cy` with this change before the owner pushes a version 3 manifest.
- Keychain root: payload stays version 1 (or 2 with the owner signing key) until the first serial is recorded, then version 3.
- State file `root/manifest-serials.json`: created on first record (`0600`); deleting it resets the box to first use.
- Rollback of this change: an older `cy` refuses version 3 manifests and version 3 root payloads; going back means re-signing with the older `cy` and `cy keychain migrate` again, so updates should only move forward.

## Build Steps

1. Manifest serial and version 3 - `src/secrets/manifest.rs` - unit tests pass.
2. The record - `src/secrets/serials.rs`, `src/secrets/root.rs` - unit tests pass.
3. Read paths - `service.rs`, `bind_cli.rs`, `privileged/server.rs` - rollback refused.
4. Owner side - `owner.rs`, `secret_cli.rs` - serial bump, `cy secret sign`, stale checkout refusal.
5. Stale rules - `commands/run.rs`, `bind_cli.rs`.
6. README.

## Test Plan

- Unit, `src/secrets/manifest.rs`: `serials_use_version_3_and_old_versions_still_parse` - "Signed manifests carry a serial" (both scenarios), "Manifests from before serials stay loadable" (parsing).
- Unit, `src/secrets/serials.rs`: `first_use_then_only_forward` - "First use", "Older manifests are refused"; `a_damaged_record_is_not_a_reset` - the record failure rule.
- Integration, `tests/secret_access.rs`: `a_rolled_back_manifest_is_refused` - "A reverted manifest", "Stale checkout", "Going back on purpose", verify reporting; `a_manifest_from_before_serials_reads_until_the_owner_signs_again` - "Migration".
- Integration, `tests/secret_delivery.rs`: `a_stale_default_branch_warns_and_is_audited` - "cy run with an unreachable origin".
- Integration (macOS), `tests/codehash.rs`: `exec_refuses_a_stale_or_rolled_back_manifest` - "cy exec with an unreachable origin", "Keychain box", rollback through `cy exec`.

## Verification

- `cargo fmt --check` - no diff.
- `cargo clippy --all-targets -- -D warnings` - no warnings.
- `cargo test --workspace` - all pass, including the tests above (codehash tests on a Mac with `security` and `codesign`).
- `openspec validate manifest-rollback --strict` - valid.
- `nix build .#cylinder` on darwin - builds and runs the test suite in the sandbox.
