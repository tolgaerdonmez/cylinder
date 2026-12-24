# Implementation Plan

## Technical Decisions

### D1: Bound the rename to public interfaces

- **Options considered**:
  - Global textual replacement of `cylinder`, `cy-priv`, `Approver`, `priv`, and related identifiers.
  - An explicit public-interface mapping, retaining protocol/storage compatibility and internal domain vocabulary.
- **Choice**: rename root package to `cylinder-cli`; bin entrypoint to `src/bin/cy-bolt.rs`; executable invocations, help/errors/docs/tests and Nix sudo paths to `cy-bolt`; Xcode project to `Cylinder.xcodeproj`; app targets/source folders to `CylinderMac`, `CylinderIOS`, `CylinderIOSTouch`, `CylinderWidget`, `CylinderNotificationService`; app product/display name to `Cylinder`. Keep `CylinderApproverKit` and internal protocol/domain terms where they are not public identities.
- **Rationale**: this implements public-naming without invalidating signed objects. The apps' pairing Keychain service changes; the CLI's separate stored root-item service `cylinder` does not, because changing it would strand existing box/owner keys rather than merely pair an app again. No `cy-priv` compatibility executable or setuid alias is installed.

### D2: Migrate hub data, not Apple key material

- **Options considered**:
  - Leave all old paths in place; copy/merge old and new state; a guarded one-time hub directory rename plus explicit app re-pairing.
- **Choice**: compute both hub defaults beneath the same XDG state base. With no explicit `--dir`, no new `cylinder/hub`, and only legacy `cylinder-hub`, rename it atomically with `std::fs::rename` after creating the `cylinder` parent. Refuse if destination exists or source/destination are not on the same filesystem. Explicit `--dir` never migrates. Update launchd examples to boot out `cylinder-hub` before bootstrapping `com.tolgaerdonmez.cylinder.hub`.
- **Rationale**: satisfies the new hub path while preserving roster/request state and avoiding merges. Apple pairing keys remain bound to their original access group/service; public app identities deliberately start unpaired. Rollback is: stop the hub, move `cylinder/hub` back only when the legacy path is absent, and restore the old service definition.

### D3: Vendor the XcodeGen tool, not its generated project

- **Options considered**:
  - Nix/global XcodeGen; committing `Cylinder.xcodeproj`; first-party release archive cached in the ignored build tree.
- **Choice**: add `apps/scripts/xcodegen.sh`. It downloads `https://github.com/yonaskolb/XcodeGen/releases/download/2.44.1/xcodegen.zip` with `curl --fail --location` and verifies `a2e905fb68446e9bb4008cdfe2e13e3f176d0cbcca828b71770f8e53fca91b73` using `shasum -a 256`. It unpacks the complete `xcodegen/` directory (including resources and licence) into a temporary sibling of `apps/build/tools/xcodegen-2.44.1`, checks its `bin/xcodegen --version`, and only then atomically promotes the valid directory. `gen.sh` resolves `$XCODEGEN`, then the cache, then the downloader. Overrides must report exactly `2.44.1`.
- **Rationale**: meets contributor-app-builds without committing generated projects. The archive's binary was inspected and is unsigned, so no `codesign`/`spctl` claim is made; the pinned digest protects both executable and resources. A corrupt/incomplete cache is removed or rejected before execution.

### D4: Publish ten crates with registry-resolvable manifests

- **Options considered**:
  - Publish only `cylinder-cli`; publish all runtime/development dependencies; remove all development path dependencies to reduce the package set.
- **Choice**: publish all ten canonical crates. Set `publish = true` per package (remove inherited `publish = false` from workspace package), add `version = "0.1.0"` to all internal 0.1.0 path dependencies including root dev-dependencies and the approval self-dev-dependency; `cylinder-axi` stays 1.0.0 while depending on SDK 0.1.0. Add common repository/homepage/documentation/readme/keywords/categories and per-crate `include` lists. Copy both root licence notices into each publishable package directory.
- **Rationale**: `cylinder-cli` has runtime and development dependencies on the other nine; retaining its tested manifest makes the ten-crate sequence the simplest reliable initial publication. Include only compile resources, package tests/vectors where useful, Cargo manifests/lock, README and licences; never `apps/`, `openspec/`, `.github/`, local signing files or credentials.

