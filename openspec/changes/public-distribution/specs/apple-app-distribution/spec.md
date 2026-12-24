# Spec Delta

## Purpose

Defines the public Mac app download and the separate iOS path from distribution signing through TestFlight and App Store review.

## ADDED Requirements

### Requirement: The Mac app ships as a universal notarized DMG
The public macOS artifact SHALL be a signed universal DMG containing **Cylinder.app** and an `/Applications` link. The app and every nested Mach-O SHALL contain arm64 and x86_64 slices where applicable, use Developer ID Application with hardened runtime, and the app and DMG SHALL be notarized, stapled and Gatekeeper-assessed. macOS distribution SHALL use GitHub Releases and the `cylinder` Homebrew cask, not the Mac App Store.

#### Scenario: Inspect and mount the DMG
- **WHEN** architecture, signature, notarization and staple checks run and the DMG is mounted
- **THEN** it contains the correctly identified universal Cylinder.app and Applications link, and all assessments succeed

#### Scenario: Install from a fresh download
- **WHEN** a user installs the quarantined DMG through Finder or installs the cask
- **THEN** the same Cylinder.app opens without a Gatekeeper bypass and pairs under the public macOS identifier

### Requirement: App Store distribution is distinct from Ad Hoc release
The iOS build SHALL retain `release` as its registered-device Ad Hoc mode and add a separate `appstore` mode using Apple Distribution and App Store profiles for the app, widget and notification extension. `appstore` SHALL export/upload through App Store Connect rather than install an IPA on a device, SHALL require push with the production environment, and SHALL NOT use ad-hoc signing. The Mac SHALL reject `appstore` as an iOS-only mode.

#### Scenario: Inspect the two distribution exports
- **WHEN** iOS `release` and `appstore` exports are inspected
- **THEN** the first remains Ad Hoc and the second uses App Store distribution profiles, Apple Distribution, no debugging entitlement and `aps-environment = production`

#### Scenario: Select appstore for macOS
- **WHEN** the Mac build is asked to use `appstore`
- **THEN** it stops with an iOS-only mode error before archiving

### Requirement: TestFlight precedes public App Store release
The owner SHALL create the App Store Connect record for `com.tolgaerdonmez.cylinder`. A manually dispatched, protected-environment iOS workflow SHALL archive and upload the selected tested tag to TestFlight; a release tag alone SHALL NOT upload iOS or submit App Store review. Internal testing SHALL precede external beta review, and the owner SHALL submit for App Store review only after TestFlight validation and required beta/review approvals.

#### Scenario: Run the release pipeline
- **WHEN** the macOS/Linux GitHub Release workflow completes without a separate approved iOS dispatch
- **THEN** no TestFlight build or App Store submission occurs

#### Scenario: Approve an iOS upload
- **WHEN** the selected tag passes preflight and the protected iOS environment is approved
- **THEN** one IPA containing the app, widget and notification extension uploads to the matching app record for TestFlight, with its build number and processing result recorded

### Requirement: Production push is proven before submission
The real-device push-entitlement fix SHALL be merged and validated before App Store packaging. TestFlight and App Store builds SHALL carry the production APNs entitlement and App Store profiles for all three iOS bundle IDs, and the review/test hub SHALL be configured with an owner-created production APNs key held outside the repository with owner-only permissions.

#### Scenario: A closed TestFlight app receives a request
- **WHEN** a synthetic request becomes pending while the TestFlight app is closed and production push is configured
- **THEN** the device receives the alert, the extension replaces it only after authenticated retrieval, and tapping opens that request without deciding it

### Requirement: App Review can use a synthetic hub without private infrastructure
The review package SHALL include accurate metadata, privacy and encryption-export answers, purpose strings, screenshots, support/privacy URLs, and review steps using an ephemeral demo hub and synthetic signed requests. The demo SHALL require no real cylinder box, owner key, personal credential, repository, Tailnet or customer data, and SHALL add no hidden review-only behavior to the app. The owner SHALL supply the public submission content and keep the demo available through review.

#### Scenario: Reviewer completes the documented loop
- **WHEN** an App Review tester follows the supplied demo pairing link and instructions on a device with no other cylinder setup
- **THEN** the tester can pair, inspect a synthetic request, approve or deny it, and observe the signed outcome without access to any real user system

### Requirement: Public app upgrades preserve the new identity
Upgrades between TestFlight builds and from TestFlight to the App Store build SHALL retain pairing when team and public identifiers are unchanged. Downgrades or replacement by another team/identifier SHALL follow the explicit pair-again behavior rather than weakening Keychain/app-group checks.

#### Scenario: Move from TestFlight to App Store
- **WHEN** a paired TestFlight app is replaced by the App Store build with the same team and public identifiers
- **THEN** its pairing and keys remain usable and no migration prompt is needed
