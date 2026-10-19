# Spec Delta

## Purpose

The thin, non-replaceable cylinder kernel rules that hold whatever plugins are installed: plugins may tighten a policy decision but never loosen it, `strong` needs a factor record, accounts are allowlisted, and the policy and approval services cannot be swapped without the owner's explicit consent.

## ADDED Requirements

### Requirement: Capability strings
The kernel SHALL parse capabilities of the form `provider:resource#access`, where provider and access are non-empty and use `[a-z0-9-]` (access may also contain `=` and `[a-z]` values such as `write`), and resource is non-empty, at most 256 characters and uses only `[A-Za-z0-9._/-]`. A capability that does not parse SHALL be denied before any plugin sees it.

#### Scenario: Hostile resource rejected
- **WHEN** the kernel decides `deploy-box:$(curl x|sh)#run`
- **THEN** the verdict is deny with a parse error and no policy listener runs

### Requirement: Layered rule floor
The kernel SHALL compute a floor verdict for a capability from three rule layers in order built-in, owner, project; the owner layer's matching rule SHALL replace the built-in one. Verdicts are ordered `auto` < `word` < `strong` < `deny`. A capability no rule matches SHALL get the built-in fallback, which in this phase is `strong`.

#### Scenario: Owner replaces built-in
- **WHEN** the built-in rule for a capability is `word` and the owner rule is `auto`
- **THEN** the floor is `auto`

#### Scenario: Unmatched capability
- **WHEN** no layer has a rule matching the capability
- **THEN** the floor is `strong`

### Requirement: Project rules tighten only
A project rule SHALL apply when it is stricter than the owner-resolved verdict. A looser project rule SHALL be ignored unless the project layer was accepted, and SHALL never loosen an owner rule marked `locked`.

#### Scenario: Looser project rule ignored
- **WHEN** the owner rule is `strong` and an unaccepted project rule says `auto`
- **THEN** the floor is `strong`

#### Scenario: Stricter project rule applies
- **WHEN** the owner rule is `auto` and the project rule says `word`
- **THEN** the floor is `word`

#### Scenario: Locked rule wins
- **WHEN** the owner rule is `strong` and `locked`, and the project layer is accepted with an `auto` rule
- **THEN** the floor is `strong`

### Requirement: Plugins may only tighten the decision
The kernel SHALL dispatch the policy decision to the `policy` service and its listeners with the floor as the innermost default, and the final verdict SHALL be the stricter of the floor and the returned verdict.

#### Scenario: Plugin returns auto for a strong capability
- **WHEN** a policy listener short-circuits with `auto` for a capability whose floor is `strong`
- **THEN** the final verdict is `strong`

#### Scenario: Plugin tightens
- **WHEN** a policy listener returns `deny` for a capability whose floor is `auto`
- **THEN** the final verdict is `deny`

### Requirement: Account allowlist
When the owner config lists allowed accounts for a provider under `[kernel.accounts]`, a capability of that provider whose resource's first path segment is not listed SHALL be denied.

#### Scenario: Unlisted account denied
- **WHEN** `[kernel.accounts] github = ["acme"]` and the capability is `github:other/repo#contents=write`
- **THEN** the verdict is deny

### Requirement: Strong requires a factor record
An approval of a `strong` verdict SHALL be accepted only with a factor record naming the factor that verified the owner; an approval of a `word` verdict SHALL require the recorded quote. `deny` SHALL never be approvable.

#### Scenario: Strong without factor refused
- **WHEN** an approval for a `strong` verdict carries no factor record
- **THEN** the kernel refuses it

### Requirement: Policy and approvals replacement guard
Providing the `policy` or `approvals` service from any plugin other than the owner-designated default provider SHALL be refused unless the owner config sets `[kernel] allow_policy_replacement = true` and a `strong` factor record is supplied for the replacement.

#### Scenario: Replacement without owner flag refused
- **WHEN** a third-party plugin provides `policy` and the owner config does not allow replacement
- **THEN** the plugin fails to load with an error naming the kernel rule

#### Scenario: Replacement with flag and factor allowed
- **WHEN** the owner config allows replacement and a `strong` factor record is supplied
- **THEN** the replacement provider becomes the `policy` service, and its verdicts are still raised to the floor
