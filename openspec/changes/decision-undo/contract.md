# Contract 1.14: proposed text

The proposal, as it went into the contract with task 1.1 (`openspec/changes/remote-approval/contract.md` and its copy `docs/approval-contract.md`). The contract is the normative text; where the two differ, it counts. Additions only: nothing of 1.13 is removed or renamed. Each part below says where it goes.

## Status line

`Status: **1.14, frozen for milestone 1**`

## Section 2, a new rule 14

14. **Offer Undo only when the signed request has `hold_ms` and `GET /v1/info` says `features.undo`.** Send every answer, yes or no, the moment it is given; keep none back. Draw the time to undo from `hold_ms`, counted from the tap, never longer than `resolution.held.left_ms` allows. Say that an answer was taken back only after the command's state is `applied`. Without `hold_ms` or without `features.undo`, offer neither Undo nor a note after the denial.

## Section 3, "Keys" table

Row "Device **auth key**", column "Used for": `every API call, deny, commands (also decision.undo and decision.hold)`.

## Section 4.1, the request

A new top-level field, after `roster_version` in the example:

```json
"hold_ms": 6000
```

- `hold_ms`: how long this box holds a device's decision before it counts (4.2, "A held decision"). Present when the box holds decisions; absent from a box older than 1.14 and from a box where holding is switched off. Such a box applies a decision at once. A value from 1000 to 30000.

## Section 4.2, after "A request is decided once."

**A held decision (since 1.14).** A box whose request has `hold_ms` does not apply a device's decision when it takes it. It holds it:

- From that moment the request is answered: every other decision for it is refused with `decided`, whoever signs it, and an orchestrator cannot decide it either.
- Nothing is granted or denied yet. The requester sees the request as waiting.
- The hold ends `hold_ms` after the box took the decision, on the box's clock. Then the box checks the decision once more against its roster and applies it. No device, app or hub is needed for that.
- Until the hold ends, `decision.undo` (4.3) takes the decision back, and the request waits again as before. **A decision that was taken back never counts again**, however often it is handed over: the box remembers its digest. A new answer is a new decision with a new `decided_at`.
- A decision the box took before `expires_at` is applied at the end of its hold, also when `expires_at` lies in between.
- `constraints` and `note` are applied with the decision at the end. Lifetimes count from there.
- **One decision may follow a held one:** a `deny` by the same device, with a later `decided_at`, for a request whose held decision is that device's `deny`. It takes the place of the first and is held for `hold_ms` from then, also when `expires_at` lies in between. This is how a note follows a denial. When it comes too late it is refused, and the first denial stands.

A decision signed by the owner key is not held, and neither is one made at the box by an orchestrator or with the owner's factor. They count at once.

## Section 4.3, the command

Replace "Version 1 has one command" by:

Version 1 has three commands.

- `grant.end` ends the grant and every grant made from it. It only takes access away, so the auth key may sign it.
- `decision.undo` (since 1.14) takes a held decision back:

  ```json
  {
    "v": 1, "id": "cm_3m1x8d4b6n5h2k9q0v7c", "command": "decision.undo",
    "box": "devbox", "request": "ar_5h2k9q0v7c3m1x8d4b6n",
    "decision": "sha256:4c1d…64 hex", "device": "dv_3f9c21aa07be4d10",
    "issued_at": 1797175402000, "expires_at": 1797261802000
  }
  ```

  `decision = "sha256:" + lowercase hex(SHA-256(decision body bytes))`, over the decoded `body_b64` of the decision it takes back. It has no `grant`. A box applies it when the device's `tiers` include the request's tier, the box holds exactly that decision, and the hold has not ended. The request then waits again: same bytes, same `expires_at`, open to everyone who could decide it before. It gives no access and ends none, so the auth key may sign it, without a prompt.
- `decision.hold` (since 1.14) keeps a held **denial** longer:

  ```json
  {
    "v": 1, "id": "cm_0v7c3m1x8d4b6n5h2k9q", "command": "decision.hold",
    "box": "devbox", "request": "ar_5h2k9q0v7c3m1x8d4b6n",
    "decision": "sha256:4c1d…64 hex", "hold_ms": 120000,
    "device": "dv_3f9c21aa07be4d10",
    "issued_at": 1797175402000, "expires_at": 1797176002000
  }
  ```

  `hold_ms`: from 1000 to 120000. The hold then ends `hold_ms` after the box took the denial, when that is later than its end now. A box refuses it for an approval. An app sends it while the owner writes a note, and sends the denial again with the note when he is done (4.2).
- `grant.end` has `grant` and neither `request`, `decision` nor `hold_ms`; the other two have `request` and `decision` and no `grant`. A box and a hub refuse a command with a field that does not belong to it.
- `expires_at` is at most 24 hours after `issued_at`. A box applies a command once (by `id`). **Give a `decision.undo` the full 24 hours.** It can only hit the one decision it names, and only while that is held. A box that was away for an hour gets the answer and its take-back in one call, and a take-back that ran out by then would leave the answer standing.

## Section 5.2, the error table

| HTTP | `code` | Meaning for the app |
|---|---|---|
| 409 | `not_held` | no decision with this digest waits for or is held by the box: the request waits again, was answered anew, or is final. The body has `"request"`. |

## Section 5.3

### `GET /v1/info`

`"features": { "events": true, "push": false, "scope": true, "partial": true, "undo": true }`

A hub without `features.undo` is older than 1.14 and refuses `decision.undo` and `decision.hold` as `unsupported_version`.

### `GET /v1/requests` and `GET /v1/requests/{id}`

