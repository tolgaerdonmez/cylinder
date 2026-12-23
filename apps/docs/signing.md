# Keys, signing and installing

## Modes

`APPROVER_SIGN_MODE` in `apps/Signing.local.xcconfig` picks one; git ignores that file. Copy it from `apps/Config/Signing.example.xcconfig`. The source is the same for all four.

| Mode | For | Needs | Mac keys are in | Limits |
|---|---|---|---|---|
| `adhoc` | Mac only | nothing | a Keychain item that trusts this one build | every new build pairs again; other programs can delete the item |
| `personal` | trying the iPhone app | a free Apple account in Xcode | the data protection keychain | the iPhone app stops after 7 days; no push |
| `team` | daily use on your own Mac, first iPhone builds | a paid team | the data protection keychain | the iPhone build can be debugged from the paired Mac |
| `release` | the iPhone build to rely on; a Mac app for other Macs | a paid team and distribution certificates | the data protection keychain | the Mac app also needs a Developer ID certificate and notarization |

Only `release` needs a Developer ID certificate, and only on the Mac.

## Build and install

```sh
apps/scripts/mac-build.sh [mode]      # builds, signs and checks apps/build/ApproverMac.app
apps/scripts/mac-install.sh           # installs that app to /Applications and starts it
apps/scripts/ios-install.sh [mode]    # builds, installs and starts the iPhone app
```

- `--dry-run` prints every step, and the ones that may need you, and changes nothing.
- When only you can do the next step, the script names it and exits with 3. Do it and run the script again.
- Without a mode the scripts take the one of the local file. `mac-build.sh` without that file builds `adhoc`.
- **In every mode but `adhoc`, Xcode may create certificates, App IDs and profiles in the team** (`-allowProvisioningUpdates`).
- `check-bundle.sh` runs on each signed build. It refuses a Mac app without the hardened runtime or with an entitlement that lets other code in, and an iPhone app that can be debugged in `release` mode.
- The app that an install replaces is kept in `apps/build/previous/`.

## What needs which role

| Step | When | Role in the team |
|---|---|---|
| Sign in to Xcode (Settings > Accounts) | once | none for a personal team, else member |
| Register the iPhone and the Mac | once per device | Account Holder, Admin, App Manager or Developer |
| App IDs, app group, development certificate and profiles | `team`, first build | the same; a Developer needs access to Certificates, Identifiers & Profiles |
| Unlock the iPhone, tap Trust, turn on Developer Mode | first install | none |
| Trust the developer on the iPhone | `personal` | none |
| Distribution certificate and Ad Hoc profile | `release`, iPhone | Account Holder, Admin or App Manager |
| Developer ID Application certificate | `release`, Mac | Account Holder. An Admin may be able to use a cloud-managed one: `mac-build.sh --cloud-certificate release` |
| Notarization login: `xcrun notarytool store-credentials <name>`, then that name as `APPROVER_NOTARY_PROFILE` | `release`, Mac, once | Account Holder, Admin, App Manager or Developer |

The `release` mode has not been run yet: it waits for the certificates.

## Push

A request reaches a closed iPhone app within seconds when all of this is there. Needs a paid team. In an example, `com.example` is your `APPROVER_BUNDLE_PREFIX`.

