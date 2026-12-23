# cylinder approval contract (hub API and signed objects)

Status: **1.15, frozen for milestone 1** (2026-12-23). Owner: the `remote-approval` protocol planner.
The apps build against this file. Field names, error codes and paths do not change within `cylinder-hub/1` and `cylinder-approval/1`; additions are listed in the change list at the bottom.
The answers to `app-needs.md` are in section 9 (points 1 to 45).

Two protocols:

- `cylinder-approval/1`: the signed objects (request, decision, command, roster). Authority lives here.
- `cylinder-hub/1`: the HTTP API of the hub (`cy-hub`), the one program both apps talk to. It carries and lists; it decides nothing.

## 1. Shape in one picture

```text
agents -> cy  (box "mac")     --+
                                +-- box sync, HTTP -->  cy-hub  <-- same client API --  Mac app    (socket path or http://127.0.0.1:7717)
agents -> cy  (box "devbox")  --+   (tailnet)          (on the Mac)                     iPhone app (https://<mac>.<tailnet>.ts.net…)
```

- **One hub, a separate program (`cy-hub`), on the main Mac.** It listens on loopback only. Tailscale Serve puts one `https://` URL with a trusted certificate in front of it for the phone and for remote boxes. It runs whether or not the Mac app runs (a login service). **The Mac app is a client like the phone.**
- A box (the Mac itself or a remote machine) creates a **request**, signs it and gives it to the hub.
- An app shows it and sends back a **decision** signed by the device. The hub passes it to the box. **Only the box decides whether a decision counts.** The hub holds no key that can approve anything and never touches cylinder's own state.
- **The Mac's own box is a box like any other.** It hands its requests to the hub and fetches decisions through the same box sync as a remote box. The hub has no shortcut into cylinder's database, on any machine, so nothing here changes if cylinder's state on the Mac later moves to its own user.
- The hub also keeps a read-only view for the apps: activity, grants, boxes, devices. These lists are **reports**: they are what boxes told the hub, passed on by a program any local process could imitate. Show them as reported. Decisions never depend on them.
- Milestone 1 has no end-to-end envelope and no relay mailboxes: the hub is the owner's own Mac and the tailnet is the transport. The signed objects below are what a later hosted relay would carry sealed, unchanged.

## 2. Rules an app must follow

1. **Render the decision screen only from `signed.body_b64`.** Decode it, parse it, show it. Hub summary fields are for lists, badges and widgets only.
2. **Verify before showing a decide button:** the roster signature under the pinned owner key, then the request signature under that box's key from the roster. If either fails, show the request as "not verified" with deny only.
3. **Compute `request_digest` yourself** from the bytes you rendered (4.2). Never copy a digest from the hub.
4. **`approve` is signed with the decide key**, and each approval has its own signature. A Mac asks for Touch ID every time. On an iPhone one Face ID may count for the approvals of the next five minutes (section 3). `deny`, commands and API calls are signed with the auth key (no prompt).
5. **Keys never leave the device.** Both are created in the Secure Enclave. (Tests use plain P-256 keys; the protocol cannot tell and does not need to.)
6. Text that comes from an agent (`prompt.explanation`, `requester.job`, `requester.harness`) is untrusted: plain text, no links, no markdown. The explanation may stand first, because it is what the owner reads to understand the request, but it is always marked as the agent's words, and cylinder's own facts (capabilities and risk) are on the same screen, not folded away, before approve can be pressed. Never style agent text like cylinder's text.
7. Unknown fields in a request body: ignore them for layout, but keep them visible in the raw JSON view. Unknown `kind` or `v`: show "update the app to decide this", deny only.
8. Show a box whose roster entry has `"enforced": false` as advisory (see section 8).
9. Show `requester.observed` (written by the box) apart from `requester.job` and `requester.harness` (claimed by the agent).
10. Take the hub address only from the pairing link or from an owner-signed roster. Do not assume that whatever answers on `127.0.0.1:7717` is the hub: rules 1 to 3 are what make a false hub harmless.
11. **Offer a scope only when the signed request has `subject.scopes`**, and only the values listed there. Preselect `once`. Send the pick as `constraints.scope`. Without `subject.scopes`, send no scope: the box would refuse the decision.
12. `subject.command` comes from the agent. Show it as the agent's text (rule 6), in a monospaced face, whole. Where the box is enforced, say next to it that cylinder limits the grant to one run and does not check which command runs.
13. **Offer a choice of capabilities only when the signed request has `subject.partial`** and `GET /v1/info` says `features.partial`. Start with all of them on; on a dangerous request an app may start with only those whose verdict is `auto`. Send `constraints.capabilities` only when the owner switched something off, as the exact strings of `prompt.capabilities[].capability`. Show the ones in `subject.partial.required` as always included with the other capabilities of their resource, not as switches. With nothing left on, offer deny, not approve.
14. **Offer Undo only when the signed request has `hold_ms` and `GET /v1/info` says `features.undo`.** Send every answer, yes or no, the moment it is given; keep none back. Draw the time to undo from `hold_ms`, counted from the tap, never longer than `resolution.held.left_ms` allows. Say that an answer was taken back only after the command's state is `applied`. Without `hold_ms` or without `features.undo`, offer neither Undo nor a note after the denial.

## 3. Keys and encodings

| Key | Type | Lives | Used for |
|---|---|---|---|
| Device **auth key** | P-256 signing, Secure Enclave, usable without a prompt after first unlock | each device | every API call, `deny`, commands (also `decision.undo` and `decision.hold`) |
| Device **decide key** | P-256 signing, Secure Enclave, user presence (`biometryCurrentSet` preferred): every signature on a Mac, on an iPhone at the latest five minutes after the last Face ID | each device | `approve` |
| Device **kem key** | P-256 key agreement, Secure Enclave, no prompt | each device | **unused in milestone 1.** Registered at pairing so a later hosted relay can seal messages to the device without pairing again. Send it. |
| Box key | ed25519 | each box | signs requests and the box's calls to the hub |
| Owner key | ed25519 | the owner's Mac (Keychain) | signs the roster |

**A remembered Face ID (iPhone only).** An app may use one authentication of the decide key for several approvals:

- at most five minutes, counted from the Face ID; an approval in between does not extend it;
- the authentication itself is kept (iOS: the evaluated `LAContext`) and invalidated at the end, so the Secure Enclave refuses to sign afterwards. A timer beside a key that still signs is not enough;
- it ends when the phone locks, when the owner says so, when the pairing ends, and as soon as the app can no longer tell whether the phone was locked;
- a device passcode is never remembered, and pairing always asks;
- never on a Mac, also not for an iPhone app that runs there: other programs could click for the owner;
- while no Face ID follows, the app says so and asks for more than a tap.

A box and the hub cannot see any of this: the signature is the same.

- Bytes are **base64url without padding**.
- Public keys are strings: `p256:<base64url of the 65-byte X9.63 point>` (CryptoKit `x963Representation`) and `ed25519:<base64url of the 32 bytes>`.
- P-256 signatures: ECDSA over SHA-256, the raw 64 bytes `r || s` (CryptoKit `rawRepresentation`). `s` is **not** normalized: CryptoKit and the Secure Enclave return either form, and boxes and the hub accept both. ed25519 signatures: 64 bytes.
- Times are unix milliseconds. Durations end in `_ms` or `_s`.
- Ids: request `ar_…`, device `dv_…`, command `cm_…`, pairing `pr_…`, grant `g_…`. **Grant ids are unique per box only: always use them with `box`.**
- `device id = "dv_" + first 16 hex characters of SHA-256(the 65 auth key bytes)`.
- Fingerprint shown to people = first 16 hex characters of SHA-256(raw public key bytes), in groups of four.

**Text rules.** They hold for every signed object and for the pairing claim.

