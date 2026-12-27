# keychain-owner Specification

## Purpose
Keeps a Mac's owner signing key, like its box identity, only in the Keychain root that the current `cy` alone can read, so that the default macOS setup needs no passphrase and no key file.

## Requirements

### Requirement: Fresh setup in the Keychain
`cy keychain init [--keychain <file>]` SHALL, on macOS, create one Keychain root item (service `cylinder`, account the absolute state directory, ACL trusting only the running `cy`) holding a new age identity, a new owner signing key and its public key, write the marker `root/keychain.json` recording that the root holds the owner key, read the item back without any prompt, and print the box recipient and the owner's public key. It SHALL ask for no passphrase and write no key to a file.

#### Scenario: Fresh Mac
- **WHEN** `cy keychain init` runs on a state directory with no marker, no `root/age.key` and no `root/owner-signing.json`
- **THEN** it exits 0, `cy keychain status` reports `root: keychain` and `owner: keychain`, and neither key file exists

### Requirement: Init refuses an existing setup
`cy keychain init` SHALL change nothing and exit 1 when the box already has a marker, `root/age.key`, `root/owner-signing.json`, a configured `owner_key`, or a Keychain item for the state directory that this box never created.

#### Scenario: Box with a plain identity
- **WHEN** `root/age.key` exists
- **THEN** `cy keychain init` exits 1, names `cy keychain migrate`, and writes no item or marker

#### Scenario: Planted item
- **WHEN** a Keychain item for the state directory exists and the box has no marker
- **THEN** `cy keychain init` exits 1 and writes no marker

### Requirement: Moving the owner key on request
`cy keychain migrate --owner-key` SHALL unseal `root/owner-signing.json` with the owner passphrase (terminal or `--passphrase-file`) and store the signing key in the Keychain root with the box identity, keeping an existing root's identity and pins, and record it in the marker. It SHALL delete `root/owner-signing.json` only after the Keychain copy reads back with the same public key.

#### Scenario: Owner key mismatch
- **WHEN** the unsealed key's public half differs from the configured `owner_key` or from the owner key already in the Keychain root
- **THEN** it exits 1 and changes nothing

#### Scenario: Existing passphrase Mac
- **WHEN** a box with `root/owner-signing.json` runs `cy keychain migrate --owner-key` with the right passphrase
- **THEN** `root/owner-signing.json` is gone, `cy keychain status` reports `owner: keychain` and `owner_factor: presence`, and the box recipient is unchanged

#### Scenario: Wrong passphrase
- **WHEN** the passphrase does not unseal the key
- **THEN** it exits 1 and the marker, the item and `root/owner-signing.json` are unchanged

### Requirement: Plain migrate is unchanged
`cy keychain migrate` without `--owner-key` SHALL behave as before this change: it stores the configured public `owner_key` only, leaves `root/owner-signing.json` in place, and the box keeps its passphrase factor.

#### Scenario: Migrate without the flag
- **WHEN** a box with `root/owner-signing.json` runs `cy keychain migrate`
- **THEN** `root/owner-signing.json` still exists and `cy keychain status` reports `owner_factor: passphrase`

### Requirement: Root payload and marker versions
A root item holding the owner signing key SHALL be written as payload version 2, and its marker as marker version 2; a box without it SHALL keep writing version 1, byte-compatible with the previous format. A loaded payload's signing key SHALL match its stored public owner key, or the root is refused. Every rewrite of the root (pins, `cy keychain trust`) SHALL keep the signing key.

#### Scenario: Trust keeps the owner key
- **WHEN** `cy keychain trust` rewrites a root that holds the owner key
- **THEN** the rewritten item still holds the same owner key and the marker still records it

### Requirement: Reporting the owner factor
`cy keychain status` SHALL report `owner` (`keychain`, `file` or `none`) and `owner_factor` (`presence` or `passphrase`). On macOS, `cy doctor` SHALL report the owner factor and, when it is `passphrase`, SHALL print how to move to the Keychain (`cy keychain migrate --owner-key`, or `cy keychain init` on a fresh box); it SHALL not switch by itself.

#### Scenario: Doctor on a passphrase Mac
- **WHEN** `cy doctor` runs on macOS for a box whose owner key is `root/owner-signing.json`
- **THEN** it reports `owner_factor: passphrase` and names `cy keychain migrate --owner-key`
