# Tasks

Groups 2, 3, 4, 5, 7 and 11 can run at the same time once group 1 is merged; group 6 follows 2 to 5; groups 8, 9 and 10 follow 6 and 7; group 12 needs the owner; group 13 needs the `remote-approval` core; group 14 waits for a Developer ID certificate and nothing waits for it. Each group owns the directories named in implementation-plan.md - Build Steps and asks the owner of group 1 for changes to `Package.swift`, `project.yml`, `Config/` and `scripts/lib.sh`.

## 1. Scaffold and interface freeze

- [ ] 1.1 Create `apps/CylinderApproverKit/Package.swift` with the six library targets, the `fake-hub` executable and all test targets (iOS 26.0, macOS 26.0, Swift 6 mode, no dependencies); verify `swift build` and `swift test` succeed on empty targets
- [ ] 1.2 Write one `API.swift` per module with the public protocols and model types of design.md - Approach (`KeyStore`, `HubTransport`, `HubClient` calls, the stores, the request display model); verify every module compiles against the others' stubs
- [ ] 1.3 Add `apps/project.yml`, `apps/Config/Base.xcconfig`, `apps/Config/Signing.example.xcconfig` and `apps/scripts/gen.sh`; verify the generated project compiles unsigned for `generic/platform=macOS` and `generic/platform=iOS`, or record the fallback of D4 in implementation-plan.md
- [ ] 1.4 Add `apps/scripts/lib.sh`, `apps/scripts/test.sh` and `apps/scripts/check-identity.sh` (team, profile, private words from `.private-words` or `CYLINDER_PRIVATE_WORDS`); verify `check-identity.sh` fails on a planted `DEVELOPMENT_TEAM` line and passes without it
- [ ] 1.5 Update `.gitignore` and add the `apps` job to `.github/workflows/ci.yml`; verify `git status` stays clean after `gen.sh` and a build, and the job runs `apps/scripts/test.sh`
- [ ] 1.6 Write `apps/README.md` (layout, how to test, the rule for shared files); verify each command in it runs as written

## 2. ApprovalProtocol

- [ ] 2.1 Implement encodings, public key strings, signed objects, request, decision, command and roster models that keep the exact body bytes and ignore unknown fields; verify `VerificationTests` covers valid request, wrong box key, roster rollback, foreign roster and unknown kind
- [ ] 2.2 Implement the digest, the decision, command and pairing-claim bodies (encoded once, sorted keys) and the API auth bytes including `Cy-Valid-Until`; verify the provisional `api-auth`, `decision` and `command` vectors pass byte for byte
- [ ] 2.3 Implement the pairing offer parser and the six words with the bundled BIP-39 list; verify the pinned SHA-256 of the list and the pairing vector's words
- [ ] 2.4 Implement `AgentText` (one line, plain, no links); verify `AgentTextTests` with markdown, control characters and bidirectional marks
- [ ] 2.5 Write `VectorTests` to read `crates/cylinder-approval/vectors/v1/` when present and `Tests/Vectors/provisional` otherwise, printing which; verify both paths with a temporary directory
- [ ] 2.6 Document the module in `apps/README.md` (what it verifies, where vectors come from); verify the section names every public type used by other modules

## 3. ApprovalKeys

- [ ] 3.1 Implement `KeyStore` with key roles (auth, decide, kem), `SoftwareKeys` and `SecureEnclaveKeys` (decide key with `biometryCurrentSet` or the passcode variant, prompt text from the caller); verify `KeyStoreTests` shows one presence step for approve and none for deny, with software keys
- [ ] 3.2 Implement `PairingRecord` and the three backends (`DataProtectionBackend`, `BuildTrustedBackend`, `SoftwareBackend`) with create, read, replace and wipe of the single item; verify the tests against a throwaway keychain file leave the login keychain untouched and show no prompt
- [ ] 3.3 Implement `BackendChoice` (debug → software and presence `none`; access group present → data protection; else build-trusted); verify `BackendChoiceTests` for all three and that a debug build cannot create an enclave key
- [ ] 3.4 Map enclave and keychain errors to states (cancelled, biometry changed, item missing, item unreadable after an update); verify each mapping with a failing stub
- [ ] 3.5 Document key roles, backends and what is never written to disk in `apps/docs/signing.md`; verify it matches the specs `approver-kit` and `approver-build`