### D5: Fix target, artifact and version contracts

- **Options considered**:
  - Host-only artifacts and independent app/plugin versions; a four-target matrix with one CLI/app version and independent axi version.
- **Choice**: build locked Release packages `cylinder-cli`, `cylinder-hub`, and `cylinder-axi` for the four targets in release-artifacts. GNU builds use Ubuntu 22.04 (glibc 2.35). macOS builds use `macos-26`; run the x86_64 smoke test on Intel or under Rosetta, failing if neither is available. Assert architecture with `file`/`lipo`. Package `cy`, `cy-bolt`, `cy-hub`, README/install notes and licences in each CLI tar. Build axi with `cy-axi bundle`; package its independent `axi-1.0.0-…` names. Add the source-only `cylinder-sdk-X.Y.Z.tar.gz` and `cylinder-macos-X.Y.Z-universal.dmg`.
- **Rationale**: names are deterministic, directly downloadable and satisfy `src/plugins/sources.rs::asset_matches`; direct axi URLs avoid the generic GitHub source's first-matching-asset ambiguity. `v` belongs only to the Git tag; crate/app marketing versions are `X.Y.Z`. Each manual iOS dispatch supplies a unique positive build number that overrides `CURRENT_PROJECT_VERSION` for that archive/upload and is recorded in its provenance.

### D6: Use separate local and public macOS signing paths

- **Options considered**:
  - Broaden `scripts/sign-macos.sh` until ad-hoc and release behavior share one mode; keep it unchanged and add a release-only script.
- **Choice**: retain the existing ad-hoc contributor script and add `scripts/release/sign-macos.sh` for a list of Mach-O files. It uses Developer ID Application, `--options runtime`, `--timestamp`, stable public identifiers, an ephemeral CI keychain when supplied, the existing system-dylib/entitlement checks, `codesign --verify --strict`, Team ID verification and per-binary hardening smoke checks. `scripts/release/notarize-macos.sh` submits exact-binary zips with team ASC API credentials, retains submission IDs/logs, staples only apps/DMGs, and assesses the results.
- **Rationale**: preserves the tested local path while making downloadable identity impossible to confuse with ad-hoc. A CSR-backed exportable Developer ID identity is required for headless codesign; cloud-only certificate private keys cannot be exported.

### D7: Make protected credentials explicit and ephemeral

- **Options considered**:
  - Repository secrets available to every job; protected environments scoped by external action.
- **Choice**: protected `release`, `homebrew`, `ios-testflight`, and `crates-io` environments. Secret names only: `MACOS_DEVELOPER_ID_P12`, `MACOS_DEVELOPER_ID_PASSWORD`, `APPLE_DISTRIBUTION_P12`, `APPLE_DISTRIBUTION_PASSWORD`, `ASC_KEY_ID`, `ASC_ISSUER_ID`, `ASC_PRIVATE_KEY`, `HOMEBREW_TAP_TOKEN`, and `CRATES_IO_TOKEN`. `APPLE_TEAM_ID` is a non-secret protected variable; APNs keys remain owner-only 0600 files on the hub, not GitHub release secrets. Import `.p12` values into a random temporary keychain, lock/remove it on exit, write `.p8` material to a mode-0600 temporary file, and scan logs/artifacts for accidental material.
- **Rationale**: least privilege and clean separation of notarization/upload, Apple distribution, tap updates, and crates publication. No credential value, team-specific export plist, personal review response, or local signing file enters the public repository.

### D8: Sign checksums keylessly and attest provenance

- **Options considered**:
  - SHA-256 only; a persistent minisign key; Sigstore keyless plus GitHub artifact attestations.
