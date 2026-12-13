# Tasks

## 1. Presence

- [x] 1.1 Add `cylinder-sys::presence` (LAContext, timeout, outcome sorting); verify `cargo test -p cylinder-sys presence` passes without a dialog
- [x] 1.2 Add `src/presence.rs` and `App::presence`/`with_presence`; verify the library builds

## 2. Keychain root

- [x] 2.1 Payload and marker version 2 with the owner signing key, `owner_in_keychain`, `owner_signing_key`; unit tests for both versions
- [x] 2.2 `root::init` and `migrate` with an owner key to move; status `owner` and `owner_factor`

## 3. Owner factor

- [x] 3.1 `approve::owner_factor` and `approve_strong`; use them in `cy approve`, `cy policy accept`, `cy ssh-keys register`
- [x] 3.2 Sign through presence in `Tools::unseal` and `boxes::owner_key`; refuse `--passphrase-file` and `cy secret owner-key init` on a presence box

## 4. CLI

- [x] 4.1 `cy keychain init`, `cy keychain migrate --owner-key [--passphrase-file]`, status and doctor lines, help texts

## 5. Tests

- [x] 5.1 `tests/owner_presence.rs` (fake presence, in-process)
- [x] 5.2 `tests/keychain_default.rs` (macOS, throwaway keychains, `CYLINDER_NO_TTY`)

## 6. Docs

- [x] 6.1 README Quick start, approval levels, commands, security model and roadmap; `docs/guide.md`; `SECURITY.md`

## 7. Checks

- [x] 7.1 `cargo fmt --check`, clippy, the relevant tests, `openspec validate keychain-default --strict`
- [ ] 7.2 Owner GUI check: one real Touch ID prompt for a `strong` approval on the owner's Mac (a script prepared outside the repo runs everything up to the prompt; the dry run without a dialog passes)
