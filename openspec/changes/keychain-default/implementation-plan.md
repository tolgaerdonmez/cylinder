# Implementation Plan

## Technical Decisions

### D1: Calling LocalAuthentication

- **Options considered**:
  - Raw `objc_msgSend` and a hand-built block literal - no new crates, but hand-written ABI for blocks.
  - `objc2-local-authentication` with `objc2`, `objc2-foundation` and `block2` - generated bindings, macOS-only dependencies of `cylinder-sys`.
- **Choice**: the `objc2` crates, only in `cylinder-sys` (the one crate that allows `unsafe`), with only the `LAContext`/`LAError` features.
- **Rationale**: design - "LocalAuthentication"; the generated signatures remove hand-written ABI; they link system frameworks only, which the hardened nix build requires.

### D2: Waiting for the reply

- **Options considered**:
  - Run a `CFRunLoop` until the reply.
  - Block on an `mpsc` channel the reply block sends on, with `recv_timeout`; invalidate the context on timeout.
- **Choice**: the channel, 120 s timeout.
- **Rationale**: the reply arrives on a private queue, so no run loop is needed; a timeout closes a forgotten prompt instead of hanging an agent's command.

### D3: The seam

- **Options considered**:
  - An environment variable that fakes presence in debug builds.
  - A `Presence` trait object on `App` (like `Clock`), replaced in in-process tests.
- **Choice**: the trait object; binary-level tests use `CYLINDER_NO_TTY`, which only ever makes `cy` stricter.
- **Rationale**: spec - "The prompt is behind a seam"; no build of `cy` can be told by its environment to skip the prompt.

### D4: Storing the owner key

- **Options considered**:
  - A second Keychain item.
  - An optional `owner_signing` seed in the root payload (version 2), flagged in the marker (version 2).
- **Choice**: the payload field and the marker flag.
- **Rationale**: design - "one item"; versions make an older `cy` refuse instead of misread.

### D5: The strong path of `cy approve`

- **Options considered**:
  - Keep it in `cli.rs` and branch there.
  - Move it into `grant::approve::approve_strong` with `owner_factor` shared by policy accept and ssh-keys.
- **Choice**: move it.
- **Rationale**: in-process tests can drive it with a fake presence; one place picks the factor.

## File / Module Layout

- `crates/cylinder-sys/Cargo.toml` (modified) - the `objc2` dependencies.
- `crates/cylinder-sys/src/presence.rs` (new) - `confirm`, `available`, outcome sorting.
- `src/presence.rs` (new) - `Presence`, `PresenceError`, `SystemPresence`, a test fake.
- `src/app.rs` (modified) - `presence` field, `with_presence`.
- `src/secrets/root.rs` (modified) - payload/marker v2, `init`, `owner_in_keychain`, `owner_signing_key`, `migrate` with an owner key, status fields.
- `src/secrets/owner.rs` (modified) - `Tools` presence, `unseal(purpose)`, `owner_key_init` refused on a presence box.
- `src/grant/approve.rs` (modified) - `owner_factor`, `approve_strong`, pending hints.
- `src/cli.rs`, `src/commands/policy.rs`, `src/commands/k8s.rs`, `src/boxes.rs`, `src/secret_cli.rs`, `src/bind_cli.rs` (modified) - callers, `cy keychain init`, `migrate --owner-key`, doctor, help texts.
- `tests/owner_presence.rs` (new) - in-process tests with fake presence; `tests/keychain_default.rs` (new, macOS, throwaway keychains) - binary-level tests.
- `README.md`, `docs/guide.md`, `SECURITY.md` (modified).

## Data & Migrations

- Payload: `{version: 2, kind, identity, owner_key, owner_signing, bound}` when the owner key is held; version 1 otherwise (unchanged bytes).
- Marker: `{version: 2, keychain, service, account, owner_signing: true}` when held; version 1 otherwise.
- Migration is the explicit `cy keychain migrate --owner-key`; rollback for an owner who wants the file back is not automated (the README says the key does not leave the Keychain).

## Build Steps

1. FFI and seam: `cylinder-sys::presence`, `src/presence.rs`, `App::presence` - unit tests pass without a dialog.
2. Root: payload/marker v2, `init`, `owner_signing_key`, `migrate` with an owner key, status - unit tests for encode/decode and versions.
3. Owner factor: `owner_factor`, `approve_strong`, policy accept, ssh-keys register, signing in `Tools` and `boxes::owner_key`.
4. CLI: `cy keychain init`, `migrate --owner-key`, doctor/status lines, help texts.
5. Tests: in-process and binary-level.
6. Docs: README, guide, SECURITY.md.

## Test Plan

- Unit (`cylinder-sys`): outcome sorting; the full LAContext path with interaction off ends `Unavailable` without a dialog - "The prompt is behind a seam".
- Unit (`src/secrets/root.rs`): payload v1 round trip unchanged, v2 with a signing key, a signing key that does not match the public key refused; marker v1/v2 parsing - "Root payload and marker versions".
- Integration, in-process (`tests/owner_presence.rs`): factor choice from the marker - "Which factor a box uses"; `approve_strong` with a confirming, declining and unavailable fake - "Strong approvals by presence", "No prompt, no approval"; passphrase path unchanged without the marker.
- Integration, binary, macOS with throwaway keychains (`tests/keychain_default.rs`): `init` on a fresh box, refusals with `age.key` and with a planted item - "Fresh setup in the Keychain", "Init refuses an existing setup"; `migrate --owner-key` with right and wrong passphrase and plain `migrate` unchanged - "Moving the owner key on request", "Plain migrate is unchanged"; `approve` and `secret set` pending under `CYLINDER_NO_TTY` - "No prompt, no approval", "Signing by presence"; `--passphrase-file` refused; `status`/`doctor` owner factor - "Reporting the owner factor"; `trust` keeps the owner key.
- Manual (owner, GUI): one real Touch ID prompt on the owner's Mac (see tasks).

## Verification

- `cargo fmt --check` - clean.
- `cargo clippy --all-targets -- -D warnings` - clean (macOS here; Linux in CI).
- `cargo test -p cylinder-sys`, `cargo test --lib`, `cargo test --test owner_presence --test keychain_default --test codehash --test grants --test policy_cli --test secret_tools` - pass.
- `openspec validate keychain-default --strict` - valid.
- CI on the PR - green.
