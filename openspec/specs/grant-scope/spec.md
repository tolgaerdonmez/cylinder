# grant-scope Specification

## Purpose
Covers the scope of access a job asks for while it runs: the command it may name, the two scopes a request offers, how the owner's approval chooses one, what a grant for one run may do and when it ends, and how an extension reaches the job.

## Requirements

### Requirement: A job can name the command it asks for
A request made from inside a grant SHALL accept a command (a program and its arguments) and SHALL store it with the child grant and put it into the signed request as `subject.command`. A command with more than 32 arguments, more than 2000 characters in total, or a character the contract's plain text rule forbids SHALL be refused with `grant.command_invalid`; cylinder SHALL NOT rewrite it.

#### Scenario: A named command is in the signed request
- **WHEN** a job requests `github-worker` on another repository with `-- git push origin fix`
- **THEN** the pending child grant stores that command and its signed request has `subject.command` `["git", "push", "origin", "fix"]`

#### Scenario: A command with a line break
- **WHEN** a job names a command with an argument that contains a line break
- **THEN** the request is refused with `grant.command_invalid` and no grant is created

### Requirement: A request from a job offers two scopes
The signed request of a child grant SHALL carry `subject.scopes` with `once` and `job`, and `subject.once_ttl_ms`, the longest life of a grant for one run (`[grants] once_ttl`, one hour unless the owner set it). A request that is not from a job SHALL carry neither.

#### Scenario: A child request offers both
- **WHEN** a job's request becomes pending on a box with a roster
- **THEN** its signed request has `subject.scopes` `["once", "job"]` and `subject.once_ttl_ms` 3600000

#### Scenario: A first grant offers none
- **WHEN** an orchestrator's request becomes pending
- **THEN** its signed request has no `subject.scopes`

### Requirement: An approval chooses the scope, and no choice means one run
An `approve` decision MAY carry `constraints.scope`. The box SHALL accept it only when the request offered that scope, and SHALL refuse any other with reason `constraints`, leaving the grant pending. An approval of a child grant without a scope, by a decision or by a local path, SHALL count as `once`. The scope SHALL be stored with the grant and named in the `grant.approved` audit record.

#### Scenario: Approved until the job ends
- **WHEN** a device approves a job's request with `constraints.scope` `job`
- **THEN** the child grant is approved with scope `job`

#### Scenario: Approved without a scope
- **WHEN** a device approves a job's request and the decision carries no scope
- **THEN** the child grant is approved with scope `once`

#### Scenario: A scope the request did not offer
- **WHEN** a decision for an orchestrator's request carries `constraints.scope` `job`
- **THEN** the box refuses it with reason `constraints` and the grant is still `pending`

### Requirement: cy approve takes the scope
`cy approve <id>` SHALL accept `--scope once|job` for a child grant. Without the flag it SHALL ask at a terminal, with `once` as the default, and SHALL take `once` when there is no terminal. The owner's prompt SHALL name the scope. `--scope` on a grant that is not a child SHALL be refused with `approval.constraints`.

#### Scenario: Extended from a terminal
- **WHEN** the owner runs `cy approve <id> --scope job` for a pending child grant and confirms
- **THEN** the child grant is approved with scope `job`

#### Scenario: No terminal and no flag
- **WHEN** `cy approve <id>` approves a child grant without `--scope` and without a terminal
- **THEN** the child grant is approved with scope `once`

### Requirement: A grant for one run is used once and ends with it
A grant with scope `once` SHALL be started by at most one `cy run`; a second SHALL be refused with `grant.once.used`. It SHALL give out tokens only while that run holds the grant's run lock, and refuse with `grant.once.not_running` otherwise. It SHALL end when the run exits, whether or not the caller asked for that, and its maximum lifetime SHALL not pass `once_ttl` from the moment it is issued.

#### Scenario: A second run
- **WHEN** `cy run` is called again for a `once` grant whose run has started
- **THEN** it is refused with `grant.once.used`

#### Scenario: The run exits
- **WHEN** the command of a `once` grant exits
- **THEN** the grant is `ended`

#### Scenario: No token outside the run
- **WHEN** a token is asked for with the lease of a `once` grant that no run holds
- **THEN** it is refused with `grant.once.not_running`

#### Scenario: A long request is capped
- **WHEN** a child request with a maximum lifetime of three days is approved with scope `once`
- **THEN** the issued grant ends at most one hour after it was issued

### Requirement: The run of a grant for one run is the named command
When a `once` grant has a stored command, `cy run --grant <id>` SHALL start that command, and SHALL refuse a different one with `run.command_differs`. Without a stored command it SHALL start the command it is given. The audit record of the run SHALL hold the command that was started.

#### Scenario: The named command runs
- **WHEN** `cy run --grant <id>` is called without a command for a `once` grant that stores `git push origin fix`
- **THEN** `git push origin fix` is started with the grant's environment

#### Scenario: Another command
- **WHEN** `cy run --grant <id> -- git push --force origin main` is called for that grant
- **THEN** it is refused with `run.command_differs` and the grant's one run is not used

### Requirement: An extension is served through the job's own lease
When a token for a repository is asked for with a grant's lease, cylinder SHALL mint it under the newest active child of that grant with scope `job` that covers the repository, and under the grant itself when there is none. The `lease.minted` audit record SHALL be the child's and SHALL name the parent and the other children. The parent's record SHALL NOT change.

#### Scenario: The job reaches the new repository with its own lease
- **WHEN** a job whose grant covers `acme/app` has an active `job` child for `acme/lib` and asks for a token for `acme/lib` with its own lease
- **THEN** it gets a token minted under the child, and the audit record names the child and the parent

#### Scenario: The parent stays as it was approved
- **WHEN** an extension of a grant is approved and issued
- **THEN** the parent's capabilities, repositories, summary and lifetime are unchanged

#### Scenario: A grant for one run is not an extension
- **WHEN** a job has an active `once` child for `acme/lib` and asks for a token for `acme/lib` with its own lease
- **THEN** it is refused as not covered

### Requirement: An extension takes nothing away
In `app-bot` mode the token of an extension SHALL also carry, for that repository, what the parent and its other live `job` children have there. It SHALL be revoked with the first of these children that ends, and SHALL NOT be served after that.

#### Scenario: More access on the same repository
- **WHEN** a job that may write contents of `acme/app` gets a `job` child for `workflows=write` there and asks for a token with its own lease
- **THEN** the token has both permissions, and after the child has ended the job's next token has only the first

### Requirement: The scope is shown wherever the grant is
The result of a child grant, `cy grant show`, `cy grant list` and the grant the box reports to the hub SHALL carry its `scope` and its `command`. The result of an approved `once` grant SHALL say how to run it; the result of an approved `job` grant SHALL say that the job's own workspace now covers it.

#### Scenario: The result says how to use a grant for one run
- **WHEN** a waiting job learns that its request was approved with scope `once`
- **THEN** the result has `scope` `once` and a help line with `cy run --grant <id>`

#### Scenario: The hub lists the scope
- **WHEN** a box reports an active child grant with scope `job`
- **THEN** `GET /v1/grants` shows it with `scope` `job` and its parent
