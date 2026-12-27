# keychain-root Specification

## Purpose
Keeps the box's age identity and the owner's public key where only the current `cy` can read them, so that no other program of the same user can decrypt the project's secrets. Such a program can still delete the item or replace it with its own; that stops the box from decrypting but reveals nothing.

## Requirements

### Requirement: Migration stores the root
`cy keychain migrate [--keychain <file>]` SHALL store the box's age identity (from `root/age.key`, or a new one when there is none), the configured `owner_key` and an empty set of binding pins in one generic-password item (service `cylinder`, account the absolute state directory) of the login keychain or the given keychain file, created with an ACL whose only trusted application is the running `cy`, and SHALL write the marker `root/keychain.json`.

#### Scenario: Migration
- **WHEN** the owner runs `cy keychain migrate` on a box with `root/age.key`
- **THEN** the item exists with an ACL listing only this `cy`'s cdhash, and `cy box identity` prints the same recipient as before

### Requirement: Plain file removed only after read-back
`cy keychain migrate` SHALL read the item back through the marker without any prompt and SHALL delete `root/age.key` only when the read-back identity and owner key match what it stored.

#### Scenario: Plain file gone
- **WHEN** the migration's read-back matches
- **THEN** `root/age.key` no longer exists and `cy keychain status` reports `root: keychain`

### Requirement: Migration refuses conflicts
`cy keychain migrate` SHALL refuse without a configured `owner_key`, and SHALL change nothing when the keychain already holds a different identity or owner key for this state directory.

#### Scenario: No owner key
- **WHEN** the owner config has no `owner_key`
- **THEN** `cy keychain migrate` exits 1 and writes no item, marker or file change

### Requirement: Only the current cy reads the root
With the marker present, every use of the box identity and of the owner key (grant reads, `cy exec`, owner commands) SHALL come from the Keychain item, read with user interaction off. A `cy` the ACL does not trust SHALL fail with a message naming its cdhash and `cy keychain trust`, and SHALL raise no prompt.

#### Scenario: Updated cy
- **WHEN** a rebuilt `cy` (another cdhash) runs `cy exec` or `cy keychain status`
- **THEN** it reports the root as untrusted and tells the owner to run `cy keychain trust`, without any dialog

### Requirement: Writes only create items
Every write of the root (pins from `cy bind add`/`remove`, `cy keychain trust`, a `cy keychain migrate` that keeps an existing item) SHALL create new items with the running `cy`'s ACL - a staging item, then the main item, each read back - and SHALL never write data into an existing item.

#### Scenario: Swapped item
- **WHEN** another program replaces the item with one any program may read after `cy` loaded the root and before it saves it
- **THEN** the save deletes that item and creates one whose ACL lists only this `cy`, and the replaced item never receives the identity

### Requirement: Migration never adopts an unknown item
When an item for the state directory already exists, `cy keychain migrate` SHALL change nothing and exit 1 unless `root/age.key` holds the same identity or the marker shows the box migrated before. An item it keeps SHALL be rewritten so the running `cy` is its only trusted application.

#### Scenario: Planted item on a fresh box
- **WHEN** an item exists for a state directory that has neither `root/age.key` nor the marker
- **THEN** `cy keychain migrate` exits 1 and writes no marker

#### Scenario: Planted copy of the plain identity
- **WHEN** an item any program may read holds the same identity as `root/age.key`
- **THEN** `cy keychain migrate` replaces it with an item whose ACL lists only this `cy` before removing `root/age.key`

### Requirement: Re-approving after an update
`cy keychain trust` SHALL read the item, allowing the Keychain's password prompt only when stdin is a terminal and `CYLINDER_NO_TTY` is unset; without a terminal it SHALL exit 3. After reading, it SHALL rewrite the item so the running `cy` is its only trusted application: a staging item first, then the main item, each read back before the next step; an interrupted rewrite SHALL be finished from the staging item.

#### Scenario: Trust narrows the ACL
- **WHEN** the owner runs `cy keychain trust` with a `cy` that can read the item
- **THEN** the item's ACL lists exactly that `cy`'s cdhash

### Requirement: Decryption inside cy
Reading a granted or bound key SHALL decrypt the sops file inside `cy`: the age X25519 stanza addressed to the box, the header MAC, the AES-256-GCM value with its path as additional data, and the file's MAC over every value. A file whose MAC does not match SHALL be refused. The box identity SHALL never be passed to `sops`; on a box with a Keychain root, owner writes that need to decrypt SHALL use the owner's identity.

#### Scenario: Tampered file
- **WHEN** a value of a covered file is altered or two encrypted values are swapped
- **THEN** the read fails and no value is returned

### Requirement: Doctor and status
`cy keychain status` and `cy doctor` SHALL report where the root lives, this `cy`'s cdhash and whether it is hardened, the box recipient, the pinned bindings and any problem (untrusted, missing item, plain file left). `cy doctor` SHALL print `separation: keychain-bound (secrets only)` for a readable Keychain root and a hardened `cy`, and `none` on macOS without one.

#### Scenario: Doctor after migration
- **WHEN** `cy doctor` runs on a migrated box with a hardened `cy`
- **THEN** it prints `separation: keychain-bound (secrets only)`