## 4. HubClient

- [ ] 4.1 Implement `HubEndpoint` (`https://`, loopback `http://`, `unix:`), `URLSessionTransport` and `UnixSocketTransport`; verify `EndpointTests` refuses `http://` on iOS rules and both transports pass against a local listener
- [ ] 4.2 Implement every app-facing call of `cylinder-hub/1` with signed headers and typed results; verify each call against a scripted transport
- [ ] 4.3 Map every error code of the contract to a typed error with the hub's time where given; verify `ErrorMappingTests` covers the whole table
- [ ] 4.4 Implement the event stream with `Last-Event-ID` resume, `reset`, ping timeout and growing reconnect delay, and the summary long-poll; verify `EventStreamTests` for a gap-free, repeat-free resume
- [ ] 4.5 Implement `Reachability` (tailnet off, machine silent, hub not running, clock, version, revoked); verify `ReachabilityTests` for each input error

## 5. FakeHub

- [ ] 5.1 Implement the fake's state machine with software owner, box and device keys, signature checks as the contract requires, pairing, requests, decisions, commands, activity with rollups and statistics, grants, roster, devices and events; verify `FakeHubTests` for a pair, approve, deny and end-grant round trip
- [ ] 5.2 Implement the scenes of implementation-plan.md - Build Steps 5; verify one test per scene, including `decided-elsewhere` and a refused bad signature
- [ ] 5.3 Implement `FakeHubTransport` (in process) and `FakeHubServer` with the `fake-hub` command and `apps/scripts/fake-hub.sh`, which prints a pairing link; verify `curl` gets `GET /v1/info` and an event stream from the running command
- [ ] 5.4 Document scenes and the command in `apps/README.md`; verify each documented scene name starts

## 6. ApproverCore

- [ ] 6.1 Implement `Session` and `PairingFlow` (offer checks, keys, claim, words, pinning, replace-only-after-unpair, revoked, unpair, biometry changed); verify `PairingFlowTests` and `LaunchRouteTests.testPairLinkWhilePaired`
- [ ] 6.2 Implement `PendingStore` and `RequestModel` (verified or not, dangerous or not, decidable, advisory, observed apart from claimed); verify `PendingStoreTests` and `HostileHubTests`
- [ ] 6.3 Implement `DecisionFlow` (approve with presence, deny, note, shorter lifetime, same-bytes retry, every outcome state, live resolution); verify `DecisionFlowTests` against the fake's scenes
- [ ] 6.4 Implement `GrantsStore`, `ActivityStore` and `RosterStore` (grouping, rollups, statistics, end-grant states, hub address switch, new-device notice, freshness); verify `GrantsTests`, `ActivityTests` and `RosterTests`
- [ ] 6.5 Implement `SnapshotCache`, `NotificationPolicy`, `MenuBarState`, `WidgetEntry` and `LaunchRoute`; verify `CacheTests` (no trust state on disk, edited cache), `NotificationPolicyTests`, `MenuBarStateTests`, `WidgetEntryTests` and `LaunchRouteTests`
- [ ] 6.6 Implement `PushRegistrar` and `NotificationRewriter` behind `features.push`, and `CyDeviceCommand` and `TailnetCheck` for the Mac; verify `PushTests`, `CyDeviceCommandTests` with a stub `cy`, and `DevicesModelTests`

## 7. ApproverUI

