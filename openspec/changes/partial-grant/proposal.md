# Proposal

## Why

A request names several capabilities, and the owner can only take all of them or none. After using the real apps he asked for partial permission: he picks what he finds necessary, and the rest counts as refused.

## What Changes

- **An approval may name the capabilities it allows** (`constraints.capabilities`), a signed subset of the request's exact strings. Without a list, all of them, as today.
- **The signed request says that a choice is possible** (`subject.partial`) and which capabilities come along with others and cannot be picked alone (`required`).
- **The grant is issued with the allowed ones only:** tokens, repositories, secrets and their variable names. A capability the approver refused is not given to the job's further requests by a rule alone.
- **BREAKING for such grants only:** a partial approval that leaves out a GitHub capability of a `user` mode grant is issued in `app-bot` mode, because GitHub cannot narrow the user token (design D4).
- **A choice is offered only when the box's App can give a part** (design D8); a grant that cannot be issued that way fails and never uses the user token.
- **The agent is told** what it got, what was refused, the note, and how to ask again. The audit log, the hub's grants and the activity say it too.
- **`cy approve <id> --only <capability>`** (repeatable), for the owner, and for an orchestrator on `word`.
- **`decided_at`** in a grant's snapshot.
- **Contract 1.11**, additions only, with vectors.
- Not in this change: the app screens, picking per repository or label with one word, a narrower form of one capability (`contents=read` for a requested `contents=write`), changing a grant after it was approved.

## Capabilities

### New Capabilities

- `partial-grant`: how an approval picks capabilities, what the grant then is, and how everyone is told.

### Modified Capabilities

None. `openspec/specs/` is empty; the rules this change builds on are in the unarchived changes `remote-approval` and `grant-scope`.

## Impact

- `crates/cylinder-approval`: `Constraints.capabilities`, `Subject.partial`, the check, vectors.
- `src/grant/`, `src/cache.rs`, `src/approval/`, `src/privileged/`, `src/cli.rs`, `src/state.rs` (one column `refused`).
- `crates/cylinder-hub`: grant fields, `features.partial`, the activity, development tools.
- `plugins/axi`, `docs/guide.md`, `SECURITY.md`, both contract files.
