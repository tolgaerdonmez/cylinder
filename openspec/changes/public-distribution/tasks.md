# Tasks

## 1. Clean baseline and release guardrails

- [ ] 1.1 Rebase the implementation branch only after PR 44 (`plugin-kinds`), `decision-undo`, `apps-undo`, and the real-device `push-entitlement` fix are merged; verify `git log` contains their merge commits and the full required CI is green on the rebased SHA
- [ ] 1.2 **OWNER:** create protected `release`, `homebrew`, `ios-testflight`, and `crates-io` environments and a `v*` tag ruleset; verify an unapproved test dispatch cannot read protected secrets or publish
- [ ] 1.3 Add preflight version/SHA checks, gitleaks source/history scanning, `cargo deny check`, and `cargo audit` to the release tooling; verify injected version mismatch, secret fixture, and failing audit each stop before any signing/upload job

## 2. Rust and Nix public naming

- [ ] 2.1 Rename the root package to `cylinder-cli` and `src/bin/cy-priv.rs`/public invocations to `cy-bolt`, updating Cargo lock, CLI help/errors and tests; verify `cargo test --workspace` passes and `cargo build --locked --package cylinder-cli --bins` produces exactly `cy` and `cy-bolt`
- [ ] 2.2 Update `nix/package.nix`, `nix/module.nix`, flake comments and NixOS fixtures for `cylinder-cli`/`cy-bolt` while retaining `services.cylinder`; verify both NixOS checks pass and `stat` plus sudo negative tests prove 0755, no setuid, stable path and no arguments
- [ ] 2.3 Update current Rust/Nix/SSH documentation for the matched CLI/helper upgrade and rollback; verify an allowlisted `rg` finds `cy-priv` only in migration notes, historical records or compatibility fixtures

## 3. Apple identities and state migration

- [ ] 3.1 Rename the Xcode project, app targets/products and target folders to the Cylinder names while retaining the shared kit and protocol scheme; verify unsigned Mac/iOS compiles produce `Cylinder.app` and existing pairing/link vector tests pass
- [ ] 3.2 Set the four public bundle IDs, app group, apps' pairing Keychain service and public signing defaults in project/plists/entitlements; verify `check-identity.sh`, `check-bundle.sh --self-test`, and signed-profile inspection accept exactly the public values and reject the old development prefix
- [ ] 3.3 Implement the guarded default hub move to `$XDG_STATE_HOME/cylinder/hub`/`~/.local/state/cylinder/hub` in `crates/cylinder-hub`; verify `cargo test -p cylinder-hub --test state_migration` covers legacy-only, both-present, explicit `--dir`, XDG/HOME and failed-move rollback
- [ ] 3.4 Update launchd label/plist/log/APNs paths and app/hub migration guides; verify a real stopped-service upgrade preserves hub state, an old development app starts unpaired without reading old keys, and a same-public-identity upgrade retains pairing

## 4. Public brand

- [ ] 4.1 Move the complete finalized `logo/` set into `docs/assets/brand/` with its provenance/licence README; verify light/dark PNGs, marks, favicon and touch icon exist and the already integrated app icon/menu-bar catalogs still byte-match their finalized sources
- [ ] 4.2 Add the repository-relative light/dark `<picture>` README header with alternative text; verify the asset/link checker passes and GitHub renders the correct image in both appearances with no external image request

## 5. Contributor builds without Nix

- [ ] 5.1 Add `apps/scripts/xcodegen.sh` with the pinned 2.44.1 URL/SHA-256, complete-resource atomic cache under `apps/build/tools`, exact-version `XCODEGEN` override and self-tests; verify corrupt downloads, unsupported overrides and incomplete caches fail before execution and the valid cache works offline
- [ ] 5.2 Route `gen.sh`/shared build scripts through the repository-local generator and remove `nix_tool`; verify a fresh-clone `env PATH=/usr/bin:/bin:/usr/sbin:/sbin apps/scripts/test.sh` passes with no `nix` available and no signing configuration
- [ ] 5.3 Remove Nix setup/invocation from `.github/workflows/apps.yml` and document Xcode/iOS SDK, Rust and local tool requirements in `apps/README.md`; verify the app CI log shows the local generator and all package/check/unsigned stages green
- [ ] 5.4 Keep `scripts/sign-macos.sh` explicitly ad-hoc and update its `cylinder-cli` build invocation and contributor signing docs; verify a cargo-built `cy` passes the script/hardening checks on a SIP-enabled Mac and is never described as notarized

