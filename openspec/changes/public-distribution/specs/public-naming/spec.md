# Spec Delta

## Purpose

Defines cylinder's canonical public names and identifiers, the compatibility boundaries of the rename, and how development installations move without silently transferring trust.

## ADDED Requirements

### Requirement: Public names are canonical
The product SHALL be `cylinder`; both apps SHALL display **Cylinder**. Executables SHALL be `cy`, `cy-bolt`, and `cy-hub`; `cy-axi`/`axi` SHALL stay unchanged, with no `cy-priv` command or alias. Crates SHALL be `cylinder-cli`, `cylinder-approval`, `cylinder-core`, `cylinder-core-macros`, `cylinder-plugin-sdk`, `cylinder-sys`, `cylinder-plugin-host`, `cylinder-plugin-conformance`, `cylinder-axi`, and `cylinder-hub`.

#### Scenario: Inspect a release installation
- **WHEN** the binaries, app bundle, package metadata and current installation documentation are inspected
- **THEN** they use only the canonical names, with `cy-priv` and `Cylinder Approver` confined to explicit migration notes or compatibility fixtures

### Requirement: Public identifiers are stable
Identifiers SHALL be `com.tolgaerdonmez.cylinder` (iOS), `.mac` (macOS), `.widget`, and `.notifications` suffixes on that iOS ID. App group SHALL be `group.com.tolgaerdonmez.cylinder`; apps' pairing Keychain service `com.tolgaerdonmez.cylinder`; launchd label `com.tolgaerdonmez.cylinder.hub`; hub state `$XDG_STATE_HOME/cylinder/hub` or `~/.local/state/cylinder/hub`.

#### Scenario: Inspect built apps and service configuration
- **WHEN** the signed app bundles, their embedded profiles and entitlements, and the hub service example are inspected
- **THEN** every identifier and state path has exactly its public value and no unresolved development prefix remains

### Requirement: The Linux privilege boundary survives the rename
The NixOS module SHALL remain `services.cylinder`; its privileged helper SHALL be installed as an ordinary mode-0755 `cy-bolt`, never setuid. Its sudo rule SHALL permit only `/run/current-system/sw/bin/cy-bolt` with no arguments as the dedicated `cylinder` user, and the worker/orchestrator separation SHALL remain unchanged.

#### Scenario: Evaluate and exercise the NixOS module
- **WHEN** the NixOS VM tests inspect the installed helper and attempt arguments, another user, or a worker acting as orchestrator
- **THEN** the helper is not setuid and every attempt to widen the existing privilege boundary is refused

### Requirement: Development app identities pair again
Moving from `dev.cylinder.local` app identifiers or the former Keychain service/app group to the public identities SHALL start the app unpaired and explain that pairing is required. The migration SHALL NOT copy old key blobs, pairing state, or trust into the new identity. Later upgrades that keep the public team and identifiers SHALL retain pairing.

#### Scenario: Replace a development app
- **WHEN** a paired development app is replaced by a build using the public identifiers
- **THEN** the new app starts unpaired, asks to pair again, and never reads the old Keychain item or app-group state

#### Scenario: Upgrade a public app
- **WHEN** a newer build with the same public team and identifiers replaces a paired public app
- **THEN** the existing pairing continues to work

### Requirement: The hub moves state without merging it
When the new default hub state directory is absent and only the legacy `cylinder-hub` directory exists, `cy-hub` SHALL move that directory to the new default before opening it. If both exist, or an explicit `--dir` is supplied, it SHALL NOT merge, overwrite, or silently select between them; the two-directory case SHALL stop with an actionable error.

#### Scenario: Upgrade an existing hub
- **WHEN** a hub with state only at the legacy default starts the renamed version
- **THEN** its roster and request state are available at `cylinder/hub` and the legacy path no longer exists

#### Scenario: Both state directories exist
- **WHEN** both the legacy and new default hub state directories exist
- **THEN** startup stops without modifying either and tells the owner to choose one

### Requirement: Protocol compatibility is not a naming exercise
The wire protocols SHALL remain `cylinder-hub/1` and `cylinder-approval/1`, and existing `cylinder-approver://` pairing and request links SHALL continue to parse. Internal module names and stored protocol fields need not change merely to remove the words `priv` or `approver`; user-facing command names and product identity SHALL change.

#### Scenario: Run existing protocol fixtures
- **WHEN** the existing signed vectors and a pre-rename pairing/request link are exercised against the renamed implementation
- **THEN** verification and parsing produce the same results as before the rename

### Requirement: Public brand assets render by color scheme
The repository SHALL carry the finalized light/dark logo renders, reusable marks, favicon and touch icon under its public documentation assets. The README SHALL use a `<picture>` header whose dark source selects the dark render and whose fallback is the light render. The existing app icon catalogs and menu-bar symbols SHALL remain the finalized brand assets.

#### Scenario: Read the README in either appearance
- **WHEN** the README is rendered with light or dark color-scheme preference
- **THEN** the corresponding logo loads from a repository-relative path with alternative text and no external image dependency
