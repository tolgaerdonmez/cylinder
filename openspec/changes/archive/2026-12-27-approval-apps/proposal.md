# Proposal

## Why

The owner asked (2026-12-22) for a macOS menu bar app and a native iOS app with which he sees and decides every request his agents make, "so users can always be on top of things even though agents are running elsewhere".
Today a request waits until the owner types `cy approve` at the machine, and nothing shows him what his agents were granted without being asked: in one real database 7826 of 7852 grants were approved automatically.
The `remote-approval` change gives cylinder signed requests, signed device decisions and a hub (`cy-hub`) on the owner's Mac; this change builds the two apps that speak to it.

## What Changes

- **One Swift package, `CylinderApproverKit`**, in `apps/`: the signed objects of `cylinder-approval/1`, the client of `cylinder-hub/1`, device keys in the Secure Enclave, the shared state and the shared SwiftUI views. It is tested on a Mac without a device, against the JSON test vectors the Rust crate ships.
- **A macOS menu bar app, "Cylinder Approver"**: a panel with what needs the owner, what runs now and today's activity; approve with Touch ID, deny, end a grant, pair a phone, manage devices. It is its own app, not a module of another menu bar app, because it holds approval keys.
- **A native iOS app** (SwiftUI, Liquid Glass through the system components): the waiting requests as a deck of cards with the whole request on each, swiped or answered by button; behind one button who has access now, earlier requests, activity, machines and settings; pairing by QR code or link, approve with Face ID, deny with an undo, end a grant. It reaches the hub over the owner's tailnet only.
- **A dangerous request looks and behaves differently from a harmless one**, driven only by the risk fields cylinder signs into the request: its own place and colour, the safe action as the default, and one extra deliberate step before Face ID.
- **Honest behaviour without push**: live while the app is open, background refresh, a badge, a local notification, a widget with its age shown; every offline case has its own screen. The push registration code is in place and off until the hub offers push.
- **A fake hub** in the package, so both apps are built and tested before `cy-hub` exists, and replaced by `cy-hub serve --dev` for the end-to-end check once it does.
- **Command-line build, signing and install** for the Mac and the iPhone, in four signing modes chosen by a local, ignored file: ad hoc, a free personal team, development signing in a paid team, and release signing (Developer ID with notarization on the Mac, Ad Hoc distribution on iOS). Release signing is a separate, later step that nothing else waits for. No team identifier, organisation name or bundle prefix is committed.

Nothing in the Rust crates changes. No existing behaviour changes.

## Capabilities

### New Capabilities

- `approver-kit`: what the shared package must verify, sign and refuse, and how it is tested without a device.
- `approver-pairing`: pairing a device with the hub, the key check, pairing again, and what happens when a device is removed.
- `approver-requests`: the pending list, the request screen, approve and deny, the treatment of dangerous requests, and every end state of a request.
- `approver-overview`: what is shown first, activity without noise, active grants and ending them, boxes and devices.
- `approver-connectivity`: reaching the hub over the tailnet, each offline state, what works before push, and where push plugs in.
- `approver-appearance`: Liquid Glass on the navigation and control layer only, minimum OS versions, and accessibility.
- `approver-build`: building, signing, installing and updating both apps from the command line without committing signing identity.

### Modified Capabilities

None. `openspec/specs/` is still empty, and this change adds no requirement to a capability of another change. It depends on the protocol capabilities of the `remote-approval` change (`cylinder-approval/1`, `cylinder-hub/1`) and restates none of them.

## Impact

- New top-level directory `apps/` (Swift, about 9 to 12 thousand lines): `apps/CylinderApproverKit` (package), `apps/ApproverMac`, `apps/ApproverIOS`, `apps/ApproverWidget`, `apps/project.yml`, `apps/scripts`, `apps/Config`.
- `.gitignore`: `apps/Signing.local.xcconfig`, `apps/build/`, `apps/*.xcodeproj`, `.build/`.
- CI: one new macOS job that runs `swift test` for the package and compiles the iOS targets without signing. No change to the Rust jobs.
- Tools, never installed globally: Xcode 26 or newer with the iOS SDK; XcodeGen through `nix shell nixpkgs#xcodegen`.
- Depends on the `remote-approval` change for `cy-hub`, `cy device pair|remove` and `crates/cylinder-approval/vectors/v1/`. Until those exist the apps build and test against the fake hub and provisional vectors.
- Owner steps (each named in `implementation-plan.md`): sign in to Xcode once, pair each device once, allow notifications, and in a paid team the registrations his role there allows; a Developer ID certificate is needed only for release signing.
- Out of scope: the push sender and the notification service extension's release (the seam is built, the feature is off), Live Activities, an end-to-end envelope and a hosted relay, request kinds other than `grant`, an Apple Watch app, App Store distribution, Android.
