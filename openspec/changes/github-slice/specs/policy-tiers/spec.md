# Spec Delta

## Purpose

Decides how each requested capability may be granted - unattended, after the owner's word in chat, after an owner factor, or never - from built-in defaults per requester role and the owner's own rules.

## ADDED Requirements

### Requirement: Four verdicts
Every capability SHALL get exactly one verdict: `auto` (granted, nobody asked), `word` (granted after the owner's relayed quote), `strong` (granted after an owner factor the orchestrator cannot produce) or `deny`. A grant's verdict SHALL be the strictest of its capabilities' verdicts and its grant-level rules.

#### Scenario: Strictest wins
- **WHEN** a grant requests one `auto` and one `word` capability
- **THEN** the grant's verdict is `word`

### Requirement: Orchestrator default table
cylinder SHALL ship orchestrator defaults: `auto` for reads, content, pull-request and issue writes, `k8s` view and agent secrets; `word` for workflow edits and other secret paths; `strong` for deployment credentials, cluster-admin, Hetzner writes, deletes, money, plugin installs, policy acceptance and `github` resume; `deny` for GitHub administration. Unmatched capabilities SHALL be `strong`.

#### Scenario: Unmatched capability
- **WHEN** a capability matches no rule
- **THEN** its verdict is `strong`

#### Scenario: Orchestrator defaults
- **WHEN** the orchestrator requests `contents=write` on one repository, `workflows=write`, and `administration=write`
- **THEN** the verdicts are `auto`, `word` and `deny`

### Requirement: Job default table
Requests made with a job's lease SHALL use the job table: reads `word`, writes `strong`, administration `deny`.

#### Scenario: Job defaults
- **WHEN** a job (holding its grant's lease) requests `contents=read` and `contents=write`
- **THEN** the verdicts are `word` and `strong`

### Requirement: Grant-level escalation
A grant that writes to more than one repository, or asks for a maximum lifetime past the policy maximum, SHALL be at least `word`.

#### Scenario: Lifetime past the maximum
- **WHEN** the orchestrator asks for a grant with a maximum lifetime past the policy maximum
- **THEN** the grant's verdict is at least `word`

#### Scenario: Multi-repository write
- **WHEN** the orchestrator requests `contents=write` on two repositories
- **THEN** the grant's verdict is `word`

### Requirement: Owner rule layer
Rules in the owner's `policy.toml` SHALL replace the built-in rule for the capabilities they match, may name a requester role, and may be `locked`. Malformed rule files SHALL fail with file and line.

#### Scenario: Owner moves a capability to auto
- **WHEN** the owner's policy sets `github:*#workflows=write` to `auto`
- **THEN** an orchestrator's workflow request is `auto`

### Requirement: Code-bound word approvals
A `word` request SHALL return `pending` with a cylinder-generated summary of the canonical capabilities and a short code. It SHALL be approved only by a relayed quote that contains that code; the audit record SHALL store the summary, the code and the quote. Against a compromised orchestrator `word` is equivalent to `auto`, and the documentation SHALL say so.

#### Scenario: Quote without the code
- **WHEN** `cy approve <id> --quote "yes"` is run for a pending `word` grant whose code is not in the quote
- **THEN** the grant stays pending and the command fails

#### Scenario: Quote with the code
- **WHEN** the quote contains the code
- **THEN** the grant is approved and the audit record has the summary, code and quote

### Requirement: Passphrase strong factor
A `strong` approval SHALL read the owner's passphrase from `/dev/tty` with echo off and verify it against an argon2 hash in the root store. Without a terminal the request SHALL stay pending. A wrong passphrase SHALL be refused. A hash file that is not a regular file owned by the current user with mode `0600` or stricter SHALL be refused. On macOS the documentation SHALL say the hash is forgeable by any same-user process.

#### Scenario: No terminal
- **WHEN** `cy approve` runs for a `strong` grant without a controlling terminal
- **THEN** the grant stays pending and the exit code is 3

#### Scenario: Wrong passphrase
- **WHEN** the wrong passphrase is given
- **THEN** approval is refused and the grant stays pending

#### Scenario: Loose hash file
- **WHEN** the hash file is group- or world-readable
- **THEN** verification is refused
