# decision-undo Specification

## Purpose
A device's answer to a request counts from the moment its box has it, becomes final a few seconds later, and can be taken back until then, whether or not the app that sent it is still open.

## Requirements

### Requirement: A box says that it holds answers
The signed request of a box that holds decisions SHALL carry `hold_ms`, the time this box holds a device's decision before it counts. The time SHALL be `[grants] hold`, six seconds unless set, at most thirty seconds. A box where it is `0` SHALL leave `hold_ms` out and SHALL apply a device's decision at once.

#### Scenario: The default
- **WHEN** a box makes a request and `[grants] hold` is not set
- **THEN** the signed request has `hold_ms` 6000

#### Scenario: Holding turned off
- **WHEN** `[grants] hold` is `0` and a device approves a request of that box
- **THEN** the request has no `hold_ms` and the grant is approved at once

#### Scenario: A time that is too long
- **WHEN** `[grants] hold` is `45s`
- **THEN** every command that reads the config fails with `config.invalid` and names the key

### Requirement: A device's answer is held before it counts
When a box takes a device's decision that passes every check of the contract, it SHALL NOT change the grant. It SHALL keep the signed decision, when it took it and when the hold ends (`hold_ms` later on its own clock), and SHALL write one audit record `approval.held` with the signed decision. Until the hold ends the grant SHALL stay `pending`, nothing SHALL be issued, and no output of `cy` SHALL tell the requester that an answer exists or which one.

#### Scenario: An approval is held
- **WHEN** a device approves a `strong` request and three seconds pass
- **THEN** the grant is `pending`, `cy grant wait` still waits, no token exists, and the audit log has `approval.held` with the signed decision

#### Scenario: A denial is held
- **WHEN** a device denies a request and three seconds pass
- **THEN** the grant is `pending` and the waiting agent has not been told

#### Scenario: The requester cannot tell
- **WHEN** a job runs `cy grant show` on its own request while an answer is held
- **THEN** the output and its JSON are the same as for a request nobody answered

### Requirement: A held answer becomes final by time alone
A held decision SHALL count as final once the box's clock passes the end of its hold, whether or not the hub, the device or any app can be reached. The first `cy` process that looks at grants after that SHALL apply it in one transaction, as a decision is applied today. The process that took the decision SHALL stay and apply it when the hold ends within ten seconds. Before it applies it, the box SHALL check the decision once more against the roster it holds then.

#### Scenario: Nobody takes it back
- **WHEN** a device approves and six seconds pass
- **THEN** the grant is `approved`, the waiting agent gets its grant, and `grant.approved` names the device and holds the signed decision

#### Scenario: The app is gone
- **WHEN** a device denies, the app is closed, and six seconds pass
- **THEN** the grant is `denied`

#### Scenario: The hub goes away after it passed the answer on
- **WHEN** the box holds an approval and the hub does not answer any more
- **THEN** the grant is `approved` six seconds after the box took the decision

#### Scenario: The box restarts in the middle
- **WHEN** the box is restarted two seconds after it took an approval, and a `cy` command runs ten seconds later
- **THEN** that command finds the held decision in the database and applies it

#### Scenario: The sync stays until the end
- **WHEN** `cy approvals sync` takes a decision into hold and nothing else runs on the box
- **THEN** the same run applies the decision six seconds later and reports the result to the hub

#### Scenario: A clock that was set back
- **WHEN** the box's clock is earlier than the moment it took the held decision
- **THEN** the decision counts as final, and is not held any longer

#### Scenario: The device was removed meanwhile
- **WHEN** a newer roster without the deciding device arrives while its approval is held
- **THEN** at the end the decision is refused with `device`, nothing is granted, and the request waits again

### Requirement: Nobody else answers a held request
While a decision is held, the box SHALL refuse every other decision for that request: an orchestrator's, the owner's at the box, another device's and the owner key's. A local command SHALL fail with `approval.held` and say when the answer becomes final. A signed decision SHALL be refused with `decided`. The one exception is the second denial of the requirement "A note can follow a denial".

#### Scenario: An orchestrator in the six seconds
- **WHEN** a device denies a `word` request and an orchestrator runs `cy approve <id> --reason "…"` two seconds later
- **THEN** the command fails with `approval.held`, and four seconds later the grant is `denied`

