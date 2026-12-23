# Design

## Context

Checked on `main` at `f219e4b`.

- An approval is a quote that contains a six-character code (`word`) or an owner factor (`strong`): Touch ID on a Mac whose Keychain root holds the owner key, else a passphrase at a terminal (`src/grant/approve.rs`). The kernel accepts only a quote for `word` (`src/kernel/mod.rs`, `check_approval`).
- A pending grant is one row. Its prompt (capabilities, risk, reason) is built for display and not stored. Its deadline is checked only when someone approves, so a request nobody answered stays `pending` forever (`approve.rs:223`; `maintain` in `src/grant/mod.rs` only sweeps active grants). An approved grant that is never resumed stays `approved` forever.
- There is no deny command and no way to wait. On a `cy-priv` box a job cannot request at all: `Op::Grant` is orchestrator-only (`src/privileged/server.rs`).
- cylinder has no daemon. The owner's Mac reaches a box over SSH with requests signed by the owner key (`src/privileged/signed.rs`, `src/boxes.rs`); boxes pin that key.
- On macOS agents run as the same user as cylinder: tiers, role checks and audit are advisory there (`SECURITY.md`). A separate design proposes moving the Mac's state behind `cy-priv` ("the Mac as a box"); the owner has not decided. This design must work with and without it.
- The app side is planned in the change `approval-apps` against `contract.md` in this folder (version 1.3). That file is normative for field names, encodings, paths and error codes; this design explains why.

## Goals / Non-Goals

**Goals:**

- A paired Mac or iPhone can decide every grant request (`word` and `strong`) of every box, with a signature the box checks.
- The same small protocol works when the hub is the owner's Mac on the tailnet (now) and when it is a hosted relay (later), without changing a signed object.
- Agents can ask, wait, learn the answer and give up; jobs on a `cy-priv` box can ask; nothing stays pending past its time.
- The owner sees what happened and what is live across boxes without being flooded, and can end a grant from a device.
- A box without a roster behaves exactly as today. The hub being down never blocks or slows `cy` beyond a small bound.
- Every piece is compatible with real separation on macOS, whichever way it is done.

**Non-Goals:**

- End-to-end envelope, hosted relay, mailboxes (later step; see D2).
- Request kinds other than grants (D9 lists them and why).
- Teams and several owners (R7; nothing here blocks them: decisions are independent signed objects, and the roster can gain roles).
- `cy audit` and `cy axi audit` (the second half of issue 15), a plugin seam for other carriers, a veto event for listeners, k-of-n approvals.
- Sending push notifications (the contract fixes the place; the sender is the change `push-notifications`).
- The apps.

## Approach

### Parts

```text
 box (cy; on NixOS cy + cy-priv)                 hub (cy-hub)                      devices
 --------------------------------                ---------------                   -------------------
 grant pending                                   stores what it is handed          Mac app, iPhone app
   -> request: built, signed (box key)  --sync-> lists, events, summary  <--API--  verify roster + box
   <- decision (verified here, applied) <-sync-- keeps signed decision   <-------  signature, show bytes,
   <- command grant.end (verified here)          keeps signed command    <-------  sign decision/command
   <- roster (owner-signed, verified)            pins owner key, keeps roster
   -> audit records, grant snapshots    ------>  activity feed, grants view
 owner's Mac only:
   cy approvals init / cy device pair   --roster (owner key, Touch ID)--> hub --> boxes, devices
```

| Part | Where | Does | Trusted for |
|---|---|---|---|
| `cylinder-approval` crate | library, no I/O | object types, signing bytes, verification, digest, pairing words, test vectors | correctness (tested against vectors) |
| Box side, `src/approval/` | in `cy`; on a `cy-priv` box the privileged half | stores requests, signs them, keeps the roster, verifies and applies decisions and commands, builds and reads sync bodies | everything: this is where a decision counts |
| Carrier, `src/approval/carrier.rs` | in `cy`, unprivileged | one HTTP call to the hub with bounded time | nothing (holds signed bytes only) |
| Hub, `crates/cylinder-hub` | `cy-hub`, on the owner's Mac | carries, lists, streams, rolls up | nothing for decisions; for the lists only as a report |
| Owner tools | `cy approvals …`, `cy device …` on the machine with the owner key | sign the roster after Touch ID | the owner key is the root |
| Devices | the apps | show signed bytes, sign with Secure Enclave keys | their own keys |

