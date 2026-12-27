# Proposal

## Why

A request that waits for the owner reaches his iPhone late or not at all while the app is closed: iOS runs the background refresh when it likes, and never after a force-quit. He used the app and asked why no notification came. The contract of `remote-approval` fixed the place for push from the start; the sender is missing.

## What Changes

- **The hub sends pushes** through Apple's push service with the owner's key: an alert when a request begins to wait for a device that may decide it, and a silent push when it is over, so that the app takes the notification away.
- **`cy-hub serve` takes the keys**: `--push-team`, `--push-sandbox-key` and `--push-production-key`, one key for each of Apple's two services. Without a usable key everything works as before and `features.push` is `false`.
- **The iPhone app registers** when it was built with push and the hub offers it, and its settings say whether a request reaches a closed app within seconds or late, and why late.
- **The notification service extension** fetches the request over the tailnet, checks it, and only then replaces the generic text.
- **`cy-hub dev apns`** plays Apple's service on this machine, so that everything except the phone can be tested without an Apple account.
- **`cy approvals status`** says whether the hub pushes.
- **Contract:** no new field, path or code. The text of "Push target" says what is true now.
- Not in this change: pushes about activity, time-sensitive notifications, Live Activities, another push service than Apple's, a push to the Mac app (it follows the hub while it runs).

## Capabilities

### New Capabilities

- `push-notifications`: when the hub pushes, what a push may say, how the key is kept, and what the app does with a push.

### Modified Capabilities

None. `openspec/specs/` is empty; the rules this change builds on are in the unarchived changes `remote-approval` (contract 5.3, "The push target is reserved") and `approval-apps` (`approver-connectivity`).

## Impact

- `crates/cylinder-hub`: `apns.rs`, `push.rs`, `dev/apns.rs`, two tables, four options. Dependencies: `jsonwebtoken` (already used by `cy`), `h2` (already there through `reqwest`).
- `src/approvals_cli.rs`: the status line.
- `apps/`: `ApproverCore`, the settings, the iPhone target, the extension, the build checks, `real-hub.sh`.
- `docs/guide.md`, `SECURITY.md`, `apps/docs/`, both contract files.
- Whoever runs it needs a paid Apple team with a push key. Nobody else needs anything.
