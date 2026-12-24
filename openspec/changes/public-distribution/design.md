# Design

## Context

See proposal.md - Why. The research baseline is `origin/main` `51a39d3`; the current repository has development Apple identities, an ad-hoc-only CLI signing helper, Nix-generated Xcode projects, publication disabled, and no release workflow. The finalized app icons/menu-bar catalogs are already integrated and byte-identical to the brand deliverable; the README logo assets are not.

This change specifies behavior against a future clean `main`, not against the four branches currently in flight. PR 44 (`plugin-kinds`), `decision-undo`, `apps-undo`, and the real-device `push-entitlement` fix must land first. The implementer rebases onto their merged result and resolves the rename mechanically there; this change must not cherry-pick or recreate their features. Earlier capability deltas remain unarchived, so all capabilities here are new rather than MODIFIED.

## Goals / Non-Goals

**Goals:**

- One canonical public identity across executables, apps, Apple services, crates, documentation and release assets, without changing signed protocol compatibility.
- Reproducible contributor builds and prebuilt user channels with explicit trust evidence and owner-controlled publication.
- Separate automated artifact creation from irreversible/external actions (crates publication, TestFlight upload, App Store submission).
- A reviewer-exercisable iOS app using real signed protocol flows and entirely synthetic infrastructure.

**Non-Goals:**

- Redesigning approval behavior, plugin protocols, Linux privilege separation, or app UI beyond names/assets.
- A `cy` self-updater, Sparkle, Mac App Store, Homebrew core, cargo-binstall, public Nix cache, musl, npm/PyPI SDK packages, or automatic App Store release.
- Moving old development key blobs or silently merging hub state; rewriting public history; committing credentials, personal review data, or generated Xcode projects.

## Approach

```
clean main + version vX.Y.Z
  │
  ├─ contributor path (no Nix)
  │    pinned XcodeGen → unsigned app tests; cargo + ad-hoc sign-macos.sh for local cy
  │
  └─ protected release preflight
       ├─ rust-build matrix (2 macOS + 2 GNU Linux targets)
       │    ├─ Linux: package CLI/hub + axi archives
       │    └─ macOS: unsigned binaries → Developer ID sign → notarytool → package
       ├─ universal Cylinder.app → sign → notarize/staple app → signed DMG → notarize/staple DMG
       ├─ plugin/source artifacts → direct versioned axi URLs
       └─ release: all assets → SHA256SUMS + keyless signature + provenance → GitHub Release
            └─ homebrew: formula cylinder-cli + cask cylinder

manual, independently approved:
  ios-testflight: tested tag → Apple Distribution/App Store profiles → production APNs checks
                  → TestFlight → owner-approved App Store review via synthetic demo hub
  crates-publish: dry-run + serial dependency stages → clean-CARGO_HOME install checks
```

Public naming is a bounded migration layer. Executable/product identifiers change; protocol domains and `cylinder-approver://` remain stable so existing signed objects and links are not invalidated. The app identity move intentionally creates a new trust domain and pairs again. The hub alone gets a state-directory move because its state is service data rather than an Apple keychain identity.

The release scripts, not YAML alone, own packaging and verification so the same commands can be rehearsed locally. GitHub Actions orchestrates those scripts and supplies ephemeral credentials only in protected jobs. The tag pipeline publishes desktop artifacts/Homebrew; iOS and crates are separate manual workflows to prevent a tag from implicitly invoking every external system.

## Design Decisions

### Land one coordinated change after clean main

- **Alternatives:** implement rename/release immediately on `51a39d3`; split every channel into independent changes; coordinate this change after the four in-flight efforts.
- **Choice:** one coordinated public-distribution change with independently verifiable task groups, implemented after a clean rebase.
- **Why:** artifact names, crate metadata, app identifiers and documentation must agree at the first public release. Landing now would duplicate large plugin/app diffs and make the push fix especially difficult to validate; channel task groups can still be reviewed and tested separately.

### Preserve signed compatibility instead of renaming every technical word

- **Alternatives:** replace every `approver`/`priv` string including protocols and stored fields; rename only visible products/commands and retain compatibility surfaces.
- **Choice:** the latter. `cylinder-hub/1`, `cylinder-approval/1`, `cylinder-approver://`, existing signed vectors and internal implementation vocabulary remain.
- **Why:** the requested product rename must not masquerade as a protocol break. Existing pair/request links and signatures remain useful; no setuid compatibility alias or old product identity is retained.

### Prebuilt GitHub/Homebrew first, crates second

- **Alternatives:** crates.io as the main install channel; GitHub Releases/Homebrew as primary; a self-updater.
- **Choice:** GitHub Releases plus the tap are primary, crates.io is a manually published source channel, and Nix remains parallel.
- **Why:** cargo installs compile and cannot post-sign macOS binaries, whereas the primary channel must be no-rebuild and notarized. A self-updater would add a new trust/update boundary outside this change.