- **Choice**: after all artifacts are final, generate sorted relative-path `SHA256SUMS`, sign it with `cosign sign-blob` using GitHub OIDC (`id-token: write`) and upload `SHA256SUMS.sigstore.json`; use `actions/attest-build-provenance` for release artifacts. Document `cosign verify-blob` with expected certificate OIDC issuer and repository/workflow identity plus `gh attestation verify`.
- **Rationale**: provides publisher authentication/provenance without another persistent secret. Apple platform signatures remain independent and mandatory.

### D9: Orchestrate three workflows around rehearsing scripts

- **Options considered**:
  - Inline all release logic in one workflow; reusable scripts with separate tag/iOS/crates workflows.
- **Choice**:
  - `.github/workflows/release.yml`: protected tag → `preflight` → `rust-build` → `mac-sign` → `notarize-macos` → `plugin-and-source-artifacts` → `release` → `homebrew`.
  - `.github/workflows/ios-testflight.yml`: `workflow_dispatch` with exact tag and unique positive build number, protected approval, preflight, App Store archive/export/upload, internal TestFlight checks.
  - `.github/workflows/crates-publish.yml`: `workflow_dispatch` with exact version, protected approval, serial dry-run/publish stages and clean install checks.
- **Rationale**: separates desktop release from irreversible/external actions while allowing local rehearsal of signing/package/check scripts. The release workflow never submits App Store review or publishes crates. Homebrew runs only after all GitHub assets are available.

### D10: Distinguish tap formula and cask tokens

- **Options considered**:
  - Formula and cask both named `cylinder`; formula `cylinder-cli` and cask `cylinder`; submit to Homebrew core.
- **Choice**: owner-created `tolgaerdonmez/homebrew-cylinder`, formula `cylinder-cli`, cask `cylinder`. The formula selects target archive by OS/architecture, installs all three binaries mode 0755, and has no compile/self-update fallback. The cask installs `Cylinder.app` from the universal DMG. Update the tap in a second repository through `HOMEBREW_TAP_TOKEN`; test install/upgrade/uninstall before finishing.
- **Rationale**: unambiguous user commands and alignment with the root crate name; tap-first is the declared channel. No generic hub launch service is added until owner-key configuration is represented.

### D11: Add `appstore` without redefining Ad Hoc `release`

- **Options considered**:
  - Change existing iOS `release` from Ad Hoc to App Store; add a separate mode and upload script.
- **Choice**: add `appstore` to the iOS mode parser and `apps/scripts/ios-upload.sh`; Mac scripts reject it. Keep iOS `release` / export method `release-testing` for registered devices. `appstore` uses `method = app-store-connect`, `destination = upload`, Apple Distribution and explicit App Store provisioning-profile mappings for the three public iOS IDs, with `xcodebuild` authentication-key arguments. Reuse the landed push-entitlement fix; require `APPROVER_PUSH=YES` and production APNs in `check-bundle.sh`.
- **Rationale**: existing device-release semantics remain stable while public distribution gets an unambiguous, non-installing path. Explicit profile mappings prevent an Ad Hoc profile from slipping into an App Store export.

### D12: Use production app behavior with synthetic review infrastructure

- **Options considered**:
  - Debug fixtures shipped behind a review switch; owner's real hub; ephemeral `cy-hub serve --dev` plus `cy-hub dev box` at a dedicated HTTPS endpoint.
- **Choice**: the latter, with generated one-use demo owner/box/device keys, synthetic requests and no roster relationship to any real box. `apps/docs/app-store.md` contains the review checklist and a template for pairing/steps; actual endpoint, one-use pairing secret, support/privacy URLs and personal account answers are supplied only in App Store Connect by the owner. `docs/privacy.md` states actual data flows and push/Keychain behavior without invented compliance claims.
- **Rationale**: the reviewer uses the real signed protocol and shipping UI, while no review-only application behavior or private infrastructure is needed. Tear down the endpoint and revoke demo material after review.

