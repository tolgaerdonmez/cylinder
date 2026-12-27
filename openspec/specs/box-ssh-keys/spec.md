# box-ssh-keys Specification

## Purpose
Gives every box its own SSH authentication and signing keys, generated on that box and never copied off it, registered once on the owner's GitHub account only through an owner-approved `strong` step.

## Requirements

### Requirement: Keys generated on the box
`cy ssh-keys generate` SHALL create, for the box named by `--box` or the `ssh-keys` plugin's `box` setting (`[a-z0-9-]`, 1 to 40 characters), an ed25519 authentication key and an ed25519 signing key in the plugin's key directory (default `~/.ssh`): private files with mode 0600 and public `.pub` files, creating the directory as 0700 if missing.

#### Scenario: First run
- **WHEN** `cy ssh-keys generate --box devbox` runs with an empty key directory
- **THEN** `cylinder_devbox_auth`, `cylinder_devbox_signing` and their `.pub` files exist and the private files have mode 0600

#### Scenario: Invalid box name
- **WHEN** the box name is `../x`
- **THEN** the command fails and writes nothing

### Requirement: Existing keys reused
Existing keys SHALL be reused and never overwritten; an existing file that is not a matching ed25519 key pair SHALL be an error.

#### Scenario: Second run
- **WHEN** the command runs again
- **THEN** the same keys are reported as existing and the files are unchanged

### Requirement: Private keys never shown
Generation output SHALL list each key's path, public key and SHA-256 fingerprint and SHALL never contain private key material.

#### Scenario: Output has no private key
- **WHEN** keys are generated or reported
- **THEN** stdout and stderr contain neither private key

### Requirement: Registration is strong
`cy ssh-keys register` SHALL be a `strong` action regardless of the policy verdict for `ssh-keys:<box>#register`, which can only make it stricter (`deny`). Without an owner factor it SHALL return pending (exit 3) with the approval prompt and SHALL not call GitHub.

#### Scenario: No factor on the box
- **WHEN** `cy ssh-keys register --box devbox` runs before an owner factor exists
- **THEN** it exits 3, names the capability `ssh-keys:devbox#register` as `strong`, and the `gh` program is never run

#### Scenario: Owner rule cannot loosen it
- **WHEN** the owner policy makes `ssh-keys:*#register` `auto`
- **THEN** registration still needs the owner factor

### Requirement: Registration through the owner's gh login
With a `strong` approval, registration SHALL add the authentication public key to the owner's GitHub account as an authentication key and the signing public key as a signing key, through the configured `gh` program (the owner's existing login), sending only public keys. A failed `gh` call SHALL fail the command and record nothing for that key.

#### Scenario: Fresh registration with a fake gh
- **WHEN** registration runs with a factor against a fake `gh` with no keys
- **THEN** the fake receives one authentication-key and one signing-key creation carrying the two public keys, and no private key bytes reach it

### Requirement: Registered once and audited
A key already present on the account (same key material) SHALL be recorded and not added again. Each outcome SHALL be stored with the GitHub key id and an audit row `ssh-keys.register` in the same transaction.

#### Scenario: Audited
- **WHEN** a fresh registration succeeds
- **THEN** two `ssh-keys.register` audit rows exist with the GitHub key ids

#### Scenario: Already registered
- **WHEN** registration runs again, or the keys were added by hand earlier
- **THEN** no creation call is made and the result says `already-registered`
