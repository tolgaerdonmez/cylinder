# grants Specification

## Purpose
Grants give one job a set of capabilities for a limited time: the unit an orchestrator requests, the owner approves when policy asks, and cylinder ends through lifecycle events rather than timers.

## Requirements

### Requirement: Grant requests return a structured result
`cy grant <subject> --profile <profile> --repo <owner/name>…` SHALL expand the profile into capabilities, decide them through the kernel and return one of `active`, `pending` or `denied` with the grant id, subject, canonical capabilities, verdict and, for `pending`, what approval is needed. Exit codes SHALL be 0 for `active`, 3 for `pending` and 4 for `denied`. A subject SHALL be a name of `[A-Za-z0-9._-]`.

#### Scenario: Auto-tier request is active
- **WHEN** the orchestrator requests a grant whose capabilities are all `auto`
- **THEN** the result is `active` with a grant id, exit code 0, and an audit record of the grant

#### Scenario: Denied request
- **WHEN** a requested capability is `deny`
- **THEN** the result is `denied` with the reason, exit code 4, and nothing is issued

### Requirement: Sliding lifetime capped by a maximum
A grant SHALL expire `idle_ttl` (default 24 h) after its last mint or privileged call, and never later than `max_ttl` (default 7 days) after it was issued. Cached token reads SHALL NOT extend it. An expired grant SHALL be refused by the credential helper and the shim and disposed by the next `cy gc`.

#### Scenario: Re-minted grant stays active
- **WHEN** a grant's token is re-minted every 50 minutes for 30 hours
- **THEN** the grant is still active after 30 hours

#### Scenario: Unused grant expires
- **WHEN** a grant is not minted for 24 hours after its last mint
- **THEN** it is expired

#### Scenario: Maximum lifetime holds
- **WHEN** a grant is re-minted every 50 minutes for 8 days
- **THEN** it expires 7 days after it was issued

### Requirement: Pending grants are persisted request records
A `word` or `strong` request SHALL be stored as a pending record (`pending → approved → active`, or `denied`, or `expired`). `cy approve <id>` in another process SHALL advance a pending record that has not expired; `cy grant resume <id>` SHALL issue an approved record. An expired pending record SHALL NOT be approvable.

#### Scenario: Approved by another process, then resumed
- **WHEN** a pending `word` grant is approved by a second process with the code and then resumed
- **THEN** it becomes active

#### Scenario: Expired pending request
- **WHEN** a pending request is approved after its pending lifetime passed
- **THEN** approval is refused and the record is `expired`

### Requirement: Ending a grant
`cy grant end <id>` SHALL dispose the grant's durable fiber: revoke every installation token it minted at GitHub, remove its workspace and token cache, record the SHAs pushed under it in the audit log, and mark it ended. Ending an ended grant SHALL succeed without doing anything.

#### Scenario: End revokes, wipes and audits
- **WHEN** an `app-bot` grant with a minted token is ended
- **THEN** GitHub receives `DELETE /installation/token` with that token, the workspace directory is gone, and the audit log has the end record with the pushed SHAs

### Requirement: Lifecycle-driven cleanup
Cleanup SHALL be driven by events, never by a timer or polling loop: `cy run --grant <id> --end-on-exit -- <cmd>` SHALL end the grant as soon as the command exits, whatever its status or signal; a wrapper killed before it could end the grant SHALL be detected by the next non-hot-path `cy` call (or boot-time `cy gc`) and its grant ended; `cy git-credential get` SHALL NOT run garbage collection.

#### Scenario: Worker exit ends the grant
- **WHEN** a worker run under `cy run --end-on-exit` exits normally, or is killed with `SIGKILL`
- **THEN** its grant is ended immediately and `cy run` returns the worker's status

#### Scenario: Killed wrapper is reaped
- **WHEN** the `cy run` wrapper itself is killed with `SIGKILL`
- **THEN** the next `cy gc` or other non-hot `cy` call ends that grant

#### Scenario: No gc on the hot path
- **WHEN** `cy git-credential get` runs while another grant has expired
- **THEN** that other grant is not disposed by it
