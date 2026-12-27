# partial-grant Specification

## Purpose
Lets whoever approves a grant allow only some of the capabilities it asks for, and makes the rest unreachable and visibly refused.

## Requirements

### Requirement: A request says whether it can be approved in part
The signed request of a grant with at least two capabilities that can be picked apart, whose GitHub capabilities the box's App can all give, SHALL carry `subject.partial.required`: the capabilities that come along with others. That list SHALL hold `github:<resource>#metadata=read` for every resource that has another capability in the request, and nothing else.

#### Scenario: Two capabilities on one repository
- **WHEN** a grant asks for `contents=write`, `issues=write` and `metadata=read` on `acme/app`
- **THEN** its request has `subject.partial.required` with only `github:acme/app#metadata=read`

#### Scenario: Nothing to pick
- **WHEN** a grant asks for `contents=read` and `metadata=read` on one repository
- **THEN** its request has no `subject.partial`

#### Scenario: The App cannot give a part
- **WHEN** a request names a repository the App is not installed on, or a permission the App does not have, or GitHub does not answer
- **THEN** it has no `subject.partial`, and it can be approved or denied as a whole

### Requirement: A part is never issued with the user token
A grant that was approved in part SHALL fail with `grant.partial.app`, and SHALL NOT be issued with the user token, when the App cannot give what is left.

#### Scenario: The App was removed after the approval
- **WHEN** the App no longer covers the repository when the grant is issued
- **THEN** the grant is `failed`, its error says why, and no token was given out

### Requirement: An approval may name what it allows
An `approve` decision SHALL be accepted with `constraints.capabilities` only when the request offers it, the list is not empty, has no string twice and none the request does not have, and holds each required capability exactly when another capability of the same resource is listed. Anything else SHALL be refused with `constraints`, by hub and box alike, and the request SHALL stay pending. No list SHALL mean all.

#### Scenario: A subset
- **WHEN** a device approves with `contents=write` and `metadata=read` of a request that also asks for `issues=write`
- **THEN** the grant has the first two and `issues=write` is refused

#### Scenario: A list that widens
- **WHEN** a decision lists a capability the request does not have
- **THEN** it is refused with `constraints` and the request is still pending

#### Scenario: A list without what the rest needs
- **WHEN** a decision lists `contents=write` without the required `metadata=read` of the same repository
- **THEN** it is refused with `constraints`

#### Scenario: A box that does not know partial approvals
- **WHEN** a decision with a list names a request without `subject.partial`
- **THEN** it is refused, and nothing is granted

### Requirement: The grant holds only what was allowed
From the approval on, the grant SHALL hold only the allowed capabilities, the repositories they still name and the variables of the allowed secrets, for issuing, resuming, running once, minting, reading secrets and through `cy-priv`. Its verdict SHALL NOT change.

#### Scenario: A repository left out
- **WHEN** every capability of `acme/lib` was refused and the job asks for a token for `acme/lib`
- **THEN** it gets none

#### Scenario: A secret left out
- **WHEN** a secret key was refused
- **THEN** the job gets neither its file nor its variable

#### Scenario: GitHub access left out in user mode
- **WHEN** a GitHub capability of a `user` mode grant was refused
- **THEN** the grant is in `app-bot` mode and its token has only the allowed permissions

#### Scenario: Different permissions on two repositories
- **WHEN** writing is allowed on `acme/app` and only reading on `acme/lib`
- **THEN** the token for `acme/lib` cannot write

#### Scenario: An extension on a repository the job could read
- **WHEN** a job that may read `acme/lib` asks for more there and gets only `issues=write`, until it ends
- **THEN** its token for `acme/lib` reads the code and writes issues, and does not write code

### Requirement: A job does not get by rule what was refused to it
A job's request for access that was refused in its own grant or in an earlier request of it, or for more of the same, SHALL need at least the verdict at which it was refused.

#### Scenario: Asking again under an automatic rule
- **WHEN** a rule gives jobs `issues=write` at once, and `issues=write` was refused to this job
- **THEN** its new request for it is pending

### Requirement: Everyone is told what was refused
`cy grant wait`, `cy grant show`, their JSON and `cy axi` SHALL list the allowed and the refused capabilities, the decider's note and how to ask again. The `grant.approved` audit record, the grant's snapshot and the activity SHALL name the refused ones. The snapshot SHALL carry `decided_at`.

#### Scenario: The waiting agent
- **WHEN** an agent waits and the owner approves in part with the note "no issues, please"
- **THEN** the command exits 0 and prints the allowed and the refused capabilities, the note and the call to ask again

#### Scenario: The hub
- **WHEN** a box reports a grant approved in part
- **THEN** `GET /v1/grants` has the allowed ones in `capabilities`, the others in `refused`, and `decided_at`

### Requirement: Approving in part at the box
`cy approve <id> --only <capability>`, repeatable, SHALL approve in part, with the owner's factor, or with `--reason` as an orchestrator for `word`. The command SHALL add the required capabilities itself and SHALL refuse a capability the request does not have. The owner's prompt SHALL name what is allowed and what is refused.

#### Scenario: The owner at the box
- **WHEN** the owner runs `cy approve <id> --only github:acme/app#contents=write` and confirms
- **THEN** the grant has `contents=write` and `metadata=read` on `acme/app` and nothing else

#### Scenario: An orchestrator and a strong request
- **WHEN** an orchestrator runs `cy approve <id> --only <capability> --reason "…"` for a `strong` request
- **THEN** it is refused
