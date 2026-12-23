# Proposal

## Why

Today the apps keep a denial to themselves for six seconds so that it can be undone; an approval goes out at once and has no undo, only `End it`. So the undo lives in the app: what happens when the app is left has to be decided there, and until the six seconds are over the box knows nothing, so an orchestrator can still answer the request.

The owner asked (2026-12-23) that every answer, yes or no, goes to cylinder at once and counts, also when he leaves the app, and that cylinder itself keeps a short time in which the answer can be taken back. Asked whether an approved agent starts at once or waits for that time, he chose that it waits six seconds, for every approval.

## What Changes

- **A box holds a device's decision for six seconds before it counts.** From the moment the box has it, the request is answered: nobody else can decide it. Nothing is granted or denied until the time is over. The time runs on the box's clock and needs neither the app nor the hub.
- **A new signed command, `decision.undo`, takes a held decision back.** The request then waits again, exactly as before. It never gives access, so the auth key signs it, without Face ID. Any paired device that may decide the request can send it.
- **A note after a denial still works:** `decision.hold` keeps a held denial for up to two minutes while the note is written, and the same device may send the denial again with the note.
- **The signed request says that its box holds decisions** (`hold_ms`), and the hub says that it passes take-backs on (`features.undo`). An app offers Undo only when both are there.
- **The agent waits six seconds after every approval from a device** and sees the grant as waiting until then.
- **Decisions made at the box count at once, as today:** `cy approve` and `cy deny` by the owner, and an orchestrator's decision with a reason. Automatic grants have no request and do not change. (The owner's terminal is asked on the card `cylinder-undo-terminal`; this is the recommended answer.)
- **Both apps:** every answer is signed and sent at once. Undo with the ring, six seconds, now after a yes too; `End it` follows it. "Taken back" is said only after the box confirmed it.
- **Contract 1.14**, additions only, with vectors. The proposed text is `contract.md` in this change; the contract files change when the code does.
- **`[grants] hold`** sets the time (default `6s`, `0` turns holding off, at most `30s`).
- Not in this change: taking back from a terminal, Undo on another device than the one that answered (the protocol allows it, the apps do not show it), an undo after the six seconds for an answer that a slow box has not fetched yet, the apps' old way of keeping a denial back as a fallback for older boxes, pausing the time of an approval.

## Capabilities

### New Capabilities

- `decision-undo`: how a box holds, finishes and takes back a device's decision, and what the hub and a waiting agent see meanwhile.
- `approver-undo`: what both apps send, show and say around an answer and its undo.

### Modified Capabilities

None. `openspec/specs/` is empty; the rules this change builds on are in the unarchived changes `remote-approval`, `grant-scope`, `partial-grant` and `approval-apps`.

## Impact

- `crates/cylinder-approval`: `Request.hold_ms`, two command kinds, the rule for a second denial, sync fields, vectors.
- `src/approval/` (store, apply, sync), `src/grant/` (deciding, expiry, waiting), `src/privileged/`, `src/config.rs`.
- `crates/cylinder-hub`: commands, decisions, sync, events, feed, development tools.
- `apps/CylinderApproverKit` (protocol, core, both UIs), on top of the branch `apps-mac-calm`.
- `nix/tests/linux-priv.nix`, `docs/guide.md`, `SECURITY.md`, both contract files.
- **Agents wait six seconds longer for every approval from a device.** Denials reach the agent six seconds after they were given, as they do today through the apps.
