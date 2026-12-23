# Spec Delta

## Purpose

Lets an installed plugin deny a request or make it stricter, at one place in the decision, within a time limit, and tells the agent and the owner which plugin did it and why.

## ADDED Requirements

### Requirement: Guards are asked about every new request
A plugin whose manifest declares a guard SHALL be asked once about every new request: from `cy grant`, from a running job, and from a plugin. It SHALL be asked after the owner's rules and the policy of every project the request touches gave each capability its level, and before the request is stored, shown or issued. `cy policy check` SHALL ask the same guards and give the same answer as `cy grant`.

#### Scenario: Asked for a job's request
- **WHEN** a running job asks for more access and a guard is installed
- **THEN** the guard received that request, with the job as requester, before anything was stored

#### Scenario: The check equals the grant
- **WHEN** a guard denies `github:acme/lib#contents=write` and `cy policy check` is asked about it
- **THEN** it answers `deny` and names the plugin

### Requirement: Guards are asked about a kubeconfig
`cy k8s kubeconfig` hands out access without a grant. When the rules make it `auto`, the guards SHALL be asked before anything is minted, with the requester, the capability and the lifetime of the token. Without an installed plugin the command SHALL read and start nothing more than before.

#### Scenario: A role the rules allow
- **WHEN** an owner rule makes `k8s:acme-data#dagster-operator` `auto` and a guard denies it
- **THEN** no kubeconfig is written, the command exits 4 with `grant.denied_by_plugin`, and the audit log names the plugin

### Requirement: What a guard does to a kubeconfig
A shorter lifetime SHALL shorten the token, and SHALL refuse it where Kubernetes gives none that short. A raised or denied capability, or a failed guard, SHALL mint nothing. The refusal SHALL read like that of a grant and SHALL be audited with the plugin's name and reason.

#### Scenario: A shorter kubeconfig
- **WHEN** a guard shortens a kubeconfig of one hour to fifteen minutes
- **THEN** the token is asked for with fifteen minutes

#### Scenario: Shorter than Kubernetes can
- **WHEN** a guard allows five minutes
- **THEN** no kubeconfig is written

### Requirement: Guards are asked about nothing else
Guards SHALL NOT be asked when every capability is already denied, about `cylinder:` capabilities, or when a request is approved, resumed, used or ended. They SHALL NOT be asked by `cy ssh-keys register`, which always needs the owner in person, nor by `cy exec`, which delivers only what the owner bound to that program; the guide and `SECURITY.md` SHALL say so.

#### Scenario: Already denied
- **WHEN** an owner rule denies the only capability of a request
- **THEN** no guard was started

#### Scenario: Not asked on the way to a token
- **WHEN** the credential helper answers for an active grant
- **THEN** no guard was started

### Requirement: What a guard may answer
A guard's answer SHALL be able to do three things only: raise the level of capabilities of the request (to `word`, `strong` or `deny`), shorten the request's longest lifetime (not below five minutes), and give one reason of at most 200 characters in one plain line. A level that is not stricter than the one the capability has SHALL be ignored. An answer with an unknown field, a capability the request does not have, or text that is not one plain line SHALL count as the guard's failure.

#### Scenario: Raised to the owner's level
- **WHEN** a guard raises a capability from `auto` to `strong`
- **THEN** the request is pending at `strong`, and an orchestrator's reason does not approve it

#### Scenario: A shorter lifetime
- **WHEN** a guard shortens a request of three days to one hour
- **THEN** the stored request, the signed request and the grant have one hour as their longest lifetime

#### Scenario: One capability denied
- **WHEN** a guard denies one of three capabilities
- **THEN** the request is denied, as it is when a rule denies one of them

### Requirement: The strictest answer of all guards counts
All guards SHALL be asked at the same time, each with the request as the rules left it. The level of each capability SHALL be the strictest of its level from the rules and every guard's answer, and the lifetime the shortest. The order of plugins SHALL NOT change the result.

#### Scenario: Two guards disagree
- **WHEN** one guard raises a capability to `word` and another to `strong`
- **THEN** the request is pending at `strong` and its record names both plugins with their reasons

### Requirement: A time limit for guards
A guard SHALL have five seconds for its answer, its start included. The owner config SHALL be able to set this per plugin between one and thirty seconds. A guard over its limit SHALL be stopped and counts as failed (see `plugin-boundary`).

#### Scenario: Five seconds
- **WHEN** a guard sleeps for a minute
- **THEN** `cy grant` returns within about five seconds with `grant.plugin_failed`

#### Scenario: A slower guard the owner allowed
- **WHEN** the owner config gives a plugin ten seconds and its guard answers after seven
- **THEN** its answer counts

### Requirement: The agent learns which plugin refused
A request a guard denied SHALL end with exit status 4 and the code `grant.denied_by_plugin`. The JSON result SHALL carry the plugin's name and its reason, and the text SHALL read `refused by plugin <name>:` followed by the reason in quotes, as text that is not cylinder's. A raised request SHALL say in its result which plugin raised it. A guard's failure SHALL be told apart from its denial (`grant.plugin_failed`).

#### Scenario: Denied with a reason
- **WHEN** the guard `office-hours` denies a request with the reason `no writes after 22:00`
- **THEN** the text holds `refused by plugin office-hours: "no writes after 22:00"` and the JSON holds `plugin` and `reason`

### Requirement: The owner learns which plugin refused or raised
The audit record of a request a guard denied SHALL name the plugin and its reason, with `decided_by: "plugin"`. The hub's activity SHALL show it as refused by that plugin. A request a guard raised SHALL carry, on the terminal prompt and in the signed request, one risk line written by cylinder per raising plugin (`raised to <level> by plugin <name>`) followed by the plugin's reason, marked as the plugin's text.

#### Scenario: In the audit log
- **WHEN** a guard denies a request
- **THEN** `cy audit` shows `grant.denied` with the plugin's name, and the activity of the hub shows the same

#### Scenario: On the phone
- **WHEN** a guard raises a request to `strong`
- **THEN** the signed request has a risk line that names the plugin, and the reason is not styled as cylinder's text
