# Implementation Plan

## Technical Decisions

### D1: The connection to Apple

- **Options considered**: a crate for APNs; `reqwest` with HTTP/2 and `jsonwebtoken`.
- **Choice**: the second.
- **Rationale**: both are in the tree already, and the protocol is one `POST` with six headers. Three settings matter: HTTP/2 without an upgrade, no redirects (the provider token goes to Apple only), and a keep-alive while a push is under way, because a Mac that slept has a dead connection.

### D2: Where the queue lives

- **Options considered**: memory; a queue table that the sync fills; a table of states that a task derives.
- **Choice**: the third, `pushes` with one row per request and device.
- **Rationale**: design D1. The states are in the head of `push.rs`.

### D3: The stand-in for Apple

- **Options considered**: a fake inside the test; a server in `cylinder_hub::dev` with a command.
- **Choice**: `dev::apns::StandIn` and `cy-hub dev apns`, on the `h2` crate.
- **Rationale**: the hub's tests, the apps' `real-hub.sh` and a person at a terminal use the same one. `h2` keeps HTTP/2 out of the hub's own listeners. The stand-in checks what Apple checks: token, headers, push type, priority, sizes. `--push-server` takes a loopback address only, so no option can send a provider token anywhere else.

### D4: Testing the extension

- **Options considered**: a test target in Xcode, which needs a simulator; the logic in the package.
- **Choice**: `PushAnswer` in `ApproverCore`, with the system's own content classes. The extension target only passes on.

## File / Module Layout

**Hub** (`crates/cylinder-hub/`)

- `src/apns.rs` (new): keys, provider token, one push, what an answer means, what is logged.
- `src/push.rs` (new): registration, what is due, the sender task.
- `src/dev/apns.rs` (new): the stand-in.
- `src/store.rs`, `src/serve.rs`, `src/main.rs`, `src/api_client.rs`, `src/api_box.rs`, `src/lib.rs`, `src/dev/mod.rs`, `Cargo.toml`, `README.md` (modified).
- `tests/push.rs` (modified).

**Box**: `src/approvals_cli.rs`, `tests/devices.rs` (modified): the status line.

**Apps** (`apps/`)

- `CylinderApproverKit/Sources/ApproverCore/Push.swift` (new): registration, `PushConfiguration` from the build, the text, `PushAnswer`.
- `ApproverCore/API.swift`, `Notifications.swift`, `PendingStore.swift`, `Session.swift`, `FixtureSession.swift`; `ApproverUI/SettingsView.swift`, `Wording.swift` (modified).
- `ApproverIOS/AppDelegate.swift` (new); `AppModel.swift`, `ApproverIOSApp.swift`, `Notifications.swift`, `Info.plist` (modified).
- `ApproverNotificationService/NotificationService.swift`, `scripts/{gen,lib,test,check-bundle,real-hub}.sh`, `Config/Signing.example.xcconfig` (modified).
- Tests: `PushTests.swift`, `RealHubTests.swift`, `Rig.swift`, `WordingTests.swift`.

**Docs**: `docs/guide.md`, `SECURITY.md`, `apps/README.md`, `apps/docs/signing.md`, `apps/docs/manual-checks.md`, both contract files.

## Data & Migrations

- `hub.db` gets the tables `push_targets` and `pushes`, made at the start when they are missing. An older hub ignores them; no step back is needed.
- A device registers at its next connection. Deleting the hub's folder loses the targets until then.

## Build Steps

1. The hub's sender with the stand-in - `apns.rs`, `push.rs`, `dev/apns.rs` - `cargo test -p cylinder-hub --test push` passes.
2. The core of the apps - `Push.swift`, settings - `swift test` passes.
3. The iPhone target, the extension and the build checks - `apps/scripts/test.sh` passes with the extension built.
4. Both against each other - `apps/scripts/real-hub.sh` passes with push on.
5. Contract, guide, security, manual checks.
6. By hand, by whoever holds the Apple account and the phone: capability, key, profiles, install, `manual-checks.md`.

## Test Plan

| Scenario | Test |
|---|---|
| No key | `tests/push.rs::without_a_key_push_is_501` |
| Others can read the key | `tests/push.rs::a_key_others_can_read_is_not_used_and_the_hub_runs` |
| Apple refuses the key | `tests/push.rs::a_refused_key_is_not_offered_until_it_works` |
| The wrong environment | `tests/push.rs::a_registration_is_checked` |
| The app was deleted | `tests/push.rs::a_token_that_is_gone_is_dropped`, `a_registration_apple_refuses_is_refused_by_the_hub_too` |
| A removed device | `tests/push.rs::removed_devices_get_nothing`, `RealHubTests.aClosedAppHearsOfARequest` |
| A strong request; the box refuses a decision | `tests/push.rs::only_devices_that_may_decide_and_once` |
| Decided elsewhere | `tests/push.rs::a_request_that_ends_elsewhere_is_taken_away`, `an_expired_request_is_taken_away_too`, `nobody_hears_of_a_request_that_is_over` |
| What Apple sees | `tests/push.rs::an_alert_is_what_the_contract_says_and_nothing_of_the_request` |
| Apple cannot be reached (log) | `tests/push.rs::the_log_names_neither_a_request_nor_a_device_token` |
| Apple is silent | `tests/push.rs::a_silent_apple_holds_nobody_up`, `it_tries_again_and_gives_up_after_seven_times` |
| The hub restarts | `tests/push.rs::what_was_due_goes_out_after_a_restart` |
| The phone is off the tailnet | `PushTests.theGenericTextStays`, `theTimeIsUp` |
| The phone was away | `PushTests.aRequestThatIsOverMakesNoSound` |
| Generic text (tap) | `PushTests.aTapOpensItsRequest`; on a phone by hand |
| Push works; Apple stopped taking the key | `PushTests.registersOnceForEachToken`, `everyConnectionRegistersAgain`, `WordingTests.whetherARequestArrivesAtOnce` |
| Notifications are off | `PushTests.whetherNotificationsAreAllowed`; on a phone by hand |

## Verification

- `cargo test -p cylinder-hub`, `cargo test --test devices`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`: pass.
- `apps/scripts/test.sh`: passes, and builds the app with the extension.
- `apps/scripts/real-hub.sh`: passes with push on, and nothing goes to Apple.
- `diff openspec/changes/remote-approval/contract.md docs/approval-contract.md`: no output.
- `npx -y @fission-ai/openspec@1.14.3 validate push-notifications --strict`: valid.
- `apps/docs/manual-checks.md`, "Push", on the owner's iPhone.