#### Scenario: Another device
- **WHEN** one device approves and another device denies the same request one second later
- **THEN** the second decision is refused with `decided`, the hub answers `409 already_decided`, and the first decision stays held

#### Scenario: The owner at the box
- **WHEN** the owner runs `cy approve <id>` while a device's denial is held
- **THEN** the command fails with `approval.held` before any prompt and says in how many seconds the answer is final

### Requirement: A device can take a held answer back
The command `decision.undo` SHALL name the request and the digest of the decision it takes back. A box SHALL apply it when it is signed with the auth key or the decide key of a device on its roster whose tiers include the request's tier, names the decision the box holds, and the hold has not ended. The box SHALL then drop the held decision and write one audit record `approval.undone` with the signed command. A box SHALL apply each command once.

#### Scenario: Signed without presence
- **WHEN** the take-back of an approval is signed with the auth key
- **THEN** it is accepted

#### Scenario: Another device takes it back
- **WHEN** one device approves and another device that may decide the request sends `decision.undo`
- **THEN** it is accepted

#### Scenario: A device that may not decide this tier
- **WHEN** a device with `tiers` `["word"]` sends `decision.undo` for a `strong` request
- **THEN** it is refused with `tier` and the decision stays held

#### Scenario: Too late
- **WHEN** `decision.undo` reaches the box after the hold ended
- **THEN** the decision is applied first, the result of the command is `expired`, and the grant is what the decision made it

#### Scenario: It names another decision
- **WHEN** `decision.undo` names a digest that is not the held decision's
- **THEN** its result is `refused` and the held decision stays

#### Scenario: The same command twice
- **WHEN** the hub hands over a `decision.undo` the box applied before
- **THEN** nothing changes and the box reports the same result again

#### Scenario: The decision is handed over again
- **WHEN** a decision was taken back and the hub, or a job that kept an old answer, hands the same decision to the box again
- **THEN** it is not held and never applied, the request keeps waiting, and the box reports again that it was taken back

#### Scenario: A box that was away
- **WHEN** a decision and its `decision.undo` lie at the hub for fifty minutes and the box then syncs, before the request runs out
- **THEN** the command is still valid and the request waits again

#### Scenario: A key that is no device's
- **WHEN** a `decision.undo` is signed with a key that is not on the roster
- **THEN** it is refused with `device` and audited once

### Requirement: Taking back gives nothing and leaves the request as it was
After a take-back the request SHALL wait again exactly as before the decision: same bytes, same deadline, open to everyone who could decide it before. A take-back SHALL never change a grant, issue anything or close a request.

#### Scenario: An approval taken back
- **WHEN** a device approves and sends `decision.undo` for that decision three seconds later
- **THEN** the grant is `pending`, nothing was issued, the result of the command is `applied`, and the request can be approved or denied anew

#### Scenario: A denial taken back
- **WHEN** a device denies and takes it back in time
- **THEN** the grant is `pending` and the agent keeps waiting

#### Scenario: Taken back after the request ran out
- **WHEN** a decision is taken back after the request's `expires_at`
- **THEN** the request waits for a moment and expires at the next look, and nothing is granted

### Requirement: A request does not run out while its answer is held
A decision that the box took before the request's `expires_at` SHALL be applied when its hold ends, also when `expires_at` lies in between. A held request SHALL NOT expire.

#### Scenario: Approved two seconds before the end
- **WHEN** a device approves two seconds before `expires_at` and six seconds pass
- **THEN** the grant is `approved`

#### Scenario: An answer after the end
- **WHEN** a decision reaches the box after `expires_at`
- **THEN** it is refused with `expired`, as before

### Requirement: Scope, part and lifetime travel with the held answer
The constraints of a held decision SHALL be applied when its hold ends, exactly as if it had been applied at once, and the grant's lifetimes SHALL count from that moment. During the hold the stored request and the grant SHALL NOT be narrowed or changed.

#### Scenario: Only this run
- **WHEN** a device approves a job's request with the scope `once` and six seconds pass
- **THEN** the grant is for one run and its longest life counts from the end of the hold

#### Scenario: A partial approval taken back
- **WHEN** a device approves two of three capabilities and takes it back
- **THEN** the request still offers all three, and nothing is recorded as refused

