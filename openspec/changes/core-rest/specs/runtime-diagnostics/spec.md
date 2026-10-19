# Spec Delta

## Purpose

Makes the runtime explain itself: which plugins run where, what each one waits for and who could provide it, so an operator or agent can fix a stuck setup without reading code.

## ADDED Requirements

### Requirement: Registry diagnostics
Runtime diagnostics SHALL report, for every fiber, its scope path, and for every pending fiber each missing service with the plugins known to provide it; and for every scope, its label, its isolated names and each service provided in it with its provider. Diagnostics SHALL be serializable to JSON.

#### Scenario: Missing service names its providers
- **WHEN** a plugin waits for `store` and the catalog knows `store-sqlite` provides it
- **THEN** the diagnostics list `store` with candidate `store-sqlite` for that plugin

#### Scenario: Provided services by scope
- **WHEN** a scope `project acme/app` provides `project`
- **THEN** the diagnostics list that scope with service `project` and its provider

### Requirement: Doctor reports plugins and projects
`cy doctor` SHALL boot the configured plugins (built-in defaults plus the owner's `cylinder.toml`) and report each one's state and waits, and SHALL report the policy status of every project listed in the owner config or holding an acceptance record, using only already-fetched commits (no network).

#### Scenario: Plugins listed
- **WHEN** `cy doctor` runs with no owner config
- **THEN** it lists `policy-layers` and `project-git` as active, and `github-app` and `workspace-fs` as pending (waiting for the journal) without making the report unhealthy

### Requirement: Doctor health
A plugin that failed or stopped (not active and not merely waiting for a service), a malformed owner config or a malformed project policy SHALL make the `cy doctor` report unhealthy, and an owner config error SHALL name the file and line. A project that was never fetched SHALL be reported as `unresolved` without making the report unhealthy.

#### Scenario: Unknown plugin in owner config
- **WHEN** the owner's `cylinder.toml` enables a plugin `nope` that `cy` does not know
- **THEN** `cy doctor` reports an error naming the file and `plugins.nope` and exits non-zero

#### Scenario: Project awaiting acceptance
- **WHEN** a project's fetched default-branch policy differs from its accepted content
- **THEN** `cy doctor` lists that project as awaiting acceptance

#### Scenario: Project never fetched
- **WHEN** a project in the owner config was never fetched
- **THEN** `cy doctor` lists it as `unresolved` and still exits 0
