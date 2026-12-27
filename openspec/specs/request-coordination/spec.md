# request-coordination Specification

## Purpose
Covers how an agent asks for access, waits for the owner, learns the answer and gives up, how requests that nobody answered end, and how a job asks for more than its grant holds, on a Mac and on a `cy-priv` box.

## Requirements

### Requirement: A pending result says how to wait
The result of a grant that is pending SHALL include the grant id, what it needs (`word` or `strong`), the approval deadline, the request id when there is one, and the exact command to wait for the answer. It SHALL keep exit code 3.

#### Scenario: A pending grant
- **WHEN** a grant request is decided `strong`
- **THEN** the JSON result has `state: "pending"`, `needs: "strong"`, `pending_until`, `request` and `wait: "cy grant wait <id>"`

### Requirement: An agent can wait for the answer
`cy grant wait <id> [--timeout <duration>]` SHALL return as soon as the grant leaves `pending`, or when the timeout (default ten minutes) passes. Approved: it SHALL issue the grant and return the same result as `cy grant resume`. Denied: exit 4 with the owner's note. Expired or withdrawn: fail with `grant.expired` or `grant.withdrawn`. Timeout: exit 3 with the grant still pending.

#### Scenario: Approved while waiting
- **WHEN** an agent runs `cy grant wait` and a device approves the request
- **THEN** the command issues the grant and exits 0 with the workspace in its result

#### Scenario: Denied with a note
- **WHEN** the owner denies the request with a note
- **THEN** the command exits 4 and prints `owner says:` with the note

#### Scenario: Nobody answers in time
- **WHEN** the timeout passes
- **THEN** the command exits 3 and the grant is still `pending`

### Requirement: Waiting works without the hub
While waiting, `cy grant wait` SHALL collect decisions from the hub, and when the hub does not answer it SHALL keep watching the box's own state so that a local `cy approve` still ends the wait.

#### Scenario: The hub is unreachable
- **WHEN** the hub does not answer and the owner approves with `cy approve` at the box
- **THEN** the waiting command notices and issues the grant

### Requirement: The owner or the orchestrator can deny
`cy deny <id> [--note <text>]` SHALL move a pending grant to `denied`, audit `grant.denied` with who denied and the note, and close its request. A job SHALL NOT be able to deny or approve.

#### Scenario: Denied at the terminal
- **WHEN** an orchestrator runs `cy deny g_1 --note "not today"`
- **THEN** the grant is `denied`, the note is stored, and a device that tries to decide the request gets `already_decided`

#### Scenario: A job tries to deny
- **WHEN** a process inside a grant's workspace runs `cy deny`
- **THEN** it is refused with `approval.job`

### Requirement: A requester can give up
Ending a pending grant (`cy grant end <id>`) SHALL close its request as withdrawn by the requester, and the hub SHALL show it as `withdrawn`.

#### Scenario: Withdraw
- **WHEN** an agent ends its pending grant
- **THEN** the grant is `ended`, the request is closed as `withdrawn`, and a later decision for it is refused

### Requirement: Pending requests that ran out of time become expired
A pending grant whose approval deadline has passed SHALL be marked `expired` with a `grant.expired` audit record by the next command that lists, shows, waits for, approves, syncs or maintains grants. No command SHALL report such a grant as `pending`.

#### Scenario: A request from weeks ago
- **WHEN** a pending grant's deadline passed three weeks ago and someone runs `cy grant list`
- **THEN** the grant shows as `expired` and one `grant.expired` record with `pending: true` exists

### Requirement: An approval that is not used runs out
An approved grant that is not issued within `[grants] approved_ttl` (default one hour) after its approval SHALL be marked `expired` in the same way, and `cy grant resume` SHALL refuse it.

#### Scenario: Approved and forgotten
- **WHEN** a grant was approved two hours ago and never resumed
- **THEN** `cy grant resume` fails with `grant.expired` and the grant shows as `expired`

### Requirement: An approval outlives a failed issue
When issuing fails and nothing was given out, a grant that a person, device or orchestrator approved SHALL stay `approved` until that deadline with the error stored, the failure SHALL be audited as `grant.issue_failed`, and the error SHALL say that `cy grant resume` tries again. A grant that policy allowed at once, or one whose clean-up did not finish, SHALL become `failed`.

#### Scenario: GitHub does not answer once
- **WHEN** an approved grant cannot be issued because GitHub does not answer, and `cy grant resume` runs again before the deadline
- **THEN** it is issued without a new approval