- [ ] 7.1 Build the request screen from the display model: header with observed and claimed requester, sections in the fixed order, danger header, ticks on the capabilities, decision bar in a `safeAreaBar` with the system glass button styles, raw view; verify `RequestScreenModelTests` for order, strong and harmless layouts, the one-second guard and the advisory label
- [ ] 7.2 Build a view for every state in design.md - States; verify `DeckRenderTests` and `PanelRenderTests` render each state on macOS without a crash
- [ ] 7.3 Build Now, Activity, Grants, Boxes, the pairing views and the offline views for both platforms, with the report note on Activity and Grants; verify `RenderSmokeTests.testReportNote` and an unsigned iOS compile
- [ ] 7.4 Add the colour assets (light, dark, high contrast), semantic text styles and the stacked layouts for accessibility sizes; verify the smoke tests at the smallest and the largest text size
- [ ] 7.5 Add `apps/Config/glass-allowlist.txt` (empty) and `apps/scripts/check-appearance.sh` with a self-test; verify it fails on a planted `glassEffect` call and passes on the tree
- [ ] 7.6 Add VoiceOver labels, the reading order and the Reduce Motion transitions, and list them in `apps/docs/manual-checks.md`; verify the checklist has one line per accessibility scenario of `approver-appearance`

## 8. iOS app

- [ ] 8.1 Create `ApproverIOSApp` with the deck, the pages behind its key, and settings; verify an unsigned device compile and that the app opens on the deck in a debug run against the fake hub
- [ ] 8.2 Add the QR scanner, paste, and handling of `cylinder-approver://pair`, `request/<id>` and `pending`; verify links route as `LaunchRouteTests` expect in a debug run
- [ ] 8.3 Add background refresh, the badge and local notifications with the single "Open" action; verify with the debugger's simulated background fetch that one notification is posted once
- [ ] 8.4 Write `Info.plist` and the entitlements (Face ID and camera texts, background fetch, app group, keychain group; no transport exception, no local network text); verify `apps/scripts/check-bundle.sh` on the built app
- [ ] 8.5 Add the iOS section to `apps/README.md`; verify the documented run against the fake hub works

## 9. Mac app

- [ ] 9.1 Create `ApproverMacApp` with the menu bar item (symbol, count, danger mark) and the panel (a list of quiet lines, one open request at a time); verify `PanelTests` and `PanelRenderTests`, and that a debug build shows the fake hub's `two-pending` scene and approves with software keys
- [ ] 9.2 Add the pages for access, earlier requests, everything that happened and machines to the panel, and the settings window; verify ending a grant and the report note against the fake hub
- [ ] 9.3 Add "Add a phone" under "Machines" with the QR code from `cy device pair --json` and the advice to compare on the device, remove with `cy device remove`, the terminal command when `cy` is missing; verify with the stub `cy` of `CyDeviceCommandTests`
- [ ] 9.4 Add notifications, start at login, pairing by link with the confirmation sheet, and the tailnet self-check warning; verify the warning appears when the roster's tailnet URL is unreachable and loopback answers
- [ ] 9.5 Write `Info.plist` and the entitlements (hardened runtime, no debugging or library exceptions, keychain group in team mode); verify `apps/scripts/check-bundle.sh` on an ad hoc release build
- [ ] 9.6 Add the Mac section to `apps/README.md`; verify the documented ad hoc build and run work

## 10. Widget and push seam

- [ ] 10.1 Create the widget (count, nearest expiry, "as of" time, accented rendering, opens `cylinder-approver://pending`); verify it compiles and `WidgetEntryTests` pass
- [ ] 10.2 Create the notification service extension that fetches, verifies and only then rewrites the text, built only with `APPROVER_PUSH = YES`; verify `PushTests` for the unreachable-hub case and that a default build contains no extension
- [ ] 10.3 Document in `apps/README.md` what works before push and how push is switched on later; verify it matches design.md - Before push

## 11. Build, signing and install

