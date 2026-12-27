# owner-presence Specification

## Purpose
Lets the owner confirm owner-only actions on a Mac with Touch ID or the account password at a macOS prompt instead of a cylinder passphrase, and keeps that confirmation failing closed when nobody can answer it.

## Requirements

### Requirement: Which factor a box uses
A box SHALL use the presence factor exactly when its Keychain marker records that the root holds the owner signing key; every other box (Linux, `cy-priv`, a Mac without that marker) SHALL use the owner passphrase as before.

#### Scenario: Linux box
- **WHEN** `cy approve` runs on Linux for a `strong` grant
- **THEN** it reads the passphrase from the terminal exactly as before this change

### Requirement: Strong approvals by presence
On a presence box, `cy approve <grant>` for a `strong` grant, `cy policy accept` and `cy ssh-keys register` SHALL show one LocalAuthentication prompt (policy: device owner authentication) whose reason names the action and its subject (the grant id and summary, the project, or the box), and SHALL record the factor `macos-presence` when the owner confirms. They SHALL read no passphrase.

#### Scenario: Owner confirms
- **WHEN** the owner confirms the prompt for a pending `strong` grant
- **THEN** the grant is approved and its audit record names the factor `macos-presence`

#### Scenario: Owner cancels
- **WHEN** the owner cancels the prompt or authentication fails
- **THEN** `cy approve` exits 1 with `approval.not_confirmed` and the grant stays pending

### Requirement: No prompt, no approval
When no prompt can be shown (`CYLINDER_NO_TTY` is set, there is no GUI session, the account has no password, or the platform is not macOS) or the owner does not answer within the timeout, the action SHALL not happen: approvals and policy acceptance stay pending (exit 3) with a hint that names the owner's presence at this Mac, and owner writes exit 3 without changing any file.

#### Scenario: Agent without a GUI
- **WHEN** `cy approve` runs with `CYLINDER_NO_TTY=1` on a presence box
- **THEN** it exits 3, the grant stays pending, and the hint names Touch ID or the account password, not a terminal passphrase

### Requirement: Signing by presence
On a presence box, every use of the owner signing key (manifest signing by `cy secret set|allow`, `cy box add|remove`, `cy bind add|remove`, and requests signed for remote boxes) SHALL read the key from the Keychain root and show the presence prompt once per command before signing; `--passphrase-file` SHALL be refused with a usage error there.

#### Scenario: Signing without presence
- **WHEN** `cy secret set` runs with `CYLINDER_NO_TTY=1` on a presence box
- **THEN** it exits 3 and the manifest and its signature are unchanged

### Requirement: The prompt is behind a seam
The presence check SHALL be one interface that commands call with a reason, so that tests replace it with a fake that confirms, declines or is unavailable, and no test shows a real dialog.

#### Scenario: Fake presence
- **WHEN** a test runs a `strong` approval with a fake that declines
- **THEN** the approval fails and no dialog appears