### D13: Keep brand sources and release documentation in the repository

- **Options considered**:
  - Copy only two README PNGs; copy the complete public logo set and document its provenance; replace already integrated app catalogs again.
- **Choice**: copy the complete `final/logo/` set to `docs/assets/brand/`, add its brand README with original-artwork/tooling notes, use repository-relative `<picture>` sources in the root README, and leave the verified app icon/menu-bar catalogs unchanged. Add `docs/distribution.md` for users and `docs/release.md` for maintainers; update existing guide/app/signing pages in the groups that change their behavior.
- **Rationale**: supplies light/dark renders, marks, favicon/touch icon and provenance without redundant app-asset churn or external image dependencies. Documentation lands beside each implementation group rather than in a final documentation-only phase.

## File / Module Layout

### Naming, apps and contributor builds

- `Cargo.toml`, `Cargo.lock` (modified) - root `cylinder-cli`, `cy-bolt`, publish metadata/versioned dependencies/include.
- `src/bin/cy-priv.rs` → `src/bin/cy-bolt.rs` (renamed) - privileged helper entrypoint; `src/**` (modified) - public command/help/error invocations only.
- `tests/priv.rs`, `tests/priv_support/` (renamed to `bolt.rs`, `bolt_support/`) and other affected integration fixtures (modified) - canonical helper and compatibility coverage.
- `nix/package.nix`, `nix/module.nix`, `nix/tests/*.nix`, `flake.nix` comments (modified) - build `cylinder-cli`, install `cy-bolt`, preserve `services.cylinder` and narrow sudo.
- `apps/project.yml`, `apps/project.push.yml`, `apps/Config/*.xcconfig` (modified) - Cylinder targets/products and public defaults; generated ExportOptions stay ignored.
- `apps/Approver*` → `apps/Cylinder*` (renamed target folders), Info.plists/entitlements (modified) - public IDs, app group, pairing Keychain service and Cylinder display name; protocol URL scheme unchanged.
- `apps/scripts/xcodegen.sh` (new), `apps/scripts/gen.sh`, `apps/scripts/lib.sh` (modified) - verified local generator and `XCODEGEN` resolution.
- `apps/scripts/mac-build.sh`, `mac-install.sh`, `ios-install.sh`, `check-bundle.sh`, `check-identity.sh`, `check-install.sh` (modified) - public names/IDs, universal Mac output and mode validation.
- `apps/scripts/ios-upload.sh`, `apps/scripts/check-release.sh` (new) - App Store export/upload and negative/positive distribution checks.
- `.github/workflows/apps.yml` (modified) - no Nix; same contributor test entrypoint.
- `crates/cylinder-hub/src/main.rs`, `crates/cylinder-hub/tests/state_migration.rs` (new/modified) - default path and safe migration.

### Packaging and release

- `crates/*/Cargo.toml`, `plugins/axi/Cargo.toml`, per-package `LICENSE-APACHE`, `LICENSE-MIT`, README/include resources (modified/new) - ten publishable standalone packages.
- `scripts/release/package-rust.sh`, `sign-macos.sh`, `notarize-macos.sh`, `package-app.sh`, `package-sources.sh`, `check-artifacts.sh`, `check-packages.sh`, `publish-crates.sh` (new) - locally rehearsable release stages.
- `scripts/release/test-release.sh` (new) - artifact/name/checksum/manifest negative tests.
- `.github/workflows/release.yml`, `ios-testflight.yml`, `crates-publish.yml` (new) - protected orchestration.
- `README.md`, `docs/guide.md`, `docs/distribution.md`, `docs/release.md`, `docs/privacy.md`, `apps/README.md`, `apps/docs/signing.md`, `apps/docs/manual-checks.md`, `apps/docs/app-store.md`, `crates/cylinder-hub/README.md` (modified/new) - install/update/verify, migration, credentials by name, App Review and privacy guidance.
- `docs/assets/brand/` (new) - finalized logo renders/marks/favicon/touch icon and provenance README; existing app catalogs unchanged.
- `openspec/changes/approval-apps/proposal.md` (modified) - replace the stale Nix/XcodeGen and release-out-of-scope assumptions with pointers to this change once implementation lands.

