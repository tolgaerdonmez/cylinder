# Spec Delta

## Purpose

Makes the `cy` that holds the Keychain root a hardened-runtime process without `get-task-allow`, so no other program of the same user can inject code into it through the dynamic loader. Debugger attach is left to macOS and is not claimed beyond that.

## ADDED Requirements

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
