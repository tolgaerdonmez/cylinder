# Implementation Plan

## Technical Decisions

### D1: Where the rules live

- **Options considered**: in `src/grant/`, with the hub trusting the box; or in `crates/cylinder-approval`, used by hub, box, command line and vectors.
- **Choice**: `crates/cylinder-approval/src/partial.rs` with `required`, `offer`, `complete` and `check`.
- **Rationale**: one rule for every place that has to agree on it.

### D2: Storing the refused part

- **Options considered**: a field in the `request` JSON (that struct refuses unknown fields, so an older `cy` could not read the row); a column.
- **Choice**: column `refused`, a JSON array of capabilities, `NULL` when nothing was refused.

### D3: Tokens for one repository

- **Options considered**: a cache entry per account with the common permissions only; an entry per account and repository.
- **Choice**: `cache::token` takes the repository of the call. For a grant with refused capabilities the entry is per account and repository.
- **Rationale**: design D5; other grants keep their entries and their number of tokens.

## Files

- `crates/cylinder-approval/src/partial.rs` (new), `decision.rs`, `request.rs`, `check.rs`, `tests/generate.rs`, `vectors/v1/`.
- `src/grant/partial.rs` (new): narrowing a stored request, what was refused to a job, texts.
- `src/grant/mod.rs`, `approve.rs`, `child.rs`, `src/state.rs`, `src/cache.rs`, `src/commands/`, `src/cli.rs`.
- `src/approval/request.rs`, `apply.rs`, `owner.rs`, `sync.rs`; `src/privileged/request.rs`, `server.rs`.
- `crates/cylinder-hub/src/grants.rs`, `feed.rs`, `api_client.rs`, `dev/`.
- `plugins/axi/src/commands.rs`, `text.rs`; docs.

## Build Steps

1. Contract and this plan.
2. Objects, check and vectors.
3. Grant core, tokens, command line, `cy-priv`.
4. Hub and development tools.
5. `cy axi`, guide, `SECURITY.md`.

## Test Plan

- `crates/cylinder-approval`: unit tests of `partial.rs`; `positive_cases` and `negative_cases` with `request-grant-partial.json`, `decision-approve-partial.json` and the new negative cases.
- `tests/grants.rs`: narrowing, refusals, the orchestrator, asking again as a job, `once`, resume, the texts.
- `tests/github.rs`: the mode, permissions per repository, a repository that is not the grant's any more.
- `tests/secret_delivery.rs`: a refused key has neither file nor variable.
- `tests/approvals.rs`: a device's subset, a widening list, a forged one, a replay, a request without the offer, the owner key.
- `tests/priv.rs`: `--only` through `cy-priv`, minting for what was left out.
- `crates/cylinder-hub/tests`: `features.partial`, `refused`, `decided_at`, the activity, the development tools.
- `tests/axi.rs`: what the agent is told.

## Verification

- The named tests, `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`.
- `diff openspec/changes/remote-approval/contract.md docs/approval-contract.md`: no output, both at 1.11.
- `openspec validate partial-grant --strict`.
- CI: the full suite and the NixOS VM test.
