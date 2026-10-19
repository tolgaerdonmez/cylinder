# Spec Delta

## Purpose

Gives the generic runtime named child scopes with their own lifetime and per-scope configuration, so an application can run plugins per project or per grant and tear them down as a unit.

## ADDED Requirements

### Requirement: Owned child scopes
The runtime SHALL let a context open a named child scope that isolates a given set of service names and owns a fiber named after the scope. Plugins loaded and services provided through the scope's context SHALL belong to that fiber. Disposing the scope SHALL tear down everything it owns in reverse order, and disposing the parent SHALL dispose the scope.

#### Scenario: Disposing a scope
- **WHEN** a plugin is loaded in a scope and the scope is disposed
- **THEN** the plugin is disposed, its isolated services are gone and services outside the scope are untouched

#### Scenario: Sibling scopes are isolated
- **WHEN** two sibling scopes each provide an isolated service under the same name
- **THEN** each scope sees its own value and the parent sees neither

### Requirement: Intercept
The runtime SHALL let a context derive a child context that overrides configuration for a named plugin. Plugins loaded from configuration through that context, or its descendants, SHALL receive their configuration merged with the overrides (innermost wins) and validated as a whole; a validation error caused by an override SHALL name the intercept. `intercept` SHALL only touch a plugin's `config`, never whether it is enabled.

#### Scenario: Scoped config override
- **WHEN** a plugin is configured with `greeting = "hi"` and loaded through a context intercepting it with `greeting = "hey"`
- **THEN** the plugin receives `greeting = "hey"` and a plugin loaded through the parent receives `"hi"`

#### Scenario: Invalid override
- **WHEN** the intercept sets a field to the wrong type
- **THEN** loading fails with an error that names the intercept and the field

### Requirement: Project scopes
`cy` SHALL make each policy decision for a project inside a scope named `project <owner/repo>` that isolates the `project` service, which SHALL describe that project (name, resolved commit, policy state). The `policy` service SHALL stay shared with the root scope, so a policy provider the owner installed keeps applying to project decisions.

#### Scenario: Two projects
- **WHEN** scopes are open for `acme/a` and `acme/b`
- **THEN** each scope's `project` service names its own project and decisions use that project's rules