## Data & Migrations

1. **Source prerequisite**: merge the four named dependencies and require green CI. Rebase the implementation branch; do not carry their patches in this change.
2. **Rust/Nix helper**: install `cy-bolt` and invoke it together in one release. NixOS upgrades are atomic; plain-Linux/SSH upgrade instructions install `cy-bolt` before switching the matching `cy`. No old privileged alias or setuid bit. Roll back the matching CLI/helper pair together.
3. **Apps**: changing team/prefix/service/app group intentionally starts unpaired. Tell users to remove/close the development app, install Cylinder, and pair again. Do not read/copy/delete the old pairing Keychain item automatically. Public same-identity upgrades retain pairing.
4. **Hub**: with the service stopped, the first renamed default-path start performs the guarded rename described in D2. Update launchd label/plist/log examples and APNs key paths. Both directories present is a manual conflict; explicit `--dir` is untouched. Roll back only while stopped and only if the legacy destination is absent.
5. **Crates**: manifests gain registry versions without changing workspace source resolution. crates.io versions cannot be deleted; recovery is a corrective new release or owner-approved yank, never force replacement.
6. **GitHub/Homebrew**: create a new tag/release for corrections; never overwrite signed assets or silently rewrite a tap formula to different bytes. Homebrew downgrade/upgrade behavior is recorded in release notes.
7. **iOS**: supply a larger `CURRENT_PROJECT_VERSION` override at every upload even when marketing version is unchanged; record the input in workflow/ASC evidence rather than moving the desktop `vX.Y.Z` tag. TestFlight/App Store upgrades keep public identity; downgrades/other-team installs pair again. App Store submission/review remains manually reversible until release, but uploaded build numbers are not reused.

## Build Steps

1. **Rebase and release guardrails**: confirm the four dependencies are merged/green; add owner-created protected environments/tag ruleset documentation, secret-name templates with no values, full-history/source secret scanning and dependency audit configuration. Done when CI can prove the exact tagged SHA and no secret is required for preflight.
2. **Rename Rust and Nix**: rename the root package/helper and all public invocations/docs/tests; update Nix package/module and VM assertions. Done when workspace tests and NixOS privilege tests pass and no current `cy-priv` surface remains.
3. **Rename apps and migrate services**: rename Xcode targets/products/identifiers/plists/entitlements, add guarded hub state move and launchd migration, update migration docs. Done with app/check/hub tests and explicit old-development/public-upgrade checks.
4. **Integrate public brand**: move the complete logo set, add README picture/provenance, verify light/dark paths and confirm existing app catalogs still match the brand source.
5. **Remove Nix from app builds**: add verified XcodeGen cache/override and no-Nix `apps.yml`; document Apple/Rust tool requirements and retain local ad-hoc CLI signing. Done by a no-Nix fresh-clone app test and app CI run.
6. **Prepare crate packages**: update all ten manifests/licences/includes; add package checker. Done when package lists/normalized manifests are clean, workspace tests pass, and independent crates dry-run; dependent dry-runs are rehearsed serially in the publication workflow.
7. **Assemble unsigned artifacts**: implement four-target locked builds, smoke/conformance checks, CLI/axi/SDK archives, version/tag assertions and checksum-manifest logic. Done when every unsigned artifact passes content/name/architecture tests before any credential is used.
8. **Rehearse Apple signing**: **OWNER** creates CSR-backed Developer ID and team ASC API key plus protected secrets; implement release signing/notarization/DMG scripts. **OWNER-ASSISTED** run a local signed rehearsal and SIP/quarantine/Keychain matrix. Done only with Accepted notary results and recorded trust behavior.
9. **Publish desktop channels**: add `release.yml`, Sigstore signature/attestation and tap update; **OWNER** creates tap/token and approves release. Done with a real tagged GitHub Release, independent verification, and Homebrew install/upgrade/uninstall checks.
10. **Publish iOS through TestFlight/App Store**: **OWNER** creates Apple Distribution identity, IDs/group/profiles/app record/production APNs key; implement `appstore` and manual workflow; validate internal/external TestFlight and production push; prepare review demo/metadata; **OWNER** submits to App Review and releases after approval.
11. **Publish crates manually**: **OWNER** creates least-scope crates token and approves the manual run; execute the five serial stages with dry-runs/index waits and clean-CARGO_HOME installs. Done when all ten packages and documented binaries resolve from crates.io without the checkout.
12. **Run integrated verification**: execute every command/manual gate below on the final tagged commit, update tasks only with evidence, and run strict OpenSpec validation. No additional feature/docs work belongs here.

