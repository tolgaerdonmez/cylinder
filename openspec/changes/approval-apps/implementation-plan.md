# Implementation Plan

Read with proposal.md, design.md and the seven delta specs. The protocol is the contract of the `remote-approval` change (version 1.9); nothing here redefines it.
All agent times are for AI coding agents. What needs the owner is listed separately in "Owner steps".

## Technical Decisions

### D1: UI framework

- **Options considered**:
  - SwiftUI on both platforms, AppKit and UIKit only where SwiftUI has no API - gets the Liquid Glass components by using standard views; a few bridges (QR scanner, activation policy).
  - UIKit and AppKit - full control, twice the view code, glass adoption by hand.
  - One Mac Catalyst app - one target, but a menu bar item and a panel are not Catalyst features.
- **Choice**: SwiftUI, Swift 6 language mode, tools version 6.2.
- **Rationale**: the owner asked for native iOS with Liquid Glass "properly"; `approver-appearance` requires system components to carry the glass.

### D2: Package shape

- **Options considered**:
  - One package with six library targets (`ApprovalProtocol`, `ApprovalKeys`, `HubClient`, `ApproverCore`, `ApproverUI`, `FakeHub`) and one executable (`fake-hub`) - clear ownership per directory, dependencies enforced by the compiler.
  - One target - simpler manifest, no boundary between protocol code and UI, agents collide.
  - Several packages - more manifests for no gain.
- **Choice**: one package, six libraries, one executable, all declared by the scaffold step so nobody edits `Package.swift` later.
- **Rationale**: design decision "one package, thin apps"; the build order needs disjoint directories.

### D3: Dependencies

- **Options considered**:
  - Apple frameworks only (CryptoKit, Security, LocalAuthentication, Network, Observation, SwiftUI, WidgetKit, BackgroundTasks, UserNotifications, VisionKit, CoreImage) - nothing to audit or pin.
  - Third-party packages for HTTP, snapshot tests or view inspection - less code, a supply chain inside the program that signs approvals.
- **Choice**: no third-party Swift package.
- **Rationale**: an approver must be small and auditable (`approver-build`, hardened builds).

### D4: Project file

- **Options considered**:
  - XcodeGen `project.yml`, run through `nix shell nixpkgs#xcodegen` (2.44.1, available for Apple silicon), generated project ignored - small, reviewable, no merge conflicts.
  - A committed Xcode project - no generator, but agents cannot edit it safely and parallel work conflicts.
  - No project: build bundles with shell scripts - works for the Mac app, not for an iOS app with a widget and provisioning.
- **Choice**: XcodeGen. If the scaffold step finds it cannot produce a project this Xcode accepts, fall back to a minimal committed project that references the folders, and record that here.
- **Rationale**: design decision "XcodeGen, not a committed Xcode project"; `approver-build` (command line only).

### D5: Cryptography

- **Options considered**:
  - CryptoKit: `P256.Signing` and `SecureEnclave.P256.Signing` (raw `r || s`, X9.63 public keys), `SecureEnclave.P256.KeyAgreement` for the kem key, `Curve25519.Signing` to verify box and owner signatures, `SHA256`, `HMAC<SHA256>`.
  - Security framework `SecKey` calls - DER signatures to convert, more code.
- **Choice**: CryptoKit. Signatures are not normalised to low-S; the contract side accepts both.
- **Rationale**: these are exactly the encodings the contract names; `approver-kit` (signing bytes match the vectors).

### D6: Where keys and trust state live

- **Options considered**:
  - One Keychain generic-password item per pairing that holds a small record: the three Secure Enclave key blobs (`dataRepresentation`), the pinned owner key, the device id, the highest roster version, the hub addresses. Not synchronised, `AfterFirstUnlockThisDeviceOnly`.
  - Permanent `SecKey` items with application tags - works only in the data protection keychain, so the ad hoc Mac build would need a second design.
  - A file in Application Support - a blob in a file is usable by any program of the same user.
