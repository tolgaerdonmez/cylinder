# Proposal

## Why

cylinder is public, but its identities are still development identities, its app builds require Nix, and it has no supported prebuilt release path. The CLI and helper cannot be published as crates today, public macOS artifacts have no Developer ID/notarization pipeline, and the iPhone's Ad Hoc `release` mode cannot reach App Store users.

## What Changes

- **BREAKING:** establish the public names and identifiers: `cy-bolt` replaces `cy-priv`; both apps are **Cylinder**; Apple bundle IDs, app group, Keychain service, launchd label and hub state directory move to their public values. Old development app installs pair again; signed protocols and the `cylinder-approver://` pairing/link scheme stay compatible.
- Build the Mac and iPhone apps without Nix by pinning XcodeGen 2.44.1 inside ignored `apps/build/tools`, checking its archive SHA-256, allowing an exact-version `XCODEGEN` override, and removing Nix from `apps.yml`. Local ad-hoc signing and the Nix flake remain supported.
- Make the root package `cylinder-cli` (bins `cy` and `cy-bolt`) and prepare all ten workspace crates for serial crates.io publication with versioned path dependencies, metadata, narrow package contents and licence notices.
- Add tagged release pipelines for four Rust targets, signed/notarized macOS executables, axi plugin and SDK/source archives, checksums with cryptographic signature and provenance, GitHub Releases, and a Homebrew tap with formula `cylinder-cli` and cask `cylinder`.
- Produce a notarized, stapled universal **Cylinder.app** DMG for GitHub Releases/Homebrew. Add a distinct iOS App Store export/upload mode, production push validation, TestFlight, and an owner-approved App Store submission path with a synthetic review hub.
- Add the finalized brand assets and light/dark README header, and document installation, verification, updates, source installs and the remaining owner steps. No `cy` self-updater, Mac App Store, Homebrew core submission, cargo-binstall metadata, public binary cache, musl, npm/PyPI, or Sparkle work is included.
- Land implementation only after PR 44 (`plugin-kinds`), `decision-undo`, `apps-undo`, and the real-device `push-entitlement` fix are merged and `main` is green; rebase rather than duplicating those branches' work.

## Capabilities

### New Capabilities

- `public-naming`: canonical product, executable, crate and Apple/service identities, compatibility limits, migration, and public brand rendering.
- `contributor-app-builds`: reproducible Mac/iPhone contributor and CI builds without Nix, plus local CLI signing.
- `release-artifacts`: tagged prebuilt artifacts, platform signing, integrity evidence, GitHub Releases, Homebrew, plugin downloads, and update behavior.
- `crate-publishing`: package contents, dependency-ordered manual publication, and honest `cargo install` behavior.
- `apple-app-distribution`: the universal Mac DMG and the iOS TestFlight/App Store path, including production push and review support.

### Modified Capabilities

None - `openspec/specs/` is empty; the earlier changes these capabilities refine have not been archived.

## Impact

- Rust manifests and binary entrypoint, privileged call sites/tests/docs, `nix/package.nix`, `nix/module.nix` and NixOS tests.
- Xcode targets, source directories where needed, Info.plists, entitlements, build/sign/check scripts, `apps.yml`, and app signing/distribution documentation.
- New release, iOS TestFlight and manual crates workflows; release packaging/signing/verification scripts; protected GitHub environments with secret names only.
- GitHub Releases and the owner-created `tolgaerdonmez/homebrew-cylinder` tap; crates.io and App Store Connect records are external systems and require owner approval.
- `README.md`, `docs/guide.md`, new distribution/release/privacy guidance, and `docs/assets/brand/`; the finalized app icon and menu-bar catalogs already match their source and need no replacement.
- Owner-only: Apple certificates/keys/profiles/app record, GitHub environment/tag protection and secrets, Homebrew tap/token, crates.io token/publication approval, TestFlight/App Store submission, and public support/privacy/review content.