### Separate external publication workflows

- **Alternatives:** one tag workflow that also publishes crates and iOS; three workflows with protected, manually approved external actions.
- **Choice:** `release.yml`, `ios-testflight.yml`, and `crates-publish.yml`; App Store submission itself remains an owner action.
- **Why:** GitHub assets/Homebrew are reproducible from a tag, while crates.io versions and App Store uploads are irreversible or review-affecting. Separate approval boundaries make the distinction visible and testable.

### Keyless release provenance rather than another long-lived signing key

- **Alternatives:** hashes alone; a minisign key; Sigstore keyless signature plus GitHub build provenance.
- **Choice:** SHA-256 for content identity, Sigstore keyless signature over `SHA256SUMS`, and GitHub artifact attestation for provenance.
- **Why:** Linux needs more than unauthenticated hashes, and keyless GitHub OIDC avoids adding a persistent release key beside Apple/crates credentials. macOS still requires Apple Developer ID/notarization; provenance does not replace platform trust.

### Pin the unsigned upstream XcodeGen archive by digest

- **Alternatives:** keep Nix; require global XcodeGen/Mint; commit an Xcode project; use the first-party pinned archive with SHA-256.
- **Choice:** XcodeGen 2.44.1, its complete archive/resources under ignored `apps/build/tools`, and the verified digest in the spec. An exact-version override supports offline/managed contributors.
- **Why:** this meets the no-Nix contributor requirement with one auditable input. The downloaded 2.44.1 binary was inspected and is unsigned, so requiring Apple signature/notarization for this build tool would be false and would block the planned path; the pinned archive digest is the supply-chain gate.

### Use a real synthetic hub for App Review

- **Alternatives:** ship hidden fixture/review behavior in the app; ask reviewers to use the owner's hub/box; run an ephemeral development hub/box with synthetic keys and requests.
- **Choice:** the ephemeral demo service and explicit App Review instructions.
- **Why:** the reviewer exercises the production app's real signed pairing/decision behavior without private infrastructure or a review backdoor. Demo keys have no authority over any real box.

### Move hub state once, never merge identities or directories

- **Alternatives:** leave hub state at `cylinder-hub`; silently prefer one directory; move only when the new path is absent and refuse ambiguity.
- **Choice:** a single same-filesystem rename from the legacy default, no move for explicit `--dir`, and a hard stop when both defaults exist. App key material is never migrated.
- **Why:** hub continuity is useful, while silent merges or copied Apple key blobs could conceal trust/data conflicts. Rollback remains a stopped-service directory move.

## Risks / Trade-offs

- [Large rename conflicts with landed app/plugin changes] → rebase only after all four dependencies are green; use semantic call-site updates plus full workspace/NixOS/app tests rather than global blind replacement.
- [Crates names can be claimed before publication and published versions are permanent] → check ownership/availability at preflight and immediately before each serial publish; stop rather than substituting names.
- [Developer ID headless CI needs an exportable private key, unlike cloud-only Xcode signing] → owner creates a CSR-backed identity and protected ephemeral-keychain CI import; never store certificate material in the repository.
- [Notary/App Store latency or rejection is outside repository control] → retain submission IDs/logs, make retries idempotent, gate release on Accepted, and keep TestFlight/App Review manually approved.
- [GitHub macOS runners do not enforce SIP hardening] → require a fresh quarantined test on a SIP-enabled Mac before first release and after identity changes.
- [Bare CLI tickets cannot be stapled] → notarize the exact binary zip and document online ticket verification; only app/DMG get stapled.
- [A universal app and x86_64 CLI can be built but inadequately exercised] → assert Mach-O slices and run Intel/Rosetta smoke tests; failure to obtain the execution environment fails rather than silently skipping.
- [Keychain behavior may differ between ad-hoc cdhash and Developer ID requirements] → measure install/upgrade/downgrade/trust cases and publish only observed instructions.
- [The pinned XcodeGen binary is unsigned] → verify the exact first-party archive digest before unpack/execution, pin resources too, and isolate it to project generation rather than release signing.
- [Public demo infrastructure could expose data or become a substitute authority] → synthetic keys/state only, no real box registration, no customer data, explicit expiry/teardown after review.
- [Many release secrets increase operational risk] → named protected environments, least-scope tokens, ephemeral keychains, artifact/log scans, and no credential values in specs or documentation.

## Open Questions

- The final App Store marketing copy, screenshots, public support/privacy URLs, and ephemeral review-hub address are owner-provided submission content. They do not alter the build or pipeline design, but TestFlight external review/App Store submission cannot finish until they are supplied.
- Exact release timing remains subject to the four landing branches, Apple processing, and crates.io name availability; these are external gates rather than alternative designs.