- **Choice**: the single item. Backends behind `KeyStore`: `DataProtectionBackend` (`kSecUseDataProtectionKeychain`, the team's access group), `BuildTrustedBackend` (file-based keychain, access list naming only this build), `SoftwareBackend` (in memory or a test keychain file; debug and tests). `BackendChoice` picks at run time: debug build → software; the process has a `keychain-access-groups` entitlement → data protection; otherwise → build-trusted.
- **Rationale**: `approver-kit` "Trust state lives only in the Keychain"; `approver-build` "Four signing modes from the same source" and "Key storage follows the signature"; one item makes wipe and replace atomic.

### D7: Presence

- **Options considered**:
  - Decide key created with `.privateKeyUsage` and `.biometryCurrentSet`; presence declared `biometry`.
  - `.userPresence` (biometry or passcode) - works with the lid closed, weaker; declared `passcode`.
- **Choice**: `biometryCurrentSet` when biometry is enrolled; the passcode variant only when it is not, after an explicit choice on the pairing screen. The prompt text comes from an `LAContext` with the request's title and box.
- **Rationale**: design decision "Presence"; `approver-pairing` "No biometry enrolled", "Biometry changed".

### D8: Talking to the hub

- **Options considered**:
  - `URLSession` with async calls; `bytes(for:)` for the event stream; a second transport on `Network.framework` that speaks HTTP/1.1 over `unix:<path>`; both behind `HubTransport`.
  - `URLSession` only - no socket path, which the contract offers for the Mac app.
- **Choice**: both transports behind one protocol; `HubEndpoint` parses `https://`, `http://127.0.0.1…` and `unix:`.
- **Rationale**: `approver-connectivity` (iOS HTTPS only; Mac loopback or socket); the fake hub plugs in as a third, in-process transport.

### D9: JSON and signed bytes

- **Options considered**:
  - Decode the body with `Decodable` models that ignore unknown fields, keep the exact bytes next to the model, show the raw view from the bytes. Bodies the device signs are encoded once with sorted keys and those bytes are sent.
  - Re-encode a canonical form - the contract says nobody re-serialises.
- **Choice**: the first.
- **Rationale**: contract section 3; `approver-kit` "The digest comes from the bytes that were shown".

### D10: App state

- **Options considered**:
  - `@Observable` stores on the main actor in `ApproverCore`, an actor for the client, strict concurrency.
  - A reducer architecture or a database with observers - more machinery than five lists need.
- **Choice**: Observation.
- **Rationale**: the UI package and both apps observe the same stores; tests drive the stores without views.

### D11: Local cache

- **Options considered**:
  - JSON files (the last lists with their signed requests; the widget's counts; the posted notifications and their detail setting), without the roster, which holds the owner key and the hub address, in Application Support on the Mac and in the app group container on iOS, read by the widget.
  - SwiftData or SQLite - migrations for data that is disposable.
- **Choice**: JSON files, versioned by a number in the file; an unreadable file is deleted.
- **Rationale**: offline screens show the last known content; the cache is display-only and never a source of keys or addresses (`approver-kit` "Edited cache").

### D12: Fake hub

- **Options considered**:
  - Swift: a state machine used in process, plus a small HTTP/1.1 server on `NWListener` for the apps, with scenes and its own software box, owner and device keys.
  - Wait for `cy-hub serve --dev` - blocks the apps on the core.
  - A fake in Rust - ties app agents to the Rust build.
- **Choice**: the Swift fake. The in-process form stays for unit tests; the end-to-end step uses `cy-hub serve --dev` with `cy-hub dev box`.
- **Rationale**: the brief requires the apps to be buildable before the core is ready; `approver-kit` "A fake hub ships with the package".

### D13: Six words

- **Options considered**:
  - The BIP-39 English list as a package resource, with a test that pins its SHA-256.
  - A generated Swift array - 2048 lines of source to review.
- **Choice**: resource file.
- **Rationale**: `approver-pairing` "Words match the vector".

### D14: The extra step for a dangerous request

- **Options considered**:
  - A: press and hold the approve control, then presence - compact; a motor habit; needs a separate path for assistive input and one custom glass control.
  - B: tick each `warn` or `danger` risk line, then presence - reads slower, works with every input method, no custom control.
  - C: tick each capability that is not automatic, then presence - like B, on cylinder's plain sentence instead of a short label that repeats it.
- **Choice**: C. `ApproverCore` holds the ticks (`capabilitiesToConfirm`, `confirm`, `readiness`).
- **Rationale**: design decision "An extra step by ticking each capability that is not automatic"; `approver-requests` "A dangerous request looks and behaves differently".

### D15: Background work on iOS

- **Options considered**:
  - `BGAppRefreshTask` every 15 minutes at the earliest, fetching the summary; plus, behind a setting that is off, a background `URLSession` long-poll of `GET /v1/summary?since=&wait=` with `Cy-Valid-Until`.
  - Keeping the app alive with an audio or location mode - against the platform rules and the battery.
- **Choice**: app refresh; the long-poll only if the device spike passes (a request created 5 minutes after leaving the app raises a notification within 60 seconds in 8 of 10 tries, phone locked, on mobile data).
- **Rationale**: `approver-connectivity` "Before push the phone refreshes in the background and says so".

### D16: Notifications

- **Options considered**:
  - Local notifications with the request id as identifier (so they can be removed), one category whose only action opens the app, generic text unless details are on.
  - Approve and deny actions on the notification - the reflex the specs forbid.
- **Choice**: the first, on both platforms.
- **Rationale**: `approver-overview` "Notifications and the badge"; `approver-connectivity` "Nothing is approved in the background".

### D17: QR code

- **Options considered**:
  - Scan with VisionKit's data scanner on iOS, show with Core Image's QR generator on the Mac; pasting a link always works.
  - A hand-written AVFoundation capture pipeline - more code for the same result.
- **Choice**: VisionKit and Core Image.
- **Rationale**: `approver-pairing` "Pairing starts from a link or a QR code".

### D18: Signing configuration

- **Options considered**:
  - `apps/Config/Base.xcconfig` with `#include? "../Signing.local.xcconfig"`; the local file is ignored and holds `APPROVER_SIGN_MODE`, `APPROVER_TEAM_ID`, `APPROVER_BUNDLE_PREFIX`, `APPROVER_DEVICE_ID`, `APPROVER_NOTARY_PROFILE`, `APPROVER_PUSH`. Bundle identifiers, the app group and the keychain group are derived from the prefix.
  - Environment variables - easy to leak into logs and CI.
  - Values in `project.yml` - committed.
- **Choice**: the ignored xcconfig, with `Signing.example.xcconfig` committed. `APPROVER_SIGN_MODE` is `adhoc`, `personal`, `team` (development signing in a paid team: an Apple Development certificate and development profiles that name the owner's Mac and iPhone) or `release` (Developer ID and notarization on the Mac, Ad Hoc distribution on iOS). Without a local file the default prefix is `dev.cylinder.local` and builds are unsigned or ad hoc. The release configuration sets `CODE_SIGN_INJECT_BASE_ENTITLEMENTS = NO` on the Mac so that a development-signed build carries no debugging entitlement.
- **Rationale**: `approver-build` "Signing identity is local"; the owner's instruction to keep the team out of the repository.

### D19: Building and installing

- **Options considered**:
  - Scripts around `xcodebuild`, `codesign`, `notarytool`, `stapler` and `devicectl`.
  - Fastlane - a Ruby toolchain for four commands.
- **Choice**: scripts in `apps/scripts`, each printing the owner step it is waiting for and exiting non-zero instead of skipping.
- **Rationale**: `approver-build` "Install on the Mac and the iPhone from the command line".

### D20: Running `cy` from the Mac app

- **Options considered**:
  - `Process` with `cy device pair --json` and `cy device remove <name> --json`, `cy` found in a fixed list of locations, the resolved path shown in the Devices pane.
  - Reimplement pairing confirmation in the app - needs the owner key, which is not in the app in this milestone.
- **Choice**: `Process`; when `cy` is not found, show the command.
- **Rationale**: `approver-pairing` "Adding an approver device is an explicit act on the Mac".

## File / Module Layout

All new unless marked.

```text
apps/
  README.md                         build, test, sign, install; signing modes; what needs the owner
  project.yml                       XcodeGen: ApproverMac, ApproverIOS, ApproverWidget, ApproverNotificationService
  Config/Base.xcconfig              deployment targets (iOS 26.0, macOS 26.0), Swift 6, optional include of the local file
  Config/Signing.example.xcconfig   the keys of the local file, with placeholders
  Config/glass-allowlist.txt        source files allowed to call a custom glass effect; empty
  Signing.local.xcconfig            (ignored) team id, bundle prefix, mode, device id, notary profile
  docs/manual-checks.md             the device and accessibility checks of the test plan, as a checklist
  docs/signing.md                   modes, roles needed, moving to another team
  scripts/lib.sh                    reads the local file, finds the device, prints owner steps
  scripts/test.sh                   package tests, unsigned compile of all targets, the three checks
  scripts/gen.sh                    runs XcodeGen through nix
  scripts/check-appearance.sh       glass allowlist, no custom bar backgrounds, deployment targets
  scripts/check-identity.sh         no team, profile or private word in committed files under apps/
  scripts/check-bundle.sh           Info.plist rules; hardened runtime and entitlements of a built app
  scripts/mac-build.sh              adhoc | personal | team | release; notarizes and staples in release mode
  scripts/mac-install.sh            copies to /Applications, starts it
  scripts/ios-install.sh            builds for the paired iPhone, installs and starts it with devicectl
  scripts/fake-hub.sh               runs the fake hub on loopback with a scene

  CylinderApproverKit/
    Package.swift
    Sources/ApprovalProtocol/       Base64URL, PublicKey, SignedObject, Request, Decision, Command, Roster,
                                    Digest, Verifier, PairingOffer, PairingClaim, KeyCheckWords, AuthHeader,
                                    AgentText; Resources/bip39-english.txt
    Sources/ApprovalKeys/           KeyRole, DeviceKeys, KeyStore, SecureEnclaveKeys, SoftwareKeys, PairingRecord,
                                    KeychainItem, DataProtectionBackend, BuildTrustedBackend, BackendChoice, Presence
    Sources/HubClient/              HubEndpoint, HubTransport, URLSessionTransport, UnixSocketTransport, HubClient,
                                    HubModels, HubError, EventStream, Reachability
    Sources/ApproverCore/           Session, PairingFlow, PendingStore, RequestModel, DecisionFlow, GrantsStore,
                                    ActivityStore, RosterStore, SnapshotCache, NotificationPolicy, PushRegistrar,
                                    NotificationRewriter, LaunchRoute, MenuBarState, WidgetEntry, CyDeviceCommand,
                                    TailnetCheck
    Sources/ApproverUI/             Answering (what becomes of an answer, for both), Card, CardParts, Words, Look, Lookup,
                                    GrantParts, SessionNotes, Wording, Requests, Grants, Activity, SettingsView, PairingView,
                                    SessionGate, SignedRequestView, Parts, Style
    Sources/ApproverUI/Phone/       PhoneView, PhoneNavigation, Deck (order, swipes, a card that goes by itself), DeckView,
                                    Answers, OutcomeBar, DeckBar, SideSwipe, AccessPages, LookupPages
    Sources/ApproverUI/Mac/         PanelView, Inbox (the list, the open request, the pointer), RequestList, RequestPage,
                                    MacPages, MacWords, MacLook, Choices
    Sources/FakeHub/                FakeHub (state machine), Scenes, FakeBox, FakeHubTransport, FakeHubServer
    Sources/fake-hub/main.swift     the loopback server as a command
    Tests/ApprovalProtocolTests/    VectorTests, VerificationTests, AgentTextTests
    Tests/ApprovalKeysTests/        KeyStoreTests, BackendChoiceTests
    Tests/HubClientTests/           AuthHeaderTests, ErrorMappingTests, EventStreamTests, ReachabilityTests, EndpointTests
    Tests/FakeHubTests/             FakeHubTests
    Tests/ApproverCoreTests/        PairingFlowTests, PendingStoreTests, DecisionFlowTests, HostileHubTests, GrantsTests,
                                    ActivityTests, RosterTests, CacheTests, NotificationPolicyTests, PushTests,
                                    LaunchRouteTests, MenuBarStateTests, WidgetEntryTests, CyDeviceCommandTests,
                                    DevicesModelTests, DeckOnTheHubTests
    Tests/ApproverUITests/          DeckTests, DeckRenderTests, PanelTests (clicks), PanelRenderTests, RequestModelTests
    Tests/Vectors/provisional/      vectors made by the Swift side until the shared ones exist

  Gallery/                          the screens with made-up content, a package of its own; scripts/gallery.sh

  ApproverMac/                      ApproverMacApp, MacApp, MenuBarItem, MacNotifications, LoginItem, MacSettings,
                                    DebugOptions, BackgroundMode, Info.plist, ApproverMac.entitlements
  ApproverIOSTouch/                 TouchTests: real touches on the app in a simulator, against the fake hub
  ApproverIOS/                      ApproverIOSApp, AppModel, QRScanner, PhoneLock, BackgroundTasks, Notifications,
                                    Info.plist, ApproverIOS.entitlements
  ApproverWidget/                   PendingWidget, Info.plist, ApproverWidget.entitlements
  ApproverNotificationService/      NotificationService, Info.plist (built only when APPROVER_PUSH = YES)

.gitignore                          (modified) apps/Signing.local.xcconfig, apps/build/, apps/*.xcodeproj, .build/
.github/workflows/ci.yml            (modified) job "apps" on a macOS runner with Xcode 26 or newer
README.md                           (modified) a short section that points to apps/README.md
```

Shared files have one owner: `Package.swift`, `project.yml`, `Config/` and `scripts/lib.sh` belong to step 1; later steps ask for a change instead of editing them.

## Data & Migrations

- **Keychain item** (one per app install): service `<bundle prefix>.approver`, account `pairing`. Value: a JSON record `{ v: 1, device_id, name, auth_blob, decide_blob, kem_blob, presence, owner_key, roster_version, roster_b64, hub_urls }`. A record with an unknown `v` is treated as "not paired"; the item is replaced, never edited in place. Wipe = delete the item.
- **Display files** in Application Support (Mac) or the app group container (iOS), readable by this user only: `snapshot-v1.json` (the last lists), `widget-v1.json` (counts and times), `notifications-v1.json` (posted notifications, detail on or off). Disposable. On unpair the first two are deleted and the posted notifications forgotten; an unreadable snapshot, one of another version or of another pairing is deleted.
- **Preferences** (`UserDefaults`): start at login, last selected tab. Neither they nor the display files are trusted by a decision screen. The notification settings are in a file because the notification extension needs them too.
- **No cylinder state changes.** Nothing in the Rust crates, the database or the config.
- **Rollback**: delete the apps; run `cy device remove <name>` for each paired device. Nothing else was written.

## Build Steps

Each step is one work package with its own directory. Times are agent time per step.

| Wave | Steps | Agents | Wall time |
|---|---|---|---|
| 1 | 1 | 1 | 35-45 min |
| 2 | 2, 3, 4, 5, 7 (on fixtures), 11 | 6 | 60-90 min |
| 3 | 6, then the rest of 7 | 1-2 | 75-100 min |
| 4 | 8, 9, 10 | 3 | 60-80 min |
| 5 | 12 (with the owner), 13 (when the core has landed), 15 | 1-2 | 60-90 min |
| later | 14 (when a Developer ID certificate exists; nothing waits for it) | 1 | 30-45 min |

Total: 11 to 15 hours of agent time, about 5 to 7 hours of wall time with up to six agents, before review rounds. Step 14 adds 30 to 45 minutes whenever it happens.

1. **Scaffold and interface freeze** (35-45 min) - `apps/README.md`, `apps/project.yml`, `apps/Config/`, `apps/scripts/{lib,test,gen,check-identity}.sh`, `Package.swift`, one `API.swift` per module with the public protocols and model types the other modules compile against, `.gitignore`, the CI job. Done when `apps/scripts/test.sh` passes with empty implementations, `gen.sh` yields a project that compiles unsigned for macOS and iOS, and the XcodeGen fallback question is answered.
2. **ApprovalProtocol** (45-60 min) - `Sources/ApprovalProtocol`, its tests, `Tests/Vectors/provisional`. Done when the vector, verification and agent-text tests pass.
3. **ApprovalKeys** (45-60 min) - `Sources/ApprovalKeys`, its tests. Done when the key store tests pass with software keys, a debug build cannot create an enclave key, and no test shows a prompt.
4. **HubClient** (50-70 min) - `Sources/HubClient`, its tests. Done when every call, every error code, the event stream with resume and both transports are tested against a scripted transport.
5. **FakeHub** (60-80 min) - `Sources/FakeHub`, `Sources/fake-hub`, `apps/scripts/fake-hub.sh`, its tests. Scenes: `quiet`, `two-pending`, `strong-only`, `decided-elsewhere`, `expired`, `submitted-then-refused`, `revoked`, `clock-skew`, `too-old`, `forged-request`, `new-device`, `busy-day` (8000 activity rows). Done when the fake answers every app-facing call of the contract and its tests pass.
6. **ApproverCore** (75-100 min) - `Sources/ApproverCore`, its tests. Done when pairing, deciding, ending a grant, the lists, the cache, the notification policy, routing and the hostile-hub tests pass against the in-process fake.
7. **ApproverUI** (70-90 min) - `Sources/ApproverUI`, its tests, `apps/Config/glass-allowlist.txt`, `apps/scripts/check-appearance.sh`. First half on fixture models from step 1; finished against step 6. Done when every state of design.md has a view, the model tests and the render smoke tests pass, and the appearance check passes.
8. **iOS app** (60-80 min) - `apps/ApproverIOS`. Tabs, the bottom accessory, QR scanner, link handling, background refresh, badge, notifications, settings. Done when it compiles unsigned for a device, `check-bundle.sh` passes on its plist, and it runs against the fake hub on the phone or a simulator.
9. **Mac app** (60-80 min) - `apps/ApproverMac`. Menu bar item, panel, window with Activity, Grants, Devices and Settings, running `cy device pair|remove`, notifications, start at login, the tailnet self-check. Done when an ad hoc build pairs with the fake hub through a link and approves a request with software keys in a debug build.
10. **Widget and push seam** (40-55 min) - `apps/ApproverWidget`, `apps/ApproverNotificationService`, the push parts of `ApproverCore` tests. Done when the widget compiles and its entry tests pass, and the push tests show no call while the hub reports `push: false`.
11. **Build, signing and install scripts, documents** (45-60 min) - `apps/scripts/{mac-build,mac-install,ios-install,check-bundle}.sh`, `apps/docs/`, `apps/README.md`, the repository README section. The `release` mode is written and checked up to the point where the certificate is asked for. Done when an ad hoc Mac build passes `check-bundle.sh`, and the scripts stop with a clear message at each owner step.
12. **Device checks with the owner** (30-45 min, plus about 30 min of his time) - `apps/docs/manual-checks.md` filled in. Built in `team` mode (development signing) when the paid team is set up in Xcode, otherwise `adhoc` on the Mac and `personal` on the iPhone. A real Touch ID and Face ID signature, notifications from the Mac app, pairing by QR code, the accessibility checks, the background long-poll spike, an update that keeps the pairing.
13. **End to end against the real hub** (45-60 min) - no new source directory; fixes land in the owning module. Run both apps against `cy-hub serve --dev` with `cy-hub dev box`, through Tailscale Serve for the phone; switch `VectorTests` to `crates/cylinder-approval/vectors/v1/` and delete the provisional vectors; check the event stream and a 300-second wait through Serve.
14. **Release signing, later and separate** (30-45 min, plus the owner's part) - no new source. On the Mac: `mac-build.sh release` with a Developer ID certificate, notarization, stapling, Gatekeeper check; pair again only if the keychain group changed (it does not when the team and prefix stay the same). On the iPhone: `ios-install.sh` in `release` mode with an Ad Hoc distribution profile, so the installed build cannot be debugged. Nothing else in this plan waits for this step.
15. **Integration checks** (15-20 min) - the Verification section below.

### Owner steps

| Step | When | Role or permission it needs |
|---|---|---|
| Sign in to Xcode with the Apple account once | before the first signed build | none for a personal team; membership of the paid team for team mode |
| Copy `Signing.example.xcconfig` to `Signing.local.xcconfig` and fill it in | once per team | knows the team id and picks a bundle prefix |
| Unlock the iPhone and keep it connected during install; trust the developer profile on the phone (personal team only) | each install | none |
| Allow notifications, the camera (QR code) and Face ID on first use | first start | none |
| Pair each device: confirm with Touch ID on the Mac only the six words the device shows | once per device and per team | the owner key on the Mac |
| Register the iPhone and the Mac in the team | team mode, once | Add devices: Account Holder, Admin, App Manager or Developer |
| App IDs for the Mac app, the iOS app, the widget and the app group | team mode, once | Register App IDs: the same four roles (a Developer needs access to Certificates, Identifiers & Profiles) |
| Development certificate and development profiles for the Mac and the iPhone (valid a year) | team mode | the same four roles |
| Distribution certificate and an Ad Hoc profile for the iPhone | release mode, iOS | Account Holder, Admin or App Manager |
| Developer ID Application certificate | release mode, Mac | the Account Holder creates it; Apple's roles table also lists a cloud-managed kind that an Admin can create, worth trying first |
| Developer ID provisioning profile | release mode, Mac | Create distribution profiles: Account Holder, Admin or App Manager |
| Notarization login stored with `notarytool store-credentials` | release mode, Mac, once | Notarize software: Account Holder, Admin, App Manager or Developer; an app-specific password for his own Apple account |
| APNs key | when push is built, not in this change | Create keys: Account Holder, Admin or App Manager |
| Download an iOS simulator runtime | optional | none; a large download |

The owner is an Admin of the paid team, so every line except the classic Developer ID certificate is within his own role. `team` mode needs none of the release lines: a development-signed Mac app built on the Mac that runs it starts without Gatekeeper, uses the data protection keychain and keeps its keys across updates.
Nothing is created at Apple by this change's agents, and the paid team's signing identity is not used in any automated test.

### Moving to another team

What breaks: the keychain access group contains the team id, so the keys are unreadable and every device pairs again (the contract treats it as a new device under the same name); bundle identifiers registered in one team cannot be registered in another, so the prefix changes too; the app group, the notification permission, the login item and the widget are per bundle identifier; an APNs key belongs to a team.
How it stays cheap: the team id and the prefix are the two lines of the local file; nothing on the phone or in the app is the only copy of anything; pairing takes about two minutes per device; the hub stores the push topic per device. Use a prefix that belongs to whoever signs, and do not create an App Store record under a team that should be left later.

## Test Plan

Unit and integration tests run with `swift test` on a Mac, against the in-process fake hub and software keys. "Manual" means a line in `apps/docs/manual-checks.md` that is ticked in step 12 or 13.

**approver-kit**

| Scenario | Test |
|---|---|
| Valid request; Request signed by another key; Roster rollback; Roster from another owner | `ApprovalProtocolTests/VerificationTests` |
| Hub summary differs from the signed body | `ApproverCoreTests/DecisionFlowTests.testDigestFromSignedBytes` |
| Approve asks for presence; Deny needs no presence | `ApprovalKeysTests/KeyStoreTests` (a counting presence stub) |
| API call matches the vector | `HubClientTests/AuthHeaderTests` |
| Unknown kind | `ApprovalProtocolTests/VerificationTests.testUnknownKind` |
| Markup in the reason; Direction characters in a signed body | `ApprovalProtocolTests/AgentTextTests`, `ApproverCoreTests/HostileHubTests` |
| Negative vector; Vectors not yet shipped | `ApprovalProtocolTests/VectorTests` |
| Test run | `apps/scripts/test.sh` in CI, which has no way to answer a prompt |
| Fake refuses a bad signature; Scene "decided elsewhere" | `FakeHubTests/FakeHubTests` |
| No trust state on disk; Edited cache | `ApproverCoreTests/CacheTests` |
| Debug build | `ApprovalKeysTests/BackendChoiceTests` |

**approver-pairing**

| Scenario | Test |
|---|---|
| Valid offer; Expired offer; Plain HTTP on the phone | `ApproverCoreTests/PairingFlowTests`, `HubClientTests/EndpointTests` |
| Claim; No biometry enrolled | `PairingFlowTests` |
| Words match the vector | `ApprovalProtocolTests/VectorTests.testPairingWords` |
| Owner rejects on the Mac; Fingerprint mismatch | `PairingFlowTests` |
| Link opened while paired | `ApproverCoreTests/LaunchRouteTests.testPairLinkWhilePaired` |
| Pair a phone; A cy that still reports the words; cy not found | `ApproverCoreTests/CyDeviceCommandTests` (a stub script as `cy`) |
| New device | `ApproverCoreTests/RosterTests.testNewDeviceNotice` |
| Revoked; The owner agrees; Unpair while offline | `PairingFlowTests` |
| It was not the hub | `ApproverCoreTests/HostileHubTests` |
| Owner-signed removal | `ApproverCoreTests/RosterTests` |
| Update keeps the pairing | Manual (step 12): install a newer build over the old one |
| Biometry changed | `PairingFlowTests.testDecideKeyInvalidated` (the stub key store fails as the enclave does); Manual optional |

**approver-requests**

| Scenario | Test |
|---|---|
| Order | `ApproverCoreTests/PendingStoreTests` |
| Fixed order; Long capability; Observed and claimed; What stands with a capability; Where it runs | `ApproverUITests/PanelRenderTests`; Manual at the largest text size |
| Eight requests waiting, one of them strong; When to look closely; An agent's friendly title | `PanelTests.whatAClosedLineSays`, `PanelRenderTests.theList` |
| Double click on the yes; Double click on the no | `PanelTests.aStrongOneFromTheListToTheYes`, `.aNoItsUndoAndItsNote`, `.allOfThemWithoutMovingThePointer` |
| Denied from its line | `PanelTests.denyingFromALine` |
| A strong request arrives while the pointer is on the list | Manual, with the real pointer |
| Long request | `PanelTests.everyRequest` at three sizes of text and on a small screen |
| Forged request from a local program | `ApproverCoreTests/HostileHubTests` |
| Strong request; Harmless request | `RequestModelTests`, `DecisionFlowTests` |
| A name that speaks for cylinder | `PanelRenderTests.onlyAnAgentSpeaksInABubble` (what VoiceOver finds) |
| Earlier request of a box that is gone | `ApproverCoreTests/EarlierRequestsTests`, `PanelRenderTests.earlierRequests` |
| Friendly words for an admin permission | `HostileHubTests`; the marking in `PanelRenderTests`, `DeckRenderTests` |
| Changed before the tap; Changed under the prompt | `DecisionFlowTests` |
| Face ID cancelled | `ApproverCoreTests/DecisionFlowTests.testPresenceCancelled` |
| A strong request arrives while a harmless one is on top; Back in the app; Over while the card is under the thumb; He taps "Next" as the card goes | `ApproverUITests/DeckTests` |
| The orchestrator answers the card on top | `DeckTests`, `ApproverIOSTouch/TouchTests` |
| Not far enough; Nothing ticked; Tap and flick while remembered | `DeckTests`, `ApproverIOSTouch/TouchTests` |
| Two quick swipes; An orchestrator was faster; Left in between | `ApproverCoreTests/DeckOnTheHubTests` |
| Undo | `DeckTests`, `TouchTests` |
| VoiceOver; A risk that no capability shows; Friendly words over an admin permission | `ApproverUITests/DeckRenderTests` |
| Double tap from the list; One tick missing | `PanelTests.aStrongOneFromTheListToTheYes`, `RequestModelTests.noStrongRequestIsApprovedWithoutTicks` |
| Deny with a note; Preset above the request's maximum | `DecisionFlowTests` |
| Strong request on a word-only device | `DecisionFlowTests.testNotDecidable` |
| Decided elsewhere; Waiting for a remote box; Expired while open; Request changed; Box refused | `DecisionFlowTests` with the fake hub's scenes |
| Timeout after signing | `DecisionFlowTests.testRetrySendsSameBytes` |
| Request from the Mac's own box | `PanelRenderTests.whatSpeaksAgainstIt` |
| Approved on the Mac while open on the phone | `DecisionFlowTests.testLiveResolution` |

**approver-overview**

| Scenario | Test |
|---|---|
| Quiet day; Opened from a link; One request pending; One request pending and no connection | `ApproverCoreTests/LaunchRouteTests`, `PendingStoreTests`, `PanelTests.whatIsSeenFirst` |
| Two hundred automatic grants; Open a rollup | `ApproverCoreTests/ActivityTests` |
| Report note | `ApproverUITests/PanelRenderTests.everyPage` |
| Quiet, and the hub does not answer | `ApproverUITests/PanelRenderTests.withoutTheHub` |
| The earlier requests cannot be loaded | `ApproverCoreTests/EarlierRequestsTests` |
| Thirty-one read-only grants; Remote box not yet reached; Refused | `ApproverCoreTests/GrantsTests` |
| Stale box | `ApproverCoreTests/RosterTests` |
| Remove a device from the phone | `ApproverCoreTests/DevicesModelTests` |
| Automatic grants (menu bar item) | `ApproverCoreTests/MenuBarStateTests` |
| New request, details off; A flood of forged requests; Request decided elsewhere | `ApproverCoreTests/NotificationPolicyTests` |

**approver-connectivity**

| Scenario | Test |
|---|---|
| Info.plist | `apps/scripts/check-bundle.sh` |
| Roster names a new address; The Mac's own hub; Unsigned hint | `ApproverCoreTests/RosterTests`, `ConnectionTests` |
| Tailscale off on the phone; Mac asleep; Hub not running | `HubClientTests/ReachabilityTests` (error to state); Manual on the phone for the first two |
| Clock wrong; App too old | `HubClientTests/ErrorMappingTests` |
| Sleep and wake | `HubClientTests/EventStreamTests` |
| Refresh finds a new request; Second refresh | `ApproverCoreTests/NotificationPolicyTests` |
| Stale widget | `ApproverCoreTests/WidgetEntryTests` |
| Notification action | `ApproverCoreTests/LaunchRouteTests.testNotificationOpensRequestOnly` |
| Hub without push; Extension cannot reach the hub | `ApproverCoreTests/PushTests` |
| Another program on the loopback port | `ApproverCoreTests/HostileHubTests` |

**approver-appearance**

| Scenario | Test |
|---|---|
| Source check; Custom glass outside the allowlist; Deployment target | `apps/scripts/check-appearance.sh` (and its self-test with a planted file) |
| Strong request over any background; Colour removed | `ApproverUITests/PanelRenderTests`, `DeckRenderTests` |
| Largest text size; VoiceOver order; Reduce Motion | `PanelRenderTests.aStrongRequestIsReadInItsOrder` on the Mac; Manual (step 12) on the iPhone and the Mac |

**approver-build**

| Scenario | Test |
|---|---|
| Fresh clone | the CI job runs `apps/scripts/test.sh` |
| Identity committed by mistake; No local file | `apps/scripts/check-identity.sh` self-test; `mac-build.sh team` without the file |
| Ad hoc Mac build; Team build; No Developer ID certificate | Manual (step 12): `security` shows where the item is; the `team` build is made before any Developer ID certificate exists |
| Debug entitlement present | `apps/scripts/check-bundle.sh` self-test on a debug build |
| Edited preferences | `ApproverCoreTests/CacheTests.testEditedPreferencesAndCache` |
| Development-signed iPhone build | `apps/scripts/ios-install.sh --dry-run` self-test on the message; Manual (step 12) |
| iPhone locked | Manual (step 12) |
| Notarization check | Manual in step 14, by `mac-build.sh release` itself |
| Move to another team | Manual when it happens; rehearsed by moving from `adhoc` or `personal` to `team` |

## Verification

| Command or check | Expected |
|---|---|
| `apps/scripts/test.sh` | `swift test` passes; the macOS and iOS targets compile unsigned; the three check scripts pass |
| `apps/scripts/check-appearance.sh` | no custom glass outside the allowlist, no custom bar background, deployment targets 26.0 |
| `apps/scripts/check-identity.sh` | no team, profile or configured private word under `apps/` |
| `apps/scripts/mac-build.sh adhoc` then `apps/scripts/check-bundle.sh apps/build/*.app` | a hardened, ad hoc signed app with no forbidden entitlement |
| `apps/scripts/fake-hub.sh --scene two-pending`, open the printed pairing link in a debug Mac build | the panel lists a strong and a word request; approve and deny reach the fake |
| `apps/scripts/real-hub.sh` | `ApproverCore` pairs through the real `cy`, approves, denies, ends a grant and is removed, in a temporary folder; not in CI |
| `apps/scripts/ios-install.sh` with the phone unlocked | the app starts on the iPhone and pairs with the fake hub through Tailscale Serve |
| `apps/docs/manual-checks.md` | every line ticked or marked with the reason it could not be done |
| After the core has landed: `swift test` with `crates/cylinder-approval/vectors/v1/` present; both apps against `cy-hub serve --dev` | all vectors pass; a request made by `cy-hub dev box` is approved from each app and the box applies it |
| `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` | unchanged: no Rust file was touched |
| `openspec validate approval-apps --strict` | valid |
