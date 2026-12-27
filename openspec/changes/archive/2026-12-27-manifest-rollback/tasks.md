# Tasks

## 1. Manifest and record

- [x] 1.1 Add `serial` and `version = 3` to `src/secrets/manifest.rs`; verify `cargo test --lib manifest` passes
- [x] 1.2 Add `src/secrets/serials.rs` and the `serials` map in the Keychain root payload (version 3); verify `cargo test --lib serials` passes

## 2. Read paths

- [x] 2.1 Admit the serial in the `secrets` service and in `cy exec`; carry `stale` and `serial` on `SecretSet` and in `cy-priv`'s decrypt reply; verify `a_rolled_back_manifest_is_refused` passes
- [x] 2.2 Report the serial and the record in `cy secret verify`

## 3. Owner side

- [x] 3.1 Sign with the next serial, refuse an out-of-date checkout, add `cy secret sign`; verify `a_manifest_from_before_serials_reads_until_the_owner_signs_again` passes

## 4. Stale inputs

- [x] 4.1 `cy run` warns and audits `stale`; verify `a_stale_default_branch_warns_and_is_audited` passes
- [x] 4.2 `cy exec` refuses stale inputs; verify `exec_refuses_a_stale_or_rolled_back_manifest` passes on macOS

## 5. Docs and checks

- [x] 5.1 Document the serial, migration, stale rules and limits in `README.md`
- [x] 5.2 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`, `openspec validate manifest-rollback --strict` and the darwin `nix build`
