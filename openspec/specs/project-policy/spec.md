# project-policy Specification

## Purpose
Lets each project set its own approval tiers in its repository while guaranteeing that nothing in a repository loosens a verdict, and that a stricter rule goes away only after the owner accepts that exact content.

## Requirements

### Requirement: Three policy layers
A policy decision SHALL use three rule layers in order: the built-in layer compiled into `cy`, the owner layer read from `policy.toml` in the owner config directory, and the project layer read from `.cylinder/policy.toml` of the project the decision is made for. The owner's matching rule SHALL replace the built-in one. A decision made for no project SHALL use only the built-in and owner layers.

#### Scenario: Owner rule replaces built-in
- **WHEN** the built-in layer says `word` for a capability and the owner layer says `auto`
- **THEN** the verdict is `auto`

### Requirement: Owner policy file
A missing owner `policy.toml` SHALL count as an empty layer; a malformed one SHALL make every command that decides fail with the file and line.

#### Scenario: Malformed owner policy
- **WHEN** the owner `policy.toml` has a syntax error on line 3
- **THEN** `cy policy check` fails with an error naming that file and line 3

### Requirement: Rule matching and labels
A rule SHALL match a capability when its capability pattern matches the canonical capability string (`*` matches any run of characters) and every label the rule lists is carried by the capability. Within a layer the matching rule with the most labels wins, then the one with the most literal characters, then the stricter one.

#### Scenario: Label rule outranks a specific rule
- **WHEN** a layer has `github:acme/app#contents=write` = `auto` and `*` with label `env=prod` = `strong`, and the capability is labelled `env=prod`
- **THEN** the layer's verdict is `strong`

### Requirement: Capability labels
A capability's labels SHALL be the union of the labels of every `[[label]]` entry whose pattern matches it, from the owner's `cylinder.toml` and, for capabilities inside the project's resources, the project's `.cylinder/cylinder.toml`. Labels SHALL have the form `key=value`; any other form SHALL be a validation error.

#### Scenario: Labels from both files
- **WHEN** the owner labels `deploy:*` with `team=ops` and the accepted project labels `deploy:acme/app/*` with `env=prod`
- **THEN** `deploy:acme/app/web#run` carries both labels

### Requirement: Built-in production lock
The built-in layer SHALL contain a locked rule giving `strong` to any capability labelled `env=prod`. A locked built-in rule SHALL yield to a looser owner rule only when that owner rule requires all of the built-in rule's labels.

#### Scenario: Production label is strong
- **WHEN** the owner's `cylinder.toml` labels `deploy:acme/shop#run` with `env=prod` and the owner's only matching rule is an unlabelled `deploy:*` = `auto`
- **THEN** the verdict is `strong`

#### Scenario: Owner unlocks explicitly
- **WHEN** the owner adds a rule `deploy:*` with label `env=prod` = `word`
- **THEN** the verdict for the labelled capability is `word`

### Requirement: Project resources
The project layer SHALL apply only to capabilities whose resource lies inside the project's resources: by default the project's `owner/repo` and everything under `owner/repo/`, plus the patterns listed in `[project] resources` of the project's `cylinder.toml`. For other capabilities the project's rules and labels SHALL be ignored.

#### Scenario: Other repository ignores the project layer
- **WHEN** the project `acme/app` has an accepted rule `github:*#contents=write` = `strong` and the owner rule is `word`
- **THEN** `github:acme/app#contents=write` is `strong` and `github:acme/other#contents=write` is `word`

### Requirement: Unaccepted project content only tightens
While the project's current content is not the accepted content, the verdict under the current content SHALL be the strictest of: the verdict without any project input, the verdict with the project's labels, and the project rule's verdict. A looser project rule SHALL be ignored.

#### Scenario: Looser rule ignored before acceptance
- **WHEN** the owner rule is `strong` and an unaccepted project rule says `auto`
- **THEN** the verdict is `strong`

#### Scenario: Stricter rule applies immediately
- **WHEN** the owner rule is `auto` and an unaccepted project rule says `word`
- **THEN** the verdict is `word`

### Requirement: Grants use the project's policy
`cy grant` and `cy policy check` SHALL decide every capability with the rules for the requester's role and with the policy of every project the request names (its repositories and the `owner/repo` its capabilities start with). A project SHALL only make the result stricter, also with accepted content.

