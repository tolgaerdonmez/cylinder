# workspace Specification

## Purpose
Gives each active grant a private directory with everything a worker process needs to use its access - environment, `gh` shim, git hooks, lease - without ever putting a secret value in its environment.

## Requirements

### Requirement: Workspace layout
Issuing a grant SHALL create a `0700` workspace named after the grant under `$TMPDIR` on macOS or `$XDG_RUNTIME_DIR` on Linux, containing `env`, `bin/gh`, `hooks/` and `lease`. The workspace SHALL reference `cy` by a stable path (a profile path on `PATH` that resolves to the running binary when one exists), so it keeps working after a package upgrade. Its removal SHALL be a journaled effect undone when the grant ends.

#### Scenario: Layout and permissions
- **WHEN** a grant is issued
- **THEN** the workspace directory is mode `0700` and holds `env`, `bin/gh`, `hooks/prepare-commit-msg` and `lease`

#### Scenario: Survives an upgrade
- **WHEN** the stable `cy` path is repointed to a new binary after the workspace was created
- **THEN** the workspace's helper and shim still work

### Requirement: No secret values in the environment
The workspace `env` file and the environment `cy run` gives its child SHALL contain only paths and non-secret settings. Tokens SHALL reach git and `gh` only through the helper and the shim.

#### Scenario: Planted token absent
- **WHEN** a grant's token is minted and cached
- **THEN** neither the `env` file nor the environment of a `cy run` child contains it

### Requirement: The gh shim
`bin/gh` SHALL run the real `gh` (the first `gh` on `PATH` that is not a shim) with `GH_TOKEN` set from the shared token cache, overriding any keyring login. It SHALL resolve the owner from `-R`/`--repo`, an `api repos/<owner>/<repo>` path or the current repository's `origin` remote, refuse repositories outside the grant, and refuse a call whose owner it cannot resolve when the grant covers more than one owner.

#### Scenario: Token overrides keyring
- **WHEN** a worker runs `gh` through the shim
- **THEN** the real `gh` receives the grant's token in `GH_TOKEN`

#### Scenario: Ambiguous call
- **WHEN** a grant covers two owners and `gh api user` runs outside any repository
- **THEN** the shim refuses with a structured error

### Requirement: Agent named on every pull request
After a successful `gh pr create` or `gh pr edit` through the shim, cylinder SHALL append an `Agent: <job> (<harness>, <box>)` footer to the pull request body (once) and add the label `agent:<job>` through the API, whatever arguments the agent used.

#### Scenario: PR attribution
- **WHEN** a worker creates a pull request through the shim
- **THEN** the pull request body ends with the footer and has the `agent:<job>` label

### Requirement: Doctor warnings
`cy doctor` SHALL report `separation: none` on macOS unless a separate worker user or sandbox is detected, and SHALL warn that grants are not narrow while the owner's broad `gh` login answers `gh auth token`. Every grant result on macOS SHALL carry the separation warning.

#### Scenario: Broad gh login reachable
- **WHEN** `gh auth token` succeeds for the owner
- **THEN** `cy doctor` lists the warning
