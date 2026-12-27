# approval-hub Specification

## Purpose
Describes the hub (`cy-hub`): the one service that approver apps and boxes talk to. It carries requests, decisions, commands and rosters and keeps a read-only view for the apps, and it is never trusted to decide anything.

## Requirements

### Requirement: The hub holds no authority
The hub SHALL NOT hold the owner key, a box key or a device key, SHALL NOT read or write cylinder's state directory, and SHALL NOT change a signed object it carries. A box SHALL verify every decision, command and roster it receives from the hub as if it came from a stranger.

#### Scenario: A hub that forwards a forged decision
- **WHEN** a hub hands a box a decision whose signature does not verify under a roster device
- **THEN** the box refuses it and the grant stays `pending`

#### Scenario: The hub runs without cylinder state
- **WHEN** `cy-hub serve --dir <empty folder>` starts on a machine with no cylinder state
- **THEN** it serves `GET /v1/info` and waits for a roster

### Requirement: The hub listens on loopback and pins the owner key
`cy-hub serve` SHALL listen on `127.0.0.1` unless told otherwise, and with `--socket <path>` SHALL serve the same API on a Unix socket that only its own user can open. It SHALL take the owner key from `--owner-key` or from the first roster published to it, and from then on SHALL accept a published roster only if it verifies under that key and has a higher version.

#### Scenario: The API over a socket
- **WHEN** the hub runs with `--socket` and a client sends `GET /v1/info` over that socket
- **THEN** it gets the same answer as over loopback

#### Scenario: A roster from another owner
- **WHEN** a roster signed by a different key is published to a hub that already pinned an owner key
- **THEN** the hub refuses it and keeps serving the roster it has

### Requirement: Every client call is signed by a roster device
Except for the info call and the pairing claim, the hub SHALL answer a client only when the call carries a device id and a signature by that device's auth key over the method, path with query, time, nonce, validity and body hash (domain `cylinder-hub-auth/1`). It SHALL refuse a device that left the roster (`device_revoked`) and an unknown device (`unauthenticated`).

#### Scenario: A removed device calls
- **WHEN** a device that is no longer on the roster lists requests
- **THEN** the hub answers `403` with code `device_revoked`

### Requirement: Client calls cannot be replayed or kept
The hub SHALL refuse a call whose time is more than ten minutes from its clock (`clock_skew`) and a nonce it has seen (`replayed`). A longer validity SHALL be honoured only for the summary call and for at most sixty minutes; within it the same call MAY be repeated with the same nonce.

#### Scenario: A replayed call
- **WHEN** the same signed call is sent twice
- **THEN** the second gets `401` with code `replayed`

### Requirement: Boxes sync in one signed call
Every box, the owner's Mac included, SHALL talk to the hub with one call: it hands in new signed requests, the state of requests that changed, changed grants, audit records after the last acknowledged one and the results of commands, and it receives a newer roster if there is one, the decisions and commands waiting for it, and what the hub acknowledged. Handing in the same item twice SHALL change nothing.

#### Scenario: A request reaches the hub
- **WHEN** a box syncs with a new pending request
- **THEN** clients see it in the pending list and receive a `request` event

### Requirement: The hub checks who syncs
The body of a sync SHALL be signed by the box key and name the box, a time and a nonce. The hub SHALL refuse a box that is not on the roster or whose signature does not verify, and a request whose signature does not verify under that box's roster key.

#### Scenario: A box that is not on the roster
- **WHEN** a machine whose key is not in the roster calls sync
- **THEN** the hub answers `401` and stores nothing

### Requirement: A sync can wait for a decision
A sync MAY ask to wait up to 25 seconds for a decision on one request, and the hub SHALL answer as soon as one arrives.

#### Scenario: Waiting for a decision
- **WHEN** a box syncs with a wait on a request and a device decides it five seconds later
- **THEN** the sync call returns at that moment with the signed decision

### Requirement: On a cy-priv box the unprivileged side carries
On a `cy-priv` box the privileged side SHALL only build and sign what is handed in and verify and apply what comes back; the network call SHALL be made by the unprivileged caller, which holds signed bytes only. A job SHALL get a sync body that holds only its own child requests, and orchestrators and the sync service the full one.

#### Scenario: A job syncs on a cy-priv box
- **WHEN** a job with its lease asks the privileged side for a sync body
- **THEN** the body holds that job's child requests and no audit record or grant of anyone else

### Requirement: The hub never blocks cylinder
A box SHALL give a hub call a bounded time (at most two seconds outside an explicit wait), SHALL treat any hub failure as "not delivered yet" and finish its command normally, and after a failure SHALL skip hub calls that are not about a pending request for five minutes. Whatever was not delivered SHALL be delivered by a later sync. Token minting, the credential helper and the `gh` shim SHALL never call the hub.

