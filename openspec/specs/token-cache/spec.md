# token-cache Specification

## Purpose
Lets many short-lived helper and shim processes share one set of tokens without a daemon, without torn reads and without wasting or double-spending single-use refresh tokens.

## Requirements

### Requirement: Shared, locked, atomic cache
The credential helper and the `gh` shim SHALL read tokens from one per-grant cache. A token SHALL be written under an exclusive file lock, to a temporary file that is renamed into place, so a reader sees either the old or the new entry. At most one mint per grant SHALL be in flight; a process that waited for the lock SHALL use the token the lock holder wrote.

#### Scenario: Twenty parallel gets at the expiry edge
- **WHEN** 20 helper processes ask for a token while the cached one has less than 10 minutes left
- **THEN** exactly one token is minted and every process gets a complete token

### Requirement: Single-use refresh under concurrency
User-token refresh SHALL happen under a box-wide lock: the lock holder re-reads the stored token, refreshes only if it is still near expiry, and persists the rotated refresh token before any process uses the new access token.

#### Scenario: Parallel refresh
- **WHEN** 20 processes need the user token while it is near expiry
- **THEN** GitHub receives exactly one refresh request and every process gets the new token

### Requirement: Disposal claimed once
Two concurrent `cy gc` runs SHALL dispose an expired grant exactly once.

#### Scenario: Parallel gc
- **WHEN** two `cy gc` processes run at once on an expired grant
- **THEN** its compensators run once and both succeed
