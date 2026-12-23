# Tasks

## 1. Hub

- [x] 1.1 Read the keys, sign the provider token and send one push (`apns.rs`), with the stand-in for Apple (`dev/apns.rs`); verify the unit tests of `apns.rs` pass
- [x] 1.2 Keep one target per device and derive what is due (`push.rs`, two tables), drop targets of devices that leave; verify `cargo test -p cylinder-hub --test push` passes
- [x] 1.3 Add `--push-team`, `--push-sandbox-key`, `--push-production-key`, `--push-server` and `cy-hub dev apns`; verify `the_log_names_neither_a_request_nor_a_device_token` passes, which runs the program
- [x] 1.4 Say in `cy approvals status` whether the hub pushes; verify `status_says_whether_the_hub_pushes` passes

## 2. Apps

- [x] 2.1 Register at every connection and say which of the two applies (`PushProviding.reach`); verify `PushTests` pass
- [x] 2.2 Move the extension's work into the package (`PushAnswer`), with the badge and without a sound for what is over or known; verify `theExtensionChangesThePush`, `theGenericTextStays` and `theTimeIsUp` pass
- [x] 2.3 Connect the iPhone target: token, silent push, tap, permission in the settings; verify `apps/scripts/test.sh apps` builds it with the extension
- [x] 2.4 Check a built app for the parts of push and for the environment in its signature; verify `check-bundle.sh --self-test` passes
- [x] 2.5 Run `real-hub.sh` with push on; verify `aClosedAppHearsOfARequest` passes
- [x] 2.6 Keep the card of a tapped push on top when the app comes to the front; verify `whatWasOpenedOnTheWayBackStaysOnTop` and, in a simulator, `apps/scripts/ios-touch.sh testAPushOpensItsCard` pass

## 3. Contract and docs

- [x] 3.1 Say in both contract files what push does now; verify they are identical
- [x] 3.2 Update the guide, `SECURITY.md`, the hub's README, `apps/README.md`, `signing.md` and `manual-checks.md`; verify every option in them is in `cy-hub serve --help`

## 4. With the Apple account and the phone

- [ ] 4.1 Create the topic-specific key for `sandbox`, turn on the push capability, hand the key to the hub and restart it; verify `cy approvals status` says `push is on`
- [ ] 4.2 Build the app with `APPROVER_PUSH = YES` and install it; verify its settings say that a request arrives within seconds
- [ ] 4.3 Go through "Push" in `apps/docs/manual-checks.md` on the owner's iPhone
- [ ] 4.4 For a build in `release` mode: a second key for `production`; verify the same
