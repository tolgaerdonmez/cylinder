# Spec Delta

## Purpose

A durable effect journal that lets resources acquired by one `cy` process (tokens, workspaces) be undone later, in reverse order, by any other `cy` process, surviving crashes and reboots, without trusting journal contents as instructions.

## ADDED Requirements

### Requirement: Durable fibers and two-phase effects
The journal SHALL record durable fibers (an id, a kind, a record and an optional expiry) and, for each fiber, an ordered list of effects. An effect SHALL be journaled in two phases: an intent row, durably written before the side effect starts, and a commit that attaches the side effect's handle. Writing either phase SHALL fail the operation if it cannot be written.

#### Scenario: Intent before effect
- **WHEN** a process journals an intent and the intent cannot be written
- **THEN** the call fails and the caller does not run the side effect

#### Scenario: Commit attaches the handle
- **WHEN** the side effect succeeds and the caller commits with its handle
- **THEN** the effect is open and a later disposal passes that handle to the compensator

### Requirement: Process exit detaches
Ending a process, dropping a durable fiber handle or unloading the plugin that created an effect SHALL NOT dispose durable effects. Only an explicit end, expiry or rollback SHALL dispose them.

#### Scenario: Exit leaves effects live
- **WHEN** process A opens a fiber, journals and commits an effect, and exits with status 0
- **THEN** the resource the effect created still exists and its row is still open

#### Scenario: Plugin unload leaves effects live
- **WHEN** the plugin that registered a compensator is disposed
- **THEN** the journal rows of its effects stay open

### Requirement: Disposal by any process
Disposing a fiber SHALL run the compensator of each of its effects in reverse order, one at a time, from whichever process disposes it. A compensator SHALL receive only the validated payload, the commit handle if any, the fiber's record and the host's fixed roots. A disposed effect SHALL have its payload and handle erased from the journal.

#### Scenario: A issues, B ends
- **WHEN** process A issues a fiber with two effects and exits, and process B disposes the fiber
- **THEN** B runs the compensators in reverse order, both resources are gone, and the fiber is disposed

#### Scenario: Payload erased
- **WHEN** an effect is disposed
- **THEN** its stored payload and handle are no longer in the database

### Requirement: Failed and concurrent disposal
A failing compensator SHALL leave its effect failed and retryable while the remaining effects are still disposed. Disposal SHALL claim rows atomically so that two concurrent disposers compensate each effect once.

#### Scenario: Failure is retryable
- **WHEN** a compensator fails once and garbage collection runs later
- **THEN** the effect is failed after the first disposal and disposed after garbage collection

#### Scenario: Concurrent disposal compensates once
- **WHEN** two processes dispose the same fiber at the same time
- **THEN** each compensator ran once in total

### Requirement: Crash recovery by garbage collection
Garbage collection SHALL compensate intents whose writer did not commit within the intent lease, retry effects left disposing or failed after their claim lease, finish fibers left disposing, and dispose fibers past their expiry. `cy gc` SHALL run this for the cylinder state directory.

#### Scenario: Crash between intent and commit
- **WHEN** a process journals an intent, performs the side effect and is killed before committing
- **THEN** a later garbage collection runs the compensator with no handle and the resource is gone

#### Scenario: Crash during disposal
- **WHEN** a process is killed while a fiber is disposing
- **THEN** a later garbage collection finishes the disposal

#### Scenario: Expired fiber
- **WHEN** a fiber's expiry has passed
- **THEN** garbage collection disposes it

### Requirement: Versioned payloads
Each effect kind SHALL declare a version and a payload type. The journal SHALL validate a payload against its kind when it is written and again before a compensator sees it, upgrading an older version through the kind's upgrade step and refusing a newer one.

#### Scenario: Old payload version upgraded
- **WHEN** a row was written with version 1 of a kind whose current version is 2
- **THEN** the compensator receives the payload converted by the kind's upgrade step

#### Scenario: Newer payload version refused
- **WHEN** a row claims a version newer than the kind's current version
- **THEN** the row is refused and no compensator runs

### Requirement: Payloads carry no filesystem targets
A payload, handle or fiber record string that is an absolute path, starts with `~`, contains `$` or a `..` path segment SHALL be refused. A refused row SHALL never reach a compensator and SHALL be reported by diagnostics. Its fiber SHALL NOT count as disposed while the row is refused; every later disposal SHALL check the row again, so that a version that accepts it finishes.

#### Scenario: Forged row with a home path
- **WHEN** an effect row is inserted directly into the database with a payload naming `$HOME/.ssh` or `/Users/someone`
- **THEN** garbage collection and disposal refuse that row, no compensator runs for it, and diagnostics report it as refused

### Requirement: Row authentication
When the host configures a row-authentication key, every fiber and effect row SHALL carry an authentication tag over its identity, kind, version, payload and handle, and a row whose tag is missing or does not verify SHALL be refused.

#### Scenario: Forged row under row authentication
- **WHEN** the host configured a row-authentication key and a row is inserted without a valid tag
- **THEN** that row is refused and reported

### Requirement: Diagnostics and `cy doctor`
Diagnostics SHALL report every live effect whose kind has no registered compensator, every refused row with its reason, every failed effect with its last error, and the audit chain status, without payloads or handles. A missing compensator SHALL never cause a row to be dropped. `cy doctor` SHALL print this report as text or, with `--json`, as JSON, and exit 1 when it reports a problem.

#### Scenario: Missing compensator reported
- **WHEN** the database holds an open effect of a kind no loaded plugin registers
- **THEN** `cy doctor --json` lists that effect under missing compensators, exits 1, and the row is still open afterwards
