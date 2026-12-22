# Spec Delta

## Purpose

How both approver apps are built, signed, installed and updated from the command line, with the signing identity kept out of the repository and the built app protected against tampering.

## ADDED Requirements

### Requirement: Everything builds from the command line
The repository SHALL provide scripts that run the package tests, build the Mac app and build the iOS app without opening Xcode, and the tests and an unsigned compile of every target SHALL work on a fresh clone with no signing configuration.

#### Scenario: Fresh clone
- **WHEN** `apps/scripts/test.sh` runs on a fresh clone
- **THEN** the package tests pass and the iOS and macOS targets compile unsigned

### Requirement: Signing identity is local
The team identifier, organisation name, bundle identifier prefix, device identifier and notarization profile name SHALL be read from one local file that git ignores, and SHALL NOT appear in any committed file. A check script SHALL fail when a committed file under `apps/` sets a development team or names a provisioning profile.

#### Scenario: Identity committed by mistake
- **WHEN** a committed project file sets a development team
- **THEN** the identity check fails and names the file

#### Scenario: No local file
- **WHEN** a signed build is requested and the local file is missing
- **THEN** the script stops and names the example file to copy

### Requirement: Three signing modes from the same source
The build SHALL support `adhoc` (Mac only, no Apple account), `personal` (a free personal team) and `team` (a paid team: Developer ID on the Mac, development or distribution signing on iOS), chosen in the local file, with no source change between them. The running app SHALL choose its key storage from what its signature allows: the data protection keychain when the build has a keychain access group, otherwise a Keychain item that trusts only this build.

#### Scenario: Ad hoc Mac build
- **WHEN** the Mac app is built in `adhoc` mode and paired
- **THEN** its keys are in a Keychain item whose access list names only this build

#### Scenario: Team build
- **WHEN** the Mac or iOS app is built in `team` mode and paired
- **THEN** its keys are in the data protection keychain under the team's access group

### Requirement: Release builds are hardened
A release Mac build SHALL be signed with the hardened runtime and SHALL carry no entitlement that allows debugging, loading unsigned libraries or loader environment variables. The build script SHALL verify this after signing and fail otherwise. The apps SHALL load no web content and SHALL read nothing that changes a decision screen or a pinned key from a file or a preferences domain.

#### Scenario: Debug entitlement present
- **WHEN** a release build carries `get-task-allow`
- **THEN** the build script fails and names the entitlement

### Requirement: Install on the Mac and the iPhone from the command line
The scripts SHALL install the Mac app and install and start the iOS app on a paired iPhone, and SHALL stop with a message naming the step whenever the owner must act (unlock the phone, trust the developer, sign in to Xcode, allow a profile).

#### Scenario: iPhone locked
- **WHEN** the iPhone is locked during install
- **THEN** the script exits non-zero and says to unlock the phone and run it again

### Requirement: Notarized Mac builds in team mode
In `team` mode the Mac build script SHALL notarize the app with the stored notarization profile, staple the ticket, and verify that Gatekeeper accepts the result.

#### Scenario: Notarization check
- **WHEN** a `team` Mac build finishes
- **THEN** `stapler validate` and the Gatekeeper assessment both succeed

### Requirement: Updates keep keys; a team change means pairing again
Replacing an app with a newer build of the same team and bundle prefix SHALL keep its keys and pairing. A build under another team or prefix SHALL start unpaired and say that it must be paired again, with no source change needed for the move.

#### Scenario: Move to another team
- **WHEN** the local file names another team and prefix and the app is rebuilt and installed
- **THEN** the app starts unpaired, explains why, and pairs as a new device under the same name
