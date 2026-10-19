# Tasks

## 1. Names, values and recipients

- [x] 1.1 Add file, key and box name validation, the zeroized `Value` and `SecretSet`; verify their unit tests pass
- [x] 1.2 Add the `recipients.toml` model (validation, prod owner-only, write-back) and `.sops.yaml` generation; verify their unit tests pass

## 2. Identities

- [x] 2.1 Generate and store the box identity (`0600`, loose mode refused, `ssh-host-key` only as root); verify the identity cases in `tests/secret_tools.rs` pass
- [x] 2.2 Add the sealed owner signing key, passphrase input (file, terminal, pending) and the `op` read; verify the owner-key and 1Password cases pass

## 3. sops wrapper

- [x] 3.1 Implement create, set, extract, updatekeys, rotate and version with a cleared environment and explicit `--config`; verify the sops-wrapper cases in `tests/secret_tools.rs` pass

## 4. Manifest

- [x] 4.1 Implement manifest encoding, signing, verification and carry-over; verify the manifest unit tests pass

## 5. Owner operations

- [x] 5.1 Implement `init`, `allow`, `set`, `list`, `box add` and `box remove` on a checkout; verify `tests/secret_files.rs` passes

## 6. Read path

- [x] 6.1 Add `ProjectSource::file` and `GitSource::file`; add the `secrets` service, the `secrets-sops` plugin and the built-in config entry; verify `tests/secret_access.rs` passes

## 7. CLI

- [x] 7.1 Add `cy box …`, `cy secret …` and the doctor secrets section; update the default plugin list in `tests/policy_cli.rs`; verify `tests/secret_tools.rs` and `tests/policy_cli.rs` pass

## 8. Integration checks

- [x] 8.1 Update README status and `nix/package.nix`; run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `openspec validate secrets-sops --strict` and the G-1 grep; verify all pass