### Life of a request

1. `cy grant …` is decided `word` or `strong`. In the same transaction the box stores the request (the prompt it would print, now structured, plus who asks) and signs it. The result says `wait: cy grant wait <id>` (exit 3 as today).
2. Right after, `cy` syncs once: it asks the box side for a signed sync body, posts it to the hub (two seconds at most), and gives the answer back to the box side. If the hub is away the request simply waits on the box; the next sync delivers it.
3. A device lists pending requests, verifies roster and box signature, shows the bytes, and posts a signed decision. The hub checks it the way a box would (to answer the device with a precise error) and keeps it.
4. The box learns of it at its next sync: at once on the hub's own machine (the hub runs `cy approvals sync` for its local box), inside `cy grant wait` (which syncs with a 25-second wait in a loop), and on a NixOS box at least every minute from a timer. The box verifies again, for real, applies the state change in one transaction with the audit record that holds the signed decision, and reports the outcome in the same or the next sync.
5. `cy grant wait` sees `approved`, issues the grant and returns. On `denied` it shows the owner's note.

A command (`grant.end`) travels the same way, device to hub to box. The roster travels owner's Mac to hub to boxes and devices.

### The box sync (one call)

`POST /v1/box/sync` with a body signed by the box key (`{ "body_b64", "sig", "key" }`, domain `cylinder-hub-box-sync/1`):

```json
{ "v": 1, "box": "devbox", "time": 1797175400000, "nonce": "…32 hex…", "roster_version": 7,
  "requests":    [ { "body_b64": "…", "sig": "…", "key": "ed25519:…" } ],
  "resolutions": [ { "request": "ar_…", "state": "approved", "decided_by": "device", "device": "dv_…",
                     "at": 1797175401000, "note": null, "refusal": null } ],
  "grants":      [ { "id": "g_91ab", "state": "active", "…": "as in the client API" } ],
  "audit":       { "after": 4812, "records": [ { "seq": 4813, "at": 0, "plugin": "", "action": "", "subject": "", "data": {}, "prev_hash": "", "hash": "" } ] },
  "commands":    [ { "id": "cm_…", "state": "applied", "at": 1797175402000, "message": null } ],
  "wait":        { "request": "ar_…", "seconds": 25 } }
```

Answer (not signed; everything in it that matters is signed by someone else):

```json
{ "acked": { "audit_seq": 4830, "requests": ["ar_…"], "resolutions": ["ar_…"], "commands": ["cm_…"] },
  "refused": [ { "request": "ar_…", "code": "rate_limited", "message": "…", "retry_after_ms": 60000 } ],
  "roster": { "body_b64": "…", "sig": "…", "key": "ed25519:…" },
  "decisions": [ { "request": "ar_…", "signed": { "body_b64": "…", "sig": "…", "key": "p256:…" } } ],
  "commands":  [ { "body_b64": "…", "sig": "…", "key": "p256:…" } ],
  "time": 1797175400100 }
```

A body that a job carries also has `"scope": "requests"`: the answer then holds the roster, only decisions for requests the body names, and no commands. The field is signed with the rest, so the job cannot take it out.

The box applies the answer in this order: roster, decisions, commands, then records what was acknowledged. `roster` is `null` when the hub has nothing newer. Other box calls: `PUT /v1/box/roster` (a signed roster; needs no other authentication because the roster proves itself), and one call for pairing.

`POST /v1/box/pairings/{id}` with a body signed by the box key, domain `cylinder-hub-box-pairing/1`, under the same rules for box, time and nonce as sync:

