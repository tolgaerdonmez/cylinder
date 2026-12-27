# cli-contract Specification

## Purpose
Makes every `cy` command predictable for agents and safe to show: typed results, stable error codes and exit codes, no prompts on agent paths, and no secret in any output.

## Requirements

### Requirement: Typed results and errors
Every command SHALL return typed data rendered as text or, with `--json`, as one JSON document on stdout. Errors SHALL carry a stable code, a message and a hint, rendered as `{"error": {"code", "message", "hint"}}` with `--json`. Exit codes SHALL be 0 ok, 1 error, 2 usage, 3 pending approval, 4 denied.

#### Scenario: Error shape
- **WHEN** `cy grant end g_missing --json` runs
- **THEN** stdout is `{"error": {"code": "grant.not_found", ...}}` and the exit code is 1

#### Scenario: Usage error
- **WHEN** an unknown flag is given
- **THEN** the exit code is 2

### Requirement: No prompts on agent paths
Orchestrator and job commands SHALL never prompt; a request needing an owner factor SHALL return `pending`. Only `cy approve` for a `strong` grant and `cy passphrase set` read from the terminal.

#### Scenario: Strong request without terminal
- **WHEN** an orchestrator requests a `strong` capability
- **THEN** the result is `pending` with exit code 3 and nothing waits for input

### Requirement: Redacted output
Everything `cy` writes to stdout and stderr, including error messages and panic messages, SHALL pass through a redactor that replaces every secret value the process handled.

#### Scenario: Planted secret
- **WHEN** a command handles a planted fake token and fails with an error that would include it
- **THEN** neither stdout nor stderr contains the token

### Requirement: No browser without a terminal
No command SHALL launch a browser unless stdin is a terminal and `--open` was given.

#### Scenario: Non-terminal open
- **WHEN** `cy github login --open` runs without a terminal
- **THEN** no browser program is started and the URL is printed

### Requirement: Token and secret handling
`cy token` SHALL refuse unless called with `--for-shim` by a workspace `gh` shim. Secret values SHALL be held in a type that implements neither `Debug` nor `Display`. Processes that handle root material or tokens SHALL set `RLIMIT_CORE` to 0.

#### Scenario: Direct cy token
- **WHEN** `cy token --grant <id>` is run from a shell
- **THEN** it is refused and prints no token

#### Scenario: Core dumps off
- **WHEN** the shim runs the real `gh`
- **THEN** that process has a core-file limit of 0