## 6. crates.io package preparation

- [ ] 6.1 Enable publication and add metadata plus compatible versions to every internal path dependency in all ten manifests, retaining `cylinder-axi` 1.0.0 and SDK 0.1.0; verify normalized manifests contain no path-only registry dependency
- [ ] 6.2 Add narrow per-crate include lists and both licence notices to every publishable package; verify `cargo package --list` includes required source/resources/README/licences and excludes apps, OpenSpec, workflows, signing locals and credentials
- [ ] 6.3 Add `scripts/release/check-packages.sh` and document the five publish stages; verify the checker/workspace tests pass and independent packages dry-run, with dependent dry-runs explicitly deferred to their serial registry-available stage rather than skipped silently

## 7. Unsigned release assembly

- [ ] 7.1 Implement locked four-target `cylinder-cli`/`cylinder-hub`/`cylinder-axi` builds and CLI archive packaging; verify every archive has the exact name, licences/notes, 0755 binaries, target architecture, version/offline-doctor smoke results, and GNU glibc 2.35 compatibility
- [ ] 7.2 Implement per-platform `cy-axi bundle` archives and the source-only SDK/`office-hours` archive; verify direct-URL install/conformance passes for each available target, `tests/plugin_sources.rs` accepts every axi name, and no conformance/deployment sample enters the source archive
- [ ] 7.3 Implement sorted `SHA256SUMS` generation and artifact contract checks in `scripts/release/test-release.sh`; verify wrong tag/app/CLI versions, reused iOS build numbers, wrong architecture/mode, extra assets and modified bytes all fail before signing

## 8. Apple signing and local release rehearsal

- [ ] 8.1 **OWNER:** create the CSR-backed exportable Developer ID Application identity and team App Store Connect API key, then store only their values in the protected release environment; verify a non-logging CI credential check sees the expected identity/team and no credential file is tracked
- [ ] 8.2 Add `scripts/release/sign-macos.sh` with ephemeral-keychain support, timestamped hardened Developer ID signatures and all entitlement/Team ID/dylib/architecture checks; verify negative ad-hoc/debug-entitlement/non-system-dylib fixtures fail and every release Mach-O verifies
- [ ] 8.3 Add idempotent `scripts/release/notarize-macos.sh` for exact-binary CLI/plugin zips with saved submission IDs/logs; verify Apple returns Accepted and the command log contains no attempt to staple a bare executable or zip
- [ ] 8.4 Extend Mac release packaging for a universal Cylinder.app and signed DMG with `/Applications` link, app then DMG notarization/stapling; verify `lipo`, `codesign`, `stapler`, `spctl`, mounted-DMG contents and fresh quarantined launch all pass
- [ ] 8.5 **OWNER-ASSISTED:** run the SIP-enabled first-install, same-team upgrade, downgrade/replacement, `cy keychain trust`, and app pairing matrix; verify `docs/distribution.md` and `apps/docs/manual-checks.md` record the observed behavior with no unverified prompt-free-update promise

## 9. GitHub Releases and Homebrew

- [ ] 9.1 Add `release.yml` with `preflight`, matrix `rust-build`, `mac-sign`, `notarize-macos`, `plugin-and-source-artifacts`, `release`, and ordered `homebrew`; verify workflow tests and a nonpublishing rehearsal stop all publication after any failed dependency
- [ ] 9.2 Add keyless Sigstore signing of `SHA256SUMS` and GitHub build provenance with least workflow permissions; verify public `cosign verify-blob`/`gh attestation verify` instructions pass for final assets and fail for tampering or the wrong workflow identity
- [ ] 9.3 **OWNER:** create `tolgaerdonmez/homebrew-cylinder` and its least-scope tap token; add formula `cylinder-cli` and cask `cylinder` plus install/verify/update documentation; verify `brew audit --strict` and fresh install/upgrade/uninstall use released checksums without compiling
- [ ] 9.4 **OWNER-APPROVED:** run the protected `vX.Y.Z` desktop release and tap update; verify the immutable GitHub Release contains every CLI/axi/SDK/DMG/checksum/signature asset and the tap installs those exact bytes on each available macOS/Linux architecture

