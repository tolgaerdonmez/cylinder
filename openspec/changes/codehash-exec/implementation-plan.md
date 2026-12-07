# Implementation Plan

## Technical Decisions

### D1: Where the FFI lives

- **Options considered**:
  - `security-framework` crate - has no `SecCodeCopySigningInformation`, no `SecAccessCreate` with a trusted list, no suspended spawn.
  - Own declarations in a small crate that allows `unsafe`.
- **Choice**: `crates/cylinder-sys` (macOS-only modules `spawn`, `codesign`, `keychain`, `cf`) on `libc` and `core-foundation`; every `unsafe` block has a SAFETY comment; the workspace keeps `unsafe_code = "forbid"` everywhere else. `cylinder` depends on it only for `target_os = "macos"`.
- **Rationale**: program-bindings (suspended spawn, guest check) and keychain-root need these APIs; containment keeps review small.

### D2: Suspended spawn

- **Choice**: `posix_spawn` with `POSIX_SPAWN_START_SUSPENDED | POSIX_SPAWN_CLOEXEC_DEFAULT | SETSIGDEF (all) | SETSIGMASK (none)`; file actions `addinherit_np` for 1 and 2 (and 0 unless stdin is the pipe), `adddup2` of a high close-on-exec duplicate onto 3 (or 0). Resume with `SIGCONT`, kill with `SIGKILL` and reap; a dropped child is killed and reaped.
- **Rationale**: Delivery only to the approved running program (fixed descriptors, no inherited signal state).

### D3: The guest check

- **Choice**: `SecCodeCopyGuestWithAttributes(NULL, {kSecGuestAttributePid: pid})`, `SecCodeCheckValidity(code, 0, NULL)`, `SecCodeCopySigningInformation(code, Signing|Requirement|Dynamic)` for `kSecCodeInfoUnique` (cdhash), `kSecCodeInfoStatus` (dynamic flags), `kSecCodeInfoEntitlementsDict`. `exec::check_guest` is a pure function over that (`Seen`), unit-tested bit by bit. Payload is at most 16 KiB and written non-blocking before `SIGCONT`.
- **Rationale**: Delivery only to the approved running program; the pure function makes every refusal reason testable.

### D4: Manifest format

- **Choice**: `Manifest.bindings: BTreeMap<name, Binding>`; `encode()` writes `version = 1` and the old text when empty, else `version = 2` plus `[[binding]]` tables with TOML-quoted strings (`name`, `program`, `cdhash`, optional `identifier`, `args`, sorted unique `secrets`, `delivery = "fd3"|"stdin"`). `parse()` refuses version/binding mismatches, invalid fields and duplicate names. The owner `Session` carries the previous manifest's bindings into `finish()`.
- **Rationale**: Manifest compatibility; One cdhash per binding.

### D5: Keychain root

- **Choice**: marker `<state>/root/keychain.json` `{version, keychain: path|null, service: "cylinder", account: <abs state dir>}` (0600); item data JSON `{version: 1, kind: "cylinder-root", identity, owner_key, bound: {project: {binding: {cdhash, secrets}}}}`. Item created with `SecTrustedApplicationCreateFromPath(NULL)` + `SecAccessCreate` + `SecKeychainItemCreateFromContent`; read with `SecKeychainFindGenericPassword`; every write (pins, `trust`, a `migrate` that keeps an existing item) goes through one `rewrite`: create `<account>.next` → read back → delete main → create main → read back → delete `.next`; nothing writes into an existing item (no `SecKeychainItemModifyAttributesAndData`). `migrate` refuses an existing item unless `root/age.key` matches it or the marker exists. User interaction is off except in `migrate`/`trust` when stdin is a terminal and `CYLINDER_NO_TTY` is unset. `trust`: read, then `rewrite`; `load` falls back to `.next` when the main item is missing.
- **Rationale**: keychain-root requirements; design decisions "one item", "rewrite instead of changing the ACL".

### D6: Decryption inside cy

- **Choice**: `secrets::sopsfile`: armored age → binary; header parse (stanzas, `---` MAC); X25519 unwrap (HKDF-SHA256 with salt `share‖recipient`, label `age-encryption.org/v1/X25519`, ChaCha20-Poly1305 zero nonce); header HMAC (HKDF `header`); STREAM payload (HKDF salt = 16-byte nonce, `payload`, 64 KiB chunks, 11-byte counter + last flag). sops values `ENC[AES256_GCM,data,iv(32 bytes),tag,type:str]` with `AesGcm<Aes256, U32>` and additional data `<key>:`; plain `*_unencrypted` values; file order kept by a custom map visitor; MAC = uppercase hex SHA-512 over every value in order, compared with `sops.mac` decrypted with `sops.lastmodified` as additional data. HKDF is two HMAC calls (no extra crate). `SopsSecrets` uses it for every age read; SSH host keys keep sops.
- **Rationale**: Decryption inside cy; the measured sops key-file behaviour rules out a pipe.

### D7: Grant-path refusal and pins

- **Choice**: `service::refuse_bound` checks `Manifest::bound_by` and `Root::bound_by` before decrypting; with a Keychain root the root's owner key verifies the manifest (the configured key is ignored). `cy bind add/remove` update the pin when the box has a root; `cy exec` compares pin and manifest binding when a pin exists.
- **Rationale**: Bound keys refused on the grant path.

### D8: Hardened nix build