- Lengths count **Unicode scalar values** (Swift: `unicodeScalars.count`, not `count`).
- **Plain text everywhere.** Every string value and every field name in a request, decision, command and roster body, unknown fields included, is free of control characters (tab and line breaks included), U+2028, U+2029 and the direction characters U+061C, U+200E, U+200F, U+202A to U+202E and U+2066 to U+2069, which could reorder what a person reads. The same holds for the pairing claim's `name` and `model`. Ordinary right-to-left letters are allowed. An object that breaks this is refused (`invalid`). Check the decoded strings, not the JSON text: `"\u202e"` is the same character.
- In an agent's text the box replaces such characters with spaces before it signs.
- The box sync and box pairing bodies are not covered, because audit data may hold any text; the requests inside a sync are checked when they are opened. A later kind that needs line breaks, such as the diff of `config.change`, will say so itself.
- An optional field that is `null` counts as absent. (In the box's pairing call every field must be there, `null` where it does not belong to the action.)

**Signed objects.** `signature = Sign(key, UTF8(domain) || 0x0A || body_bytes)`. The signer serializes the JSON body once; nobody re-serializes it. On the wire:

```json
{ "body_b64": "<the exact body bytes>", "sig": "<signature>", "key": "<public key string of the signer>" }
```

| Object | Domain | Signer |
|---|---|---|
| Request | `cylinder-approval-request/1` | box key |
| Decision | `cylinder-approval-decision/1` | decide key for `approve`; decide or auth key for `deny`; or the owner key (4.2) |
| Command | `cylinder-approval-command/1` | auth key or decide key |
| Roster | `cylinder-roster/1` | owner key |
| Pairing claim | `cylinder-pair/1` | auth key and decide key |
| API call | `cylinder-hub-auth/1` | auth key |
| Box summary (reserved) | `cylinder-approval-summary/1` | box key |

## 4. Signed objects (`cylinder-approval/1`)

### 4.1 Request (made by a box)

```json
{
  "v": 1,
  "id": "ar_5h2k9q0v7c3m1x8d4b6n",
  "kind": "grant",
  "box": "devbox",
  "tier": "strong",
  "title": "github-worker on acme/lib",
  "requester": { "role": "job", "job": "fix-123", "harness": "claude-code", "parent_grant": "g_7c1e",
                 "observed": { "uid": 1001, "user": "worker", "via": "lease" } },
  "subject": {
    "grant": "g_91ab", "profile": "github-worker", "repos": ["acme/lib"], "mode": "user",
    "idle_ttl_ms": 86400000, "max_ttl_ms": 604800000
  },
  "prompt": {
    "severity": "high",
    "capabilities": [
      { "capability": "github:acme/lib#contents=write", "verdict": "strong", "labels": ["release"],
        "access": "write", "severity": "high", "text": "Change code in acme/lib" }
    ],
    "risk": [
      { "level": "warn", "text": "write access: github:acme/lib#contents=write" },
      { "level": "warn", "text": "labelled release: github:acme/lib#contents=write" }
    ],
    "explanation": { "what": "Push the parser fix to a branch in acme/lib and open a pull request",
                     "why": "The release build fails on empty input. The fix belongs in acme/lib, and this job can only write to acme/app." }
  },
  "created_at": 1797175000000,
  "expires_at": 1797178600000,
  "nonce": "5f1c0a9e2b7d4c61a8f03e5d7b9c1a2f",
  "roster_version": 7,
  "hold_ms": 6000
}
```

- `tier`: `word` or `strong`: what approving needs. `word` is the level an orchestrator may decide in its own name; the owner may decide it too. `strong` is only the owner's. (`auto` and `deny` never produce a request.)
- **A `word` request may be decided by an orchestrator at any moment**, also while it is on the screen. The app learns it like any other resolution: an event, or `409 already_decided`. The first decision counts.
- `kind`: `grant` in milestone 1. Reserved names: `policy.accept`, `k8s.role`, `ssh-keys.register`, `plugin.install`, and `config.change` (a change to the owner's policy or config, always `strong`; its `subject` will carry `files[]`, each with `name`, `old_hash`, `new_hash` and `diff`, a unified diff as text, which the app shows as a diff). Each kind defines its own `subject`; everything else is common. An app that does not know a kind follows rule 7.
- `requester.role`: `orchestrator` or `job`. `parent_grant` is set (else `null`) when a job asks for more than it has.
- `requester.observed`: what the **box** saw of the caller, or `null` when it could observe nothing it trusts (a Mac today). `uid` and `user` are the calling user. `via` says how the box settled the role: `lease` (the caller presented its grant's lease), `orchestrator` (the caller is a listed orchestrator user), `env` (the caller only claimed it; advisory). More fields may be added (for example `program`).
- **The risk signal is computed by cylinder, never by the app:**
  - `capabilities[].access`: `read`, `write` or `admin`.
  - `capabilities[].severity` and `prompt.severity`: `normal`, `elevated` or `high`. `high` = admin access, or the owner's policy marks this capability `strong`. `elevated` = write access, or `word`. `prompt.severity` is the highest of the capabilities.
  - `risk[].level`: `info`, `warn` or `danger`. `labels` are the owner's own words (free text): show them, do not interpret them.
  - `capabilities[].text`: the capability in plain words, written by cylinder ("Change code in acme/lib"). For a capability cylinder has no words for, it is the capability string itself. Show `text` first and the exact `capability` with it or one tap away. For a capability of an installed plugin the words are the plugin's, and cylinder puts `Plugin <name>: ` before them.
  - `capabilities[].plugin` (since 1.13): `{ "name": "tailscale", "version": "1.0.0" }`, the installed plugin that stands behind this capability and wrote its words. Left out for cylinder's own. `text` then starts with `Plugin <name>: `; a request where it does not is `malformed`. The words come from the version the owner installed, never from a running plugin. Show them as the plugin's and not as cylinder's, with the exact `capability` and cylinder's risk line about the plugin on the same screen. `access`, `severity`, `verdict` and every line of `risk` are cylinder's.
- `hold_ms` (since 1.14): how long this box holds a device's decision before it counts (4.2, "A held decision"). Present when the box holds decisions; absent from a box older than 1.14 and from a box where holding is switched off. Such a box applies a decision at once. A value from 1000 to 30000.
- `title`, `risk`, `severity` and, without `plugin`, `text` are written by cylinder. `requester.job`, `requester.harness` and `prompt.explanation` come from the agent.
- **`prompt.explanation` is always present.** `what` (at most 160 characters) says what the agent wants to do; `why` (at most 400) says why it needs this access. Each is one line of plain text: line breaks and control characters become spaces. A grant that needs the owner is refused without both (`grant.explanation_missing`), so a request never reaches a device unexplained.
- **Always on the decision screen:** box and requester; tier; the explanation, marked as the agent's; each capability with text, verdict, access and labels; risk lines; lifetime and mode; time left. The order is the app's choice within rule 6. One tap further: raw JSON, digest, box key fingerprint. A terminal prompt keeps the explanation last.

**A request from a running job** (`requester.parent_grant` is set) may carry three more fields in `subject`:

```json
"subject": {
  "grant": "g_91ab", "profile": "github-worker", "repos": ["acme/lib"], "mode": "user",
  "idle_ttl_ms": 86400000, "max_ttl_ms": 18000000,
  "command": ["git", "push", "origin", "fix-empty-input"],
  "scopes": ["once", "job"],
  "once_ttl_ms": 3600000
}
```

- `command`: the program and arguments the job says it needs the access for, or absent. At most 32 arguments and 2000 characters in total; every argument follows the plain text rule of section 3. The box refuses a command that breaks this; it never rewrites one.
- `scopes`: the scopes the box accepts for this request. Present only when `requester.parent_grant` is set. Version 1 knows `once` and `job`; ignore a value you do not know.
- `once_ttl_ms`: the longest life of the grant when it is approved with `once`. Present with `scopes`.
- `subject.max_ttl_ms` of a request from a job is already cut to what is left of the parent, so it is the time "until the job ends" at most.

What the scopes mean, in the words an app may use:

| `scope` | Label | Means |
|---|---|---|
| `once` | Only this run | One `cy run`. Tokens only while it runs. Ends when it exits, after `once_ttl_ms` at the latest. With a `command`, `cy run` starts that command. The box checks "one run" and the end; it records the command and does not check it. |
| `job` | Until the job ends | A grant of its own under the job's grant, ended with it. The job uses it through its own workspace. The job's first grant does not change. |

In `user` mode (`subject.mode`) a token is not revoked when a grant ends and reaches further than the grant's repositories; in `app-bot` mode it is revoked and restricted. An app may say so next to the mode.

**A request that can be approved in part** carries one more field in `subject`:

```json
"partial": { "required": ["github:acme/lib#metadata=read"] }
```

- Present when at least two capabilities can be picked apart **and** the box could issue a part. With `github:` capabilities that needs its App: the box looks when the request is made, and leaves the field out when the App is not installed on one of the repositories, lacks one of the permissions, or GitHub does not answer. Absent: the box takes all or nothing, and refuses a decision with a list; an app shows the capabilities without switches.
- `required`: capabilities of this request that come along with others. The *resource* of a capability is everything before its `#`. **A required capability is allowed exactly when another, not required capability of the same resource is**, so a repository that is left out leaves its `metadata=read` out too. Today the list holds only `github:<resource>#metadata=read`, which GitHub adds to every token by itself; read the list, do not assume it. It may be empty.

### 4.2 Decision (made by a device)

```json
{
  "v": 1,
  "request": "ar_5h2k9q0v7c3m1x8d4b6n",
  "request_digest": "sha256:9b1d…64 hex",
  "box": "devbox",
  "decision": "approve",
  "device": "dv_3f9c21aa07be4d10",
  "decided_at": 1797175400000,
  "constraints": { "max_ttl_ms": 3600000, "scope": "once" },
  "note": "ok for today"
}
```

- `request_digest = "sha256:" + lowercase hex(SHA-256(request body bytes))`, over the decoded `body_b64` bytes, no domain prefix.
- `decision`: `approve` or `deny`.
- `constraints` (optional, `approve` only). Version 1 has three constraints, all optional:
  - `max_ttl_ms` shortens the grant's maximum lifetime; at least 300000, at most the request's `subject.max_ttl_ms`.
  - `scope`: `once` or `job` (4.1). The box accepts it only when the request's `subject.scopes` lists it; otherwise the decision is refused (`constraints`) and the request stays pending. No `scope` on a request that offers scopes counts as `once`. With `once`, the grant's maximum lifetime is the smaller of `subject.once_ttl_ms` and `max_ttl_ms`.
  - `capabilities`: what is allowed, as exact strings of `prompt.capabilities[].capability`, in any order. Absent means all of them; a list with all of them means the same. The rest is refused. The decision is refused (`constraints`) and the request stays pending when the request has no `subject.partial`, or the list is empty, names something twice, names something the request does not have, or breaks the rule for `required` (4.1).
  - A partial approval does not change the tier. **When it leaves out a `github:` capability of a request with `subject.mode` `user`, the grant is issued in `app-bot` mode**, because GitHub cannot narrow the user token: pushes and pull requests then come from the box's App. Say so next to the switches. When the App turns out not to be able to when the grant is issued, the grant is `failed` and the activity (`grant.failed`) says why; the box never uses the user token instead.
- `note` (optional): at most 200 characters, one line. The requesting agent sees it as `owner says: …`, so the owner can answer "use the reader profile".
- A box refuses a decision that has a field or constraint it does not know.

**The owner key can sign a decision too.** Then `key` is the owner key, `device` is `"owner"`, and it counts for every tier, for `approve` and `deny`. This is what `cy approve` and `cy deny` produce on the Mac after Touch ID, so a box has one checking path for the terminal, the Mac app and the phone. Apps never produce it; they only see it as `decided_by: "owner-key"`.

A box accepts a decision only if all hold (for a device decision): the signature verifies under a key of a device on the box's current roster; for `approve` that key is the device's decide key; the device's `tiers` include the request's `tier`; `request_digest` equals the digest the box stored; `box` is the box's own name; the request is still pending and before `expires_at`; `decided_at` is between `created_at` and `expires_at`, with 10 minutes of skew allowed. A request is decided once.

**A held decision (since 1.14).** A box whose request has `hold_ms` does not apply a device's decision when it takes it. It holds it:

- From that moment the request is answered: every other decision for it is refused with `decided`, whoever signs it, and an orchestrator cannot decide it either.
- Nothing is granted or denied yet. The requester sees the request as waiting.
- The hold ends `hold_ms` after the box took the decision, on the box's clock. Then the box checks the decision once more against its roster and applies it. No device, app or hub is needed for that.
- Until the hold ends, `decision.undo` (4.3) takes the decision back, and the request waits again as before. **A decision that was taken back never counts again**, however often it is handed over: the box remembers its digest. A new answer is a new decision with a new `decided_at`.
- A decision the box took before `expires_at` is applied at the end of its hold, also when `expires_at` lies in between.
- `constraints` and `note` are applied with the decision at the end. Lifetimes count from there.
- **One decision may follow a held one:** a `deny` by the same device, with a later `decided_at`, for a request whose held decision is that device's `deny`. It takes the place of the first and is held for `hold_ms` from then, also when `expires_at` lies in between. This is how a note follows a denial. When it comes too late it is refused, and the first denial stands.

A decision signed by the owner key is not held, and neither is one made at the box by an orchestrator or with the owner's factor. They count at once.

### 4.3 Command (made by a device)

```json
{
  "v": 1, "id": "cm_8d4b6n5h2k9q0v7c3m1x", "command": "grant.end",
  "box": "devbox", "grant": "g_91ab", "device": "dv_3f9c21aa07be4d10",
  "issued_at": 1797175400000, "expires_at": 1797176000000
}
```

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
- `grant.end` has `grant` and neither `request`, `decision` nor `hold_ms`; the other two have `request` and `decision` and no `grant`; only `decision.hold` has `hold_ms`. A box and a hub refuse a command with a field that does not belong to it.
- `expires_at` is at most 24 hours after `issued_at`. A box applies a command once (by `id`). **Give a `decision.undo` the full 24 hours.** It can only hit the one decision it names, and only while that is held. A box that was away for an hour gets the answer and its take-back in one call, and a take-back that ran out by then would leave the answer standing.

### 4.4 Roster (made on the owner's Mac)

```json
{
  "v": 1, "version": 7, "issued_at": 1797170000000,
  "owner_key": "ed25519:…",
  "hub": { "urls": ["https://mac.example-tailnet.ts.net:8443"] },
  "boxes": [
    { "name": "mac", "key": "ed25519:…", "kind": "macos", "enforced": false },
    { "name": "devbox", "key": "ed25519:…", "kind": "linux", "enforced": true }
  ],
  "devices": [
    { "id": "dv_3f9c21aa07be4d10", "name": "phone", "platform": "ios",
      "auth_key": "p256:…", "decide_key": "p256:…", "kem_key": "p256:…",
      "presence": "biometry", "tiers": ["word", "strong"], "added_at": 1797170000000 }
  ]
}
```

- The roster is the single owner-signed statement of: who may approve, which boxes exist, and where the hub is.
- `version` only rises. Accept a roster only if its signature verifies under the **pinned** owner key and its `version` is higher than the one you hold.
- `hub.urls`: when a newer roster names other URLs, switch to them (this is how the hub moves without pairing again).
- `boxes[].enforced`: `true` when agents on that box cannot act as cylinder (a NixOS `cy-priv` box). `false` on a Mac today.
- `devices[].presence`: `biometry`, `passcode` or `none`: what the device said its decide key needs, nothing more. `none` may hold `word` only, and a device with `platform: "macos"` is not paired with `none` (unless the owner passes `--allow-no-presence` to `cy device pair`, which exists for debug builds with software keys and is named in the prompt): on a Mac every `approve` needs Touch ID or the password, for `word` too (a program can click a button, it cannot give a fingerprint).
- A device that is not in the newest roster gets `device_revoked` from every call: wipe the keys and offer pairing.

## 5. Hub API (`cylinder-hub/1`)

Base address: from the pairing link, later from `roster.hub.urls`. It is one of:

- `https://…` (the phone, through Tailscale Serve),
- `unix:<absolute path>` (the same HTTP API over a Unix socket; what the Mac app gets when the hub serves a socket),
- `http://127.0.0.1:<port>` (loopback; development and the fallback on the Mac).

The Swift client must take all three. All paths start with `/v1`. Bodies are JSON.

### 5.1 Authentication of a call

Every call except `GET /v1/info` and `POST /v1/pair/{id}/claim` carries:

```text
Cy-Device: dv_3f9c21aa07be4d10
Cy-Time: 1797175400000
Cy-Nonce: <16 random bytes, base64url>
Cy-Signature: <signature by the auth key>
```

Signed bytes:

```text
"cylinder-hub-auth/1\n" + METHOD + "\n" + path-with-query + "\n" + Cy-Time + "\n" + Cy-Nonce + "\n" + Cy-Valid-Until-or-empty + "\n" + hex(SHA-256(body bytes))
```

- No body: the SHA-256 of the empty string.
- The hub refuses a `Cy-Time` more than 10 minutes from its clock (`clock_skew`) and a nonce it has seen (`replayed`).
- `Cy-Valid-Until: <unix ms>` (optional header, at most 60 minutes after `Cy-Time`) is honoured **only** for `GET /v1/summary`: the call is then valid until that time, **and the same call (same nonce) may be sent again until then**, because iOS may resend a background fetch unchanged. It only reads counts.

### 5.2 Errors

Every non-2xx response:

```json
{ "error": { "code": "already_decided", "message": "approved on phone 12 s ago", "retry_after_ms": null } }
```

| HTTP | `code` | Meaning for the app |
|---|---|---|
| 400 | `invalid` | malformed body or parameter (a bug) |
| 400 | `unsupported_version` | unknown `v` or protocol: update the app |
| 401 | `unauthenticated` | auth headers missing, or a device the hub never knew |
| 401 | `bad_signature` | a signature did not verify |
| 401 | `clock_skew` | the device clock is off; `GET /v1/info` has the hub's time |
| 401 | `replayed` | nonce or command id used before: sign again |
| 403 | `device_revoked` | removed from the roster: wipe keys, pair again |
| 403 | `tier_not_allowed` | this device may not decide this tier ("use your Mac") |
| 403 | `presence_required` | `approve` must be signed with the decide key |
| 403 | `vetoed` | reserved (a policy listener said no); not sent in milestone 1 |
| 404 | `not_found` | no such request, grant, command or pairing |
| 409 | `already_decided` | someone was first; the body also has `"request"` with its `resolution` |
| 409 | `not_held` | no decision with this digest waits for or is held by the box: the request waits again, was answered anew, or is final. The body has `"request"`. |
| 409 | `digest_mismatch` | the decision is for other bytes than the request the hub holds: reload |
| 410 | `expired` | the request, command or pairing ran out of time |
| 403 | `pairing_rejected` | the owner said no on the Mac |
| 429 | `rate_limited` | wait `retry_after_ms` |
| 501 | `push_unavailable` | this hub cannot push to this device (5.3, "Push target") |
| 405 | `invalid` | this path has no such method (a bug) |
| 500 | `internal` | the hub failed; its log says why |

### 5.3 Operations

| Operation | Call |
|---|---|
| Hub info | `GET /v1/info` |
| Pair | `POST /v1/pair/{id}/claim`, `GET /v1/pair/{id}?wait=25` |
| Count, badge, widget | `GET /v1/summary` |
| List requests | `GET /v1/requests` |
| Request detail | `GET /v1/requests/{id}` |
| Decide | `POST /v1/requests/{id}/decision` |
| Activity | `GET /v1/activity`, `GET /v1/activity/stats` |
| Grants | `GET /v1/grants`, `GET /v1/grants/{box}/{grant}` |
| End a grant | `POST /v1/commands`, `GET /v1/commands/{id}` |
| Live updates | `GET /v1/events` |
| Roster and boxes | `GET /v1/roster` |
| Devices | `GET /v1/devices`, `DELETE /v1/devices/self` |
| Push target | `PUT /v1/devices/self/push`, `DELETE /v1/devices/self/push` |

List paging is the same everywhere: results are newest first by `seq` (a number the hub gives every change); pass `before=<seq>` for the next page; `next_before` is `null` at the end; `limit` defaults to 50, at most 200. Treat `next_before` as opaque and pass it back unchanged: for `GET /v1/grants` it is not a plain `seq`, because that list is sorted by tier first.

#### `GET /v1/info` (no auth)

```json
{ "protocols": ["cylinder-hub/1"], "approval": ["cylinder-approval/1"],
  "hub_id": "hub_2c7e91d0", "owner_key_fingerprint": "9b1d44c07a2e51f3",
  "time_ms": 1797175400000,
  "features": { "events": true, "push": false, "scope": true, "partial": true, "undo": true },
  "limits": { "max_body_bytes": 65536, "max_wait_s": 300, "max_page": 200, "max_skew_ms": 600000 } }
```

`owner_key_fingerprint` is `null` before the hub has its first roster.
`features.push` is `true` only while the hub holds a push key that Apple takes.
A hub without `features.scope` is older than 1.9 and refuses a decision with a scope as `invalid`. A hub without `features.partial` is older than 1.11 and refuses a decision with `constraints.capabilities` the same way. A hub without `features.undo` is older than 1.14 and refuses `decision.undo` and `decision.hold` as `unsupported_version`.

#### Pairing

1. The owner starts pairing on the Mac: `cy device pair` in a terminal, or the Mac app runs `cy device pair --json` and shows the QR code itself. The offer is a link (and the same text as a QR code):

   ```text
   cylinder-approver://pair?v=1&id=pr_4b6n5h2k9q0v&secret=<32 bytes>&owner=<owner key fingerprint, 16 hex>&exp=<unix ms>&hub=<base URL, percent-encoded>
   ```

   The base URL is opaque: any host and port (the owner's setup picks a free Tailscale Serve port). It lives 10 minutes and works once. For the Mac app on the same machine the link carries `hub=unix:<path>` (or `hub=http://127.0.0.1:7717`); opening the link is all it takes (no QR code).
2. The app creates its keys and claims:

   ```text
   POST /v1/pair/{id}/claim
   ```
   ```json
   { "v": 1, "name": "phone", "platform": "ios", "model": "iPhone17,1",
     "auth_key": "p256:…", "decide_key": "p256:…", "kem_key": "p256:…", "presence": "biometry",
     "mac": "<HMAC-SHA256(key = secret, claim bytes)>",
     "auth_sig": "<auth key signature over 'cylinder-pair/1' 0x0A claim bytes>",
     "decide_sig": "<decide key signature over the same>" }
   ```

   `claim bytes = UTF8(id + "\n" + auth_key + "\n" + decide_key + "\n" + kem_key + "\n" + presence + "\n" + platform + "\n" + name)`; an absent `kem_key` is the empty string. `name` is at most 40 characters, one line. `platform`: `ios` or `macos`.
   `model` (optional) is covered by neither the MAC nor the signatures. It may be shown as information, but it must not appear in the Touch ID prompt.
   `decide_sig` asks for Face ID once: it proves the key works before the owner relies on it.
   Response `200`: `{ "device_id": "dv_…", "state": "claimed" }`. A second claim for the same pairing gets `409 already_decided`.
3. **Key check, six words.** The app computes its own: `SHA-256(UTF8("cylinder-pair-words/1\n" + auth_key + "\n" + decide_key + "\n" + kem_key))`, the first 66 bits read as six 11-bit big-endian numbers, each an index into the BIP-39 English word list. The app shows its words until step 4 answers. This is the most dangerous step in the system: a device an agent adds can approve everything.
   The Mac asks for the words instead of showing them, so that the owner has to look at the device. `cy` shows the Touch ID prompt up to three times. Each reads "add an approver device" with the device name and six words. One set is computed from the keys the Mac received; the others are random and share no word with it. The first set is always wrong; the right one comes second or third, at random. The owner cancels until a prompt has exactly the words on the device, and confirms that one. Confirming a wrong set, or cancelling all three, ends the pairing as `rejected` with `declined` and spends the link.
   Without a prompt (an owner key behind a passphrase), `cy` offers four sets in the terminal and asks for the passphrase after the right one.
   Before the pairing has ended, nothing on the Mac may say which set is right or show the right words outside this question: not the terminal, not `--json`, not a log. An app that drives the pairing says that some words are wrong on purpose, so that strange words are no reason to worry, and that the owner looks at the device. An app that is the device says that the Mac asks for these words and offers wrong ones too. Tell the owner to cancel a pairing prompt he did not start.
4. The app waits: `GET /v1/pair/{id}?wait=25`, signed with the new auth key like any call.

   ```json
   { "state": "confirmed", "device_id": "dv_…", "owner_key": "ed25519:…",
     "roster": { "body_b64": "…", "sig": "…", "key": "ed25519:…" } }
   ```

   `state`: `claimed` (still waiting for the owner on the Mac), `confirmed`, `rejected`, `expired`. On `confirmed` the app checks that the fingerprint of `owner_key` equals `owner` from the link, verifies the roster with it, **pins `owner_key`**, and is paired. The roster gives the device id, the roster version, the boxes (name, key) and the hub URLs.
   **`cy device pair --json`** prints one JSON object per line on standard output and ends when its standard input closes (which cancels an open offer):

   ```json
   {"step":"offer","id":"pr_4b6n5h2k9q0v","link":"cylinder-approver://pair?…","expires_at":1797176000000}
   {"step":"claimed","device_id":"dv_…","name":"phone","platform":"ios","presence":"biometry","words":[],"replaces":null}
   {"step":"confirmed","device_id":"dv_…","roster_version":8}
   ```

   The last line is one of `confirmed`, `rejected` (with `"reason"`: `declined`, `mac`, `signature`, `presence`) or `expired`. `words` is always empty since 1.10 (step 3); it held the six words before. `replaces` is the id of a device of the same name that the new roster will drop. The owner-key prompt is shown by `cy`, never by the app. `cy device remove <name> --json` prints one line: `{"step":"removed","device_id":"dv_…","roster_version":9}` or `{"step":"rejected","reason":"…"}`.
5. **Pairing again** (reinstall, new signing team, restore): pair as a new device with the same `name`. The Mac prompt says it replaces the old device of that name, and the new roster drops the old one. Nothing to clean up on the phone.

#### `GET /v1/summary?since=<seq>&wait=<seconds>`

```json
{ "seq": 10231, "pending": 2, "next_expiry_at": 1797178600000,
  "pending_by_tier": { "word": 1, "strong": 1 },
  "active_grants": { "auto": 31, "word": 2, "strong": 1 },
  "roster_version": 7, "time_ms": 1797175400000 }
```

- A few hundred bytes, auth key only. Use it for the badge, the widget and background refresh.
- With `since` and `wait` (at most `limits.max_wait_s`) the call returns as soon as `seq` is above `since`, else when `wait` runs out. With `Cy-Valid-Until` it can be handed to a background `URLSession`.

#### `GET /v1/requests?state=pending|resolved|all&box=&include=signed&before=&limit=`

```json
{ "requests": [ {
    "id": "ar_5h2k9q0v7c3m1x8d4b6n", "seq": 10230, "box": "devbox", "kind": "grant", "tier": "strong",
    "severity": "high", "title": "github-worker on acme/lib",
    "requester": { "role": "job", "job": "fix-123", "harness": "claude-code", "parent_grant": "g_7c1e" },
    "state": "pending", "created_at": 1797175000000, "expires_at": 1797178600000,
    "decidable": true, "resolution": null, "last_refusal": null,
    "signed": { "body_b64": "…", "sig": "…", "key": "ed25519:…" } } ],
  "next_before": null }
```

- `state`: `pending`; `submitted` (a device decided, the box has not confirmed yet or holds the decision, see `resolution.held`); `approved`; `denied`; `expired`; `withdrawn` (the requester gave up).
- `decidable`: whether **this** device's tiers cover the request. When `false`, say "this needs your Mac" instead of offering approve.
- `signed` is present with `include=signed` (use it for the pending list: one call gives everything) and always in the detail call.
- Default `state=pending`. It also lists `submitted` requests, which are still open; `pending` in `GET /v1/summary` counts only requests in state `pending`.

#### `GET /v1/requests/{id}`

The row above with `signed`, plus:

```json
{ "resolution": { "decision": "approve", "decided_by": "device", "device": "dv_3f9c21aa07be4d10", "device_name": "phone",
                  "at": 1797175400000, "note": "ok for today", "confirmed_by_box": true, "held": null,
                  "signed": { "body_b64": "…", "sig": "…", "key": "p256:…" } },
  "last_refusal": null }
```

- `held` (since 1.14): `{ "left_ms": 5200 }` while the box holds the decision, `null` otherwise and from a hub or box older than 1.14. `left_ms` is what was left of the hold when the hub wrote this answer, worked out from the box's own clock; `0` when the time is over and the box has not reported yet. `state` is `submitted` and `confirmed_by_box` stays `false` until the decision is final.
- After `decision.undo` was applied the request is `pending` again with `resolution: null`. `last_refusal` is not touched.
- The hub does not expire a request while its box holds a decision for it.
- `decided_by`: `device`; `owner-key` (`cy approve` or `cy deny` on the Mac, Touch ID, signed with the owner key); `local-presence` and `local-passphrase` (the older local paths: a prompt or a passphrase checked by the box itself, no signature); `orchestrator` (an orchestrator decided a `word` request in its own name); `quote` (the orchestrator relayed the owner's word: only in records from before 1.9); `requester` (withdrawn); `system` (expired).
- `resolution.signed` is the stored signed decision (for `decided_by` `device` and `owner-key`): enough to verify the entry on the device. For `owner-key` the box hands it in; the hub keeps it only if it opens under the pinned owner key and names this request and its digest, else `resolution.signed` is `null`.
- With `decided_by: "orchestrator"`, `resolution.note` is the orchestrator's reason (one line, at most 200 characters). It is not the owner's note: label it as the orchestrator's. `device` and `signed` are `null`. An app that does not know the value treats it as an open value and shows it as it is.
- `resolution.decision` is `null` for `expired` and `withdrawn`: nobody decided.
- `last_refusal`: `{ "code", "message", "at", "device" }` when a box refused a submitted decision; the request is then `pending` again or shows what the box says happened. `code` is `constraints` when a box refused a scope or a list of capabilities.

#### `POST /v1/requests/{id}/decision`

Body: a signed decision `{ "body_b64", "sig", "key" }`. Response `200`: the request detail.

| Result | How it arrives |
|---|---|
| accepted and applied | `200`, `state` `approved` or `denied` |
| accepted, waiting for a remote box | `200`, `state` `submitted`; a `request` event follows |
| accepted, the box holds it | `200`, `state` `submitted` with `resolution.held`; `approved` or `denied` follows as a `request` event when the hold ended |
| a second denial of the same device over its held or waiting denial (4.2) | `200`, as the two rows above; the hold starts anew |
| a second denial that came too late | `409 already_decided`: the first one counted, without the note. Behind a box that has not answered within the 3 seconds, `200` with `submitted`, and then `denied` with the first `note` |
| already decided | `409 already_decided`, with `request.resolution` (who, which way, when) |
| expired | `410 expired` |
| device not allowed for this tier | `403 tier_not_allowed` |
| `approve` without the decide key | `403 presence_required` |
| request changed | `409 digest_mismatch` |
| clock skew | `401 clock_skew` |
| vetoed by a listener | `403 vetoed` (reserved) |

Posting the same signed decision again returns the same `200` (safe to retry); after it was taken back, the `200` has the request as it stands, and the decision is not taken again. The hub waits up to 3 seconds for the box to take the decision, not for the end of the hold, before it answers `submitted`. Any other decision for a `submitted` request gets `409 already_decided`.

#### `GET /v1/activity?level=notable&box=&job=&profile=&from=&to=&before=&limit=`

```json
{ "items": [
    { "seq": 10231, "type": "event", "level": "attention", "at": 1797175400000, "box": "devbox",
      "action": "grant.approved", "grant": "g_91ab", "request": "ar_5h2k9q0v7c3m1x8d4b6n",
      "tier": "strong", "decided_by": "device", "device": "dv_3f9c21aa07be4d10",
      "job": "fix-123", "profile": "github-worker", "requester": "job",
      "title": "github-worker on acme/lib approved", "detail": "by phone" },
    { "seq": 10229, "type": "rollup", "level": "routine", "from": 1797171800000, "to": 1797175400000, "box": "devbox",
      "count": 212, "title": "212 routine events",
      "groups": [ { "action": "grant.approved", "decided_by": "policy", "profile": "github-reader", "count": 200 },
                  { "action": "lease.minted", "decided_by": null, "profile": null, "count": 12 } ] } ],
  "next_before": 10100 }
```

- `level`: `attention` (the owner was asked; a `strong` grant was approved; any denial by the owner; a refused decision; a grant ended from an app; a device, box or roster change; an action waiting for the owner at a terminal; a `word` grant approved by a device or the owner key), `notable` (a `word` grant approved by an orchestrator, or before 1.9 by a relayed quote; any denial by an orchestrator; a job got more without the owner being asked; policy or a plugin denied a request; a plugin refused a kubeconfig (`k8s.view.refused`, `k8s.role.refused`); a grant failed), `routine` (`auto` grants, token mints, pushes, expiry and normal ends).
- The `title` of `grant.approved` names the scope of what a job asked for ("for one run", "until fix-123 ends"); `detail` does not repeat it. After a partial approval the title says "approved in part" and `detail` names what was refused. `detail` of an orchestrator's decision carries its reason.
- `approval.held` (`routine`, since 1.14): a box took a device's decision into hold. `approval.undone` (`notable`, since 1.14): a device took its answer back; `title` names the request ("github-worker on acme/lib: answer taken back"), `detail` the device ("by phone"), `decided_by` is `device`.
- `decided_by` on events: the values of 5.3 `resolution`, plus `policy` (granted or denied by policy alone, that is `auto` and `deny`) and `plugin` (refused by the guard of an installed plugin; `detail` names the plugin and carries its reason in quotes, which is the plugin's text and not cylinder's).
- Default `level=notable`: `attention` and `notable` events one by one, `routine` only as one rollup per box per hour. `level=routine` lists every event (use `box`, `from`, `to` to open one rollup). `level=attention` lists only those.
- `box`, `job`, `profile`, `decided_by` and `action` are the stable grouping keys.

#### `GET /v1/activity/stats?days=14&box=`

```json
{ "days": [ { "day": "2026-12-22", "box": "devbox",
              "auto": 212, "word": 3, "strong": 1, "denied": 2, "asked": 4, "ended_by_owner": 1 } ] }
```

Counts of grants decided that day (hub's local date), per box.

#### `GET /v1/grants?state=active|all&box=&tier=&before=&limit=` and `GET /v1/grants/{box}/{grant}`

```json
{ "grants": [ {
    "box": "devbox", "id": "g_91ab", "seq": 10231, "state": "active", "tier": "strong",
    "title": "github-worker on acme/lib", "explanation": { "what": "…", "why": "…" }, "summary": "grant for `fix-123` on box `devbox` (user mode): …",
    "job": "fix-123", "profile": "github-worker", "repos": ["acme/lib"], "mode": "user", "harness": "claude-code",
    "requester": "job", "parent_grant": "g_7c1e", "children": [],
    "scope": "once", "command": ["git", "push", "origin", "fix-empty-input"],
    "decided_by": "device", "plugin": null, "device": "dv_3f9c21aa07be4d10",
    "capabilities": [ { "capability": "github:acme/lib#contents=write", "verdict": "strong", "labels": [],
                        "access": "write", "severity": "high", "text": "Change code in acme/lib" } ],
    "refused": [], "created_at": 1797175000000, "decided_at": 1797175400000, "issued_at": 1797175420000, "last_used_at": 1797175900000,
    "idle_expires_at": 1797262300000, "max_expires_at": 1797780220000, "max_ttl_ms": 604800000,
    "ending": false, "reported_at": 1797175900000 } ],
  "counts": { "auto": 31, "word": 2, "strong": 1 }, "next_before": null }
```

- Default `state=active`. Sorted `strong`, `word`, `auto`, then newest first.
- `capabilities[].text`: the capability in plain words, as in a request (4.1).
- `explanation`: the same object as in a request (4.1), or `null`: an automatic grant may carry one but does not have to.
- `state`: `pending`, `approved`, `active`, `ended`, `expired`, `denied`, `failed`.
- `tier` is `auto`, `word` or `strong`; a grant that policy denied has `deny`.
- `refused`: what a partial approval left out, in the shape of `capabilities`, which then holds only what was allowed; `repos` and `mode` are what the grant has now. `[]` when nothing was left out, also for a grant that waits or was denied as a whole; `null` from a box older than 1.11.
- `capabilities` and `refused` carry `plugin` as in 4.1 for a capability of an installed plugin (since 1.13).
- `plugin`: the installed plugin whose guard refused it; `decided_by` is then `plugin`. `null` otherwise, and from a hub or a box older than 1.12.
- `decided_at`: when it was approved or denied, by a person or by policy; `null` before that, and from a box older than 1.11.
- `scope`: `once`, `job` or `null`, and `command`: the array or `null` (4.1). `children` lists a grant's extensions and its grants for one run.
- `max_ttl_ms`: the maximum lifetime the grant was made with, or `null` when the box did not say.
- Every field above is always there. `explanation`, `job`, `profile`, `harness`, `parent_grant`, `scope`, `command`, `refused`, `decided_by`, `plugin`, `decided_at`, `device`, `issued_at`, `last_used_at`, `idle_expires_at`, `max_expires_at` and `max_ttl_ms` may be `null`.
- `ending: true`: a `grant.end` command waits for its box. `reported_at`: when the box last told the hub about this grant.

#### `POST /v1/commands` and `GET /v1/commands/{id}`

Body: a signed command. Response `200`:

```json
{ "id": "cm_8d4b6n5h2k9q0v7c3m1x", "state": "applied", "at": 1797175401000, "message": null }
```

`state`: `applied` (ended); `already_ended`; `queued` (a remote box has not fetched it yet: it applies at the box's next contact, within about a minute on a box with the sync timer); `refused` (`message` says why); `expired`. A `command` event follows a `queued` command. Posting the same command again returns its current state. As for a decision, the hub waits up to 3 seconds for the box before it answers `queued`.

For `decision.undo` and `decision.hold` (since 1.14):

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

`already_ended` is not used for these commands. The hub never changes a request because it took such a command: the request changes when its box reports.

#### `GET /v1/events` (server-sent events)

Auth headers as for any call. Send `Last-Event-ID` to resume.

```text
id: 10231
event: change
data: {"seq":10231,"topic":"request","box":"devbox","id":"ar_5h2k9q0v7c3m1x8d4b6n","state":"pending"}

event: ping
data: {"time_ms":1797175400000}
```

- `topic`: `request`, `grant`, `activity`, `command`, `roster`, `box`. Events are thin: fetch the object. `seq` is the same counter as in lists and `GET /v1/summary`, so a client that slept resumes from its last `seq` with no gap and no repeat.
- In `data`, `box` is `null` for `roster`. For `activity`, `id` is the entry's `seq` as text and `state` is its level; routine entries are announced once per box sync, not one by one. For `roster`, `id` is the version as text and `state` is `published`. For `box`, `id` is its name and `state` is `fresh`.
- The stream opens with a `ping`, before anything else, so that a client sees at once that it is open.
- `event: reset`: the hub cannot replay from that id (it keeps 7 days, or it has a new database): reload the lists. `seq` starts at the current time in milliseconds in a new database, so a number from an earlier one always gets a `reset`.
- `ping` every 20 seconds.
- No stream available (widget, background)? `GET /v1/summary?since=…&wait=…` is the long-poll form.

#### `GET /v1/roster`

```json
{ "roster": { "body_b64": "…", "sig": "…", "key": "ed25519:…" },
  "boxes": [ { "name": "devbox", "kind": "linux", "enforced": true, "key_fingerprint": "41c07a2e51f39b1d",
               "last_seen_at": 1797175100000, "pending": 1, "active_grants": 14, "fresh": true } ] }
```

`fresh`: the box talked to the hub in the last 3 minutes. The hub cannot call a box; "reachable now" means this.

**Reserved: a box-signed summary.** Each entry of `boxes[]` also has `"summary"`, `null` in milestone 1. Later it is a signed object (`{ "body_b64", "sig", "key" }`, domain `cylinder-approval-summary/1`, signed by the box key) whose body is `{ "v", "box", "at", "audit_seq", "audit_hash", "active_grants": ["g_…"], "pending_requests": ["ar_…"] }`. With it an app can check the hub's lists against what the box itself signed. Parse and keep the field now; do not require it.

#### `GET /v1/devices` and `DELETE /v1/devices/self`

```json
{ "devices": [ { "id": "dv_3f9c21aa07be4d10", "name": "phone", "platform": "ios", "self": true,
                 "key_fingerprint": "3f9c21aa07be4d10", "presence": "biometry", "tiers": ["word", "strong"],
                 "added_at": 1797170000000, "last_seen_at": 1797175400000, "last_decision_at": 1797175400000 } ] }
```

- `DELETE /v1/devices/self` (`204`): the hub stops serving this device at once and stops passing its decisions on. The roster drops it at the next roster change on the Mac.
- **Removing another device is not an app operation in milestone 1.** It needs the owner key, which is on the Mac: `cy device remove <name>` (the Mac app can run it).

#### Push target: `PUT /v1/devices/self/push`, `DELETE /v1/devices/self/push`

A hub without a push key answers `501 push_unavailable`, and `features.push` is `false`. An app registers only while `features.push` is `true`, and at every connection: the hub may have lost what it held.

```json
{ "kind": "apns", "token": "<APNs device token, hex>", "topic": "<bundle id>", "environment": "production" }
```

- `PUT` replaces the device's one push target (`204`). `DELETE` removes it (`204`). `environment`: `sandbox` for an app with development signing, else `production`.
- `PUT` answers `501 push_unavailable` also when the hub has no key for that environment, and when Apple refused exactly this registration. The app then says that push does not work.
- The hub drops the target when Apple says that the token is gone, and when the device leaves or is no longer on the roster.
- The hub (on the Mac) sends to APNs itself with the team's APNs key; there is no other server.
- **A push never carries request content.** When a request becomes pending for a tier the device may decide:

  ```json
  { "aps": { "alert": { "title": "cylinder", "body": "A request is waiting" },
             "mutable-content": 1, "sound": "default", "thread-id": "cylinder-requests",
             "category": "cylinder.request" },
    "cy": { "v": 1, "topic": "request", "id": "ar_5h2k9q0v7c3m1x8d4b6n", "seq": 10230 } }
  ```

  Headers: `apns-collapse-id` = the request id, `apns-expiration` = the request's `expires_at` (in seconds, as Apple wants it), priority 10.
  The notification service extension fetches `GET /v1/requests/{id}` over the tailnet and, after the checks of section 2, replaces the text (box, title, tier). If it cannot reach the hub, the generic text stays.
- When the request is resolved elsewhere, expires or is withdrawn, a background push (`"content-available": 1`, same `cy` object with `"state"`, same collapse id, priority 5) lets the app remove the notification. It is not kept for a phone that is away (`apns-expiration` 0), because Apple keeps one push per app and an alert about another request may be waiting there.
- At most one alert per request, and none for what waited already when the device registered. Nothing else pushes in the first push version (no activity pushes).
- Tapping opens `cylinder-approver://request/<id>`; `cylinder-approver://pending` opens the list.

## 6. What milestone 1 does not give an app

- **No push from a hub without a key** (5.3). A phone then learns of a request while the app is open (events), by background refresh, or through the nudge hook: the hub can run a command of the owner's choosing when a request arrives, which can send a content-free nudge through an app he already has, with the link `cylinder-approver://pending`.
- **The hub must be reachable.** If the Mac sleeps, the phone sees nothing and remote boxes cannot deliver requests; they stay pending on the box and can still be approved there.
- **No end-to-end envelope** (see section 1).
- **Activity and grant lists are reports, not signed by boxes.** On a Mac where agents run as the owner's user, an agent could fake them. Decisions do not depend on them. The box-signed summary (reserved in `GET /v1/roster`) is the later fix.
- **Only `kind: grant`.** Other owner actions (policy acceptance, Kubernetes roles, SSH key registration, plugin installs) appear in the activity feed as "waiting at a terminal" (`attention`), not as requests.
- **No device removal from an app** (other than itself).
- **No Undo from another device or from a terminal** in the apps and in `cy`. The protocol lets any device that may decide a request take its answer back.

## 7. Test vectors, software keys, reference server

- Vectors: `crates/cylinder-approval/vectors/v1/*.json` in the cylinder repository, readable without Rust: `request-grant.json`, `request-grant-job.json` (a job's request with `command`, `scopes` and `once_ttl_ms`), `decision-approve.json`, `decision-approve-scope.json` (one decision per scope for that request), `request-grant-partial.json` (requests that can be approved in part), `decision-approve-partial.json` (partial approvals), `request-grant-plugin.json` (requests with capabilities of installed plugins), `decision-deny.json`, `command-grant-end.json`, `request-grant-hold.json` (a request with `hold_ms`, an approval and a denial for it, and the denial again with a note), `command-decision-undo.json` and `command-decision-hold.json` (the commands for those decisions), `roster.json`, `pairing.json` (claim bytes, MAC, signatures, the six words), `box-pairing.json` (the box's pairing call; not used by apps), `api-auth.json` (the signed bytes of example calls), `negative.json` (bad signature, wrong digest, expired, replayed, wrong box, unknown field, auth key used for `approve`, a scope that was not offered, an unknown scope, lists of capabilities that break 4.2, a plugin's words that are not marked, commands with a field that is missing or belongs to another one, times to hold outside their limits). Each file carries the test private keys it uses. There is no sealed-envelope vector: milestone 1 has no envelope.
- Software keys: every operation works with a plain P-256 key. `presence` is what the device declares; the hub cannot check it.
- Reference server: `cy-hub serve --dev --dir <empty folder>` runs the real hub with no cylinder state. `cy-hub dev box …` plays a box (creates signed requests, reports grants and activity, applies decisions) and `cy-hub dev device …` plays a device with software keys. Use it instead of a fake once it exists; until then build the fake from this file. `cy-hub dev box` holds decisions (`--hold-ms`, default 6000, `0` for a box that does not); `cy-hub dev device undo <request>` and `cy-hub dev device hold <request> --ms <n>` send the commands.

## 8. What a decision is worth, per box

- On a box with `"enforced": true` (NixOS with `cy-priv`), agents cannot write cylinder's state, forge a request or apply a decision. A decision there is real.
- On a box with `"enforced": false` (a Mac today), agents run as the same user as cylinder. They can approve their own requests without any app, and they can write a request for that box with any text in it. An approval from the app is then a convenience and a record, not a guard. Show such boxes as advisory. A decision made for such a box counts only on that box (it names the box and the digest).
- The app cannot be made to approve something on an enforced box that it did not show: the box signed the bytes, the app showed those bytes, the decision names their digest, and the box compares.

**What an undo is worth.** On an enforced box the time to undo is the box's own: no app, hub or agent can shorten it, and a take-back that the box applied is real. A take-back is carried, not guaranteed: if it does not reach the box in time, the decision counts, and the command's state says `expired`. On a box where a waiting job carries the hub's answers itself, that job can leave a take-back out. On a box that is not enforced the hold is a convenience, like the approval.

## 9. Answers to `app-needs.md`

| # | Answer |
|---|---|
| 1 | Yes: one `https://` base URL (Tailscale Serve in front of a loopback port), opaque, from the pairing link. No plain HTTP and no raw addresses for the phone. |
| 2 | `cy-hub`, a separate program that runs as a login service. The Mac app is a client like the phone. |
| 3 | Same API over a Unix socket path (`unix:<path>`) or `http://127.0.0.1:7717`; one Swift client with a socket transport. |
| 4 | `roster.hub.urls`, owner-signed (4.4). |
| 5 | `GET /v1/info`. |
| 6 | 5.2: `device_revoked`, `unauthenticated`, `bad_signature`, `clock_skew`, `unsupported_version`, `rate_limited`. |
| 7 | `cylinder-approver://pair?…` with version, id, one-time secret, owner key fingerprint, expiry, base URL (5.3). |
| 8 | Two roles kept apart: decide key (prompt every time) and auth key (no prompt); a third `kem_key` (no prompt) is registered for later sealing. |
| 9 | Six words from the device's keys, shown on the device; the Mac asks for them among wrong ones (5.3 step 3). |
| 10 | `GET /v1/pair/{id}`: `state` (`claimed` = waiting for the owner), `device_id`, and the roster (version, boxes with keys). |
| 11 | The same link with the loopback URL; `cy device pair --json` for an app that wants to drive it. |
| 12 | Pair again with the same `name`: the new roster drops the old device (5.3 step 5). |
| 13 | `GET /v1/requests?state=pending&include=signed`: every listed field is in the signed body; the digest is computed by the app. "Store or project" is `subject.repos`. |
| 14 | `access` and `severity` per capability, `prompt.severity`, `risk[].level` (4.1). Labels are free text. |
| 15 | `signed.body_b64` and `signed.sig`; box keys are in the roster. |
| 16 | `GET /v1/events` with `Last-Event-ID` and one `seq` counter; `reset` when too old; long-poll form in `GET /v1/summary`. |
| 17 | `GET /v1/summary`: `pending`, `next_expiry_at`; auth key only. |
| 18 | 4.2: `decision`, `constraints.max_ttl_ms`, `note`. |
| 19 | Yes: same signed decision, same answer. |
| 20 | Table under `POST /v1/requests/{id}/decision`. `vetoed` is reserved. |
| 21 | `devices[].tiers` in the roster, and `decidable` on each request row. |
| 22 | The Mac app decides with its own device keys, exactly like the phone. `cy approve` at a terminal stays as the path without any app; on the Mac it signs a decision with the owner key (4.2). |
| 23 | `GET /v1/activity`: `decided_by`, `tier`, and the grouping keys `box`, `job`, `profile`; automatic entries come pre-grouped as rollups and can be listed raw. |
| 24 | `GET /v1/activity/stats`. |
| 25 | `GET /v1/grants`. |
| 26 | In scope: `grant.end` (4.3), results `applied`, `already_ended`, `refused`, `queued`. |
| 27 | `GET /v1/roster`: `boxes[]` with `kind`, `enforced`, fingerprint, `last_seen_at`, counts, `fresh`. The hub cannot probe a box; `fresh` is the honest signal. |
| 28 | `GET /v1/devices`. Removing itself: `DELETE /v1/devices/self`. Removing another device: `cy device remove` on the Mac only. |
| 29 | `resolution.signed` in the request detail, plus the request's own `signed`. |
| 30 | `GET /v1/summary` and paged lists; push needs a key on the hub (5.3). |
| 31 | `GET /v1/summary?since=&wait=` with `Cy-Valid-Until`: a plain signed `GET` with no body. |
| 32 | 5.3 "Push target": built since 1.15; `501` from a hub without a key. |
| 33 | The hub's `on_pending` hook (section 6); `cylinder-approver://pending` and `cylinder-approver://request/<id>` are the links it and push use. |
| 34 | Section 7. No sealed-envelope vector. |
| 35 | Yes (section 7). |
| 36 | `cy-hub serve --dev` with `cy-hub dev box` and `cy-hub dev device` (section 7). |
| 37 | Frozen as of 1.0. |
| 38 | The URL is opaque. Setup (docs and `cy approvals init --hub-url`) takes the URL the owner chose; the guide says: look at `tailscale serve status`, pick a free HTTPS port, never replace an entry, never use Funnel. `cy` does not change Tailscale's settings itself. |
| 39 | `cy approvals status` also calls the roster's own hub URL from the Mac and says "devices and remote boxes cannot reach the hub" when it does not answer. |
| 40 | Both forms of `s` are accepted (section 3); a vector with a non-normalized `s` is in `negative.json`'s sibling `decision-approve.json`. |
| 41 | Accepted: with `Cy-Valid-Until`, the same nonce is taken again until that time (5.1). |
| 42 | Not verified on this side either. The 20-second ping stays; it is the first check of the end-to-end task. If Serve buffers the stream, the long-poll form of `GET /v1/summary` with a shorter `wait` is the fallback, with no contract change. |
| 43 | `cy-hub serve --dev` and `cy-hub dev box` are in the plan (piece C2) for exactly this. |
| 44 | 5.3 step 4: the line format of `cy device pair --json` and `cy device remove --json`. |
| 45 | Noted. One adjustment: a macOS device with `presence: "none"` pairs only with `cy device pair --allow-no-presence` (4.4), so debug builds work and release pairing cannot be downgraded silently. |

## Appendix: the box side (not used by apps)

Every box, the Mac's own included, calls `POST /v1/box/sync` with a body signed by the box key: it hands in new requests, what happened to old ones, changed grants and new audit records, and receive decisions, commands and a newer roster. `PUT /v1/box/roster` publishes an owner-signed roster. Pairing offers are opened, polled and rejected through `POST /v1/box/pairings/{id}`; a published roster confirms them.

- The sync answer has `refused`: `[ { "request": "ar_…", "code": "rate_limited", "message": "…", "retry_after_ms": 60000 } ]`, the requests the hub did not take. `request` is `null` when the id cannot be read. With `retry_after_ms: null` the same request would be refused again, so the box does not send it again.
- `refused` also names grant snapshots the hub did not take: `{ "request": null, "grant": "g_…", "code": "invalid", "message": "…", "retry_after_ms": null }`. A snapshot must have every field of `GET /v1/grants` that the box knows and that may not be `null`, with its type; `children` may be left out. What the hub had stored for that grant stays.
- A sync body may have `"scope": "requests"`, for a body that a job carries. The answer then holds the roster, only decisions for requests this body names (`requests`, `resolutions`, `wait`), the `decision.undo` and `decision.hold` commands for those requests (since 1.14), and no other command. Such a body carries their results in `commands`. Without `scope` the answer holds everything that waits for the box. Any other value is refused.
- Decisions and commands are handed out in every sync until the box reports what became of them. A box that gets one it has handled already reports its result again. A decision that it holds already stays held as it is; one that was taken back is not taken again.
- A sync body's `wait` may carry `holding`, the digest of the decision the box holds for that request (since 1.14). The hub then answers the call as soon as another decision or a command for the request waits, or the request is closed. A body without `scope` is also answered as soon as anything else waits for the box that it does not hold yet, because the run that waits is the one that would fetch it: answers given in a row are each held at once.
- A resolution may carry `held` (since 1.14): `{ "decision": "sha256:…", "verb": "approve", "device": "dv_…", "at": 1797175400000, "until": 1797175406000, "note": null }`, with `state: "pending"`. The times are the box's clock, like `time` of the same body. After a take-back it carries `undone`: `{ "decision": "sha256:…", "device": "dv_…", "at": 1797175403000 }`, where `device` took it back. Both fields are left out when they do not apply. A hub older than 1.14 ignores a `pending` resolution without a refusal, so it ignores these.
- A box takes an answer in the order roster, decisions, commands about decisions, other commands. So a decision and its take-back in one answer leave the request waiting.
- A box older than 1.14 refuses the two new commands as `unsupported_version` and reports them `refused`.
- A resolution carries `signed`, the signed decision, when `decided_by` is `owner-key`; otherwise the field is left out.
- A hub from before 1.9 refuses a sync that carries `decided_by: "orchestrator"`. Update the hub before the boxes, or together with them.
- For a grant that a plugin refused, a box says `decided_by: "policy"` with `plugin` beside it, because a hub from before 1.12 knows no `plugin` value and would not take the snapshot. A hub from 1.12 on shows `decided_by: "plugin"`.
- `limits.max_body_bytes` holds for client calls and for each request a box hands in. A sync body may have 8 MiB.

The full description is in the OpenSpec change `remote-approval` (`design.md`, spec `approval-hub`).

## Change list

- 2026-12-22, draft 0: first version, before the code check and before `app-needs.md`.
- 2026-12-22, 1.0: answers `app-needs.md` (section 9). Changes from draft 0:
  - Phone transport is HTTPS through Tailscale Serve only; the hub is a separate program and the Mac app is a client.
  - Link scheme is `cylinder-approver://`.
  - Apps verify the roster and the box signature (was optional).
  - Request: added `access`, `severity`, `risk[].level`; removed `prompt.verdict` (same as `tier`).
  - Decision: added `constraints.max_ttl_ms`.
  - Roster: added `hub.urls`, `boxes[].kind`, `boxes[].enforced`; `kem_key` should be sent.
  - API: auth string gained the `Cy-Valid-Until` line; added `include=signed`, `decidable`, `last_refusal`, `resolution.signed`, `GET /v1/activity/stats`, `GET /v1/devices`, `DELETE /v1/devices/self/push`, `since`/`wait` on `GET /v1/summary`; `resolution.by` became `decided_by` + `device`; request state `refused` removed; command state `already_ended` added; pairing claim bytes gained `platform`.
  - Push target made concrete after the owner said the apps will likely be signed with a paid Apple team: registration body, payloads, headers, links. Still `501` in milestone 1.
- 2026-12-22, 1.1: additions after the Mac separation design ("the Mac as a box"). Nothing from 1.0 was removed or renamed.
  - A decision signed by the owner key counts for every tier (4.2); new `decided_by` value `owner-key`.
  - `requester.observed`, written by the box (4.1, rule 9).
  - Reserved kind `config.change`, shown as a diff (4.1).
  - Reserved `boxes[].summary` in `GET /v1/roster`: a box-signed summary of audit head, active grants and pending requests; domain `cylinder-approval-summary/1`.
  - Stated plainly: the Mac's own box uses the same box sync as a remote box in this milestone, and the hub never reads cylinder's state (section 1).
  - The hub can be reached over a Unix socket: base address `unix:<path>` (section 5, pairing link).
  - A macOS device is not paired with `presence: "none"` (4.4); the pairing prompt reads "add an approver device" (5.3); rule 10 on not trusting the loopback port; lists are called reports.
- 2026-12-22, 1.2: answers to `app-needs.md` points 38 to 45. Additions only.
  - P-256 `s` is not normalized; verifiers accept both forms (section 3).
  - With `Cy-Valid-Until`, the same call may be resent until that time (5.1).
  - `cy device pair --json` and `cy device remove --json` line formats (5.3).
  - `cy device pair --allow-no-presence` for a macOS device with `presence: "none"` (4.4).
  - The base URL is opaque; setup picks the Tailscale Serve port.
- 2026-12-22, 1.3: the owner wants every request explained by the agent (what and why).
  - `prompt.requester_says` is replaced by `prompt.explanation` with `what` and `why`, required (4.1). Nothing had shipped with the old field.
  - Added `capabilities[].text`, the capability in plain words (4.1).
  - Rule 6 and the display rule: the explanation may stand first, marked as the agent's; cylinder's facts stay on the same screen.
  - Grants carry `explanation` or `null` (5.3).
- 2026-12-22, 1.4: clarifications from the first implementation. Additions only.
  - Text rules (section 3): lengths in Unicode scalar values, one line, no bidirectional control characters, `null` counts as absent.
  - The claim's `model` is unsigned and must not appear in the Touch ID prompt (5.3).
  - Vector file `box-pairing.json` (section 7).
- 2026-12-22, 1.5: the plain text rule of section 3 covers every string and field name in the four signed bodies, unknown fields included, instead of a list of fields.
- 2026-12-22, 1.6: grants carry `capabilities[].text`, the capability in plain words, like a request (5.3).
- 2026-12-22, 1.7: confirmed readings from the hub. Additions and clarifications only.
  - A box hands in the signed bytes of an owner-key decision; when the hub keeps them (5.3, appendix).
  - The sync answer lists `refused` requests; decisions and commands repeat until the box reports them; body limits (appendix).
  - `resolution.decision` is `null` for `expired` and `withdrawn`; `state=pending` also lists `submitted`; `next_before` is opaque (5.3).
  - Events: what `box`, `id` and `state` hold per topic; the stream opens with a `ping` (5.3).
  - Levels of a `word` grant approved by a device or the owner key and of a job's automatic grant (5.3).
  - A command waits up to 3 seconds for its box, like a decision (5.3). Codes `500 internal` and `405 invalid` (5.2).
  - A bad grant snapshot is refused by name and does not replace a good one (appendix); which grant fields may be `null`, and `max_ttl_ms` (5.3).
  - `owner_key_fingerprint` is `null` before the first roster; a new database starts `seq` at the current time, so old numbers get a `reset` (5.3).
- 2026-12-22, 1.8: a sync body may carry `scope: "requests"`, which keeps other requests' decisions and all commands out of an answer that a job carries (appendix).
- 2026-12-22, 1.9: the owner picks the scope of what a job asks for, and an orchestrator decides `word` requests in its own name. Additions only.
  - Request: `subject.command`, `subject.scopes`, `subject.once_ttl_ms` (4.1).
  - Decision: `constraints.scope`; no scope on a request that offers scopes means `once` (4.2).
  - Rules 11 and 12 (section 2).
  - `features.scope` in `GET /v1/info`; `scope` and `command` on grants (5.3).
  - Vectors `request-grant-job.json` and `decision-approve-scope.json`; two negative cases (section 7).
  - `decided_by: orchestrator` with its reason in `note`; an orchestrator may decide a `word` request at any moment; `quote` only in older records (4.1, 5.3).
  - Update order: the hub before the boxes, or together with them (appendix).
- 2026-12-22, 1.10: the owner has to look at the device when it is paired. In the first real try the prompt was confirmed before the words were compared.
  - The Mac asks for the six words with up to three prompts, some of them wrong on purpose, and shows the right ones nowhere else (5.3 step 3).
  - `words` in the `claimed` line of `cy device pair --json` is empty (5.3). An app takes an empty list as well as six words.
- 2026-12-22, 1.11: the owner allows only the capabilities he finds necessary; the others count as refused. Additions only.
  - Request: `subject.partial` with `required` (4.1). Decision: `constraints.capabilities` (4.2). Rule 13 (section 2).
  - A partial approval that leaves out GitHub access turns `user` mode into `app-bot` mode (4.2).
  - `features.partial` in `GET /v1/info`; `refused` and `decided_at` on grants; "approved in part" in the activity (5.3).
  - No change on the wire: what the apps do about presence (rule 4, section 3), because one Face ID may now count for five minutes on an iPhone; a dangerous request may start with fewer switches on (rule 13).
  - Vectors `request-grant-partial.json` and `decision-approve-partial.json`, and negative cases (section 7).
- 2026-12-23, 1.12: the guard of an installed plugin can refuse a request. Additions only.
  - `decided_by: "plugin"` on grants and events, `plugin` on grants (5.3); a box says it so that an older hub takes it (appendix).
  - A kubeconfig that a guard refused is an event of its own (`k8s.view.refused`, `k8s.role.refused`), `notable`; an older hub lists it as `routine`.
  - What a guard raised or shortened stands in `prompt.risk` as one line per plugin, so an older app shows it.
- 2026-12-23, 1.13: an installed plugin can stand behind a capability. Additions only.
  - `prompt.capabilities[].plugin` with the plugin's name and version (4.1), also on grants (5.3). `text` starts with `Plugin <name>: `, so an older app shows whose words they are.
  - A request with such a capability has a line in `prompt.risk` that names the plugin and its version, and one of level `danger` when what it hands out cannot be taken back.
  - Such capabilities can be in `subject.partial` like any other. `required` may name some of them: a plugin can say that an access comes along with the others of its resource.
  - Event `grant.access.issued` (`routine`): a plugin handed out access; `detail` names the plugin and the capability.
  - Vector `request-grant-plugin.json` and negative cases (section 7).
- 2026-12-23, 1.14: an answer counts when the box has it, and can be taken back for six seconds there. Additions only.
  - Request: `hold_ms` (4.1). A held decision, and the second denial of the same device (4.2).
  - Commands `decision.undo` and `decision.hold` (4.3). Rule 14 (section 2).
  - `features.undo`, `resolution.held`, error `not_held`, the command results for the new commands, `approval.held` and `approval.undone` in the activity (5.2, 5.3).
  - Sync: `wait.holding`, `held` and `undone` in a resolution, commands about decisions in a scoped answer (appendix).
  - Vectors `request-grant-hold.json`, `command-decision-undo.json`, `command-decision-hold.json`, and negative cases (section 7).
  - Update order: none. Every mix of older and newer boxes, hubs and apps works; Undo is offered only when box and hub are both 1.14.
- 2026-12-23, 1.15: the hub pushes. No new field, path or code; the text of 5.3 "Push target" says what is true now.
  - `features.push` is `true` while the hub holds a key that Apple takes. `501 push_unavailable` also names a missing key for the environment and a registration that Apple refused (5.2, 5.3).
  - The unit of `apns-expiration`; the background push also for expired and withdrawn requests, and not kept for a phone that is away (5.3).
