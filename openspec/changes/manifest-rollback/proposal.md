# Proposal

## Why

A box accepts a secrets manifest when the owner's signature verifies and the ciphertext hashes match, but the signature says "this is the owner's", not "this is the owner's latest".
Anyone who can push to the default branch can put back an older manifest with its older ciphertext, both really signed by the owner, and bring back a revoked binding or an old secret (roadmap issue #21).
And when the project cannot be fetched, the secret read paths silently use the last fetched commit: only `cy secret verify` mentions it.

## What Changes

- **A serial in the signed manifest.** Every manifest `cy` signs is `version = 3` and carries `serial = N`, one higher than the manifest it replaces (or the highest the owner's box accepted, whichever is higher). Every owner write (`cy secret set|allow`, `cy box add|remove`, `cy bind add|remove`) bumps it with no extra step. **BREAKING** for older `cy`: it refuses version 3 manifests (it rejects unknown versions), which is the safe side.
- **A per-box record of the highest serial.** A box keeps the highest serial it accepted per project: in the Keychain root (payload version 3) when the box has one, else in `<state>/root/manifest-serials.json` (the `cylinder` user's state on a Linux privileged box). The first serial seen is trusted.
- **Older manifests are refused.** The grant path (`cy run`, `cy-priv`'s decrypt) and `cy exec` refuse a manifest whose serial is below the record (`rollback refused (secret.rollback)`); `cy secret verify` reports it without recording.
- **Owner writes refuse an out-of-date checkout.** Signing from a checkout whose manifest is older than the box's record is refused (pull first), so old content is never re-signed as new.
- **Migration.** Version 1 and 2 manifests still parse, as serial 0, and are accepted until the box has seen a serial manifest for that project. `cy secret sign` (new) signs the manifest again with the next serial and changes nothing else: run it once per project and push.
- **Stale inputs.** When the default branch cannot be fetched: `cy exec` refuses; `cy run` warns on stderr and records `stale` (and the serial) in `grant.secrets.delivered`.
- **README.** The rollback protection, its limits (the record is the trust anchor; deleting it resets to first use), and the stale rules.

## Capabilities

### New Capabilities

- `manifest-rollback`: serial manifests, the per-box record, rollback refusal, migration from serial-less manifests, and the stale-input rules for `cy run` and `cy exec`.

### Modified Capabilities

None - `openspec/specs/` holds no capabilities yet; the earlier changes (`secrets-sops`, `codehash-exec`) are not archived.

## Impact

- `src/secrets/manifest.rs`, `src/secrets/serials.rs` (new), `src/secrets/root.rs`, `src/secrets/service.rs`, `src/secrets/owner.rs`, `src/secret_cli.rs`, `src/bind_cli.rs`, `src/commands/run.rs`, `src/privileged/server.rs`.
- On-disk formats: manifest version 3; Keychain root payload version 3 (written only once a serial is recorded); a new state file.
- Tests: `tests/secret_access.rs`, `tests/secret_delivery.rs`, `tests/codehash.rs`, unit tests in the changed modules.
