# Implementation Plan

`contract-1.9.md` in this folder names every new field. This plan builds on `remote-approval`: its task 2.5 (child grants and their limits) must be merged before step 2, and its task 8.1 (a job's request on a `cy-priv` box) before step 3. Step 6 starts only after the owner answered design D6.

## Technical Decisions

### D1: Where the scope travels

- **Options considered**:
  - A new signed object next to the decision: a second signature and a second check for one word.
  - A field of the request that the agent sets: the owner could not choose.
  - `constraints.scope` in the decision.
- **Choice**: `constraints.scope`, an enum `Scope { Once, Job }` in `crates/cylinder-approval`.
- **Rationale**: design D1; `Constraints` already refuses unknown fields, which is the behaviour wanted from an old box (spec "An approval chooses the scope").

### D2: How the check knows what was offered

- **Options considered**:
  - The box checks the scope after `check_decision`, in `src/approval/apply.rs` only: the hub would accept a decision the box then refuses.
  - `check_decision` compares `constraints.scope` with the request's `subject.scopes`, which it already has.
- **Choice**: in `check_decision`, refusal `Constraints`.
- **Rationale**: box and hub share the check, so the device hears the refusal at once.

### D3: Storing scope and command

- **Options considered**:
  - Inside the grant's `request` JSON: that struct refuses unknown fields, so an older `cy` could no longer read the row.
  - Three columns on `grants`: `scope`, `command` (a JSON array), `run_started_at`.
- **Choice**: columns, added like `approved_until` (the column list in `src/state.rs`).
- **Rationale**: additive, readable by an older binary, and `run_started_at` must be set in the same transaction that starts the run.

### D4: "One run" and "tokens only while it runs"

- **Options considered**:
  - A new one-time credential that `cy run` passes to its child: a second secret to guard, and git and `gh` would need to learn it.
  - The run lock that exists: `run_started_at IS NULL` is updated to now when the run starts; a mint for a `once` grant tries the lock without waiting and refuses when nobody holds it.
- **Choice**: the run lock and `run_started_at`.
- **Rationale**: spec "A grant for one run is used once and ends with it"; the cleanup of a dead wrapper already works on this lock.

### D5: Serving an extension

- **Options considered**:
  - Copy the child's capabilities into the parent at approval: the parent's record changes (design D3 forbids it).
  - The job switches to the child's workspace: the agent has to change how it works.
  - One function `grant::covering(journal, grant, owner, repo)` that returns the newest active `job` child covering the repository, else the grant; the three mint call sites use it.
- **Choice**: `grant::covering`.
- **Rationale**: spec "An extension is served through the job's own lease"; the token cache is already keyed by grant and owner, so the child's tokens stay apart.

### D6: The command given to `cy run`

- **Options considered**:
  - Always take the command from the caller and only audit it.
  - For a `once` grant with a stored command, take it from the grant; refuse a different one before the run is marked as started.
- **Choice**: from the grant.
- **Rationale**: spec "The run of a grant for one run is the named command". The caller may repeat the same command, so a script that always passes one keeps working.

### D7: What switches the quote off

- **Options considered**:
  - A setting in `cylinder.toml`: on a Mac an agent can write it; on a box it needs a config change per box.
  - The box holds a roster (`approval::enabled`).
- **Choice**: the roster.
- **Rationale**: spec `owner-word`; a roster is owner-signed, and it is already what turns approvals on.

## File / Module Layout

- `crates/cylinder-approval/src/decision.rs` (modified): `Scope`, `Constraints.scope`.
- `crates/cylinder-approval/src/request.rs` (modified): `Subject.command`, `Subject.scopes`, `Subject.once_ttl_ms`, the command limits.
- `crates/cylinder-approval/src/check.rs` (modified): the scope check.
- `crates/cylinder-approval/vectors/v1/request-grant-job.json`, `decision-approve-scope.json` (new), `negative.json` (modified).
- `src/state.rs` (modified): three columns.
- `src/config.rs` (modified): `[grants] once_ttl`.
- `src/grant/scope.rs` (new): `covering`, the rules of a `once` grant (start, running, cap), command validation.
- `src/grant/mod.rs` (modified): load and store the columns, the command on a child request, the result's `scope`, `command` and help lines.
- `src/grant/approve.rs` (modified): `Applied.scope`, the default, the cap, the terminal question, the prompt text; step 6: quote off, passphrase for `word`.
- `src/approval/request.rs`, `src/approval/apply.rs`, `src/approval/owner.rs` (modified): the request fields, passing the scope, the owner-key decision with a scope.
- `src/commands/run.rs`, `src/commands/credential.rs`, `src/commands/gh.rs` (modified): the `once` rules and `covering`.
- `src/privileged/request.rs`, `src/privileged/server.rs`, `src/privileged/approvals.rs` (modified): `Op::Request.command`, `Op::Approve.scope`, the same rules in `run` and `mint`.
- `src/cli.rs` (modified): `cy grant … -- <command>`, `cy approve --scope`.
- `crates/cylinder-hub/src/grants.rs`, `api_client.rs`, `dev/box_.rs`, `dev/device.rs` (modified): `scope`, `command`, `features.scope`, the development tools.
- `plugins/axi/src/commands.rs` and the skill text (modified).
- `docs/guide.md`, `SECURITY.md`, `docs/approval-contract.md`, `openspec/changes/remote-approval/contract.md` (modified).

## Data & Migrations

`grants` gains `scope TEXT`, `command TEXT`, `run_started_at INTEGER`, all nullable, added on open like the other added columns. No backfill: existing grants have no scope and behave as before. Rollback: an older binary ignores the columns; a `once` grant issued meanwhile would then live like any child, so end such grants before going back.

## Build Steps

1. **Objects** (`crates/cylinder-approval`): the types, the check, the vectors. Done when the crate's tests pass with the new vectors.
2. **Grant core** (`src/grant/`, `src/state.rs`, `src/config.rs`, `src/commands/`, `src/cli.rs`): command on a child request, scope at approval, the `once` rules, `covering`, results. Done when the named tests in `tests/grants.rs` pass.
3. **Box side and `cy-priv`** (`src/approval/`, `src/privileged/`): request fields, scope from a decision, the operations. Done when the named tests in `tests/approvals.rs` and `tests/priv.rs` pass and the VM test passes in CI.
4. **Hub** (`crates/cylinder-hub`): grant fields, `features.scope`, development tools. Done when the named hub tests pass. Can run next to step 2.
5. **`cy axi`, docs, contract**: the wrapper, the guide, the limits in `SECURITY.md`, contract 1.9 applied. Done when `tests/axi.rs` passes and the two contract files are identical.
6. **Approval levels** (`src/grant/`, `src/kernel/`, `src/policy.rs`, `src/privileged/`, `src/cli.rs`, `plugins/axi`, the hub's levels, docs): the orchestrator's own decision, the owner's path for `word`, the two table changes. Done when the named tests pass.

## Test Plan

Unit, `crates/cylinder-approval` (in `src/check.rs`, `src/decision.rs`, `tests/vectors.rs`):

- `a_scope_round_trips`, `positive_cases` with the new vectors → the shapes of contract 1.9.
- `a_scope_the_request_did_not_offer_is_refused`, `an_unknown_scope_is_refused`, `negative_cases` → "A scope the request did not offer".

Integration, `tests/grants.rs`:

- `a_named_command_is_stored` → "A named command is in the signed request" (the stored half).
- `a_command_with_a_line_break_is_refused` → "A command with a line break".
- `cy_approve_takes_the_scope` → "Extended from a terminal".
- `cy_approve_without_a_terminal_takes_once` → "No terminal and no flag".
- `a_once_grant_runs_once` → "A second run".
- `a_once_grant_ends_with_its_run` → "The run exits".
- `a_once_grant_mints_only_while_it_runs` → "No token outside the run".
- `a_once_grant_is_capped` → "A long request is capped".
- `a_once_grant_runs_the_named_command` → "The named command runs".
- `another_command_is_refused` → "Another command".
- `an_extension_is_served_through_the_parents_lease` → "The job reaches the new repository with its own lease".
- `an_extension_leaves_the_parent_unchanged` → "The parent stays as it was approved".
- `a_once_child_is_not_an_extension` → "A grant for one run is not an extension".
- `the_result_says_how_to_run_a_once_grant` → "The result says how to use a grant for one run".

Integration, `tests/approvals.rs`:

- `a_child_request_carries_command_and_scopes` → "A named command is in the signed request", "A child request offers both".
- `a_first_grant_offers_no_scopes` → "A first grant offers none".
- `a_device_extends_the_job` → "Approved until the job ends".
- `a_device_approval_without_a_scope_is_for_one_run` → "Approved without a scope".
- `a_scope_that_was_not_offered_stays_pending` → "A scope the request did not offer".

Integration, `tests/priv.rs`: `a_worker_names_a_command`, `a_worker_cannot_run_a_once_grant_twice`, `a_once_grant_mints_nothing_before_its_run`, `a_worker_mints_for_an_extension_with_its_own_lease` → the same scenarios through `cy-priv`.

Hub, `crates/cylinder-hub/tests/grants.rs` and `tests/dev.rs`: `a_grant_reports_its_scope` → "The hub lists the scope"; `info_names_the_scope_feature`; `dev_device_decides_with_a_scope`.

`tests/axi.rs`: `request_passes_the_command`.

End to end, `nix/tests/linux-priv.nix` (CI): a worker asks with a command, a device approves for one run, the run pushes, a second run is refused; a second request is approved until the job ends and the worker's own lease reaches the repository.

Step 6:

- `tests/grants.rs`: `an_orchestrator_approves_a_word_grant_in_its_own_name` → "Approved by an orchestrator", "No reason", "Nobody to ask"; `an_orchestrator_denies_in_its_own_name` → "Denied by an orchestrator"; `quote_is_recorded_as_the_orchestrators` → "A script with the old flag"; `strong_request_stays_pending_without_a_terminal_and_checks_the_passphrase` → "A reason for a strong grant"; `job_requests_use_the_job_table` → "A job approves its own request".
- `tests/owner_presence.rs`: `the_owner_decides_a_word_grant_too` → "The owner at the box"; `a_reason_is_not_enough_for_strong`.
- `tests/approvals.rs`: `an_orchestrators_approval_closes_the_request` → "The request at the hub".
- `tests/priv.rs`: `an_orchestrator_decides_word_and_never_strong` (with and without a roster), `a_worker_cannot_approve_or_deny`.
- `tests/policy.rs`: `orchestrator_defaults` → "A workflow change", "A secret outside the agents' folder".
- `crates/cylinder-hub/tests/feed.rs`: `an_orchestrators_decisions_are_notable`.

## Verification

- `cargo test -p cylinder-approval`: green, with the two new vector files.
- `cargo test --test grants`, `--test approvals`, `--test priv`, `--test axi` and `cargo test -p cylinder-hub`, each with the test names above as filters on a Mac: green.
- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: no output.
- CI: the full suite and the NixOS VM test are green.
- `diff openspec/changes/remote-approval/contract.md docs/approval-contract.md`: no output, both at 1.9.
- `openspec validate grant-scope --strict`: valid.
- By hand, with `cy-hub serve --dev`: a development box asks with a command, the development device approves once and then with `job`; `GET /v1/grants` shows both with their scope.