## Test Plan

Each row covers every scenario of its named requirement. Automated tests run on the final clean `main`; owner/manual evidence is attached to the release run rather than simulated.

| Spec requirement / scenarios | Automated coverage | Explicit manual/external check |
|---|---|---|
| public-naming: Public names / Inspect a release installation | `scripts/release/check-artifacts.sh`; package/bin/app assertions in `tests/bolt.rs`, `apps/scripts/check-identity.sh` | Inspect release page/app display name and allowlisted `rg` result for old names |
| public-naming: Public identifiers / Inspect built apps and service configuration | `apps/scripts/check-identity.sh`, `check-bundle.sh --self-test`, `check-release.sh` | Inspect embedded App Store/Developer ID profiles and launchd plist |
| public-naming: Linux privilege boundary / Evaluate and exercise module | `cargo test --test bolt`; `nix build .#checks.x86_64-linux.linux-priv` and `.worker-not-orchestrator` | Confirm release tar modes with `tar -tvf` |
| public-naming: Development app identities / Replace a development app; Upgrade a public app | Keychain/app-group fixtures in `check-bundle.sh` and app package tests | Paired dev→public and public→public installs in `apps/docs/manual-checks.md` |
| public-naming: Hub state / Upgrade an existing hub; Both state directories exist | `cargo test -p cylinder-hub --test state_migration` covering legacy, new, both, explicit `--dir`, XDG/HOME and failure rollback | Stop/start real launchd service and verify roster/request continuity |
| public-naming: Protocol compatibility / Run existing protocol fixtures | `cargo test -p cylinder-approval`; `cargo test --test old_version`; Swift vector/link tests | None |
| public-naming: Brand / Read README in either appearance | Asset/path checker in `scripts/release/test-release.sh`; byte comparison of app catalogs | Render GitHub README in light and dark appearance |
| contributor-app-builds: Fresh clone / Nix unavailable | `env PATH=/usr/bin:/bin:/usr/sbin:/sbin apps/scripts/test.sh` with empty cache on first run and offline cached second run | `apps.yml` on a clean GitHub macOS runner |
| contributor-app-builds: XcodeGen / Cached generator; Corrupt download; Unsupported override | `apps/scripts/xcodegen.sh --self-test` with local fixture archives, corrupt bytes, incomplete cache and fake versioned executables | Verify the real first-party archive digest once during implementation |
| contributor-app-builds: App CI / Inspect and run app CI | Workflow lint plus `apps/scripts/test.sh` | Apps workflow log has cached local path and no Nix invocation |
| contributor-app-builds: Local ad-hoc signing / Sign a contributor build | Existing `tests/codehash.rs` and `scripts/sign-macos.sh` checks | On SIP-enabled Mac, `cy doctor --offline` reports hardened |
| contributor-app-builds: Missing tools / XcodeGen cannot be obtained | Downloader failure/override self-tests assert nonzero, message and unchanged project | Fresh contributor follows `apps/README.md` prerequisites |
| release-artifacts: Tag/version / Version mismatch; Preflight failure | `scripts/release/test-release.sh` mismatched tag/build number and injected failing gate; workflow dry-run on nonpublishing ref | Confirm no external release/upload jobs start after failure |
| release-artifacts: CLI archives / Inspect CLI matrix | Matrix smoke tests, archive checker, `ldd --version` baseline | Intel/Rosetta execution evidence if not native in CI |
| release-artifacts: Plugin/source archives / Inspect source archive; Install axi direct URL | `tests/plugin_sources.rs`, `tests/plugin_cli.rs`, plugin conformance, source/archive checker | None |
| release-artifacts: macOS signing / Inspect signatures; Bare CLI notarization | `sign-macos.sh` checks, `check-artifacts.sh`, forbidden entitlement/dylib negative fixtures | Accepted notary submissions and retained IDs; no staple command on CLI/zip |
| release-artifacts: Integrity / Verify downloaded artifact | Tampered asset and wrong-identity negative tests in `test-release.sh` | `cosign verify-blob` and `gh attestation verify` against public release |
| release-artifacts: GitHub Releases / Inspect published release | Release asset manifest comparison and immutable-tag workflow assertions | Compare public release page with tested manifest |
| release-artifacts: Homebrew / Install and update from tap | Formula/cask audit and container/runner smoke tests where available | macOS arm64/Intel and Linux x86_64/aarch64 install/upgrade/uninstall on available systems |
| release-artifacts: Real macOS trust / Fresh quarantined install and upgrade | Existing codehash tests | SIP-enabled fresh-download, Gatekeeper, first/upgrade/downgrade/trust matrix |
| release-artifacts: Updates / Read update instructions | Documentation link/channel checker in `test-release.sh` | Follow one update per declared channel; verify no self-update/undeclared fallback |
| crate-publishing: Complete packages / Inspect every package | `scripts/release/check-packages.sh`, `cargo package --list`, normalized manifest review, workspace tests | Inspect package web metadata after publication |
| crate-publishing: Serial order / Publish a release | Workflow graph test plus dry-run/index wait failure injection with no publish credentials | Live serial publish stops on first real failure; stage logs prove order |
| crate-publishing: Owner approval / A release tag is created | Workflow trigger/permissions assertions | Confirm tag-only run has no crates publication; manually approve protected run |
| crate-publishing: Cargo install / Clean Cargo home; macOS unsigned then signed | Post-publish `cargo +1.99.1 install --locked` with empty `CARGO_HOME`/root; local hardening tests | Run documented macOS post-install signing commands |
| apple-app-distribution: Universal DMG / Inspect and mount; Fresh download | `lipo`, `codesign`, `stapler`, `spctl`, DMG mount/content checks in `package-app.sh` | Finder and cask quarantined installs on SIP-enabled Mac |
| apple-app-distribution: App Store mode / Two exports; appstore for macOS | `check-release.sh` export-options/profile entitlement fixtures and Mac rejection test | Inspect actual Ad Hoc and App Store signed exports |
| apple-app-distribution: TestFlight / Release pipeline; Approved upload | Workflow trigger tests assert tag-only has no iOS job; build-number/preflight failure tests | Protected manual dispatch, ASC processing, internal then external TestFlight |
| apple-app-distribution: Production push / Closed TestFlight app | Existing hub/app push tests plus `check-release.sh` production checks | Real closed-device TestFlight alert/extension/tap test after push fix |
| apple-app-distribution: App Review / Reviewer completes loop | Synthetic hub/box integration tests and metadata lint (no secrets/placeholders in public claims) | Owner/rehearsal tester follows review notes from clean device; owner supplies ASC content |
| apple-app-distribution: Public upgrades / TestFlight to App Store | App identity tests | Paired TestFlight→App Store upgrade and other-team/downgrade pair-again checks |

