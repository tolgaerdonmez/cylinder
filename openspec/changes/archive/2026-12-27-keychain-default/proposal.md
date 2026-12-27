# Proposal

## Why

On the README review board (2026-12-12) the owner asked for the macOS Keychain to be the default, with no passphrase in the default setup, before the open-source release.
Today a fresh Mac needs two passphrases typed at a terminal: `cy passphrase set` (an argon2 hash in `root/passphrase` that approves `strong` grants, `cy policy accept` and `cy ssh-keys register`) and `cy secret owner-key init` (the owner signing key, sealed with a passphrase in `root/owner-signing.json`).
The box identity reaches the Keychain only by a later, separate `cy keychain migrate`, and only the owner's *public* key goes with it.
So the Quick start's one terminal step for the owner is these passphrases, and the signing key still sits in a file any same-user program can copy and then guess offline.

## What Changes

- **`cy keychain init`** (new, macOS): on a fresh box, creates the box's age identity *and* a new owner signing key directly in the Keychain root item (ACL: only this `cy`), writes the marker and prints the owner's public key. No file ever holds either key, and no passphrase is asked.
- **Owner presence instead of a passphrase on such a box.** When the Keychain root holds the owner signing key, every owner-only action asks for the owner's presence at a macOS LocalAuthentication prompt (Touch ID, or the account password): `strong` approvals (`cy approve`), `cy policy accept`, `cy ssh-keys register`, and every use of the owner signing key (`cy secret set|allow`, `cy box add|remove`, `cy bind add|remove`, and signed requests to remote boxes). The prompt names what it approves. Without a GUI session, or with `CYLINDER_NO_TTY`, nothing is shown and the action stays pending (exit 3), as a missing terminal does today. The audit records the factor `macos-presence`.
- **Moving an existing Mac, never silently:** `cy keychain migrate --owner-key` asks the owner passphrase once, moves the sealed owner signing key into the Keychain root (with the box identity, whether or not the box migrated before), removes `root/owner-signing.json` after the Keychain copy reads back, and from then on the box uses presence. Without `--owner-key`, `cy keychain migrate` does exactly what it did before. `cy doctor` and `cy keychain status` say which owner factor the box uses and, on a Mac still using the passphrase, how to switch.
- **Linux and remote boxes are unchanged:** they keep the passphrase, `cy-priv`'s terminal factor and the passphrase hash sent to remote boxes. A Mac that switched can still `cy passphrase set`; that hash is then used only for remote boxes it sets up.
- **Docs:** README Quick start (no passphrase step on a Mac), approval levels, commands, roadmap and "Security model and limits" (what the Keychain default does and does not protect on a same-user Mac); the guide and SECURITY.md where they describe the passphrase as the macOS default; help texts.

## Capabilities

### New Capabilities

- `keychain-owner`: creating the box identity and owner signing key in the Keychain root on a fresh Mac, moving an existing Mac's owner key there on request, and reporting which owner factor a box uses.
- `owner-presence`: confirming owner-only actions with a macOS user-presence prompt on a box whose Keychain root holds the owner key, and how that prompt fails closed.

### Modified Capabilities

None in `openspec/specs/` (still empty; `keychain-root` lives in the unarchived `codehash-exec` change). This change extends `keychain-root` in effect: the root item may also hold the owner signing key, the marker records that, and `cy keychain migrate` gains `--owner-key`. Archiving both changes should fold that into `keychain-root`.

## Impact

- Code: `crates/cylinder-sys/src/presence.rs` (new, LocalAuthentication FFI), `src/presence.rs` (new, the seam), `src/secrets/root.rs` (owner key in the payload, marker v2, `init`, `migrate --owner-key`, status), `src/secrets/owner.rs` (signing through presence), `src/grant/approve.rs` (the owner factor), `src/app.rs`, `src/cli.rs`, `src/bind_cli.rs`, `src/secret_cli.rs`, `src/boxes.rs`, `src/commands/{policy,k8s}.rs`.
- Dependencies (macOS only, in `cylinder-sys`): `objc2`, `objc2-foundation`, `objc2-local-authentication`, `block2`. They link only system frameworks, so the hardened nix build's library check still holds.
- State: the root payload gains `owner_signing` (payload version 2); the marker gains `owner_signing: true` (marker version 2). An older `cy` refuses both with "unsupported version" rather than misreading them.
- Owner steps on a fresh Mac: none at a terminal; a Touch ID or password prompt for each owner-only action.
- Out of scope: the data-protection keychain and Secure Enclave keys (need a Developer ID and entitlements), real agent separation on macOS, other open PRs (#32, #37, #38, #39), the axi approval model (#23).
