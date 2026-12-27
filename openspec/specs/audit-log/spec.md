# audit-log Specification

## Purpose
An append-only, hash-chained audit log that is part of every recorded operation's transaction, so an operation that cannot be audited does not happen, and every record names the plugin that caused it.

## Requirements

### Requirement: In-transaction audit
Every journal transition (fiber opened, intent, commit, dispose claimed, effect disposed or failed, fiber disposed) and every host operation that records audit SHALL append its audit record inside the same database transaction as the operation. If the append fails, the operation SHALL fail and leave no partial state.

#### Scenario: Audit failure fails the operation
- **WHEN** appending the audit record of an intent fails
- **THEN** the intent call fails and no intent row exists

#### Scenario: Full disk fails the operation
- **WHEN** the database cannot grow and an intent is journaled
- **THEN** the intent call fails, the side effect is not started, and the database holds neither the intent nor its audit record

### Requirement: Attribution
Every audit record SHALL name the plugin that caused it, an action, a subject and structured data.

#### Scenario: Record names the plugin
- **WHEN** plugin `alpha` opens a durable fiber through its context
- **THEN** the audit record of that operation names `alpha`

### Requirement: Append-only hash chain
Each audit record SHALL carry the hash of the previous record and its own hash over its sequence number, time, plugin, action, subject, data and the previous hash. Updating or deleting an audit record through the database SHALL be refused. Verification SHALL recompute the chain and report the first record where it breaks.

#### Scenario: Tamper breaks the chain
- **WHEN** a stored audit record's data is changed after the update guard is removed
- **THEN** verification fails and names that record's sequence number

#### Scenario: Update is refused
- **WHEN** a process issues an UPDATE or DELETE on the audit table
- **THEN** the database refuses it
