# owner-word Specification

## Purpose
Draws the line between what an orchestrator may approve itself (`word`) and what only the owner may approve (`strong`), and says how each decision is recorded.

## Requirements

### Requirement: An orchestrator decides word requests in its own name
`cy approve <id> --reason <text>` SHALL approve a pending `word` grant and `cy deny <id> --reason <text>` SHALL deny a pending grant as the orchestrator's own decision, on every box, with or without a roster. The decision SHALL be recorded as `decided_by: orchestrator`. No code SHALL be made or asked for, and no text SHALL say that the owner agreed.

#### Scenario: Approved by an orchestrator
- **WHEN** an orchestrator runs `cy approve <id> --reason "both belong to the release"` for a pending `word` grant
- **THEN** the grant is `approved`, and its result and audit record name `orchestrator` and the reason

#### Scenario: Denied by an orchestrator
- **WHEN** an orchestrator runs `cy deny <id> --reason "one is enough"`
- **THEN** the grant is `denied` as decided by `orchestrator`

### Requirement: The reason is stored and shown
The orchestrator's reason SHALL be one line of 1 to 200 characters. It SHALL be stored with the grant and in its audit record, and SHALL be shown as `orchestrator says:`.

#### Scenario: No reason
- **WHEN** an orchestrator denies without a reason, or approves with an empty one
- **THEN** it is refused with `approval.reason_missing` and the grant stays `pending`

#### Scenario: The request at the hub
- **WHEN** an orchestrator approves a `word` grant on a box with a roster
- **THEN** its request is closed as decided by `orchestrator` with the reason as its note, and a later decision from a device is refused

### Requirement: Only the owner approves strong requests
A `strong` grant SHALL be approved only by a verified decision of a device or the owner key, by the owner's presence, or by the owner's passphrase. A reason SHALL be refused with `approval.insufficient`, and the grant SHALL stay `pending`.

#### Scenario: A reason for a strong grant
- **WHEN** an orchestrator runs `cy approve <id> --reason "the owner said yes"` for a pending `strong` grant
- **THEN** it is refused and the grant is still `pending`

### Requirement: The owner may decide word requests too
A device, and `cy approve <id>` without a reason at the box, SHALL decide a pending `word` grant like a `strong` one. The first decision SHALL count.

#### Scenario: The owner at the box
- **WHEN** the owner runs `cy approve <id>` for a pending `word` grant and confirms
- **THEN** the grant is approved and recorded as decided by the owner, and a reason that comes later is refused

#### Scenario: Nobody to ask
- **WHEN** `cy approve <id>` runs for a pending `word` grant without a reason and without a terminal or prompt
- **THEN** the grant stays `pending`, the exit code is 3, and the text names `--reason`

### Requirement: A job decides nothing
A job SHALL NOT approve or deny a grant, with or without a reason. On a box with `cy-priv` a reason SHALL be taken only from a caller whose user is an orchestrator.

#### Scenario: A job approves its own request
- **WHEN** a job runs `cy approve <id> --reason "I need it"`
- **THEN** it is refused (`approval.job`, or `priv.role` through `cy-priv`) and the grant stays `pending`

### Requirement: The old flag means the reason
`cy approve --quote <text>` SHALL be accepted as `--reason`, and SHALL be recorded as the orchestrator's reason. Records made before SHALL keep `decided_by: quote`.

#### Scenario: A script with the old flag
- **WHEN** a script runs `cy approve <id> --quote "yes"` for a pending `word` grant
- **THEN** the grant is approved as decided by `orchestrator` with the reason `yes`

### Requirement: What reaches secrets is the owner's
The built-in rules for orchestrators SHALL give `strong` to `github:*#workflows=write` and to reading any secret outside `<owner>/<repo>/agent/`, and `auto` to reading a secret under `<owner>/<repo>/agent/`. An owner rule MAY move each of them.

#### Scenario: A workflow change
- **WHEN** an orchestrator requests `workflows=write` without an owner rule
- **THEN** the grant needs `strong`

#### Scenario: A secret outside the agents' folder
- **WHEN** an orchestrator requests `secret:acme/app/ops/token#read` without an owner rule
- **THEN** the grant needs `strong`
