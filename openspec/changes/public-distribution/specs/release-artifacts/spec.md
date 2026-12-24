# Spec Delta

## Purpose

Defines reproducible public release artifacts and the install, verification, and update channels users can rely on without rebuilding cylinder.

## ADDED Requirements

### Requirement: A tag identifies one tested artifact set
A protected `vX.Y.Z` tag SHALL produce only when its version equals the CLI package and app marketing versions and all preflight tests, package checks, secret/dependency scans, and required CI succeed. Each iOS dispatch SHALL supply a positive integer build number greater than every previous upload; that value SHALL be the effective `CURRENT_PROJECT_VERSION`. The axi plugin SHALL retain its independent version.

#### Scenario: Version mismatch
- **WHEN** a tag's version differs from any CLI/app marketing version or an iOS dispatch reuses a build number
- **THEN** the affected pipeline stops before signing or publishing any asset

#### Scenario: Preflight failure
- **WHEN** a required test, package check, audit, or secret scan fails
- **THEN** no GitHub Release, Homebrew update, crate publication, TestFlight upload, or App Store submission is triggered

### Requirement: CLI archives cover the documented platforms
The release SHALL contain `cylinder-cli-X.Y.Z-<rust-target>.tar.gz` for `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, and `aarch64-unknown-linux-gnu`. Each SHALL contain mode-0755 `cy`, `cy-bolt`, `cy-hub`, licences and installation notes. GNU Linux artifacts SHALL document and test a glibc 2.35 minimum.

#### Scenario: Inspect the CLI matrix
- **WHEN** each CLI archive is listed and its binaries are checked for architecture, permissions, version and offline doctor behavior
- **THEN** the contents and platform tokens match the contract and `cy-bolt` is not setuid

### Requirement: Plugin and source archives have stable contents
The release SHALL contain `axi-<axi-version>-<os>-<arch>.tar.gz` using `macos`/`linux` and `arm64`/`x86_64`, with the manifest, executable, skill and TOON notice from `cy-axi bundle`. `cylinder-sdk-X.Y.Z.tar.gz` SHALL contain the TypeScript/Python SDKs, `office-hours`, licences and source README, excluding conformance/deployment samples.

#### Scenario: Inspect the source archive
- **WHEN** the SDK archive is listed
- **THEN** it is clearly a source channel, not an npm/PyPI package or production plugin bundle, and contains only the declared SDK/sample files

#### Scenario: Install axi from its direct URL
- **WHEN** `cy plugin add` receives the versioned URL of the axi archive for the current platform
- **THEN** the platform matcher selects that archive and the installed `axi` command passes its release smoke test without relying on generic release-asset ordering

### Requirement: Public macOS code is Developer ID signed and notarized
Every downloadable macOS Mach-O, including the axi executable and code nested in Cylinder.app, SHALL carry a valid Developer ID Application signature from the release team, a timestamp and the hardened runtime, with no entitlement that permits debugging, loader-environment injection, unsigned library loading or executable-memory relaxation. Apple SHALL accept each notarization submission. Ad-hoc and Apple Development signatures SHALL NOT be used for downloadable releases.

#### Scenario: Inspect release signatures
- **WHEN** `codesign`, entitlements, dynamic-library dependencies and notary results are checked for every macOS executable
- **THEN** the release identity/team and hardened flags verify and no forbidden entitlement or non-system CLI dylib remains

#### Scenario: Notarize a bare CLI archive
- **WHEN** a zip containing the exact signed CLI/plugin binaries is accepted by notarytool
- **THEN** its submission ID and Accepted result are retained, and the pipeline does not attempt the unsupported operation of stapling a bare executable or zip

### Requirement: Every asset has independent integrity evidence
The release SHALL include a `SHA256SUMS` covering every downloadable artifact, a cryptographic publisher signature over that manifest, and verifiable build provenance linking artifacts to the protected repository workflow and tag. Verification instructions SHALL use the expected repository/workflow identity rather than hashes alone.

#### Scenario: Verify a downloaded artifact
- **WHEN** a user follows the published checksum, signature and provenance commands with the expected release identity
- **THEN** an unchanged asset verifies and any modified asset or wrong signing identity fails

### Requirement: GitHub Releases are complete and immutable
The tag SHALL create a GitHub Release containing the complete artifact set and release notes. A correction SHALL use a new version/release rather than replacing assets under an existing tag.

#### Scenario: Inspect the published release
- **WHEN** the release and its assets are compared with the tested artifact manifest
- **THEN** every expected asset is present and any correction requires a new version

### Requirement: Homebrew installs the prebuilt channels
After the GitHub Release is available, the pipeline SHALL update `tolgaerdonmez/homebrew-cylinder` with formula `cylinder-cli` installing `cy`, `cy-bolt`, `cy-hub` from matching prebuilt archives and cask `cylinder` installing Cylinder.app from the universal DMG. Upgrades SHALL use released versions/checksums and SHALL NOT normally compile.

#### Scenario: Install and update from the tap
- **WHEN** a user installs, upgrades and uninstalls `cylinder-cli` or the `cylinder` cask on each available macOS architecture, and installs the formula on supported Linux architectures
- **THEN** the installed programs/app match the release checksums and the previous version is replaced without a source build

### Requirement: Release validation includes real macOS trust behavior
Before the first public release and after a signing-identity change, validation SHALL use a SIP-enabled Mac with a fresh quarantined download to assess Gatekeeper acceptance and Cylinder's own hardening checks. It SHALL record first install, same-team upgrade, downgrade/replacement and `cy keychain trust` behavior; update documentation SHALL reflect the measured result rather than promising prompt-free updates.

#### Scenario: Fresh quarantined install and upgrade
- **WHEN** the signed artifacts are downloaded with quarantine on a SIP-enabled Mac and exercised through the documented install/upgrade cases
- **THEN** Gatekeeper and the hardening checks pass and the recorded Keychain/pairing behavior agrees with the public update instructions

### Requirement: Updates stay in their declared channels
`cy` SHALL NOT update itself in this change. Users SHALL be directed to Homebrew or a newly downloaded verified release for CLI/app updates, direct versioned plugin sources with `cy plugin upgrade`, TestFlight/App Store for iOS, and the existing Nix flake when using Nix. Homebrew core, a public Nix binary cache, cargo-binstall, musl artifacts, and automatic App Store submission SHALL NOT be implied by release documentation.

#### Scenario: Read the update instructions
- **WHEN** a user follows the documented update path for any supported channel
- **THEN** it obtains a newer signed/versioned artifact through that channel without a self-updater or an undeclared fallback channel
