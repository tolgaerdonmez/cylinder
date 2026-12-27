# manifest-rollback Specification

## Purpose
A box refuses a secrets manifest older than the newest one it has accepted for that project, even when the owner really signed it, and says plainly when the default branch it reads may be out of date.

## Requirements

### Requirement: Signed manifests carry a serial
Every manifest `cy` signs SHALL be `version = 3` with a `serial` of 1 or more inside the signed text. Each owner write SHALL sign with one more than the higher of the checkout's verified manifest serial and the highest serial the signing box has accepted for the project. A version 3 manifest without a serial, or a version 1 or 2 manifest with one, SHALL be refused as malformed.

#### Scenario: An owner write bumps the serial
- **WHEN** the owner runs `cy secret set agent token` on a checkout whose manifest has serial 4
- **THEN** the new manifest is `version = 3` with `serial = 5` and the report shows `serial: 5`

#### Scenario: The serial is signed
- **WHEN** someone edits the serial in a signed manifest
- **THEN** the signature no longer verifies and the manifest is refused

### Requirement: Each box remembers the highest serial it accepted
A box SHALL record, per project, the highest manifest serial it accepted when reading secrets (grant path or `cy exec`): in its Keychain root when it has one, otherwise in a `0600` file in its state directory. The first serial a box sees for a project SHALL be accepted. A record that cannot be read or written SHALL fail the read rather than reset the box to first use.

#### Scenario: First use
- **WHEN** a box that never read `acme/app` reads a manifest with serial 3
- **THEN** the read succeeds and the box records 3

#### Scenario: Keychain box
- **WHEN** a box with a Keychain root accepts a serial through `cy exec`
- **THEN** the serial is stored in the Keychain root item and no state file is written

### Requirement: Older manifests are refused
A box SHALL refuse to read secrets (`cy run`, the privileged decrypt operation, `cy exec`) from a manifest whose serial is lower than the serial it recorded for the project, with an error naming `secret.rollback`, both serials, and how the owner moves forward. A manifest with the same serial SHALL be accepted. `cy secret verify` SHALL report the serial, the recorded serial and the rollback as a problem, without recording anything.

#### Scenario: A reverted manifest
- **WHEN** a box has accepted serial 6 and the default branch is reverted to a manifest with serial 5 and its ciphertext, both signed by the owner
- **THEN** the read fails with `rollback refused (secret.rollback)` naming serial 5 and serial 6, and nothing is delivered

#### Scenario: Going back on purpose
- **WHEN** the owner wants an old value back
- **THEN** they set it again with `cy secret set`, which signs a newer serial that every box accepts

### Requirement: Owner writes refuse an out-of-date checkout
An owner write SHALL be refused when the checkout's verified manifest has a lower serial than the signing box has accepted for the project, telling the owner to pull the default branch first.

#### Scenario: Stale checkout
- **WHEN** the owner's box has accepted serial 6 and the owner runs `cy secret set` on a checkout whose manifest has serial 5
- **THEN** the command fails, nothing is written, and the message says to pull the default branch first

### Requirement: Manifests from before serials stay loadable
Version 1 and 2 manifests SHALL still parse, as serial 0, and SHALL be accepted by a box that has recorded no serial for the project. Once a box has recorded a serial, a serial-less manifest for that project SHALL be refused as a rollback. `cy secret sign` SHALL sign the checkout's manifest again with the next serial, changing no file, binding or recipient.

#### Scenario: Migration
- **WHEN** a project's default branch has a version 1 manifest and the owner runs `cy secret sign` and pushes
- **THEN** boxes read the version 3 manifest with serial 1, and afterwards refuse the version 1 manifest if it is put back

### Requirement: Stale default-branch inputs
When the project's default branch cannot be fetched and the last fetched commit is used, `cy exec` SHALL refuse before decrypting anything, and `cy run` SHALL deliver the secrets with a warning on stderr that names the commit and says it may be out of date, and SHALL record `stale` (with the reason) for each key in its `grant.secrets.delivered` audit record.

#### Scenario: cy run with an unreachable origin
- **WHEN** a grant with secret keys is run while the project's origin is unreachable
- **THEN** the command runs with its secrets, stderr carries `may be out of date`, and the audit record's keys carry `stale`

#### Scenario: cy exec with an unreachable origin
- **WHEN** `cy exec acme/app login` runs while the origin is unreachable
- **THEN** it exits 1 with `refusing \`cy exec\`` and the program never starts