#### Scenario: A partial approval that stands
- **WHEN** a device approves two of three capabilities and six seconds pass
- **THEN** the grant holds the two and lists the third as refused

#### Scenario: Ended in the six seconds
- **WHEN** a `grant.end` for the request's grant reaches the box while an approval is held
- **THEN** the request is withdrawn as for any pending grant, the held decision is dropped, and nothing is issued

#### Scenario: Ended afterwards
- **WHEN** the hold ended, the grant was issued, and a device sends `grant.end`
- **THEN** the grant ends as it does today

### Requirement: A note can follow a denial
The command `decision.hold` SHALL name a held denial and `hold_ms`, at most 120000. A box SHALL move the end of that hold to `hold_ms` after it took the denial, when that is later, and SHALL refuse the command for an approval. While a device's denial is held, another denial for the same request signed by the same device with a later `decided_at` SHALL take its place and SHALL be held for the box's own time from then.

#### Scenario: Say why
- **WHEN** a device denies, sends `decision.hold` with 120000 after two seconds, and thirty seconds later sends the denial again with a note
- **THEN** the grant is `denied` six seconds after the second denial, and the agent reads `owner says:` with the note

#### Scenario: The app goes away while the note is written
- **WHEN** a device denies and sends `decision.hold` with 120000, and nothing else arrives
- **THEN** the grant is `denied` without a note two minutes after the box took the denial

#### Scenario: The note comes too late
- **WHEN** the second denial reaches the box after the hold ended
- **THEN** it is refused with `decided`, and the denial stands without the note

#### Scenario: The first denial is handed over again
- **WHEN** a denial with a note took the place of the first one and the first one reaches the box again
- **THEN** the denial with the note stays held and its end does not move

#### Scenario: The note is written over the request's deadline
- **WHEN** a device denies two seconds before `expires_at`, holds the denial, and denies again with a note twenty seconds later
- **THEN** the grant is `denied` with the note

#### Scenario: An approval cannot be held longer
- **WHEN** `decision.hold` names a held approval
- **THEN** its result is `refused` and the approval is final after the box's own time

#### Scenario: An approval over a held denial
- **WHEN** the device that denied sends an approval for the same request while the denial is held
- **THEN** it is refused with `decided`

#### Scenario: Longer than two minutes
- **WHEN** a `decision.hold` carries `hold_ms` 300000
- **THEN** it is refused as `malformed`

### Requirement: The hub shows what the box holds
While a box holds a decision, the hub SHALL list the request as `submitted` with `resolution.held.left_ms`, and SHALL NOT expire it. `POST /v1/requests/{id}/decision` SHALL answer as soon as the box reports that it holds the decision, not at the end of the hold.

#### Scenario: The app sees a held answer
- **WHEN** a device posts an approval and the box takes it
- **THEN** the call answers `200` with `state` `submitted` and `resolution.held.left_ms` of at most 6000, without waiting for the end of the hold

#### Scenario: Reports in the wrong order
- **WHEN** a sync body that says a decision is held arrives after the one that says it was taken back
- **THEN** the request stays `pending`

#### Scenario: A note that came too late
- **WHEN** the box denied a request before the second denial with a note reached it
- **THEN** the hub answers `409 already_decided`, and shows neither the note nor its signature as what counted

#### Scenario: A held request at its deadline
- **WHEN** the hub's clock passes `expires_at` of a request whose decision its box holds
- **THEN** the request stays `submitted` until the box reports what became of it

### Requirement: The hub passes take-backs on and decides nothing
`GET /v1/info` SHALL say `features.undo`. `POST /v1/commands` SHALL take `decision.undo` and `decision.hold` from a device that may decide the request, for a request whose signed body has `hold_ms` and whose decision at the hub has the named digest. It SHALL answer `409 not_held` when no such decision waits or is held, and `400 invalid` for a request without `hold_ms`. The hub SHALL NOT change the state of a request because of such a command: only what the box reports does.

#### Scenario: Taken back through the hub
- **WHEN** a device posts `decision.undo` for its held approval and the box applies it
- **THEN** the call answers `applied`, the request is `pending` again with no resolution, and a `request` event follows

