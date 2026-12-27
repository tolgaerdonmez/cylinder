# approval-objects Specification

## Purpose
Defines the signed objects of `cylinder-approval/1` (request, decision, command, roster) and the checks a box applies before a decision or command from an approver device counts. Authority is in these signatures, never in whatever carries them.

## Requirements

### Requirement: A pending grant has a signed request
When a grant becomes pending (`word` or `strong`) on a box that holds a roster, the box SHALL store one approval request in the same transaction and sign it with its box key. A grant decided `auto` or `deny`, and any grant on a box without a roster, SHALL produce no request. `cy grant show --json` SHALL include the request id and the stored prompt.

#### Scenario: A strong grant produces a request
- **WHEN** an orchestrator requests a grant that policy decides `strong` on a box with a roster
- **THEN** the grant is `pending`, one request with `tier: "strong"` and the grant's capabilities is stored and signed by the box key, and `cy grant show --json` shows its id

#### Scenario: No roster, no request
- **WHEN** the same grant is requested on a box that has no roster
- **THEN** the grant is `pending` as today and no request is stored or sent anywhere

### Requirement: A request is signed over the bytes it was written as
A request SHALL be a JSON object serialized once with `v`, `id`, `kind` (`grant`), `box`, `tier`, `title`, `requester`, `subject`, `prompt`, `created_at`, `expires_at` (the grant's approval deadline), `nonce` and `roster_version`. Its signature SHALL cover the domain `cylinder-approval-request/1`, a line feed and those exact bytes, and its digest SHALL be the SHA-256 of those bytes.

#### Scenario: The stored bytes verify
- **WHEN** a stored request is read back
- **THEN** its signature verifies under the box key over the stored bytes and its digest is their SHA-256

### Requirement: A request says what the box observed
`requester.observed` SHALL hold what the box itself saw of the caller (user id, user name, and whether the role came from a lease, the orchestrator list or only from the caller's environment), or `null` when the box could observe nothing it trusts. It SHALL be kept apart from the job and harness names the requester supplied.

#### Scenario: What the box observed
- **WHEN** a job on a `cy-priv` box requests a child grant with its lease
- **THEN** the request's `requester.observed` names the worker's user id and `via: "lease"`, and on a Mac without separation it is `null`

### Requirement: Capabilities carry access and severity
Each capability in a request's prompt SHALL carry `access` (`read`, `write` or `admin`) and `severity`: `high` for admin access or a capability whose own verdict is `strong`, `elevated` for write access or a `word` verdict, otherwise `normal`. `prompt.severity` SHALL be the highest of them.

#### Scenario: Admin access is high
- **WHEN** a request contains a capability with admin access
- **THEN** that capability and the prompt have `severity: "high"` and the admin risk line has `level: "danger"`

### Requirement: Risk lines carry a level and agent text stays apart
Each risk line SHALL carry a `level`: `danger` for admin access and for denied capabilities, `warn` for write access, labels and project policy warnings, `info` otherwise. The requester's explanation SHALL appear only as `prompt.explanation` with `what` (at most 160 characters) and `why` (at most 400), each flattened to one line of plain text. Each capability SHALL carry a `text` in plain words written by cylinder, or the capability string when it has none.

#### Scenario: Agent text cannot forge a risk line
- **WHEN** a requester's `why` contains line breaks and the text `risk: none`
- **THEN** it appears on one line in `explanation.why` and the `risk` and `capabilities` fields are unchanged

#### Scenario: A capability in plain words
- **WHEN** a request contains `github:acme/lib#contents=write` and a capability of a plugin without words
- **THEN** the first has a `text` that names the access and the repository, and the second has its capability string as `text`

### Requirement: A decision must come from a roster device with the right key and tier
A box SHALL accept a device decision only if its signature (domain `cylinder-approval-decision/1`, either form of the P-256 `s` value) verifies under a key of a device on the box's current roster, for `approve` that key is the device's decide key, and the device's `tiers` include the request's tier. A device with `presence: "none"` SHALL never be accepted for `strong`.

#### Scenario: A valid approval of a strong request
- **WHEN** a device on the roster with tier `strong` signs `approve` for a pending strong request with its decide key and the right digest
- **THEN** the grant becomes `approved` and the request is closed

#### Scenario: A key that is not on the roster
- **WHEN** a decision is signed by a key that no device on the box's roster holds
- **THEN** the box refuses it with reason `device`

#### Scenario: Approve signed with the auth key
- **WHEN** an `approve` decision is signed with a roster device's auth key
- **THEN** the box refuses it with reason `presence`

#### Scenario: A device without the tier
- **WHEN** a device whose tiers are only `word` approves a `strong` request
- **THEN** the box refuses it with reason `tier`

### Requirement: A decision is bound to one pending request
A box SHALL accept a decision only if `request_digest` equals the stored digest, `box` is the box's own name, the request is pending and its `expires_at` has not passed, `decided_at` is between `created_at` and `expires_at` with ten minutes of skew allowed, and the body has no field the box does not know. Each request SHALL be decided at most once.

#### Scenario: A decision for other bytes
- **WHEN** a decision names a digest that is not the stored request's digest
- **THEN** the box refuses it with reason `digest`, audits `approval.refused`, and the grant stays `pending`

#### Scenario: Too late, wrong box, unknown field, or twice
- **WHEN** a decision arrives after `expires_at`, or names another box, or carries an unknown field, or the request was already decided
- **THEN** the box refuses it with reason `expired`, `box`, `malformed` or `decided` and nothing changes

### Requirement: A refused decision changes nothing
A refused decision SHALL change no grant, SHALL be audited as `approval.refused` with the reason, and SHALL leave the request pending.

#### Scenario: A refusal is audited
- **WHEN** a box refuses a decision
- **THEN** one `approval.refused` record names the request, the reason and the signer, and the grant is still `pending`

### Requirement: A device decision is an owner factor, and word accepts a factor
A verified `approve` decision SHALL count as the owner factor `approver-device`. The kernel SHALL accept an owner factor for a `word` approval as well as an orchestrator's reason (`grant-scope`, design D6); `strong` SHALL keep requiring a factor. The approved grant SHALL record the factor and the device id, and the `grant.approved` audit record SHALL contain the signed decision.

#### Scenario: A word grant approved from a device
- **WHEN** a device approves a pending `word` grant and no reason is given
- **THEN** the grant becomes `approved` with factor `approver-device` and the audit record holds the signed decision

#### Scenario: An orchestrator approves in its own name
- **WHEN** an orchestrator runs `cy approve <id> --reason` for a pending `word` grant
- **THEN** the grant is approved and its request is closed as decided by `orchestrator`

### Requirement: The owner key can sign a decision
A decision whose signature verifies under the owner key the box trusts, with `device: "owner"`, SHALL be accepted for every tier, for `approve` and `deny`, under the same digest, box, pending, expiry, time and unknown-field checks as a device decision, and SHALL be recorded as factor `owner-key`.

#### Scenario: A decision signed by another ed25519 key
- **WHEN** a decision with `device: "owner"` is signed by a key that is not the box's trusted owner key
- **THEN** the box refuses it with reason `device`

### Requirement: cy approve and cy deny sign with the owner key where it lives
On a machine whose Keychain root holds the owner key, `cy approve <id>` and `cy deny <id>` without a reason SHALL ask for the owner's presence, sign a decision with the owner key and apply it through the same check as a device decision. On a box that does not hold the owner key, `cy approve` SHALL keep its passphrase path.

#### Scenario: cy approve on the Mac signs a decision
- **WHEN** the owner runs `cy approve <id>` for a pending strong grant on a Mac whose Keychain root holds the owner key and confirms the prompt
- **THEN** the grant is `approved` with factor `owner-key` and the audit record holds a decision signed by the owner key

### Requirement: A device can deny, with a note
A verified `deny` decision, signed with the device's decide key or auth key, SHALL move the grant to `denied`, audit `grant.denied` with `by: "device"`, the device id and the note, and close the request. The note SHALL be one line of at most 200 characters and SHALL be shown to the requester as `owner says:`.

#### Scenario: Deny with a note
- **WHEN** a device denies a pending request with the note `use the reader profile`
- **THEN** the grant is `denied` and `cy grant show` prints `owner says: "use the reader profile"`

### Requirement: A decision can only narrow
An `approve` decision MAY carry `constraints.max_ttl_ms`. The box SHALL accept it only when it is at least 300000 and at most the request's maximum lifetime, and SHALL then issue the grant with that maximum lifetime. A constraint the box does not know SHALL refuse the decision.

#### Scenario: Approved for one hour
- **WHEN** a device approves a request whose maximum lifetime is seven days with `max_ttl_ms: 3600000`
- **THEN** the issued grant ends at most one hour after it was issued

#### Scenario: A constraint that widens
- **WHEN** a decision carries a `max_ttl_ms` above the request's maximum lifetime
- **THEN** the box refuses it with reason `constraints`

### Requirement: A command must come from a roster device and applies once
A box SHALL apply a command only if its signature (domain `cylinder-approval-command/1`) verifies under the auth key or decide key of a device on its current roster, `box` is its own name, the time is before the command's `expires_at`, `expires_at` is at most 24 hours after `issued_at`, and the command id was not applied before.

#### Scenario: A command sent twice or too late
- **WHEN** the same command arrives a second time, or a new one after its `expires_at`
- **THEN** the box applies nothing and reports the first result again (`applied` stays `applied`), or `expired`

### Requirement: The grant.end command ends a grant and its children
The only command SHALL be `grant.end`: it SHALL end the grant and every grant made from it and audit `grant.ended` with the device id. Ending a grant that is already over SHALL report `already_ended`.

#### Scenario: End a grant from a device
- **WHEN** a roster device signs `grant.end` for an active grant that has one child grant
- **THEN** both grants are `ended`, their tokens are revoked, and the audit record names the device

### Requirement: A roster is accepted only from the owner and only forwards
A box SHALL accept a roster only if its signature (domain `cylinder-roster/1`) verifies under the owner key the box already trusts and its `version` is higher than the one the box holds. A box SHALL verify decisions and commands only against the roster it holds.

#### Scenario: An older or foreign roster
- **WHEN** a box is given a roster with a lower version, or one signed by another key
- **THEN** it keeps its roster and reports the refusal

### Requirement: The local approval paths stay
`cy approve` (an orchestrator's reason, Touch ID or passphrase) SHALL keep working on a box with a roster. A request decided locally SHALL be closed with who decided it, so that no device can decide it afterwards.

#### Scenario: Approved at the Mac first
- **WHEN** the owner approves a pending strong grant with Touch ID at the Mac and a device then sends `approve` for the same request
- **THEN** the device's decision is refused with reason `decided`

### Requirement: Test vectors are published
The repository SHALL contain JSON test vectors for every signed object, the digest, the pairing claim and words, the API authentication string, and negative cases, each with the test keys it uses, and the implementation SHALL be tested against them.

#### Scenario: The vectors verify
- **WHEN** the vector tests run
- **THEN** every positive vector verifies and every negative vector is refused for the reason the vector names
