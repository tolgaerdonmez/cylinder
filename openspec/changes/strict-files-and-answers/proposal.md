# Proposal

## Why

Three places do less than the code next to them. The owner operations on a checkout have their own atomic write without a sync, with a guessable temporary name and no explicit mode, although `fsutil::write_atomic` has all three. The check that GitHub accepts a new App key exists twice. The `gh` shim on a privileged box rebuilds a grant request from raw JSON and turns missing fields into empty values and zero lifetimes, so an incomplete answer looks like a grant that covers nothing.

## What Changes

- **One atomic write.** `recipients.toml`, `.sops.yaml`, the manifest, its signature and new secret files are written with `fsutil::write_atomic`, mode `0644` less the umask. They are committed files without plaintext.
- **One key check.** `cy-priv`'s key rotation calls `github::oauth::key_accepted`.
- **A typed `show` answer.** The client parses `cy-priv`'s answer into a type; a missing field is `priv.bad_response`, before a token is requested.

## Capabilities

### New Capabilities

- `strict-files-and-answers`: how owner operations write checkout files and how the shim reads its grant from `cy-priv`.

### Modified Capabilities

None - `openspec/specs/` is still empty.

## Impact

- Code: `src/secrets/owner.rs`, `src/secrets/sops.rs`, `src/privileged/server.rs`, `src/privileged/client.rs`, `src/commands/gh.rs`, `src/grant/mod.rs`.
- No change to commands, file formats or the `cy-priv` protocol.