- `state: "submitted"` now also covers a decision its box holds. There is no new state.
- `resolution` gains one field:

  ```json
  "held": { "left_ms": 5200 }
  ```

  Present while the box holds the decision, `null` otherwise and from a hub or box older than 1.14. `left_ms` is what was left of the hold when the hub wrote this answer, worked out from the box's own clock; `0` when the time is over and the box has not reported yet. `confirmed_by_box` stays `false` until the decision is final.
- After `decision.undo` was applied the request is `pending` again with `resolution: null`. `last_refusal` is not touched.
- The hub does not expire a request while its box holds a decision for it.

### `POST /v1/requests/{id}/decision`

Two rows more in the table:

| Result | How it arrives |
|---|---|
| accepted, the box holds it | `200`, `state` `submitted` with `resolution.held`; `approved` or `denied` follows as a `request` event when the hold ended |
| a second denial of the same device over its held denial | `200`, as the row above; the hold starts anew |
| a second denial that came too late | `409 already_decided`: the first one counted, without the note. Behind a box that has not answered within the 3 seconds, `200` with `submitted`, and then `denied` with the first `note` |

The hub waits up to 3 seconds for the box to take the decision, not for the end of the hold. Any other decision for a `submitted` request gets `409 already_decided`, as before. A decision that was taken back and is posted again gets the request as it stands, and is not taken again.

### `POST /v1/commands` and `GET /v1/commands/{id}`

For `decision.undo` and `decision.hold`:

| Result | How it arrives |
|---|---|
| the box did it | `200`, `state` `applied` |
| the hold was over, or the command ran out | `200`, `state` `expired`: the decision is final |
| the box refused it | `200`, `state` `refused`; `message` says why |
| the box has not fetched it | `200`, `state` `queued`; a `command` event follows |
| no such decision waits or is held | `409 not_held`, with `request` |
| the request's box does not hold decisions | `400 invalid` |
| this device may not decide the request's tier | `403 tier_not_allowed` |
| no such request | `404 not_found` |

`already_ended` is not used for these commands. The hub never changes a request because it took such a command: the request changes when its box reports. As for `grant.end`, the hub waits up to 3 seconds for the box.

### `GET /v1/activity`

- `approval.held` (`routine`): a box took a device's decision into hold.
- `approval.undone` (`notable`): a device took its answer back. `title` names the request ("github-worker on acme/lib: answer taken back"), `detail` the device ("by phone"), `decided_by` is `device`.

## Section 6

One line more: **No Undo from another device or from a terminal in the apps and in `cy`.** The protocol lets any device that may decide a request take its answer back.

## Section 7, vectors

- `request-grant-hold.json`: a request with `hold_ms`, an approval and a denial for it, and the denial again with a note.
- `command-decision-undo.json`, `command-decision-hold.json`: the commands for those decisions, signed with the auth key, and one `decision.undo` signed with the decide key.
- `negative.json`: `decision.undo` with a `grant`, `grant.end` with a `request`, `decision.undo` without `decision`, `decision.hold` with `hold_ms` 300000, `decision.hold` without `hold_ms`, `hold_ms` of 500 in a request.
- `cy-hub dev box` holds decisions (`--hold-ms`, default 6000, `0` for a box that does not). `cy-hub dev device undo <request>` and `cy-hub dev device hold <request> --ms <n>` send the commands.

## Section 8, one paragraph more

**What an undo is worth.** On an enforced box the six seconds are the box's own: no app, hub or agent can shorten them, and a take-back that the box applied is real. A take-back is carried, not guaranteed: if it does not reach the box in time, the decision counts, and the command's state says `expired`. On a box where a waiting job carries the hub's answers itself, that job can leave a take-back out. On a box that is not enforced the hold is a convenience, like the approval.

## Appendix: the box side

- A sync body's `wait` may carry `holding`, the digest of the decision the box holds for that request. The hub then answers the call as soon as another decision or a command for the request waits, or the request is closed. A body without `scope` is also answered as soon as anything else waits for the box that it does not hold yet, because the run that waits is the one that would fetch it: answers given in a row are each held at once.
- A resolution may carry `held`: `{ "decision": "sha256:…", "verb": "approve", "device": "dv_…", "at": 1797175400000, "until": 1797175406000, "note": null }`, with `state: "pending"`. The times are the box's clock, like `time` of the same body. After a take-back it carries `undone`: `{ "decision": "sha256:…", "device": "dv_…", "at": 1797175403000 }`. Both fields are left out when they do not apply. A hub older than 1.14 ignores a `pending` resolution without a refusal, so it ignores these.
- `commands` in the answer may hold `decision.undo` and `decision.hold`. An answer to a body with `scope: "requests"` holds those for the requests the body names, and still no `grant.end`. Such a body carries their results in `commands`.
- A box takes an answer in the order roster, decisions, commands about decisions, other commands. So a decision and its take-back in one answer leave the request waiting.
- A box older than 1.14 refuses the two commands as `unsupported_version` and reports them `refused`.

## Change list

- 2026-12-23, 1.14: an answer counts when the box has it, and can be taken back for six seconds there. Additions only.
  - Request: `hold_ms` (4.1). A held decision, and the second denial of the same device (4.2).
  - Commands `decision.undo` and `decision.hold` (4.3). Rule 14 (section 2).
  - `features.undo`, `resolution.held`, error `not_held`, the command results for the new commands, `approval.held` and `approval.undone` in the activity (5.2, 5.3).
  - Sync: `wait.holding`, `held` and `undone` in a resolution, commands about decisions in a scoped answer (appendix).
  - Vectors `request-grant-hold.json`, `command-decision-undo.json`, `command-decision-hold.json`, and negative cases (section 7).
  - Update order: none. Every mix of older and newer boxes, hubs and apps works; Undo is offered only when box and hub are both 1.14.
