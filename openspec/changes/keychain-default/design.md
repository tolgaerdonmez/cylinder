# Design

## Context

See proposal.md - Why.
`codehash-exec` built the Keychain root: one generic-password item per state directory, ACL trusting only the current `cy`'s cdhash, holding the box identity, the owner's *public* key and binding pins, written only by creating fresh items (`rewrite`).
Measured limits that still hold: the ACL keeps the data secret, but any same-user program can delete or replace the item; a new `cy` build cannot read it until `cy keychain trust`.
Owner-only actions today take a `FactorRecord { factor: "tty-passphrase" }` from `approve::passphrase_factor`, and owner writes unseal `root/owner-signing.json` with a passphrase.
`cy` is an ad-hoc signed command-line tool: it has no Developer ID, entitlements or provisioning profile, so it cannot use the data-protection keychain, access-control flags such as `kSecAccessControlUserPresence`, or Secure Enclave keys.

## Goals / Non-Goals

**Goals:**

- A fresh Mac set up by the Quick start has no passphrase and no key file: both keys live only in the Keychain root.
- Owner-only actions on such a Mac need the owner physically present (Touch ID, or the account password) at a system prompt that states the action.
- Existing passphrase Macs keep working unchanged until the owner runs one explicit command.
- Linux, `cy-priv` and remote boxes keep the passphrase path untouched.
- The README says plainly what this does and does not protect.

**Non-Goals:**

- Real separation between agents and `cy` on a Mac (`separation: none` / `keychain-bound (secrets only)` stays).
- Making the strong-approval record itself tamper-proof: a same-user program can still write the journal.
- Keys bound to biometry in the Secure Enclave, or the data-protection keychain (needs a signed app bundle; roadmap).
- Replacing the Keychain password prompt of `cy keychain trust` after a `cy` update.

## Approach

```
cy approve g_… / policy accept / ssh-keys register        cy secret set / box add / bind add / remote request
        │                                                          │
        ▼                                                          ▼
approve::owner_factor(app, reason)                       Tools::unseal(purpose) / boxes::owner_key
        │ marker says owner in Keychain?                           │ marker says owner in Keychain?
        ├─ no  → passphrase at /dev/tty (unchanged)                ├─ no  → passphrase → root/owner-signing.json (unchanged)
        └─ yes → app.presence.confirm(reason)                      └─ yes → root::load → owner signing key
                   │ Confirmed  → FactorRecord "macos-presence"             app.presence.confirm(purpose) → sign
                   │ Declined   → approval.not_confirmed (exit 1)
                   └ Unavailable → pending (exit 3)
```

- **`cylinder-sys::presence`** (FFI, macOS): `LAContext` with `LAPolicyDeviceOwnerAuthentication`, waiting on a channel for the reply block, invalidating the context after a timeout. Interaction can be switched off so the code path runs in tests without a dialog.
- **`src/presence.rs`** (the seam): `trait Presence { fn confirm(&self, reason) -> Result<(), PresenceError> }`; `SystemPresence` calls the FFI unless `CYLINDER_NO_TTY` is set or the OS is not macOS (then `Unavailable`). `App` carries an `Arc<dyn Presence>`, replaceable like the clock; owner-write `Tools` take it from `App`.
- **`secrets::root`**: the payload gains an optional `owner_signing` seed (payload version 2 when present), the marker an `owner_signing` flag (marker version 2). New `init`, `owner_in_keychain`, `owner_signing_key`; `migrate` takes an optional signing key to move; `status` reports `owner` and `owner_factor`.
- **Owner factor** (`grant::approve`): one function picks the factor from the marker, asks for it, and returns a `FactorRecord` or "nobody can answer" so each caller keeps its own pending report. `cy approve`'s strong path moves into `approve::approve_strong`.

## Design Decisions

- **LocalAuthentication, not a Keychain access-control flag.** A `SecAccessControl` with `.userPresence` would make the Keychain itself demand Touch ID for each read, which is stronger (the gate would not be `cy`'s own code), but it works only in the data-protection keychain, which an ad-hoc signed CLI cannot use (`errSecMissingEntitlement`). The file-based keychain's ACL prompt asks for the keychain password, offers "Always Allow", and has no Touch ID. So: the item's cdhash ACL keeps the key from every other program, and `cy` asks LocalAuthentication before using it. The gate lives in `cy`'s code, which a hardened `cy` protects from injection; this is stated in the README.
- **The marker decides the factor, not the payload.** The factor must be known when the root is unreadable (a `cy` update before `cy keychain trust`), and approvals never need the key. Editing the marker is within a same-user program's reach, like editing the journal or the passphrase hash: no new weakness, and it is documented.
- **The owner key goes into the existing root item, not a second item.** Both keys need the same ACL, the same `trust` after an update and the same create-only rewrite; one item keeps `trust` and pin saves atomic. The cost is that `cy run`'s identity reads load the owner seed into `cy`'s memory too; that is still `cy`, and nothing else can read it.
- **`init` and `migrate --owner-key` are separate from plain `migrate`.** Plain `migrate` keeps its exact behavior (and tests), so no existing Mac changes factor on update. `init` refuses anything that already exists, so it can never replace an owner key that signed manifests.
- **Presence is refused, not skipped, without a GUI.** `CYLINDER_NO_TTY` and a missing GUI session make every owner action pending, the same rule as a missing terminal today, so an agent can never reach an owner action through a path that shows nothing.
- **`--passphrase-file` is refused on a presence box.** Accepting and ignoring it would hide that the owner must be at the Mac.

## Risks / Trade-offs

- [An agent runs `cy approve` and the owner taps Touch ID without reading] → the prompt names the grant and its summary; the README tells the owner to read it. Today's passphrase prompt has the same risk when the owner types it on request.
- [A same-user program edits the journal to approve a grant, or flips the marker back to passphrase mode] → unchanged from today: tiers are advisory on a Mac (`separation: none`), stated in the README.
- [An unhardened (cargo-built) `cy` can be injected and its prompt skipped] → the existing warning already says to use the Nix build for Keychain features; the README now names the owner key and presence among them.
- [No GUI session (SSH into the Mac)] → owner actions stay pending; the owner confirms at the Mac. Remote boxes keep the passphrase.
- [Losing the Keychain item loses the owner key] → there is no backup of a key that never leaves the Keychain; `init` prints the public key and the README says a lost item means a new owner key and re-signing. A passphrase Mac that wants an off-Keychain copy can keep `cy secret owner-key init` and not migrate.
- [An older `cy` after a downgrade] → it refuses marker and payload version 2 with "unsupported version" instead of misreading them.
