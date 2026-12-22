# Implementation Plan

`contract.md` in this folder (version 1.3) is normative for every field name, encoding, path and error code. Where this plan and the contract differ, the contract wins and this plan is fixed.

## Technical Decisions

### D1: P-256 library

- **Options considered**:
  - `p256` (RustCrypto, `ecdsa` feature): pure Rust, same family as `ed25519-dalek` and `sha2` already used; reads X9.63 points and raw `r || s` signatures directly.
  - `aws-lc-rs` (already built for `jsonwebtoken`): no new crate to audit, but a C library in the path that checks approvals and a less direct API for raw keys.
- **Choice**: `p256`, used only in `crates/cylinder-approval`.
- **Rationale**: spec `approval-objects` (device signatures in CryptoKit's raw formats). CryptoKit does not normalize `s`, so verification must accept both forms: a vector with a non-normalized `s` is part of `decision-approve.json`, and if the library refuses it, the code normalizes `s` before verifying.

### D2: Where the object code lives

- **Options considered**:
  - A module in the root crate.
  - A new crate `crates/cylinder-approval` with no I/O, used by `cy`, `cy-priv` and `cy-hub`.
- **Choice**: the new crate.
- **Rationale**: design D1 and D3: the hub must share types and checks with boxes without linking cylinder; the vectors live next to the code that produces them.

### D3: Hub as its own crate and binary, on axum

- **Options considered**:
  - A `cy hub serve` subcommand: one binary, but an HTTP server inside the Keychain-trusted `cy`.
  - `crates/cylinder-hub` with binary `cy-hub`, on `axum` (tokio is already a dependency; server-sent events are built in).
  - The same on bare `hyper`: fewer crates, much more hand-written routing and streaming.
- **Choice**: `crates/cylinder-hub`, `axum`.
- **Rationale**: design D3; the crate depends on `cylinder-approval` only, never on the root crate.

### D4: Request bytes are stored as written

- **Options considered**:
  - Store fields and rebuild the JSON when needed.
  - Store the exact signed bytes (BLOB), the signature and the digest; parse for display.
- **Choice**: exact bytes.
- **Rationale**: spec "A pending grant has a signed request": signature and digest cover the bytes serialized once.

### D5: Where a box keeps its approval key and roster

- **Options considered**:
  - In the Keychain root on macOS (payload version bump, a Keychain read on every sync).
  - Files in the state directory: `approval.key` (`0600`) and `roster.json`; on a `cy-priv` box these are the cylinder user's files.
- **Choice**: files.
- **Rationale**: on a `cy-priv` box this is real protection; on a Mac today nothing in the state directory is protected anyway (design D10), and the "Mac as a box" change moves the whole directory at once. Access goes through one module (`src/approval/store.rs`) so the place can change.

### D6: Carrier and breaker

- **Options considered**:
  - `cy-priv` talks to the hub itself.
  - The unprivileged `cy` carries; the box side only builds a signed body and takes an answer.
- **Choice**: the second. `reqwest` with a connect timeout of 1 s and a total of 2 s (wait calls: wait + 5 s). After a failure `approval.hub_down_until` (five minutes ahead) is stored; syncs that carry no pending request and no wait are skipped until then.
- **Rationale**: spec "The hub never blocks cylinder" and "Boxes sync in one signed call"; keeps network parsing out of the privileged process.

### D7: When a box syncs

- **Options considered**:
  - Only on explicit `cy approvals sync`.
  - After every command that changes a grant (request, approve, deny, resume, end), inside `cy grant wait`, in `maintain`, plus a timer on NixOS and the hub's trigger on its own machine.
- **Choice**: the second. Never from `git-credential`, `gh-shim`, `token`, `git-hook` or `exec`.
- **Rationale**: specs "The hub never blocks cylinder", "Boxes report what happened", "A grant can be ended from a device".

### D8: `cy grant wait`

- **Options considered**:
  - Poll the database every second.
  - Loop: sweep, read the grant, sync with a 25-second wait on the request; when the hub is away, read the grant every 2 seconds and try the hub again every 30.
- **Choice**: the loop. Exit codes: 0 issued, 4 denied, 3 timeout, 1 with `grant.expired` or `grant.withdrawn`.
- **Rationale**: spec "An agent can wait for the answer".

### D9: Schema changes

- **Options considered**:
  - A migration framework.
  - Additive: new nullable columns added when missing (`PRAGMA table_info`), new tables with `CREATE TABLE IF NOT EXISTS`, in `src/state.rs`.
- **Choice**: additive.
- **Rationale**: matches how the state is created today; an older `cy` ignores the new columns.

### D10: Owner-key decisions from `cy approve` and `cy deny`

- **Options considered**:
  - Keep writing the factor name after a presence prompt.
  - On a machine whose Keychain root holds the owner key: prompt, sign a decision with the owner key, apply it through `approval::apply`; elsewhere keep the passphrase path.
- **Choice**: the second.
- **Rationale**: spec "The owner key can sign a decision"; design D5. When the grant has no stored request (box without a roster) the old path is used.

### D11: `cy-priv` operations and roles

- **Options considered**:
  - One `approvals-sync` operation that does the network call.
  - `request`, `wait-state`, `deny`, `sync-out`, `sync-in`, and the signed action `approvals`; a new role `syncer` (may call only `sync-out` and `sync-in`) for the timer's user; handlers in a new file.
- **Choice**: the second, with handlers in `src/privileged/approvals.rs` so that `request.rs` and `server.rs` only gain variants and dispatch arms.
- **Rationale**: D6; keeps the overlap with the later "Mac as a box" change small.

### D12: Feed rollups

- **Options considered**:
  - Materialize rollups when records arrive.
  - Compute them at query time (`GROUP BY box, hour, action, decided_by, profile`) over an indexed table that holds at most 90 days.
- **Choice**: query time.
- **Rationale**: tens of thousands of rows; one less thing to keep consistent.

### D13: Live updates

- **Options considered**:
  - Long-poll only.
  - An `events` table (the `seq` counter) plus a tokio broadcast channel; server-sent events replay from the table, then follow the channel; the summary call waits on the same channel.
- **Choice**: the second.
- **Rationale**: spec "Clients get live updates without gaps".

### D14: The hub's trigger for its local box

- **Options considered**:
  - Link cylinder and call it.
  - Run `cy approvals sync` as a child process (`--cy <path>`, default: `cy` next to `cy-hub`, else from `PATH`), at most one at a time, when a decision or command for `--local-box` arrives and every 60 seconds.
- **Choice**: the child process.
- **Rationale**: design D3; the hub never applies anything.

### D15: Pairing words

- **Options considered**:
  - Our own word list.
  - The BIP-39 English list (2048 words, widely available in Swift and Rust), embedded as a text file.
- **Choice**: BIP-39 English, six words (66 bits).
- **Rationale**: contract 5.3; a same-user attacker can grind short codes.
- **How they are compared**: the prompt is a question. It comes up to three times, and only one set of words is the device's, never the first. In the first real try a prompt with the right words was confirmed within three seconds, without a look at the device.
  - Not a dialog of cy's own: a program of the same user can click it. No program can answer the macOS prompt.
  - Not the right words in the terminal as well: the owner would compare the Mac with itself.
  - What is left: cancelling once and then guessing is right half the time.

### D16: Hub settings

- **Options considered**:
  - A section in `cylinder.toml`.
  - Flags on `cy-hub serve` (`--listen`, `--socket`, `--dir`, `--owner-key`, `--local-box`, `--cy`, `--on-pending`, `--dev`) and nothing in cylinder's config.
- **Choice**: flags.
- **Rationale**: the hub is not part of cylinder's trusted config; the box reads the hub address from the roster.

## File / Module Layout

Each piece owns its files. **Do not edit a file another piece owns**; shared edits happen in piece E.

**Piece A: objects** (`crates/cylinder-approval/`, all new)

- `Cargo.toml`, `src/lib.rs`
- `src/keys.rs`: key strings, fingerprints, P-256 and ed25519 verification.
- `src/signed.rs`: `Signed { body_b64, sig, key }`, signing bytes, domains.
- `src/request.rs`, `src/decision.rs`, `src/command.rs`, `src/roster.rs`: the bodies, `deny_unknown_fields` where the spec says so.
- `src/check.rs`: `check_decision`, `check_command`, `accept_roster`, each returning a typed refusal reason.
- `src/pairing.rs`: claim bytes, MAC, words; `words.txt`.
- `src/hubauth.rs`: the client auth string and the box sync body.
- `src/soft.rs`: software P-256 and ed25519 signers (feature `soft`), for tests and the development tools.
- `vectors/v1/*.json`, `tests/vectors.rs`.
- Root `Cargo.toml` (modified): adds both new workspace members (`crates/cylinder-approval`, `crates/cylinder-hub`) so no other piece edits that line.

**Piece B: grant coordination** (root crate)

- `src/grant/mod.rs` (modified): `sweep` (pending and approved expiry), explanation, child limits, cap and cascade, `deny`, `withdraw` reporting, stored prompt, pending result fields.
- `src/grant/approve.rs` (modified): `apply_factor` (shared by quote, factor and decision paths), note, shortened lifetime.
- `src/grant/wait.rs` (new): the wait loop against a `Syncer` trait (a no-op syncer until piece E).
- `src/kernel/mod.rs` (modified): `word` accepts a factor.
- `src/kernel/prompt.rs` (modified): `access`, `severity`, risk `level` (additive fields), a plain `text` per capability.
- `src/state.rs` (modified): new grant columns.
- `src/config.rs` (modified): `[grants] approved_ttl`.
- `tests/grants.rs`, `tests/kernel.rs`, `tests/prompt.rs` (modified).

**Piece C: hub** (`crates/cylinder-hub/`, all new)

- C1: `src/main.rs`, `src/serve.rs`, `src/store.rs` (SQLite), `src/auth.rs` (device and box calls, nonces), `src/api_box.rs` (sync, roster, pairings), `src/api_client.rs` (info, pair, summary, requests, decision, commands, roster, devices, push stub), `src/events.rs`, `src/local.rs` (the `cy approvals sync` trigger), `src/hook.rs`.
- C2: `src/feed.rs` (levels, rollups, stats), `src/grants.rs`, `src/dev/box_.rs`, `src/dev/device.rs`, `src/dev/mod.rs`, `tests/*.rs`.

**Piece D: box side** (root crate, new files only)

- `src/approval/mod.rs`, `src/approval/store.rs` (key, roster, tables), `src/approval/request.rs` (build and sign from a grant and its prompt), `src/approval/apply.rs` (decisions and commands, calling piece B's functions), `src/approval/sync.rs` (build a body, take an answer), `src/approval/carrier.rs`, `src/approval/owner.rs` (roster signing, pairing, enable-box).
- `src/approvals_cli.rs` (`cy approvals …`), `src/device_cli.rs` (`cy device …`).
- `tests/approvals.rs`, `tests/devices.rs`.

**Piece E: wiring** (root crate; runs alone on these files)

- `src/cli.rs`, `src/lib.rs`, `src/app.rs` (modified): commands, sync after grant commands, `maintain`.
- `src/grant/mod.rs` (modified, small): the call that stores the request in the pending transaction; `src/grant/approve.rs`: owner-key decisions.
- `src/commands/policy.rs`, `src/commands/k8s.rs` (modified): `approval.waiting`.
- `Cargo.toml` (modified): dependency on `cylinder-approval`; dev-dependency on `cylinder-hub`.
- `tests/approval_flow.rs` (new): `cy` against an in-process hub and a software device.

**Piece F: `cy-priv` and NixOS** (touches what a later "Mac as a box" change also touches)

- `src/privileged/approvals.rs` (new): handlers.
- `src/privileged/request.rs`, `server.rs`, `client.rs`, `signed.rs`, `mod.rs` (modified): variants, dispatch arms, the `approvals` signed action, the `syncer` role.
- `nix/module.nix` (modified): user `cylinder-sync`, service and one-minute timer; `nix/tests/linux-priv.nix` (modified).
- `tests/priv.rs`, `tests/remote_boxes.rs` (modified).

**Piece G: axi**: `plugins/axi/src/cli.rs`, `commands.rs`, `cy.rs`, `text.rs`, the skill text, `tests/axi.rs` (modified).

**Piece H: docs and packaging**: `README.md`, `SECURITY.md`, `docs/guide.md` (modified), `docs/approval-contract.md` (new, a copy of `contract.md`), `nix/package.nix` (modified: build and install `cy-hub`).

**Files a later "Mac as a box" change will also touch**: everything under `src/privileged/`, `src/grant/approve.rs` (quotes refused on a separated Mac, approve as an owner-signed action), `src/state.rs` (paths), `src/cli.rs` (routing through `cy-priv` on macOS), `nix/` (a darwin module). Rule: pieces B, E and F land first; that change then rebases. It should not start on those files while B, E or F are open. Pieces A, C, D (except `apply.rs` call sites), G are not affected.

### Seams between pieces (fixed here so pieces can run at the same time)

Piece B exports, piece D and E call:

```rust
// src/grant/mod.rs
pub fn sweep(app: &App) -> CyResult<Vec<String>>;                       // ids newly expired
pub fn deny(app: &App, id: &str, by: DecidedBy, note: Option<&str>) -> CyResult<Report>;
pub fn stored_prompt(grant: &Grant) -> Option<StoredPrompt>;            // capabilities, risk, explanation
pub fn observed(app: &App, caller: Option<&Caller>) -> Option<Observed>;
// src/grant/approve.rs
pub struct Applied { pub factor: String, pub decided_by: DecidedBy, pub device: Option<String>,
                     pub max_ttl_ms: Option<i64>, pub note: Option<String>, pub audit: serde_json::Value }
pub fn apply_factor(app: &App, id: &str, applied: Applied) -> CyResult<Report>;   // the one approve transaction
// src/grant/wait.rs
pub trait Syncer { fn sync(&self, wait_on: Option<(&str, u32)>) -> CyResult<bool>; }  // false: hub away
pub async fn wait(app: &App, id: &str, timeout_ms: i64, syncer: &dyn Syncer) -> CyResult<Report>;
```

Piece D exports, pieces E and F call:

```rust
// src/approval/mod.rs
pub fn enabled(app: &App) -> CyResult<bool>;                            // a roster exists
pub fn on_pending(tx: &Tx, app: &App, grant: &Grant, prompt: &StoredPrompt, observed: Option<Observed>) -> CyResult<String>; // request id
pub fn on_local_resolution(tx: &Tx, grant_id: &str, state: &str, decided_by: DecidedBy) -> CyResult<()>;
pub fn sync_out(app: &App, scope: Scope, wait: Option<(&str, u32)>) -> CyResult<Option<SyncOut>>;   // signed body + hub URLs
pub async fn sync_in(app: &App, answer: &[u8]) -> CyResult<SyncReport>;  // roster, decisions, commands, acks
pub async fn sync(app: &App, wait: Option<(&str, u32)>) -> CyResult<SyncReport>;                     // out, carry, in
```

Piece A's public API is the module list above; pieces C and D start against the contract and switch to the crate when A lands.

## Data & Migrations

Box state (`cylinder.db`), all additive:

- `grants`: new nullable columns `explanation` (JSON), `prompt` (JSON), `note`, `decided_by`, `device`, `approved_until`.
- New table `approval_requests`: `id` PK, `grant_id`, `body` BLOB, `sig`, `digest`, `tier`, `state`, `created_at`, `expires_at`, `decision_body` BLOB, `decision_sig`, `decision_key`, `decided_by`, `device`, `decided_at`, `note`, `sent` (0/1), `resolution_sent` (0/1).
- New table `approval_commands`: `id` PK, `body` BLOB, `sig`, `key`, `state`, `at`, `message`, `sent` (0/1).
- `app_meta` keys: `approval.audit_acked`, `approval.hub_down_until`.
- Files in the state directory: `approval.key` (`0600`, ed25519), `roster.json` (the signed roster).

Steps: (1) columns and tables are created on open; (2) nothing is backfilled: grants that were pending before the update have no request and behave as before; (3) the first sweep after the update marks old pending grants whose deadline passed as `expired` (this is the visible fix; it writes one audit record each).

Hub state (`<dir>/hub.db`, new): `meta`, `roster`, `boxes`, `devices` (last seen, last decision, removed-by-self), `pairings`, `requests`, `decisions`, `commands`, `grants`, `audit` (indexed by box and time), `events`, `nonces`. No migration; safe to delete (boxes send again from their last acknowledged record, at most seven days).

Rollback: delete `roster.json` to turn approvals off on a box; an older `cy` ignores the new columns and tables. The two expiry rules cannot be rolled back for grants already marked `expired`.

## Build Steps

Agent time is per piece, for one coding agent, without CI. Pieces in the same row of "starts" can run at the same time.

| Piece | Starts | Agent time | The owner can try afterwards |
|---|---|---|---|
| A objects | at once | 30–40 min | nothing yet |
| B grant coordination | at once | 60–75 min | **Try 0:** on the Mac, `cy grant list` shows the old stale requests as `expired`; `cy deny`; `cy grant wait` with a local `cy approve` |
| C1 hub core | at once (against the contract; switches to A's crate when it lands) | 75–90 min | |
| C2 feed, grants, development tools | when C1's store compiles (about 30 min in) | 60–75 min | **Try 1:** `cy-hub serve --dev --dir <temp>` with `cy-hub dev box` and `cy-hub dev device`: a full request, approve, end-grant loop in two terminals, without touching cylinder's state. This is also what the apps test against |
| D box side | after A | 80–100 min | |
| G axi | after B | 20 min | |
| E wiring | after B and D | 30–45 min | **Try 2:** the real thing on the Mac: `cy approvals init`, `cy-hub serve`, pair a software device (`cy-hub dev device pair`) or the Mac app, approve a `word` grant from another terminal or the app |
| F `cy-priv` and NixOS | handlers after B; sync operations after D | 75–90 min | **Try 3:** `cy approvals enable-box devbox`, approve a devbox request from the Mac or phone (after CI's VM test is green and the box is updated) |
| H docs and packaging | after E | 30 min | |

Total about 8 to 10 hours of agent work; with four or five agents about 3 to 3.5 hours of wall-clock time to Try 2, plus CI (20 to 40 minutes per pull request) and review rounds. Suggested pull requests: (1) A + B, useful alone; (2) C; (3) D + E + G; (4) F; (5) H.

1. **Piece A** - `crates/cylinder-approval/**`, root `Cargo.toml` members - done when `cargo test -p cylinder-approval` passes and the vectors are written.
2. **Piece B** - files listed above - done when the named tests in `tests/grants.rs`, `tests/kernel.rs` and `tests/prompt.rs` pass and `cy grant list` on a fixture with an overdue pending grant shows it as `expired`.
3. **Piece C1** - hub core - done when `cargo test -p cylinder-hub` passes for sync, auth, requests, decisions, events and pairing with a software box and device.
4. **Piece C2** - feed, grants, development tools - done when the feed, stats, grants and end-grant tests pass and the Try 1 loop works by hand.
5. **Piece D** - box side - done when `tests/approvals.rs` and `tests/devices.rs` pass against an in-memory carrier.
6. **Piece G** - axi - done when the two `tests/axi.rs` cases pass.
7. **Piece E** - wiring - done when `tests/approval_flow.rs` passes: grant, sync, device approval, `cy grant wait` returns the issued grant.
8. **Piece F** - `cy-priv` and NixOS - done when the `tests/priv.rs` and `tests/remote_boxes.rs` cases pass locally on Linux or in CI, and the VM test passes in CI.
9. **Piece H** - docs and packaging - done when the docs describe setup, limits and the try-out steps, and the nix build installs `cy-hub`.

## Test Plan

Keep the owner's Mac light: each piece runs only its own narrow tests. The full suite, clippy on all targets, the darwin nix build and the NixOS VM tests run in CI. No test shows a dialog (tests use the fixed presence answer) and no test touches the real state or config directories (temporary directories only).

| Piece | Run locally |
|---|---|
| A | `cargo test -p cylinder-approval` |
| B | `cargo test --test grants`, `cargo test --test kernel`, `cargo test --test prompt` |
| C | `cargo test -p cylinder-hub` |
| D | `cargo test --test approvals`, `cargo test --test devices` |
| E | `cargo test --test approval_flow` |
| F | `cargo test --test priv`, `cargo test --test remote_boxes` (Linux; in CI on macOS hosts) |
| G | `cargo test --test axi request` |

Scenario map (spec, scenario, test):

**approval-objects**

| Scenario | Test |
|---|---|
| What the box observed | `tests/priv.rs::a_job_request_records_what_the_box_observed`, `tests/approvals.rs::observed_is_null_without_separation` |
| A strong grant produces a request | `tests/approvals.rs::a_strong_grant_stores_a_signed_request` |
| The stored bytes verify | `tests/approvals.rs::a_strong_grant_stores_a_signed_request` (reads the row back and verifies) |
| No roster, no request | `tests/approvals.rs::no_roster_no_request` |
| Admin access is high | `tests/prompt.rs::admin_access_is_high_and_danger` |
| Agent text cannot forge a risk line | `tests/prompt.rs::an_explanation_cannot_forge_risk_lines` |
| A capability in plain words | `tests/prompt.rs::capabilities_have_plain_words` |
| A valid approval of a strong request | `tests/approvals.rs::a_device_approves_a_strong_request` |
| A decision for other bytes | `crates/cylinder-approval/tests/vectors.rs::negative_cases` (wrong digest) |
| A refusal is audited | `tests/approvals.rs::a_refused_decision_is_audited_and_stays_pending` |
| A key that is not on the roster | `vectors.rs::negative_cases` (unknown device) |
| Approve signed with the auth key | `vectors.rs::negative_cases` (auth key for approve) |
| A device without the tier | `crates/cylinder-approval/src/check.rs` unit `a_word_only_device_cannot_approve_strong` |
| Too late, wrong box, unknown field, or twice | `vectors.rs::negative_cases` (expired, wrong box, unknown field), `tests/approvals.rs::a_request_is_decided_once` |
| A word grant approved from a device | `tests/kernel.rs::word_accepts_an_owner_factor`, `tests/approvals.rs::a_device_approves_a_word_request` |
| An orchestrator approves in its own name | `tests/approvals.rs::an_orchestrators_approval_closes_the_request` |
| cy approve on the Mac signs a decision | `tests/approvals.rs::cy_approve_signs_with_the_owner_key` (fixed presence, test Keychain root) |
| A decision signed by another ed25519 key | `check.rs` unit `a_foreign_owner_key_is_refused` |
| Deny with a note | `tests/approvals.rs::a_device_denies_with_a_note` |
| Approved for one hour | `tests/approvals.rs::a_constraint_shortens_the_lifetime` |
| A constraint that widens | `check.rs` unit `a_wider_constraint_is_refused` |
| End a grant from a device | `tests/approvals.rs::a_device_ends_a_grant_and_its_children` |
| A command sent twice or too late | `tests/approvals.rs::a_command_applies_once`, `vectors.rs::negative_cases` (expired command) |
| An older or foreign roster | `check.rs` unit `roster_only_forwards_and_only_from_the_owner` |
| Approved at the Mac first | `tests/approvals.rs::a_local_approval_closes_the_request` |
| The vectors verify | `vectors.rs::positive_cases`, `vectors.rs::negative_cases` |

**approver-devices**

| Scenario | Test |
|---|---|
| Init on the owner's Mac | `tests/devices.rs::init_writes_roster_one` |
| Init without the owner key | `tests/devices.rs::init_needs_the_owner_key` |
| Status on a Mac | `tests/devices.rs::status_says_advisory_without_separation` |
| An offer is printed | `tests/devices.rs::pair_prints_a_link` |
| Nobody claims it | `tests/devices.rs::an_offer_expires` (test clock) |
| The app closes its end | `tests/devices.rs::closing_stdin_cancels_the_offer` |
| A device is paired | `tests/devices.rs::a_device_is_paired` |
| A claim that did not come from the scanned offer | `tests/devices.rs::a_claim_with_a_wrong_mac_is_rejected` |
| The owner says no | `tests/devices.rs::a_declined_prompt_rejects` |
| A Mac device without a presence check | `tests/devices.rs::a_mac_device_needs_presence` |
| A device without a presence check | `tests/devices.rs::presence_none_gets_word_only` |
| Pairing again after a reinstall | `tests/devices.rs::the_same_name_replaces` |
| A removed device | `tests/devices.rs::a_removed_device_is_refused` |
| A NixOS box is enabled | `tests/remote_boxes.rs::enable_box_installs_the_roster`; `nix/tests/linux-priv.nix` (CI) |
| A request not signed by the owner | `tests/priv.rs::a_roster_from_another_key_is_refused` |
| A device paired after the box was enabled | `tests/approvals.rs::a_newer_roster_is_taken_before_decisions` |

**approval-hub**

| Scenario | Test |
|---|---|
| A hub that forwards a forged decision | `tests/approval_flow.rs::a_forged_decision_from_the_hub_is_refused` |
| The hub runs without cylinder state | `crates/cylinder-hub/tests/serve.rs::starts_in_an_empty_folder` |
| The API over a socket | `serve.rs::info_over_a_socket` |
| A roster from another owner | `tests/roster.rs::a_foreign_roster_is_refused` (hub crate) |
| A removed device calls | `tests/auth.rs::a_removed_device_is_revoked` |
| A replayed call | `tests/auth.rs::a_nonce_works_once` |
| A request reaches the hub | `tests/sync.rs::a_request_is_listed_and_announced` |
| A job syncs on a cy-priv box | `tests/priv.rs::a_job_gets_a_scoped_sync_body` |
| A box that is not on the roster | `tests/sync.rs::an_unknown_box_is_refused` |
| Waiting for a decision | `tests/sync.rs::a_waiting_sync_returns_on_a_decision` |
| The hub is down | `tests/approval_flow.rs::a_dead_hub_does_not_block_a_grant` |
| A request of a silent box runs out | `tests/decide.rs::a_silent_boxes_request_expires` |
| Decide a request of the local box | `tests/decide.rs::a_local_decision_triggers_the_local_sync` (a stub `cy` script) |
| Decide a request of a remote box | `tests/decide.rs::a_remote_decision_is_submitted_then_approved` |
| Someone was first | `tests/decide.rs::already_decided_names_who` |
| The box refuses a submitted decision | `tests/decide.rs::a_refusal_is_shown` |
| Resume after sleep | `tests/events.rs::resume_has_no_gap_and_no_repeat` |
| The cheap count | `tests/events.rs::summary_counts_and_waits` |
| A second claim | `tests/pairing.rs::one_claim_per_offer` |
| A request arrives with a hook configured | `tests/hook.rs::the_hook_gets_no_agent_text` |
| Registering a push target | `tests/push.rs::push_is_501` |
| A full loop without cylinder | `tests/dev.rs::dev_box_and_dev_device_loop` |
| A flooding box | `tests/sync.rs::the_51st_request_is_refused` |

**request-coordination**

| Scenario | Test |
|---|---|
| A pending grant | `tests/grants.rs::a_pending_result_names_the_wait_command` |
| Approved while waiting | `tests/approval_flow.rs::wait_returns_the_issued_grant` |
| Denied with a note | `tests/grants.rs::wait_shows_the_owners_note` |
| Nobody answers in time | `tests/grants.rs::wait_times_out_pending` |
| The hub is unreachable | `tests/approval_flow.rs::wait_notices_a_local_approval_without_a_hub` |
| Denied at the terminal | `tests/grants.rs::deny_moves_to_denied` |
| A job tries to deny | `tests/grants.rs::a_job_cannot_deny` |
| Withdraw | `tests/approvals.rs::ending_a_pending_grant_withdraws_the_request` |
| A request from weeks ago | `tests/grants.rs::an_overdue_pending_grant_is_expired_by_list` |
| Approved and forgotten | `tests/grants.rs::an_unused_approval_expires` |
| An explained request | `tests/grants.rs::an_explanation_is_stored_and_shown_last` |
| A request without an explanation | `tests/grants.rs::an_unexplained_request_is_refused` |
| An automatic grant needs none | `tests/grants.rs::an_auto_grant_needs_no_explanation` |
| A job asks for read access to another repository | `tests/grants.rs::a_job_asks_for_a_child_grant` |
| Too many open requests | `tests/grants.rs::a_fourth_open_request_is_refused` |
| A child cannot ask | `tests/grants.rs::a_child_cannot_ask` |
| The parent ends | `tests/grants.rs::ending_a_parent_ends_its_children` |
| A child never outlives its parent | `tests/grants.rs::a_child_is_capped_by_its_parent` |
| A worker asks with its lease | `tests/priv.rs::a_worker_requests_with_its_lease`; `nix/tests/linux-priv.nix` (CI) |
| Someone else's lease | `tests/priv.rs::another_grants_lease_is_refused` |
| A worker tries to approve | `tests/priv.rs::a_worker_cannot_approve_or_deny` |
| An agent asks | `tests/axi.rs::request_prints_how_to_wait` |

**owner-activity**

| Scenario | Test |
|---|---|
| An automatic grant on a remote box | `tests/approval_flow.rs::an_auto_grant_shows_up_at_the_hub` |
| Nothing is sent twice | `tests/approvals.rs::acknowledged_records_are_not_sent_again` |
| A record is missing | `crates/cylinder-hub/tests/feed.rs::a_gap_is_flagged` |
| Levels of three events | `feed.rs::levels` |
| Who decided | `feed.rs::events_name_who_decided` |
| A day of automatic grants | `feed.rs::routine_events_roll_up` |
| Opening a rollup | `feed.rs::a_rollup_opens` |
| Daily counts | `feed.rs::stats_per_day_and_box` |
| Active grants of two boxes | `tests/grants.rs::sorted_by_tier_with_counts` (hub crate) |
| End a grant on the Mac | `tests/decide.rs::a_local_command_is_applied` |
| End a grant on a remote box | `tests/decide.rs::a_remote_command_is_queued_then_applied` |
| A policy waits on a remote box | `tests/policy_cli.rs::a_pending_acceptance_is_audited_as_waiting`, `feed.rs::waiting_is_attention` |
| Old activity | `feed.rs::old_activity_is_dropped` |

Manual checks (the owner, a few minutes each): Try 1, Try 2 and Try 3 from the build table; one pairing with the real Mac app and iPhone app once they exist (the six words match, the Touch ID prompt names the device).

## Verification

- `openspec validate remote-approval --strict`: valid.
- `cargo fmt --check`: no changes.
- `cargo clippy --all-targets -- -D warnings` (CI; locally `-p <the piece's package>`): no warnings.
- `cargo test --workspace` (CI): all pass, including the tests named above.
- `nix build` for darwin and the NixOS VM tests `nix/tests/linux-priv.nix`, `nix/tests/worker-not-orchestrator.nix` (CI): pass; the package contains `cy-hub`.
- Vectors: `cargo test -p cylinder-approval` passes, and the apps change's Swift tests pass on the same files.
- By hand: Try 1 (two terminals, temporary folder), Try 2 (the Mac), Try 3 (a remote box).
- `cy grant list` on the owner's Mac after the update shows no grant `pending` past its deadline.