| # | Step | Where | Role in the team |
|---|---|---|---|
| 1 | Turn on **Push Notifications** for the App ID `com.example.approver`. Automatic signing does it by itself at the build of step 4; do it by hand when that build says that the profile does not support push. The Mac app, the widget and the extension do not need it | Certificates, Identifiers & Profiles > Identifiers | Account Holder, Admin or App Manager |
| 2 | Make the key: topic-specific, for `com.example.approver`, environment Sandbox for `team` mode, Production for `release` mode. Download it, once | Keys | Account Holder or Admin |
| 3 | Give the key to the hub and restart it: [the guide](../../docs/guide.md#push-to-your-iphone) | the Mac with the hub | |
| 4 | Set `APPROVER_PUSH = YES` in `apps/Signing.local.xcconfig` and run `ios-install.sh`. Xcode makes the App ID `com.example.approver.notifications` for the extension, with the app group, and both profiles | this Mac | as for the first build |
| 5 | Open the app once, and look into its settings: "A new request reaches this iPhone within seconds" | the iPhone | |

- The iPhone keeps its pairing and its answer about notifications.
- **The environment has to fit.** An app with development signing gets only `sandbox` pushes, one with distribution signing only `production` ones. The app reads from its profile which it is and tells the hub; a hub without a key for it says no, and the app's settings say that the hub cannot push to it. `check-bundle.sh` refuses a build whose signature does not fit its mode.
- `release` mode needs profiles for distribution for all three App IDs: the app, `.widget` and `.notifications`. Xcode makes them at the export.
- To go back, set `APPROVER_PUSH = NO` and install again.

## Moving to another team

Change `APPROVER_TEAM_ID` and `APPROVER_BUNDLE_PREFIX` in the local file, build, install, and pair each device again under its old name; that replaces the old device. No source changes.
A new team needs a new push key too, and the hub its `--push-team`.
Keys do not move: the access group contains the team, and an App ID that is registered in one team cannot be registered in another.

## The device's keys

| Role | Signs | Prompt |
|---|---|---|
| `auth` | API calls, deny, commands | none, usable after the first unlock |
| `decide` | approve, and once at pairing | Face ID or Touch ID for each signature |
| `kem` | nothing yet; registered for a later relay | none |

The running program's own signature picks the store, never a file or a setting:

| Build | Keys | Stored in |
|---|---|---|
| Debug | software keys, presence `none` | memory: pair again after each start |
| Release, with the access group in its signature; every iPhone release build | Secure Enclave | data protection keychain, that group |
| Release, ad hoc, Mac | Secure Enclave | the default keychain, readable by this build only |
| Mac release build that is not hardened, that lets other code in, or that has another group | none: `notAllowedInThisBuild` | nothing |

- **A Mac takes Touch ID only.** The account password is refused, because a program can type it. With the lid closed and no Touch ID keyboard, approve on the iPhone. An iPhone offers the passcode only when no Face ID or Touch ID is set up, and the roster says so.
- **Enrolling or removing a finger or face ends the decide key.** Reading and denying go on; approving needs a new pairing.
- **No Keychain prompt ever appears.** An item this build may not read counts as "pair again", so a stranger's prompt for the Keychain password is not from this app.

### What is never written to disk

The key blobs, the pinned owner key, the roster version and the hub addresses are written only to the one Keychain item: service `<prefix>.approver`, account `pairing`. Never to a file, a preference, the app group's folder or a log.
A blob matters although it only works on one chip: any other program of the same user can use a blob it can read.
Unpairing deletes the item. There is no second copy.

### Checks by hand

Tests cannot use the Secure Enclave, a finger, or the owner's keychain. After a change in `SecureEnclaveHardware.swift` or one of the storages, check with a release build on the Mac, and 2 to 8 also on the iPhone:

1. The first start and pairing ask for no Keychain password. `security find-generic-password -s <prefix>.approver` finds the item for `adhoc`, and finds nothing for `team`. Do not add `-g` or `-w`.
2. Pairing asks for Touch ID once. Opening the app, denying and ending a grant never ask.
3. Approving asks once, and the prompt names the request and the box. Approving a second request at once asks again.
4. On the Mac the prompt has no password button, also after a wrong finger.
5. Cancel leaves the request pending. So does closing the request while the prompt is up, and the prompt goes away.
6. After five wrong fingers the app says that the check failed, not that it has to be paired again.
7. Installing a newer `team` build keeps the pairing. A newer `adhoc` build says "pair again", without a Keychain prompt.
8. After a restart, before the first unlock, the iPhone's background refresh does not report "not paired".
9. With the lid closed and no Touch ID keyboard, the Mac cannot pair or approve, and says why.
10. Optional, ends the pairing: enrol another finger. Approving says that the fingerprints changed; the lists still load. If it shows another error, note it: `ErrorMapping.decide` has to know it.