```json
{ "v": 1, "box": "mac", "time": 1797175400000, "nonce": "…32 hex…", "pairing": "pr_…",
  "action": "open", "expires_at": 1797176000000, "wait_s": null, "reason": null }
```

- `action`: `open` (needs `expires_at`, at most ten minutes ahead), `poll` (needs `wait_s`, 0 to 25) or `reject` (needs `reason`: `declined`, `mac`, `signature`, `presence` or `cancelled`). A field that does not belong to the action is `null`; anything else is `invalid`. `pairing` must equal the id in the path.
- Answer: `{ "state": "open", "claim": null, "time": 1797175400100 }`. `state` is `open`, `claimed`, `confirmed`, `rejected` or `expired`; `claim` is the device's claim exactly as it arrived, once there is one. A poll returns as soon as the state is not `open`, else when `wait_s` runs out.
- Only the box that opened a pairing may poll or reject it (`not_found` for others). Opening an id twice is `already_decided`. The hub never sees the secret: it is not in the body, and `cy` checks the claim.
- There is no confirm action. The hub sets `confirmed` when it accepts a roster that lists the claimed auth and decide keys.

On a `cy-priv` box the privileged side offers two operations, "build a sync body" and "take a sync answer", and the unprivileged `cy` carries. A job gets a body with only its own child requests; orchestrators and the sync service get the full one. The privileged process never opens a network connection for this feature and never waits.

### Roster and pairing

- The roster (contract 4.4) is the one owner-signed statement: devices with their keys and tiers, boxes with their keys and whether they are enforced, and the hub address. A box with a roster has approvals on; the hub address is read from it. So there is no new section in `cylinder.toml` and no config edit.
- `cy approvals init` writes version 1 on the owner's Mac. `cy approvals enable-box` sends it to a remote box over the existing owner-signed SSH path and adds the box's key. Later versions reach boxes through sync.
- Pairing: `cy device pair` opens an offer at the hub and shows a link and QR code with a one-time secret. The device claims with its public keys, a MAC under the secret and two proof-of-possession signatures. `cy` (which alone knows the secret) checks them and asks the owner for the six words derived from the keys, which only the device shows: up to three Touch ID prompts "add an approver device <name> with the words: <six words>", of which one is right and never the first. Then it signs the next roster.

### Staying on top

- Boxes hand the hub their audit records (already free of secret values) and snapshots of the grants those records touch. The hub checks that the records continue the chain.
- The hub gives each event a level and rolls routine events up per box and hour. The default feed is short even when thousands of `auto` grants happen; the detail is one call away. `GET /v1/summary` is the cheap count for badges and widgets.
- Ending a grant is a signed command. On the hub's machine it applies at once; on a remote box at the next sync.

## Design Decisions

Assumptions the owner has not confirmed are marked **(assumption)**.

### D1: Authority is in signatures; the hub only carries

