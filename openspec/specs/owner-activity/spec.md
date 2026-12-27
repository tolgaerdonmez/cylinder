# owner-activity Specification

## Purpose
Lets the owner stay on top of what agents hold when nothing needs approval: a feed of what happened on every box that does not flood, the grants that are live now, and a way to end one from a device.

## Requirements

### Requirement: Boxes report what happened
During a sync a box with a roster SHALL hand the hub its audit records after the last one the hub acknowledged (sequence number, time, action, subject, data and both chain hashes; at most 500 per call) and a snapshot of each grant those records touch. The first sync SHALL start at most seven days back. No secret value, token or lease SHALL be reported; the records are the audit log's, which holds none.

#### Scenario: An automatic grant on a remote box
- **WHEN** an `auto` grant is issued on a remote box and the box syncs
- **THEN** the hub lists the grant as active for that box and holds its `grant.approved` and `grant.issued` records

#### Scenario: Nothing is sent twice
- **WHEN** a box syncs twice with no new audit record
- **THEN** the second sync hands in no record

### Requirement: The hub notices a broken or missing record
The hub SHALL check that each box's records continue the chain it already holds (next sequence number, matching previous hash) and SHALL record an `attention` event `box.audit_gap` when they do not.

#### Scenario: A record is missing
- **WHEN** a box hands in records that skip a sequence number
- **THEN** the feed shows `box.audit_gap` for that box

### Requirement: Events have a level
The hub SHALL give every event one level: `attention` when the owner was asked or someone acted as the owner (a request, a `strong` approval, a denial by the owner, a grant ended from a device, a refused decision or command, a device, box or roster change, an audit gap, an action waiting at a terminal); `notable` for an orchestrator's decision, a job's request, a policy denial and a failed grant; `routine` otherwise.

#### Scenario: Levels of three events
- **WHEN** a box reports an `auto` grant, a `word` grant approved by an orchestrator and a `strong` grant approved by a device
- **THEN** they are `routine`, `notable` and `attention`

### Requirement: Grant events name who decided
Each grant event SHALL carry its box, job, profile, tier and who decided: `policy`, `plugin`, `orchestrator`, `device`, `owner-key`, `local-presence`, `local-passphrase`, `requester` or `system`.

#### Scenario: Who decided
- **WHEN** a box reports an `auto` grant and a grant approved from a device
- **THEN** their events carry `decided_by: "policy"` and `decided_by: "device"` with the box, job and profile

### Requirement: The feed does not flood
By default the feed SHALL list `attention` and `notable` events one by one and `routine` events only as one rollup per box and hour, with counts per action, decider and profile. A client SHALL be able to list the routine events of a box and time range, to filter by box, job and profile, and to get counts per day and box.

#### Scenario: A day of automatic grants
- **WHEN** a box reported 200 `auto` grants and one `strong` approval in one hour
- **THEN** the default feed shows the approval and one rollup with a count of at least 200

#### Scenario: Opening a rollup
- **WHEN** a client asks for routine events of that box and hour
- **THEN** it gets the single events

#### Scenario: Daily counts
- **WHEN** a client asks for the stats of the last 14 days
- **THEN** it gets, per day and box, how many grants were `auto`, `word`, `strong`, denied and asked

### Requirement: Grants are listed across boxes
The hub SHALL list grants of all boxes with box, id, state, tier, job, profile, repositories, requester, parent and children, who decided, capabilities with access and severity, issue time, last use, idle and maximum expiry, and when the box last reported the grant. The default list SHALL be the active grants, `strong` first, then `word`, then `auto`, newest first, with counts per tier.

#### Scenario: Active grants of two boxes
- **WHEN** the Mac has two active grants and a remote box has one `strong` grant
- **THEN** the list shows three grants with the `strong` one first and the counts per tier

### Requirement: A grant can be ended from a device
A device SHALL be able to post a signed `grant.end` command. For the hub's local box the hub SHALL start that box's sync at once. For a remote box the command SHALL wait for the box's next sync, the grant SHALL show as `ending`, and a NixOS box SHALL sync at least once a minute. The command's result (`applied`, `already_ended`, `refused`, `expired`) SHALL be visible to the device.

#### Scenario: End a grant on the Mac
- **WHEN** a device posts `grant.end` for an active grant of the local box
- **THEN** the answer is `applied` and the grant shows as `ended`

#### Scenario: End a grant on a remote box
- **WHEN** a device posts `grant.end` for a grant of a remote box
- **THEN** the answer is `queued`, the grant shows `ending`, and after the box's next sync the command is `applied` and the grant `ended`

### Requirement: Owner actions that cannot be decided remotely are still visible
When accepting a project policy, minting a Kubernetes role or registering SSH keys ends as pending because no owner factor could be given, cylinder SHALL audit `approval.waiting` with the kind and what is asked, and the feed SHALL show it as `attention` with where the owner has to go.

#### Scenario: A policy waits on a remote box
- **WHEN** an agent runs `cy policy accept` on a box with no terminal
- **THEN** the feed shows an `attention` event that the policy of that project waits for the owner at that box

### Requirement: The view is bounded
The hub SHALL keep activity for 90 days and resolved requests for 90 days, and SHALL drop older ones.

#### Scenario: Old activity
- **WHEN** an event is older than 90 days
- **THEN** the feed no longer lists it