- **Choice**: `postFixup` (darwin): `install_name_tool -change <nix libiconv> /usr/lib/libiconv.2.dylib`, fail on any other `/nix/store` dylib, `rcodesign sign --code-signature-flags runtime`; `installCheckPhase` runs `cy --version` and checks the signature has `runtime`. The check phase sets `CYLINDER_SKIP_MACOS_SECURITY_TESTS=1` (the build user has no keychain).
- **Rationale**: hardened-cy requirements; report E6.

## File / Module Layout

- `crates/cylinder-sys/` (new): `spawn.rs`, `codesign.rs`, `keychain.rs`, `cf.rs`.
- `src/exec.rs` (new): guest check, inspection for `bind add`, payload, argv/env, the suspended run.
- `src/bind_cli.rs` (new): `cy bind`, `cy exec`, `cy keychain`.
- `src/secrets/root.rs` (new): Keychain root, marker, migrate, trust, status.
- `src/secrets/sopsfile.rs` (new): age + sops decryption inside `cy`.
- `src/secrets/manifest.rs` (modified): bindings, version 2.
- `src/secrets/owner.rs` (modified): bindings through owner writes, `bind_add/remove/list`, owner key from the root, no box identity to sops on a Keychain box.
- `src/secrets/service.rs` (modified): in-process decrypt, bound-key refusal, root owner key.
- `src/secrets/identity.rs` (modified): `box_identity` consults the root; `file_identity`; `x25519()`.
- `src/cli.rs`, `src/secret_cli.rs`, `src/lib.rs` (modified): commands, doctor line.
- `examples/exec_probe.rs` (new): the test program.
- `tests/codehash.rs` (new); `tests/secret_access.rs`, `tests/secret_tools.rs` (modified for in-process decrypt).
- `nix/package.nix` (modified); `README.md` (modified); `runbook.md` (new, in this change).

## Data & Migrations

- Manifests: unchanged until the first binding; then `version = 2`. Rollback: `cy bind remove` of every binding writes `version = 1` again.
- Box state: `cy keychain migrate` (owner-run, runbook) writes the item and marker, then deletes `root/age.key`. Rollback before the file is deleted: delete the marker. After: the identity exists only in the Keychain; restoring a plain file means re-creating an identity (`cy box identity` after removing the marker) and re-adding the box.
- Audit: new action names only; no schema change.

## Build Steps

1. `cylinder-sys` spawn/codesign/keychain with unit tests - `cargo test -p cylinder-sys` passes.
2. `sopsfile` with a fixture written by sops 3.13.3 - decrypts, refuses tampering.
3. Manifest bindings - round trip and validation tests.
4. Keychain root, identity integration, owner/service changes - existing secrets suites pass.
5. `exec`, `bind_cli`, CLI and doctor wiring - clippy clean.
6. `tests/codehash.rs` with the probe and throwaway keychains - passes without dialogs.
7. nix derivation - `nix build` passes; signature shows `runtime`; signed `cy` runs; DYLD injection refused.
8. Docs: README, runbook.

## Test Plan

- Unit: `cylinder-sys` (`codesign::reads_a_system_binary_and_itself`, `spawn::passes_fd3_and_only_the_given_env`, `spawn::kill_reaps`); `secrets::sopsfile` (reads what sops wrote; other key, tampered plain value, swapped values → Decryption inside cy); `secrets::manifest` (bindings round trip, version rules, field checks → Manifest compatibility, One cdhash per binding); `exec` (`guest_checks` every flag/entitlement/cdhash → Delivery only to the approved running program; payload limit).
- Integration (`tests/codehash.rs`, macOS, throwaway keychain): approved program gets values on fd 3 only, clean env, no extra fds, audit with cdhash, grant path refuses bound key and serves unbound key from the root, no sops call after migration, doctor line, ACL lists only `cy` (Migration, Only the current cy, Audit, Bound keys refused); unhardened program refused at bind, changed build and other binary refused with the message, two refusal rows (Binding a program, Changed or different program); DYLD into the probe vs its hardened copy; updated `cy` untrusted without a prompt, `trust` exit 3 without a terminal, `trust` narrows the ACL (Updated cy, Re-approving); `get-task-allow` program refused at bind; pins saved after the item was swapped for an open one land in a new `cy`-only item (Swapped item); `migrate` refuses a planted item on a fresh box and rewrites a planted copy of the plain identity (Planted item on a fresh box, Planted copy of the plain identity). The Keychain prompt itself is the owner's rehearsal in `runbook.md` 3a, not a test.
- Existing suites: `secret_access`, `secret_tools`, `secret_files`, `secret_delivery`, `grants`, `cli`.
- Build: `nix build` (hardened-cy scenarios).

## Verification

- `cargo fmt --check` - no diff.
- `cargo clippy --all-targets -- -D warnings` - clean.
- `cargo test --lib`, `cargo test -p cylinder-sys`, `cargo test --test codehash --test secret_access --test secret_tools --test secret_files --test secret_delivery --test grants --test cli` - all pass, no Keychain dialog.
- `nix build .#default` - succeeds; `codesign -dvvv result/bin/cy` shows `flags=…(adhoc,runtime)`; `otool -L` lists only system libraries; `result/bin/cy --version` runs; `DYLD_INSERT_LIBRARIES=<dylib> result/bin/cy --version` does not load the dylib.
- `openspec validate codehash-exec --strict` - valid.
