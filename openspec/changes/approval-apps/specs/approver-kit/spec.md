# Spec Delta

## Purpose

The shared Swift package both approver apps are built on: it verifies what a box signed, signs what the owner decides, talks to the hub, and is tested on a Mac without a device.

## ADDED Requirements

### Requirement: Signatures are verified before anything can be decided
The kit SHALL accept a roster only when its signature verifies under the pinned owner key and its version is higher than the one held, and SHALL treat a request as verified only when its signature verifies under the key the roster lists for the box named in the request body. A request that fails either check SHALL be marked unverified.

#### Scenario: Valid request
- **WHEN** a request is signed by the key the current roster lists for its `box`
- **THEN** the kit reports it as verified

#### Scenario: Request signed by another key
- **WHEN** a request names box `devbox` but is signed by a key the roster does not list for `devbox`
- **THEN** the kit reports it as unverified and offers no approve operation for it

#### Scenario: Roster rollback
- **WHEN** a correctly signed roster with a version not higher than the held one arrives
- **THEN** the kit keeps the held roster

#### Scenario: Roster from another owner
- **WHEN** a roster is signed by a key other than the pinned owner key
- **THEN** the kit refuses it and keeps the held roster

### Requirement: The digest comes from the bytes that were shown
The kit SHALL compute `request_digest` from the decoded `body_b64` bytes it parsed for display and SHALL never copy a digest, title or summary supplied by the hub into a decision.

#### Scenario: Hub summary differs from the signed body
- **WHEN** the hub's list row carries a different title than the signed body
- **THEN** the decision's `request_digest` is the SHA-256 of the signed body bytes and the display model carries the signed title

### Requirement: Each signature uses the key the contract names
The kit SHALL sign `approve` decisions with the decide key, and SHALL sign `deny` decisions, commands and API calls with the auth key. It SHALL build the signed bytes exactly as `cylinder-approval/1` and `cylinder-hub/1` define them.

#### Scenario: Approve asks for presence
- **WHEN** an approve decision is signed
- **THEN** the decide key is used and, unless an iPhone still remembers a Face ID, the key store's presence step runs once

#### Scenario: Deny needs no presence
- **WHEN** a deny decision or a `grant.end` command is signed
- **THEN** the auth key is used and no presence step runs

#### Scenario: API call matches the vector
- **WHEN** the kit signs the example calls of `api-auth.json`
- **THEN** the signed bytes equal the vector's byte for byte

### Requirement: Unknown content fails safe
The kit SHALL report a request with an unknown `kind` or `v` as not approvable, and SHALL keep unknown fields available for the raw view without using them for layout.

#### Scenario: Unknown kind
- **WHEN** a verified request has a `kind` the kit does not know
- **THEN** it is listed, marked "update the app to decide this", and only deny is offered

### Requirement: Scopes and commands are checked like the box checks them
The kit SHALL refuse as unreadable a request whose `subject.command` names no program, has more than 32 entries or more than 2000 characters, or whose `scopes` and `once_ttl_ms` do not come together, with a positive time and a `parent_grant`. It SHALL ignore scope names it does not know, and SHALL NOT build a decision with a scope the signed request does not offer.

#### Scenario: Scope of a later version
- **WHEN** a request offers `once` and `week`
- **THEN** it is approvable and only `once` is offered

#### Scenario: Scope that was not offered
- **WHEN** a decision with `job` is asked for on a request that offers only `once`
- **THEN** the kit signs nothing

### Requirement: Agent text is inert
The kit SHALL expose `prompt.explanation.what`, `prompt.explanation.why`, `requester.job` and `requester.harness` as plain single-line text and SHALL NOT interpret links, markdown or control characters in them. A signed body that breaks the contract's plain text rule in any string or field name SHALL count as unreadable: deny only. Text of the hub's unsigned lists SHALL be cleaned the same way before it is shown.

#### Scenario: Markup in the reason
- **WHEN** an unsigned list carries an explanation with a markdown link and a line break
- **THEN** the display text is one line showing the characters literally and nothing in it is tappable

#### Scenario: Direction characters in a signed body
- **WHEN** a correctly signed request has a direction character in a capability
- **THEN** it is shown as unreadable and offers deny only

### Requirement: Shared test vectors gate the package
The kit's tests SHALL run every file in `crates/cylinder-approval/vectors/v1/`, including `negative.json`, and SHALL fail when that directory exists and a vector does not pass. Until the directory exists the tests SHALL run provisional vectors kept inside the package and say so in their output.

#### Scenario: Negative vector
- **WHEN** the test for `negative.json` runs the "wrong digest" case
- **THEN** the kit refuses it with the reason the vector names

#### Scenario: Vectors not yet shipped
- **WHEN** `crates/cylinder-approval/vectors/v1/` does not exist
- **THEN** the suite passes on the provisional vectors and prints that the shared vectors are missing

### Requirement: Everything works without a device
Every operation of the kit SHALL work with software P-256 keys behind the same key interface as Secure Enclave keys, and the package test suite SHALL pass on a Mac with no network access and no system prompt.

#### Scenario: Test run
- **WHEN** `swift test` runs in the package on a Mac
- **THEN** all tests pass and no Touch ID, Keychain or permission prompt appears

### Requirement: A fake hub ships with the package
The package SHALL contain a fake hub that implements the app-facing calls of `cylinder-hub/1`, checks device signatures as the contract requires, signs requests and rosters with its own test keys, and can be put into named scenes. It SHALL be usable in process by tests and as a loopback HTTP server by both apps.

#### Scenario: Fake refuses a bad signature
- **WHEN** a decision with a wrong signature is posted to the fake hub
- **THEN** it answers `401 bad_signature`

#### Scenario: Scene "decided elsewhere"
- **WHEN** the scene is active and a decision is posted
- **THEN** the fake answers `409 already_decided` with a resolution naming another device

### Requirement: Trust state lives only in the Keychain
The kit SHALL keep Secure Enclave key blobs, the pinned owner key, the highest roster version seen and the hub addresses only in Keychain items, and SHALL NOT write any of them, nor a copy of the roster, to a file, a preferences domain or a shared container. A request read from a cache file SHALL be checked against the roster in the Keychain like one from the hub. A debug build SHALL use software keys, SHALL declare presence `none`, and SHALL NOT create Secure Enclave keys.

#### Scenario: No trust state on disk
- **WHEN** a device has paired using the software key store with a temporary directory as its file root
- **THEN** no file under that directory contains a key blob, the owner key, the roster or a hub address

#### Scenario: Edited cache
- **WHEN** the cached snapshot file is replaced with one that names another owner key and another hub address
- **THEN** the kit still uses the owner key and hub address from the Keychain

#### Scenario: Debug build
- **WHEN** a debug build pairs
- **THEN** its claim declares presence `none` and no Secure Enclave key exists afterwards