Kept from the earlier design, and it is what makes everything else swappable. A decision counts only when a box verified a signature by a roster device (or the owner key) over the digest of the request it stored. Alternatives: trust the hub because it is on the tailnet (smaller, but then any process on the Mac that can talk to the hub's files is an approver, and moving to a hosted relay means a redesign); let a plugin replace verification (R2 option B: the kernel can no longer vouch for an approval). **R2 (assumption): the kernel verifies, carriers are replaceable.** In this milestone the carrier is one built-in HTTP client behind a small Rust trait; exposing it as a plugin service is deferred because nothing needs a second carrier yet and the format does not depend on it.

### D2: No envelope and no relay mailboxes in milestone 1

The earlier design sealed every message with HPKE to each device and ran a store-and-forward relay that sees only ciphertext. That protects against a relay the owner does not control. In this milestone the relay is the owner's Mac, which holds the same data in clear anyway, and the path is WireGuard plus TLS from Tailscale Serve. The envelope would add a second key per endpoint in use, padding, a cipher suite, Swift and Rust implementations that must agree, and test vectors, and buy nothing.

What keeps the door open, at almost no cost:

- The signed objects are the inner layer. An envelope later wraps exactly these bytes; no object changes.
- Devices register a key-agreement key (`kem_key`) at pairing now, so nobody pairs again when sealing arrives.
- Apps already verify the roster and the box signature and compute the digest themselves, so they already treat the hub as untrusted for what gets approved.

What a hosted relay will need that is not built now: the envelope, an untrusted relay cannot build the activity view (boxes then send sealed reports and the app or the Mac's hub merges them), and box-signed summaries (their place is reserved in the contract). **R1 (assumption): when the envelope comes, it is HPKE sealed per device, signed by the sender**, as the earlier design recommended; nothing here depends on that choice.

Alternative considered: build the full envelope now so the hosted step is "only an address". Rejected: it roughly doubles the protocol work on both sides for a property milestone 1 cannot use, and delays the first thing the owner can try.

### D3: The hub is a separate program that never reads cylinder's state

Alternatives: the hub inside `cy` (an HTTP server in the binary that the Keychain trusts with the owner key and box identity); the hub reads the Mac's database directly (simplest feed on the Mac, but a second, different path for the local box, and it stops working the day cylinder's state moves to its own user). Chosen: `cy-hub` is its own binary with its own SQLite file, and the Mac's box syncs like any other. Consequences: one code path for all boxes; the hub can later run under its own user, on an always-on tailnet machine, or behind a public name without code changes; the "Mac as a box" change does not touch it.

The hub starts the local box's sync by running `cy approvals sync` (configured path) when a decision or command for that box arrives and once a minute. It hands nothing to `cy` except the trigger; `cy` fetches from the hub itself.

### D4: Reach: loopback and a socket; Tailscale Serve for everything remote

The hub listens on `127.0.0.1` and optionally on a Unix socket (the Mac app prefers the socket; a local process can squat a port but not a socket in a folder it cannot write). The phone and remote boxes use one `https://` URL that Tailscale Serve provides, which satisfies iOS without exceptions. The hub does not read Tailscale identity headers: every call proves itself with a signature, so the network position of a caller means nothing.

### D5: Two device signing keys, and the owner key as a signer

- **auth key** (no prompt): API calls, `deny`, `grant.end`. **decide key** (Face ID or Touch ID for every signature): `approve`. Rule: what widens access needs presence; what only narrows does not. This lets a widget, background refresh and a quick deny work without a prompt.
- **The owner key signs decisions too.** `cy approve` and `cy deny` on the Mac sign a decision with the owner key after Touch ID and apply it through the same check as a device decision. One checking path for terminal, Mac app and phone; a signed record in the audit log instead of the name of a factor `cy` asserts; and it is exactly what a separated Mac needs later. The older local paths (a presence prompt or passphrase checked by the box itself) stay for boxes without the owner key.
- `presence` in the roster is what a device declared. The box cannot check it; the owner vouches for it when he confirms the pairing.

### D6: `word` accepts an owner factor

Settled by the owner: a paired device may decide `word` and `strong`. The kernel rule changes from "`word` needs a quote" to "`word` needs a quote with the code or an owner factor". For owners who use an app this ends "against a compromised orchestrator `word` equals `auto`" for the requests they decide themselves; the quote path remains.

### D7: Coordination

An agent's loop is: ask (exit 3, the result names the wait command), `cy grant wait` (exit 0 with the grant, 4 denied with the owner's note, 3 still pending after the timeout, or an error for expired or withdrawn), optionally give up with `cy grant end`. The owner or orchestrator can `cy deny`. A decision may carry a note for the agent and may shorten the lifetime.

The owner wants to understand every request, so the agent must explain it: what it wants to do and why it needs the access. A `word` or `strong` request without both is refused with an error the agent can act on; `auto` grants stay as they are. The explanation is the agent's claim, not a fact: cylinder adds its own plain words for each capability, and the apps keep the two apart.