#### Scenario: The box has not fetched the answer yet
- **WHEN** a device posts a decision and its take-back for a box that has not synced since
- **THEN** the take-back is `queued`, the request stays `submitted`, and at the box's next sync the request is `pending` again and the command `applied`

#### Scenario: Nothing is held any more
- **WHEN** a device posts `decision.undo` for a request that is `approved`
- **THEN** the hub answers `409 not_held` with the request

#### Scenario: A box that does not hold
- **WHEN** a device posts `decision.undo` for a request without `hold_ms`
- **THEN** the hub answers `400 invalid`

### Requirement: A take-back reaches a waiting box at once
A box that waits at the hub for a request SHALL name the decision it holds (`wait.holding`), and the hub SHALL answer the call as soon as another decision or a command for that request waits. A sync answer narrowed to a job's requests SHALL hold the `decision.undo` and `decision.hold` commands for those requests and no other command, and such a body SHALL carry their results.

#### Scenario: A waiting box
- **WHEN** a box waits with `wait.holding` and a device posts `decision.undo`
- **THEN** the sync call returns at once with the command

#### Scenario: A job carries it
- **WHEN** a job on a box with `cy-priv` waits for its own request and the owner takes his approval back
- **THEN** the answer the job carries holds the take-back, the box applies it, and the same job's next body reports `applied`

#### Scenario: A job gets no other command
- **WHEN** a `grant.end` and a `decision.undo` for another job's request wait for the box
- **THEN** the answer to a job's sync holds neither

### Requirement: An answer does not wait for the one before
While a box holds a decision and waits at the hub in a call that speaks for the whole box, the hub SHALL also answer that call as soon as any other command, or a decision the box did not report as held, waits for the box.

#### Scenario: Answers in a row
- **WHEN** the owner answers three requests of his Mac within a second or two
- **THEN** each answer is held as soon as it is posted, and none waits for the end of the one before

### Requirement: Held and taken back are in the record
A box SHALL report a held decision and a take-back in its sync body in a form an older hub ignores. The hub's activity SHALL list `approval.held` as `routine` and `approval.undone` as `notable`, with the device that took the answer back.

#### Scenario: The activity after a take-back
- **WHEN** a device takes its approval back
- **THEN** `GET /v1/activity` has one `notable` entry that says the answer was taken back and by which device, and no `grant.approved`

#### Scenario: An older hub
- **WHEN** a box that holds a decision syncs with a hub from before this change
- **THEN** the hub takes the body, keeps the request `submitted`, and shows it `approved` or `denied` when the hold ended

### Requirement: Older programs change nothing for the worse
A box, a hub or an app from before this change SHALL NOT make anything be granted that was not decided, and SHALL NOT make an Undo appear that cannot work.

#### Scenario: An older box
- **WHEN** a device answers a request of a box from before this change
- **THEN** the request has no `hold_ms`, the decision counts at once, and the hub refuses a `decision.undo` for it

#### Scenario: An older box is handed a take-back anyway
- **WHEN** a box from before this change finds `decision.undo` in a sync answer
- **THEN** it refuses the command as `unsupported_version` and changes nothing

#### Scenario: An older hub
- **WHEN** a device posts `decision.undo` to a hub from before this change
- **THEN** the hub refuses it, and `GET /v1/info` had no `features.undo`

#### Scenario: An older app
- **WHEN** an app from before this change posts an approval for a request with `hold_ms`
- **THEN** the box holds it for its time, the app sees `submitted` and then `approved`, and nothing is granted before the hold ended

### Requirement: Decisions made at the box count at once
`cy approve` and `cy deny` by the owner, with the owner key or a factor the box checks itself, and an orchestrator's decision with a reason SHALL be applied at once, as before this change. A grant that policy alone decides SHALL be issued without any hold.

#### Scenario: The owner at a terminal
- **WHEN** the owner runs `cy approve <id>` and confirms
- **THEN** the grant is `approved` at once

#### Scenario: An orchestrator
- **WHEN** an orchestrator runs `cy approve <id> --reason "…"` for a `word` request
- **THEN** the grant is `approved` at once

#### Scenario: An automatic grant
- **WHEN** policy gives a grant without asking
- **THEN** it is issued at once and no request exists
