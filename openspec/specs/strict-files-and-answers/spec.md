# strict-files-and-answers Specification

## Purpose
Owner operations replace checkout files safely, and the `gh` shim on a privileged box does not guess what its grant covers.

## Requirements

### Requirement: Checkout files are replaced atomically
Owner operations SHALL write `recipients.toml`, `.sops.yaml`, the secrets manifest, its signature and new secret files through a newly created temporary file with a random name in the same directory, synced before it is renamed into place. The file mode SHALL be `0644` or stricter, as the umask allows.

#### Scenario: A file is replaced
- **WHEN** an owner operation writes a checkout file that already exists
- **THEN** the file has the new content, is not writable by group or others, and no temporary file is left

### Requirement: The shim refuses an incomplete grant answer
On a privileged box the `gh` shim SHALL fail with `priv.bad_response` when `cy-priv`'s `show` answer lacks the grant's state, subject, capabilities, repositories, harness or box, or has one with the wrong type. It SHALL NOT request a token or run `gh` then.

#### Scenario: A field is missing
- **WHEN** the `show` answer has no `repos`
- **THEN** the shim fails with `priv.bad_response` and the message names `repos`

#### Scenario: A complete answer
- **WHEN** the `show` answer describes an active grant for the target repository
- **THEN** the shim runs `gh` with that grant's token