#### Scenario: Project tightens a grant
- **WHEN** the listed project `acme/app` denies `github:*#contents=write` on its default branch and `cy grant job --repo acme/app` runs
- **THEN** the grant is denied, and `cy policy check github:acme/app#contents=write` answers `deny`

### Requirement: Which projects a grant reads
A project SHALL be read when the owner lists it in `[projects]`, its policy was accepted, or its default branch was read before; other repositories SHALL NOT be fetched. When the remote cannot be reached the last fetched commit SHALL count.

#### Scenario: Offline
- **WHEN** the remote of a project that was read before is unreachable
- **THEN** its last fetched policy decides the grant

### Requirement: A project policy that cannot be read
A policy that is known or accepted and cannot be used SHALL deny; a listed project that was never read and cannot be reached SHALL NOT stop a grant, and the grant's audit record SHALL name it.

#### Scenario: Listed but never read
- **WHEN** a project is only listed, was never read, and its remote is unreachable
- **THEN** the grant is decided without it and its audit record names the project

### Requirement: Accepted content loosens nothing
Accepted project content SHALL only make a verdict stricter, like unaccepted content: the verdict is never looser than the one without any project input. Accepting content decides which removals count (see "Stricter of current and accepted"), and `cy policy accept` SHALL say so.

#### Scenario: Accepted looser rule
- **WHEN** the owner rule is `strong` and the accepted project rule says `auto`
- **THEN** the verdict is `strong`

### Requirement: Stricter of current and accepted
While the current content differs from the accepted content and an accepted content exists, the verdict SHALL be the stricter of the verdict under the current content (unaccepted rules) and the verdict under the accepted content (accepted rules). Removing a rule or a label SHALL therefore change nothing until accepted.

#### Scenario: Deleting a stricter rule changes nothing
- **WHEN** the accepted content raises a capability to `strong` and the current content deletes that rule while the owner rule is `auto`
- **THEN** the verdict stays `strong`

#### Scenario: Stripping the production label keeps strong
- **WHEN** the accepted `cylinder.toml` labels a capability `env=prod`, the owner allows it at `auto`, and the current `cylinder.toml` removes the label
- **THEN** the verdict stays `strong`

### Requirement: Malformed project content denies
When the project's current `policy.toml` or `cylinder.toml` cannot be parsed or validated, every capability decided for that project SHALL be denied with the file (named by project and commit) and line.

#### Scenario: Syntax error denies
- **WHEN** the project's current `policy.toml` has a syntax error
- **THEN** every decision for that project is `deny` and the reason names `.cylinder/policy.toml` and the line

### Requirement: Accepting project content
`cy policy accept <project>` SHALL resolve the project's current content, show its hash and a line diff against the accepted content, and record it as accepted only with a `strong` owner factor. Without an owner factor the command SHALL leave everything unchanged and exit with code 3 (pending approval). Malformed content SHALL NOT be accepted.

#### Scenario: Acceptance needs a factor
- **WHEN** `cy policy accept acme/app` runs on a box with no owner factor
- **THEN** it exits 3, no acceptance record is written and no audit record is appended

### Requirement: Acceptance record
An acceptance record SHALL store the project, the content hash, the commit, both files' text, the time and the factor, and SHALL be written in the same transaction as a `policy.accept` audit record.

#### Scenario: Accepted content takes effect
- **WHEN** the owner accepts the current content with a factor record
- **THEN** rules that this content no longer has stop counting and the audit log has a `policy.accept` record with the content hash

### Requirement: Project policy status
`cy policy status <project>` SHALL report the resolved commit, the current and accepted content hashes and one state: `accepted`, `awaiting acceptance` (current differs from accepted or nothing is accepted yet while project files exist), `no project policy`, `malformed` with file and line, or `unresolved` with the reason the inputs could not be resolved.

#### Scenario: Change awaiting acceptance
- **WHEN** the default branch's policy differs from the accepted content
- **THEN** the status is `awaiting acceptance`

### Requirement: Open capability names are tiered per project
Capabilities of any provider, including providers defined by plugins, SHALL be tiered by the same layers, labels and acceptance rules, per project.

#### Scenario: Plugin capability tiered per project
- **WHEN** project `acme/web` has `deploy-box:*#run` = `word`, project `acme/api` has none, and the owner rule is `auto`
- **THEN** `deploy-box:acme/web/box-1#run` is `word` for `acme/web` and `deploy-box:acme/api/box-1#run` is `auto` for `acme/api`