- [ ] 11.1 Write `apps/scripts/mac-build.sh` for `adhoc`, `personal`, `team` (development signing) and `release` (Developer ID, notarize, staple, assess); verify `adhoc` yields an app, `team` without a local file stops with the message naming the example file, and `release` without a Developer ID certificate stops naming the certificate
- [ ] 11.2 Write `apps/scripts/check-bundle.sh` (hardened runtime, forbidden entitlements, Info.plist rules) with a self-test; verify it fails on a debug build and passes on an ad hoc release build
- [ ] 11.3 Write `apps/scripts/mac-install.sh` and `apps/scripts/ios-install.sh` (build for the paired device, install and start with `devicectl`, clear messages for a locked phone, missing trust or a missing Xcode account, and the note that a development-signed build can be debugged from the paired Mac); verify the dry-run mode prints each step, each owner step and that note in `team` mode
- [ ] 11.4 Write `apps/docs/signing.md` (modes, the role each step needs, moving to another team) and the README section of the repository; verify no team, organisation or tailnet name appears with `apps/scripts/check-identity.sh`

## 12. Device checks with the owner

- [ ] 12.1 Build and install the Mac app in `team` mode (development signing; `adhoc` if the team is not set up) and pair it; verify a real Touch ID signature approves a fake-hub request, the key item is in the data protection keychain in `team` mode, and record in `manual-checks.md` whether notifications arrive
- [ ] 12.2 Install the iOS app on the paired iPhone in `team` mode (`personal` if the team is not set up) and pair it by QR code through Tailscale Serve; verify a Face ID approval and a deny reach the fake hub
- [ ] 12.3 Run the accessibility lines of `manual-checks.md` on the iPhone and the Mac (largest text, VoiceOver order, Reduce Motion, Reduce Transparency, Increase Contrast, dark mode); verify each is ticked or has a filed fix
- [ ] 12.4 Run the offline lines (Tailscale off on the phone, Mac asleep, hub stopped, Mac off the tailnet); verify each shows its own screen
- [ ] 12.5 Run the background long-poll spike against its pass mark; verify the result is recorded and the setting is removed if it failed
- [ ] 12.6 Install a newer build over each app; verify both stay paired, and that a build under another prefix starts unpaired with the explanation

## 13. End to end against the real hub

- [ ] 13.1 Point `VectorTests` at `crates/cylinder-approval/vectors/v1/` and delete the provisional vectors; verify `swift test` passes and fails when one vector is altered
- [ ] 13.2 Run both apps against `cy-hub serve --dev` with `cy-hub dev box`; verify a request is approved from each app and the box applies the decision signed by CryptoKit
- [ ] 13.3 Publish the dev hub with Tailscale Serve on a free port without replacing an entry; verify the event stream delivers within two seconds and a 300-second summary wait survives
- [ ] 13.4 Pair through the real `cy device pair --json`; verify that one of the sets in the Mac's prompts is the one on the phone, and that the Mac app shows none

## 14. Release signing (later, blocks nothing)

- [ ] 14.1 With a Developer ID certificate available, run `apps/scripts/mac-build.sh release`; verify `stapler validate` and the Gatekeeper assessment succeed and the app still opens paired
- [ ] 14.2 Install the iOS app in `release` mode with an Ad Hoc distribution profile; verify the installed app carries no debugging entitlement and still opens paired
- [ ] 14.3 Record in `apps/docs/signing.md` which certificate kind was used and who created it, without names or identifiers; verify `apps/scripts/check-identity.sh` passes

## 15. Integration checks

- [ ] 15.1 Run `apps/scripts/test.sh`, `check-appearance.sh` and `check-identity.sh`; verify all pass
- [ ] 15.2 Run `apps/scripts/mac-build.sh adhoc` and `check-bundle.sh` on the result; verify a hardened app with no forbidden entitlement
- [ ] 15.3 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test`; verify they are unchanged by this change
- [ ] 15.4 Run `openspec validate approval-apps --strict`; verify it reports the change as valid