## 10. iOS TestFlight and App Store

- [ ] 10.1 **OWNER:** create the exportable Apple Distribution identity, public app/group IDs, three App Store profiles, app record and production APNs key; verify profile bundle IDs/capabilities match the repo checks and the APNs key exists only as an owner-only 0600 hub file
- [ ] 10.2 Add iOS-only `appstore` and `apps/scripts/ios-upload.sh` while preserving Ad Hoc `release`; verify `check-release.sh --self-test` distinguishes `release-testing` from `app-store-connect`, rejects debugging/non-production push/wrong profiles, and Mac `appstore` exits before archiving
- [ ] 10.3 Add manually dispatched `ios-testflight.yml` with exact-tag and unique-positive-build-number inputs plus preflight/protected approval; verify tag-only desktop release performs no iOS upload, reuse fails before signing, an approved dispatch uploads one app/widget/extension IPA with the supplied effective `CURRENT_PROJECT_VERSION`, and App Store Connect processing succeeds
- [ ] 10.4 Validate internal then external TestFlight and production push using the landed entitlement fix; verify a closed real device receives the alert, authenticated extension replacement and tap-to-open behavior, and TestFlight/public-identity upgrades retain pairing
- [ ] 10.5 Add `docs/privacy.md` and `apps/docs/app-store.md` with accurate metadata/privacy/encryption/purpose/screenshot checklists and the ephemeral synthetic-hub review procedure; verify a clean-device rehearsal pairs and decides synthetic requests with no real box, credential, Tailnet or customer data
- [ ] 10.6 **OWNER:** supply final support/privacy/marketing/review content, run external beta review, submit App Store review after TestFlight evidence, and release only after approval; verify the public listing uses `com.tolgaerdonmez.cylinder` and TestFlight→App Store upgrade preserves pairing

## 11. Manual crates.io publication

- [ ] 11.1 Add `crates-publish.yml` and `scripts/release/publish-crates.sh` implementing the five serial stages, per-crate dry-run, registry-index wait and stop-on-first-failure; verify injected dry-run/index/ownership failures publish nothing in later stages and tag workflows have no crates permission/token
- [ ] 11.2 **OWNER:** create the scoped `CRATES_IO_TOKEN` and confirm ownership/availability of all ten names immediately before dispatch; verify the token exists only in the protected `crates-io` environment and the workflow requires manual approval
- [ ] 11.3 **OWNER-APPROVED:** publish the ten crates serially at their declared versions; verify each live registry page resolves its already published dependencies and any accidental version is handled only by a corrective new version or separate owner-approved yank
- [ ] 11.4 Install `cylinder-cli`, `cylinder-hub`, `cylinder-axi`, and `cylinder-plugin-conformance` with empty `CARGO_HOME`/install roots and run their version/smoke checks; verify `docs/distribution.md` documents source compilation, `--bin cy`, independent axi versioning and macOS post-install signing

## 12. Final integration checks

- [ ] 12.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`, no-Nix `apps/scripts/test.sh`, Nix package/NixOS checks, and package/artifact self-tests on the final tagged SHA; verify every command passes and no task was marked complete without its evidence
- [ ] 12.2 Recheck public GitHub/Homebrew/crates/TestFlight/App Store artifacts against the final SHA, checksums, signatures, provenance, identities and upgrade evidence; verify no secret/personal review data is in git, artifacts or logs
- [ ] 12.3 Run `npx -y @fission-ai/openspec@1.14.3 validate public-distribution --strict` and `npx -y @fission-ai/openspec@1.14.3 validate --all --strict`; verify both report valid and leave the change unarchived until implementation merges