### Requirement: A request carries the agent's explanation
`cy grant … --what <text> --why <text>` SHALL store both parts with the grant, each flattened to one line, and include them in the request and in the `grant.pending` audit record. Text over the limit SHALL be refused, not cut. In a terminal prompt the explanation SHALL come last, quoted, as `requester says:`.

#### Scenario: An explained request
- **WHEN** a `strong` grant is requested with `--what "Push the parser fix" --why "The release build fails"`
- **THEN** the stored prompt has both and the terminal prompt ends with them, quoted

### Requirement: A request that needs the owner must be explained
A grant decided `word` or `strong` SHALL be refused with `grant.explanation_missing`, and nothing stored, when `--what` or `--why` is missing or blank. The error SHALL name both flags and say what a good explanation holds. A grant decided `auto` MAY carry an explanation and needs none.

#### Scenario: A request without an explanation
- **WHEN** a grant that is decided `word` is requested without `--why`
- **THEN** it fails with `grant.explanation_missing`, names `--what` and `--why`, and no grant is stored

#### Scenario: An automatic grant needs none
- **WHEN** a grant that is decided `auto` is requested without an explanation
- **THEN** it is issued as before

### Requirement: A job can ask for a child grant
A request made from inside a grant SHALL create a child grant: requester `job`, the parent grant recorded, decided by the job table and the owner's rules for jobs. It SHALL name an owner-defined profile and repositories, never raw capabilities.

#### Scenario: A job asks for read access to another repository
- **WHEN** a job requests `github-reader` on another repository with an explanation
- **THEN** a child grant is `pending` with `needs: "word"`, its parent recorded, and its request names the job

### Requirement: Child requests are limited
Cylinder SHALL refuse, before policy and with a `grant.request.refused` audit record: a request from a child grant, a fourth open (pending or approved) request under one parent, a request whose parent is not active, and a request for `user` mode under a parent in `app-bot` mode. A request that names no mode SHALL get the parent's. On a box with the privileged interface it SHALL also refuse a job's request that holds a `secret:` capability, because `cy run` cannot deliver secrets there yet.

#### Scenario: Too many open requests
- **WHEN** a job with three open child requests asks for a fourth
- **THEN** it is refused with `grant.request.limit` and audited

#### Scenario: A child cannot ask
- **WHEN** a process inside a child grant requests a grant
- **THEN** it is refused with `grant.request.depth`

#### Scenario: A job asks for a wider token
- **WHEN** a job whose grant is in `app-bot` mode asks for `user` mode, on any box and whatever policy says
- **THEN** it is refused with `grant.request.mode` and audited

#### Scenario: A job asks for a secret it could not use
- **WHEN** a job on a box with the privileged interface asks for a profile with a `secret:` capability
- **THEN** it is refused with `grant.request.secrets`, audited, and nothing waits for the owner

### Requirement: A child never outlives its parent
A child's maximum lifetime and its approval deadline SHALL not pass the parent's end, and ending or expiring the parent SHALL end its children.

#### Scenario: The parent ends
- **WHEN** a parent grant with an active child is ended
- **THEN** the child is ended too, with reason `parent ended`

#### Scenario: A child never outlives its parent
- **WHEN** a child is issued while its parent has two hours left
- **THEN** the child's maximum expiry is not later than the parent's, and for a grant for one run not later than `once_ttl` after it was issued either

### Requirement: A job on a cy-priv box can ask, wait and withdraw
On a box with `cy-priv`, a job SHALL be able to request a child grant, wait for it, show it and withdraw it by presenting the lease of its own grant. These operations SHALL be refused for a lease that does not belong to the named parent. Approving and denying SHALL stay closed to jobs. Orchestrators SHALL be able to wait and deny.

#### Scenario: A worker asks with its lease
- **WHEN** the worker user sends a request operation with its grant and lease
- **THEN** a pending child grant exists and the answer names how to wait

#### Scenario: Someone else's lease
- **WHEN** a request operation names a parent grant and a lease of another grant
- **THEN** it is refused with `priv.lease`

#### Scenario: A worker tries to approve
- **WHEN** the worker user sends an approve or deny operation
- **THEN** it is refused with `priv.role`

### Requirement: Agents ask through cy axi
`cy axi request --profile <p> [--repo <r>]… --what <text> --why <text>` SHALL make a child request from inside a grant and print the grant id, what it needs, the deadline and, under `help`, the wait command. `cy axi grant <id> --wait` SHALL wait for it.

#### Scenario: An agent asks
- **WHEN** an agent runs `cy axi request --profile github-reader --repo acme/lib --what "Read the parser" --why "The bug is in its error path"`
- **THEN** the output shows a pending request and the command to wait for it