#### Scenario: The hub is down
- **WHEN** a grant is requested while the hub does not answer
- **THEN** the command finishes within its usual time plus two seconds with the same result as without a hub, and the request reaches the hub at the next successful sync

### Requirement: Clients can list and read requests
The hub SHALL list requests by state, with their signed bytes on demand, and SHALL show a request as `expired` once its `expires_at` passed even if its box said nothing.

#### Scenario: A request of a silent box runs out
- **WHEN** a request's `expires_at` passes and its box has not synced since
- **THEN** the hub lists the request as `expired`

### Requirement: The hub checks a decision and keeps it for the box
On a posted decision the hub SHALL check the signature, the roster device, the key role, the device's tiers, the digest and the expiry, answer each failure with its own error code, keep the decision for the box, and report the request as `submitted` until the box reports the outcome. Posting the same decision again SHALL give the same answer.

#### Scenario: Decide a request of a remote box
- **WHEN** a device posts a valid `approve` for a request of a remote box
- **THEN** the answer shows `submitted`, and after that box's next sync a `request` event shows `approved`

#### Scenario: Someone was first
- **WHEN** a device posts a decision for a request that is already decided
- **THEN** the hub answers `409 already_decided` with who decided, which way and when

#### Scenario: The box refuses a submitted decision
- **WHEN** a box reports that it refused a decision the hub passed on
- **THEN** the request shows what the box says its state is, with `last_refusal` set

### Requirement: The hub starts the local box's sync and applies nothing itself
When a decision or command belongs to the box the hub runs next to, the hub SHALL start that box's own sync command at once. The hub itself SHALL never apply a decision or a command.

#### Scenario: Decide a request of the local box
- **WHEN** a device posts a valid `approve` for a request of the hub's local box
- **THEN** the hub starts the local sync and the answer shows the request as `approved`

### Requirement: Clients get live updates without gaps
The hub SHALL give every change one rising sequence number and SHALL stream thin change events (topic, id, box, state) that a client can resume from its last number. It SHALL keep at least seven days of events and SHALL tell a client that asks for older ones to reload. A small summary call SHALL return the pending count, the nearest expiry and the newest sequence number, and SHALL be able to wait until that number passes a given one.

#### Scenario: Resume after sleep
- **WHEN** a client reconnects with the last sequence number it saw
- **THEN** it receives exactly the events after it, once each

#### Scenario: The cheap count
- **WHEN** a device calls the summary
- **THEN** it gets the number of pending requests and the nearest expiry in one small answer

### Requirement: The hub relays pairing without knowing the secret
The hub SHALL store a pairing offer opened by a roster box, accept one claim for it, let the box read the claim, and report `claimed`, `confirmed`, `rejected` or `expired` to the claiming device. It SHALL never receive the offer's secret. A pairing SHALL become `confirmed` only when a roster that contains the claimed device is published.

#### Scenario: A second claim
- **WHEN** a second device claims an offer that was already claimed
- **THEN** the hub refuses it

### Requirement: A nudge hook can run when a request arrives
When `on_pending` is configured, the hub SHALL run that command once per new pending request with a JSON object on standard input (request id, box, tier, kind, cylinder's title, and the link `cylinder-approver://request/<id>`). No text written by an agent SHALL be passed, and nothing SHALL be passed in arguments. A failing hook SHALL not affect the request.

#### Scenario: A request arrives with a hook configured
- **WHEN** a box hands in a new pending request
- **THEN** the hook runs once and its input holds the request id and no requester text

### Requirement: The push target is reserved
The hub SHALL expose the push registration calls of the app contract and SHALL answer them with `501 push_unavailable` and report `push: false` in its info while it has no push key. With one, the change `push-notifications` applies.

#### Scenario: Registering a push target
- **WHEN** a device registers a push target at a hub without a push key
- **THEN** the hub answers `501` with code `push_unavailable`

### Requirement: A development mode stands in for boxes and devices
`cy-hub serve --dev` SHALL run the real hub in an empty folder, and `cy-hub dev box` and `cy-hub dev device` SHALL act as a box and as a device with software keys (create and sign requests, report grants and activity, pair, list, decide, end a grant), so that the hub and the apps can be tried and tested without cylinder state.

#### Scenario: A full loop without cylinder
- **WHEN** a development box creates a request and a development device approves it
- **THEN** the development box reports the request as approved

### Requirement: The hub limits what one box can queue
The hub SHALL refuse new requests from a box that already has 50 pending requests, and SHALL limit request bodies to 64 KiB.

#### Scenario: A flooding box
- **WHEN** a box with 50 pending requests hands in another
- **THEN** the hub refuses that request with `rate_limited` and keeps the others