## Verification

### Repository and naming

- `npx -y @fission-ai/openspec@1.14.3 validate public-distribution --strict` and `... validate --all --strict` - valid.
- `cargo fmt --check`; `cargo clippy --all-targets -- -D warnings`; `cargo test --workspace` - all pass with root `cylinder-cli` and no stale package invocation.
- `rg -n 'cy-priv|Cylinder Approver|dev\.cylinder\.local' --glob '!openspec/changes/public-distribution/**' .` - matches only reviewed migration/compatibility fixtures and historical OpenSpec records, never a current command/default.
- `apps/scripts/test.sh`; `apps/scripts/check-release.sh --self-test`; `apps/scripts/xcodegen.sh --self-test` - pass without Nix.
- `nix build .#default`; `nix build .#checks.x86_64-linux.linux-priv`; `nix build .#checks.x86_64-linux.worker-not-orchestrator` on their supported systems - pass; `stat`/`tar` show `cy-bolt` mode 0755 and sudo accepts no arguments only.

### Packages and artifacts

- `for p in cylinder-approval cylinder-core-macros cylinder-plugin-sdk cylinder-sys cylinder-core cylinder-hub cylinder-axi cylinder-plugin-host cylinder-plugin-conformance cylinder-cli; do cargo package -p "$p" --list; done` - every required file present, no excluded/private files.
- `scripts/release/check-packages.sh` - normalized internal dependencies all have versions, publication is enabled, both licences and metadata exist.
- `scripts/release/test-release.sh` - artifact names/content/version mismatch/tamper/wrong-identity tests pass.
- For each target: `cy --version`, `cy-bolt` help/invocation smoke as appropriate without privilege, `cy-hub --help`, `cy doctor --offline` with temporary state/config, `file`/`lipo` architecture, and axi install/conformance - expected success and exact target.
- GNU Linux: `ldd --version` on the Ubuntu 22.04 builder is 2.35 and binaries do not require a newer glibc symbol version.

