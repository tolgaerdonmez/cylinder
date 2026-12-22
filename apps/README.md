# Approver apps

A Mac menu bar app and an iPhone app that show cylinder's pending requests and let the owner approve or deny them.
Both are clients of the hub (`cy-hub`); neither is needed to use cylinder.
The plan is the OpenSpec change `approval-apps`, the protocol is the contract of the change `remote-approval`.

**Status: scaffold.** The package has its interfaces, contract models and fixtures. The logic, the screens and the apps are still placeholders.

## Test

Needs a Mac with Xcode 26 or newer, and nix (it runs XcodeGen without installing it).

```sh
apps/scripts/test.sh            # check scripts, package tests, unsigned compile for macOS and iOS
apps/scripts/test.sh package    # only the package tests
apps/scripts/test.sh apps       # only the app targets
apps/scripts/test.sh checks     # only the check scripts
```

It needs no Apple account, no device, no simulator and no signing file, and shows no prompt.
With an iOS simulator runtime installed it also compiles the iPhone app for the simulator.
CI runs the same script (`.github/workflows/apps.yml`), only when something under `apps/` or the workflow itself changes.

To work in Xcode, generate the project first. It is ignored by git; run this again after adding or removing a file in an app target:

```sh
apps/scripts/gen.sh
```

## Build and install

```sh
apps/scripts/mac-build.sh adhoc    # the Mac app without an Apple account, at apps/build/ApproverMac.app
apps/scripts/mac-install.sh        # install it to /Applications and start it
apps/scripts/ios-install.sh        # the iPhone app; needs a team and the local signing file
```

Each takes `--dry-run`. [docs/signing.md](docs/signing.md) has the modes, what needs you, where the keys are, and the checks by hand.

## Layout

| Path | What |
|---|---|
| `CylinderApproverKit/` | The Swift package. Nearly all code is here. |
| `ApproverMac/`, `ApproverIOS/`, `ApproverWidget/` | The app targets: entry point, platform glue, `Info.plist`, entitlements. |
| `ApproverNotificationService/` | Built only with `APPROVER_PUSH = YES` (`project.push.yml`). |
| `project.yml`, `Config/` | The Xcode project (XcodeGen) and every build setting. |
| `scripts/` | `test.sh`, `gen.sh`, the build and install scripts, the checks, and what they share. |
| `docs/signing.md` | Signing modes, installing, the device's keys. |

Package modules, each using only those above it:

| Module | What |
|---|---|
| `ApprovalProtocol` | Signed objects, encodings, digest, verification, six words, signed API calls |
| `ApprovalKeys` | The device's three keys and the one Keychain item |
| `HubClient` | The calls of `cylinder-hub/1`, errors, the event stream, why the hub cannot be reached |
| `ApproverCore` | Pairing, deciding, lists, cache: facts and actions, no layout |
| `ApproverUI` | Views for both apps |
| `FakeHub`, `fake-hub` | The hub for tests and development. Uses the first three modules, linked by no app |

## Working on a module

- **`API.swift` is the interface others compile against.** Its functions call `…Implementation` types that sit in `Stubs.swift`. Write the real ones in your own files, then delete `Stubs.swift`; `API.swift` stays as it is.
- A stub fails safe: nothing verifies, nothing pairs, nothing can be approved.
- **Decode and encode contract types with `ContractJSON`.** It maps `maxTtlMs` to `max_ttl_ms`; a plain `JSONDecoder` fails.
- Codes such as `Tier` are open: a value from a newer hub decodes. A `switch` needs a `default` that is the safe branch.
- **Text of type `AgentText` was written by an agent.** Show it with `AgentTextView`, marked as the agent's words.
- Screens read the `…Providing` protocols of `ApproverCore`. `Fixtures` and `FixtureSession` give every request, phase and offline case without a hub, in debug builds only.
- No third-party package: this code signs approvals.

## Shared files

`CylinderApproverKit/Package.swift`, every `API.swift`, `project.yml`, `project.push.yml`, `Config/` and `scripts/lib.sh` have one owner, the scaffold step of the plan.
Ask for a change instead of editing them: other work compiles against them at the same time.
A new check is a new `scripts/check-<name>.sh` with a `--self-test` that proves it can fail; `test.sh` picks it up.

## Signing

Who signs is written in `apps/Signing.local.xcconfig`, which git ignores. `apps/Config/Signing.example.xcconfig` is the file to copy, and explains the four modes.
No team, profile, certificate or device belongs in a committed file; `scripts/check-identity.sh` fails when one is there.
Without the local file everything above still works.

The apps read these from their Info.plist:

| Key | Value |
|---|---|
| `ApproverKeychainService` | Service of the Keychain item |
| `ApproverKeychainGroup` | Keychain access group, usable only when the signature carries it |
| `ApproverAppGroup` | App group of the iPhone app and its widget (display data only) |