Expiry is swept by every command that lists, shows, waits, approves, syncs or maintains: pending past its deadline becomes `expired`; approved and not issued within `approved_ttl` (one hour) becomes `expired`. The hub also shows a request as expired by its own clock, so an app never shows a stale request even if the box is silent. This is the fix for the two `strong` requests that showed `pending` for weeks.

### D8: Jobs ask through a child grant (assumptions D1, D2, D3 of the request design)

- **(assumption) D1 = A:** a job's request is a child grant decided by the job table (reads `word`, writes `strong`, administration `deny`). No inbox that widens a running grant: grants stay immutable.
- **(assumption) D2:** a job names an owner-defined profile and repositories, never raw capabilities.
- **(assumption) D3:** a child is capped by its parent's end and ends with it; depth one; at most three open requests per parent.
- **D4 of that design** (a notify hook) becomes the hub's `on_pending` hook: one place, all boxes. **D5** (what an agent may read of the audit log) is out of scope with `cy audit`.
- On a `cy-priv` box the job proves itself with its grant's lease; new operations cover request, wait, show and withdraw. On a Mac the role still comes from the environment and stays advisory; the request says so in `requester.observed`.

### D9: Which owner actions reach a device

| Owner action | How it is confirmed today | Milestone 1 | Why |
|---|---|---|---|
| Grant, `word` or `strong`, from an orchestrator | quote, Touch ID, passphrase | **remote** | this change |
| A job asks for more | Mac: env-based; `cy-priv`: impossible | **remote** | this change |
| Ending a grant | `cy grant end` on the box | **remote** | signed command |
| Project policy acceptance | `strong`, synchronous | visible, not decidable | needs a stored pending action with the exact content hash and diff; next kind to add |
| Kubernetes named role | `word` or `strong`, synchronous | visible, not decidable | same pattern, second |
| SSH key registration on GitHub | `strong`, synchronous | visible, not decidable | same pattern |
| Plugin install or sync | `word` by quote; `strong` has no factor path today | visible, not decidable | a plugin runs with the owner's full authority; approving one from a phone should come with a content view |
| Owner config and policy changes | editing files | not a request yet | reserved kind `config.change`; depends on the Mac separation work |
| `cy bind add/remove`, secret manifest signing, requests to boxes, key rotation | owner key in the Mac's Keychain after Touch ID | **cannot be remote** | the signature must be made by the owner key, which exists only on the Mac. Letting a phone release it would replace a prompt macOS shows with a check against files an agent on the Mac can write |
| `cy keychain trust`, `init`, `migrate` | macOS's own Keychain password prompt | **cannot be remote** | macOS asks, not cylinder |
| Pairing or removing a device, enabling a box | owner key, Touch ID | Mac only | it defines who may approve |

"Visible, not decidable": when such a command ends as pending because nobody could confirm, cylinder audits `approval.waiting`, and the feed shows it as `attention` with the box to go to. Each of the four decidable-later kinds is a follow-up change of about an hour: the names are reserved in the contract.

### D10: What a paired device can be tricked into, on a Mac

Agents on the Mac run as the owner's user. Stated plainly:

