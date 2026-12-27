# hardened-cy Specification

## Purpose
Makes the `cy` that holds the Keychain root a hardened-runtime process without `get-task-allow`, so no other program of the same user can inject code into it through the dynamic loader. Debugger attach is left to macOS and is not claimed beyond that.

## Requirements

### Requirement: Hardened ad-hoc signature
On macOS the nix build SHALL sign `bin/cy` ad-hoc with the hardened runtime flag, after every other change to the binary, without any Apple Developer identity or keychain.

#### Scenario: Signature
- **WHEN** `codesign -dvvv` reads the built `cy`
- **THEN** its flags include `runtime` and its signature is ad-hoc

### Requirement: System libraries only
The build SHALL re-point `cy`'s libiconv from the nix store to `/usr/lib/libiconv.2.dylib` and SHALL fail when `cy` links any other nix-store dylib. The build SHALL run the signed `cy` once to prove it starts under library validation.

#### Scenario: Hardened cy runs
- **WHEN** the nix build finishes
- **THEN** `otool -L` on `cy` lists only system libraries and `cy --version` runs

#### Scenario: Injection refused
- **WHEN** `DYLD_INSERT_LIBRARIES` names a library for the built `cy`
- **THEN** the library is not loaded

### Requirement: Signing script for cargo builds
The repository SHALL provide `scripts/sign-macos.sh`, which builds `cy` with `cargo build --release` (or takes the path of a built `cy`), re-points a non-system `libiconv.2.dylib` to `/usr/lib/libiconv.2.dylib`, fails when `cy` links any other library outside `/usr/lib` and `/System`, and signs `cy` ad hoc with the hardened runtime and no entitlements.

#### Scenario: Signing a cargo build
- **WHEN** the owner runs `scripts/sign-macos.sh` on a Mac with Apple's toolchain
- **THEN** `target/release/cy` has an ad-hoc signature with the `runtime` flag and `otool -L` lists only `/usr/lib` and `/System` libraries

#### Scenario: Injection into the signed cy
- **WHEN** `DYLD_INSERT_LIBRARIES` names a library for the signed `cy`
- **THEN** the library is not loaded

### Requirement: The script checks its result
`scripts/sign-macos.sh` SHALL fail unless the new signature verifies, is ad hoc, carries the `runtime` flag and no entitlement that re-opens injection or debugging, the signed `cy` starts, and the signed `cy` reports itself hardened in `cy doctor`.

#### Scenario: Successful signing
- **WHEN** the script exits 0
- **THEN** it has printed the signed `cy`'s path and cdhash, and that `cy`'s `cy doctor` prints `cy: hardened (cdhash …)`

### Requirement: Unhardened cy refuses the Keychain, bind and exec commands
On macOS, `cy keychain init|migrate|trust`, `cy bind add|remove` and `cy exec` SHALL check the running `cy`'s own code (valid, hardened runtime with `CS_HARD` and `CS_KILL`, no `get-task-allow`, not debugged, no entitlement that re-opens injection) and SHALL refuse with exit 1 before reading or writing the Keychain, the manifest or any secret when it fails. The message SHALL name the command, the running `cy`'s path, the reason and `scripts/sign-macos.sh`.

#### Scenario: Cargo-linked cy
- **WHEN** a `cy` as cargo links it runs `cy keychain init`, `cy keychain migrate`, `cy keychain trust`, `cy bind add`, `cy bind remove` or `cy exec`
- **THEN** it exits 1 with `refusing \`<command>\`: this cy (<path>) is not hardened: …` naming `scripts/sign-macos.sh`, and the Keychain item, the binding and the bound program are untouched

#### Scenario: Hardened cy
- **WHEN** a `cy` signed by the nix build or by the script runs one of these commands
- **THEN** the hardening check passes and the command proceeds as before

### Requirement: No way around the refusal in release builds
Release builds SHALL offer no flag or variable that lifts the refusal. Debug builds SHALL lift it only when `CYLINDER_TEST_ALLOW_UNHARDENED` is set and not empty, so the test suite can run the `cy` cargo links.

#### Scenario: Release build with the test variable
- **WHEN** an unhardened release build runs `cy exec` with `CYLINDER_TEST_ALLOW_UNHARDENED=1`
- **THEN** it still refuses

### Requirement: Doctor reports the hardening
On macOS `cy doctor` SHALL report the running `cy`'s path, cdhash, whether it is hardened and why not, as the `cy` JSON field and a `cy:` text line, and an unhardened `cy` SHALL add a warning naming the refused commands and `scripts/sign-macos.sh`. Off macOS the field's `hardened` SHALL be null and no line is printed.

#### Scenario: Nix build
- **WHEN** the nix build finishes on macOS
- **THEN** the built `cy`'s doctor prints `cy: hardened`

### Requirement: Unhardened cy is unhealthy once the box relies on it
`cy doctor` SHALL report unhealthy when `cy` is not hardened and the box has a Keychain root marker; without a marker the warning alone SHALL be reported.

#### Scenario: Unhardened cy on a box with a Keychain root
- **WHEN** an unhardened `cy` runs `cy doctor` on a box with a Keychain root
- **THEN** `healthy` is false, `cy.hardened` is false and a warning starts with `this cy is not hardened`

#### Scenario: Unhardened cy on a box without a Keychain root
- **WHEN** an unhardened `cy` runs `cy doctor` on a fresh box
- **THEN** the warning is there and the report stays healthy
