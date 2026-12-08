# Proposal

## Why

The owner wants some secrets (for example a web login's username, password and TOTP seed) to be readable by exactly one program they approved, by the hash of its code: if the code changes, or another program asks, it gets nothing.
Today no check on the requester could hold on macOS: the box's age identity is a plain `0600` file (`root/age.key`) that every program of the same user can read and use to decrypt the sops files from git, `sops` receives that identity in its environment (`SOPS_AGE_KEY`, readable by the same user, report E5), `cy run` hands values over in files or variables, and `cy` itself is not hardened, so `DYLD_INSERT_LIBRARIES` injects code into it (E2).
The scout report (`data/cylinder-codehash/report.md`) showed that only three things together close this: the root key in the macOS Keychain behind an ACL that trusts only `cy`'s cdhash, `cy` starting the approved program itself and checking the running process's cdhash before handing secrets over a pipe, and both programs signed with the hardened runtime. The owner chose that design (Option C) on 2026-12-05.

## What Changes

- **`cy bind add|remove|list`**: an owner-signed `[[binding]]` in the project's signed secrets manifest names one program (its resolved path), its exact cdhash, fixed arguments, the `<file>/<key>` secrets it receives and how (fd 3 or stdin). Adding shows the program's path, nix store path, cdhash, identifier, team, hardened and `get-task-allow` flags and entitlements, refuses a program that could never pass the run-time check, and needs the owner passphrase (`strong`). One cdhash per binding; re-binding replaces it. A manifest with bindings is `version = 2`; one without stays byte-identical `version = 1`.
- **`cy exec <project> <binding>`**: reads the default branch's signed manifest with the owner key from the Keychain root, decrypts the bound keys inside `cy`, starts the program suspended (`posix_spawn` + `POSIX_SPAWN_START_SUSPENDED`) with a fixed environment and only stdin, stdout, stderr and the pipe open, checks the running process (`SecCodeCopyGuestWithAttributes` by pid + `SecCodeCheckValidity`: the approved cdhash; `CS_VALID`, `CS_RUNTIME`, `CS_HARD`, `CS_KILL` set; `CS_GET_TASK_ALLOW`, `CS_DEBUGGED` clear; none of the injection-enabling entitlements), and only then writes the secrets to the pipe and resumes it; otherwise it kills it and refuses with "program changed: cdhash X, approved Y". Both outcomes are audited with the cdhash.
- **Bound keys leave the grant path**: the `secrets` service refuses a key that a binding holds (in the signed manifest, or pinned in this box's Keychain root), so `cy run` and policy `auto` rules cannot hand it out.
- **Keychain root** (`cy keychain migrate|trust|status`): the box's age identity, the owner's public key and this box's binding pins move into one generic-password item of the login keychain (or a given keychain file) created with an ACL that trusts only the current `cy`. `migrate` removes `root/age.key` only after the Keychain copy reads back. After a `cy` update, `trust` lets the owner approve the new `cy` at one Keychain prompt and rewrites the item so only it is trusted. `cy doctor` reports `separation: keychain-bound (secrets only)`.
- **No identity in sops's environment**: every read decrypts inside `cy` (age X25519 + sops JSON values + the file's MAC), so the box identity never reaches `sops`. Owner writes on a box with a Keychain root use the owner identity from 1Password instead of the box identity. Unbound secrets keep working through the grant path.
- **Hardened `cy` from nix**: the derivation re-points `cy`'s libiconv to the system copy (library validation refuses nix-store dylibs, E6), fails on any other nix-store dylib, signs `cy` ad-hoc with the hardened runtime and checks the signed binary starts.
- A test program (`examples/exec_probe.rs`) and tests on throwaway keychains; an owner runbook in `runbook.md`.

## Capabilities

### New Capabilities

- `program-bindings`: binding secret keys to one program by cdhash, and delivering them only to that running program through `cy exec`.
- `keychain-root`: keeping the box identity and owner key in a Keychain item only the current `cy` can read, migrating to it, re-approving after a `cy` update, and decrypting inside `cy`.
- `hardened-cy`: the nix build of `cy` signed with the hardened runtime and linked only to system libraries.

### Modified Capabilities

None in `openspec/specs/` (still empty; `job-secret-access` and `secret-delivery` live in their unarchived changes). This change narrows `job-secret-access`: a bound key is refused there.

## Impact

- Code: new `crates/cylinder-sys` (the only crate with `unsafe`: `posix_spawn`, Security.framework code signing and Keychain FFI; macOS only), `src/exec.rs`, `src/bind_cli.rs`, `src/secrets/{root,sopsfile}.rs`; changes to `src/secrets/{manifest,owner,service,identity}.rs`, `src/cli.rs` (commands, doctor), `nix/package.nix`.
- Dependencies: `aes-gcm`, `hmac` (RustCrypto, matching the existing `chacha20poly1305`/`sha2`), `core-foundation`, `libc`.
- State: `<state>/root/keychain.json` (marker, not secret); the Keychain item `cylinder` / `<state dir>`; audit actions `bind.add`, `bind.remove`, `exec.bound.delivered`, `exec.bound.refused`, `keychain.migrate`, `keychain.trust`.
- Owner steps: one migration with a Keychain password, one Keychain prompt per `cy` update, a passphrase per helper update (runbook).
- Out of scope: Option D (Developer ID `.app`, data-protection keychain, Secure Enclave), any login helper itself, Linux equivalents (design notes a follow-up).