1. **They do not need the phone.** They can write the grant database and approve themselves. Pairing a phone does not make the Mac's own box safer. It makes it more convenient and leaves a signed record.
2. **They can make the Mac's box ask anything.** They can read the Mac's box key, so they can write a request "from mac" with any title, risk lines and reason. An approval of it applies only on the Mac, where they needed no approval. The apps therefore show boxes with `enforced: false` as advisory.
3. **They cannot make a device approve something on an enforced box that it did not show.** The request bytes are signed by that box's key (held by the `cylinder` user there), the app shows those bytes and signs their digest, the decision names the box, and the box compares. They can drop, delay or replay messages; a replay fails on expiry or on "already decided".
4. **They can lie in the lists.** The hub is a process of the same user: they can stop it, imitate it, show fake activity or hide a grant. Decisions do not depend on the lists, and the contract calls them reports. A box-signed summary is reserved for later.
5. **They can flood.** Many real requests, to tire the owner. Limits: three open requests per job, fifty pending per box at the hub, one notification per request.
6. **They can try to add their own approver device.** That needs the owner key, which is behind a prompt in the hardened `cy`. They can start `cy device pair` so that a Touch ID prompt appears, or race the owner's own pairing with their keys. The prompts say "add an approver device" with six words, none of which match the phone. Comparing those words is the one human check everything rests on, so the prompt forces it: it is asked up to three times, the first set is always wrong, and `cy` shows the right one nowhere else. Confirming at once adds nothing. An owner who cancels once and then confirms without comparing gives the agent an approver for every box half the time.
7. **They can forge a roster only for themselves.** A roster signed with a different key is refused by enforced boxes (they pin the owner key in root-owned config) and by devices (pinned at pairing). On the Mac itself the pin is in files the agent can write, which is point 1 again.
8. **A stolen unlocked phone** can read everything, deny and end grants. It cannot approve without the face, finger or passcode, as declared at pairing.

Compatibility with real separation on macOS: the design needs three things from a box: where its key is, where the pinned owner key and the roster are, and who applies a verified decision. Today on a Mac all three are the user's files. With a separate cylinder user they move behind `cy-priv` exactly as on NixOS, and the carrier stays on the unprivileged side as it already is. With a signed app and the data protection keychain, the device keys and the owner key get better homes and no object changes. The hub needs nothing from either.

### D11: Push later, sent by the hub itself

Built by the change `push-notifications`, whose design says how. The contract fixed registration, payload and links first: the hub posts to APNs with the team's key (`jsonwebtoken` and `reqwest` with HTTP/2 are already dependencies), so no other server is needed. A push carries only "a request is waiting" and the request id; the app's notification extension fetches and verifies the request over the tailnet. Without a key: the Mac app while it runs, the `on_pending` hook, and background refresh.

## Risks / Trade-offs

- **The Mac sleeps** → the phone sees nothing and remote boxes cannot deliver; requests wait on their box and can be approved there. Mitigation: keep the Mac awake on power, or run `cy-hub` on an always-on tailnet machine (it needs no owner key and no cylinder state). Stated in the docs.
- **A remote decision is applied only at the box's next sync** → up to a minute on a NixOS box with the timer, immediately when an agent is in `cy grant wait`; on a box without a timer, at the next `cy` command. Ending a grant has the same delay. The app shows `submitted` and `ending`.
- **One more network call on grant commands** → bounded to two seconds, skipped for five minutes after a failure unless a request is pending, never on hot paths.
- **Tailscale Serve is a manual step** → documented: read `tailscale serve status`, pick a free HTTPS port, never replace an entry, never use Funnel. `cy` does not change Tailscale's settings.
- **Not verified: that Tailscale Serve passes a server-sent event stream unbuffered and keeps a 300-second long-poll open** → a ping every 20 seconds; the first check of the apps' end-to-end task; fallback is the summary long-poll with a shorter wait, which needs no contract change.
- **The Mac is awake but off the tailnet** (another VPN is active) → the phone cannot tell this from a sleeping Mac; `cy approvals status` checks the hub's roster URL from the Mac and says so.
- **`presence` is self-declared** → the owner confirms the device; documented.
- **The hub pins the owner key on first use** → a hub claimed by a wrong roster refuses the real one loudly; `--owner-key` avoids first use.
- **Two expiry rules change behaviour** (pending and approved now really expire) → both are what the documentation already implies; called out in the changelog.
- **Audit history upload** → first sync is limited to seven days and 500 records per call.
- **Parallel work on `src/cli.rs`, `src/grant/` and `src/privileged/`** → the implementation plan gives each piece its files and puts the shared edits in one wiring step.

## Open Questions

- Whether the hub should run as a login service from the owner's nix-config or be started by the Mac app. Either works with this design; the docs describe the login service.
- The default socket path for the hub when it later runs under its own user (a root-owned folder). Today it is in the hub's own folder.
