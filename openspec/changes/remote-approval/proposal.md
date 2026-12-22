# Proposal

## Why

The owner can only answer cylinder at the machine that asks: Touch ID on the Mac, a passphrase at a box's terminal, or a quote an orchestrator relays.
Agents now run on other machines, so requests wait where nobody looks, jobs on a `cy-priv` box cannot ask for more at all, and a pending request that ran out of time still shows as `pending` weeks later.
The owner wants to see and decide every request from a Mac app and an iPhone app, and to stay on top of what agents hold even when nothing needs approval (nearly all grants are `auto`).

## What Changes

- **Signed approval objects** (`cylinder-approval/1`): a pending grant becomes a request signed by its box; a paired device answers with a decision signed by a key in its Secure Enclave and bound to the request's digest; the box verifies it. A paired device may satisfy `word` and `strong`. `cy approve` on the Mac signs the same kind of decision with the owner key, so there is one checking path.
- **Kernel rule:** `word` accepts an owner factor as well as a quote, and a verified device decision is an owner factor (`approver-device`).
- **Approver devices and a roster:** `cy device pair|list|remove` and `cy approvals init|status|sync|enable-box`. The roster is one owner-signed file: devices, boxes and the hub address. Pairing is a one-time link or QR code, a six-word key check, and the owner's confirmation on the Mac.
- **The hub** (`cy-hub`, a new binary): one small HTTP service on the owner's Mac, reached by the Mac app over loopback and by the iPhone and remote boxes over the tailnet. It carries requests, decisions and commands, and keeps a read-only view (activity, grants, boxes, devices) for the apps. It holds no authority and never touches cylinder's state.
- **Coordination for agents:** `cy grant wait`, `cy deny`, a required explanation (`--what`, `--why`) on every request that needs the owner, withdrawing a pending request, a note from the owner back to the agent, and a fix for stale pending and never-resumed approved grants (they expire, visibly).
- **Jobs can ask:** a job requests a child grant from inside its grant, with limits; on a `cy-priv` box through new lease-authenticated operations (today it cannot ask at all). `cy axi request` wraps it.
- **Staying on top:** an activity feed that groups routine events, active grants across boxes, and ending a grant from an app with a signed command.
- **Push has a fixed place** in the app contract (register a target, content-free wake) but is not built here.
- Not in this change: an end-to-end envelope and a hosted relay, request kinds other than grants (they show in the feed as waiting at a terminal), teams, `cy audit` and `cy axi audit`, the plugin seam for other carriers, the apps themselves (change `approval-apps`).

Nothing changes for a box without a roster: today's behaviour stays.

## Capabilities

### New Capabilities

- `approval-objects`: the signed request, decision, command and roster, and the rules a box applies before a decision or command counts.
- `approver-devices`: pairing a device, the owner-signed roster, what a device may decide, replacing and removing devices, enabling a remote box.
- `approval-hub`: the hub's role and limits, its client API and box API, live updates, the nudge hook and the reserved push target.
- `request-coordination`: how an agent asks, waits, learns the result and gives up; expiry of pending and approved grants; requests from jobs and their limits.
- `owner-activity`: the activity feed and its levels, grants across boxes, daily counts, and ending a grant from a device.

### Modified Capabilities

None. `openspec/specs/` is empty; the grant, tier and prompt rules this change builds on live in unarchived changes (`github-slice`, `core-rest`, `linux-worker-user`), so the new rules are written as added requirements.

## Impact

- **New crate** `crates/cylinder-approval` (objects, signing, verification, test vectors; no I/O) and **new crate** `crates/cylinder-hub` (binary `cy-hub`).
- **Core:** `src/grant/` (expiry, explanation, child limits, deny, wait), `src/kernel/mod.rs` (`word` accepts a factor), new `src/approval/` (request store, roster, verification, hub sync), `src/cli.rs` (new commands), `src/state.rs` (new columns and tables).
- **`cy-priv`:** new operations (`request`, `wait`, `deny`, `approvals-sync`) and a new owner-signed action that installs a roster; `nix/module.nix` gains a one-minute sync timer.
- **Plugin `axi`:** `cy axi request`.
- **Dependencies:** `p256` (device keys), `axum` (hub only; `tokio` is already used).
- **Docs:** `README.md`, `SECURITY.md`, `docs/guide.md`.
- **App contract:** `contract.md` in this change folder (version 1.3) is the interface the apps build against; this change copies it to `docs/approval-contract.md`.
- **Outside the repository:** Tailscale Serve on the owner's Mac and a login service for `cy-hub`.