### Apple release evidence

- `codesign --verify --strict --verbose=2 <each Mach-O>`; entitlements and `otool -L` checks; `lipo -info Cylinder.app/Contents/MacOS/Cylinder` contains `x86_64 arm64`.
- `xcrun notarytool history --key … --key-id … --issuer …` (credentials supplied only by environment) shows each recorded submission `Accepted`; CLI/zip has no staple attempt.
- `xcrun stapler validate Cylinder.app`; `xcrun stapler validate cylinder-macos-X.Y.Z-universal.dmg`; `spctl --assess --type execute Cylinder.app`; `spctl --assess --type open --context context:primary-signature <DMG>` - pass.
- On SIP-enabled Macs, fresh quarantined CLI/app/plugin installs pass Gatekeeper/hardening; the documented Keychain install/upgrade/downgrade/trust matrix matches observed behavior.
- `apps/scripts/ios-upload.sh --dry-run appstore` shows `app-store-connect`, upload destination, three App Store profiles and production push; real ASC processing succeeds and a closed TestFlight device receives/opens a synthetic request.

### Publication channels

- `shasum -a 256 -c SHA256SUMS`; `cosign verify-blob --bundle SHA256SUMS.sigstore.json --certificate-oidc-issuer https://token.actions.githubusercontent.com --certificate-identity <expected protected workflow identity> SHA256SUMS`; `gh attestation verify <asset> --repo tolgaerdonmez/cylinder` - all pass; modified bytes/wrong identity fail.
- `brew audit --strict Formula/cylinder-cli.rb`; `brew audit --strict --cask Casks/cylinder.rb`; fresh install/upgrade/uninstall on supported available systems - all pass with release checksums.
- `CRATES_IO_TOKEN` is present only in the protected manual job; each `cargo publish --dry-run -p <crate>` precedes its real publish in D4 order. Empty-Cargo-home installs of `cylinder-cli`, `cylinder-hub`, `cylinder-axi`, and `cylinder-plugin-conformance` succeed from the registry.
- App Review notes are rehearsed from a clean device against the synthetic demo hub; no real user data or authority is reachable. TestFlight internal/external and App Store approval evidence is recorded before public release.
