# Spec Delta

## Purpose

Lets an installed plugin ask for permissions through the same requests as everyone else, for the job that called it or for itself, with limits against flooding and without any way to approve what it asked for.

## ADDED Requirements

### Requirement: A plugin asks for the job that called it
A plugin whose manifest declares asking, and that was called by a job under a live grant, SHALL be able to file a request for that job through the host. Such a request SHALL be the job's request in every respect: the job's rules decide it, it counts against the job's open requests, it ends with the job's grant, and what is granted goes to the job. The signed request SHALL carry `requester.via_plugin` with the plugin's name. A plugin that was not called by a job SHALL be refused this.

#### Scenario: Filed for the job
- **WHEN** a job runs a plugin's command and the plugin files a request for `tailscale:agent-ci#join`
- **THEN** the request has the job as requester, `via_plugin` names the plugin, and the job's open requests went up by one

#### Scenario: Not stricter, not looser
- **WHEN** the same capabilities are asked for by the job itself and through the plugin
- **THEN** both requests get the same level

#### Scenario: No job behind it
- **WHEN** a plugin's command run by an orchestrator tries to file a request for a job
- **THEN** it is refused with `grant.request.parent`

### Requirement: A plugin asks for itself
A plugin SHALL be able to file a request for access it uses itself, as the requester `plugin` with its own name. Such a request SHALL need the owner (`strong`) whatever the rules say, SHALL have the explanation the plugin gives, shown as the plugin's text, and SHALL name a lifetime no longer than the policy's maximum. The plugin SHALL use the resulting grant only through the host, which hands it what a job's helper would get for that grant and nothing more.

#### Scenario: Always the owner's level
- **WHEN** a plugin asks for `github:acme/app#contents=read` for itself and the owner's rule says `auto` for that capability
- **THEN** the request is pending at `strong`

#### Scenario: Shown as a plugin's request
- **WHEN** such a request is signed
- **THEN** `requester.role` is `plugin`, the title names the plugin, and an app that does not know the role offers deny only

### Requirement: A plugin cannot decide a request
The host SHALL offer a plugin no way to approve, deny for the owner, end or change a request or a grant, and SHALL refuse a decision whose caller the box identifies as the plugin user. A request a plugin filed for itself SHALL NOT be decided by a reason.

#### Scenario: No reason approves it
- **WHEN** `cy approve <id> --reason …` is run for a request a plugin filed for itself
- **THEN** it exits 3, saying that only the owner decides it

#### Scenario: The plugin user sends approve
- **WHEN** a process of the plugin user on a box with `cy-priv` sends `approve`
- **THEN** it is refused and audited

### Requirement: Limits against flooding
One plugin SHALL have at most three open requests of its own at a time and SHALL file at most ten requests in an hour, those for jobs included. A request with the same capabilities as one the owner denied SHALL be refused for an hour after the denial. A request over a limit SHALL be refused with `grant.request.limit`, SHALL NOT reach the hub or a device, and SHALL be audited at most once per plugin per hour.

#### Scenario: The fourth open request
- **WHEN** a plugin with three open requests of its own files a fourth
- **THEN** it is refused with `grant.request.limit` and no device is told

#### Scenario: Asking again after a no
- **WHEN** the owner denies a plugin's request and the plugin files the same one a minute later
- **THEN** it is refused, saying when it may ask again

#### Scenario: A burst
- **WHEN** a plugin files fifty requests in a minute
- **THEN** ten were stored or refused by their own rules, forty were refused by the limit, and the audit log has one record for the limit
