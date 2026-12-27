# Implementation Plan

Read design.md first. The wire text is `contract.md` in this change. Times below are agent time; what needs the owner or a real wait is named where it occurs.

## Technical Decisions

### D1: Where the held decision is stored

- **Options considered**:
  - A new request state `held` in `approval_requests.state` - every query that means "open" (`state = 'pending'`, about fifteen places in `src/approval/`) has to learn it, and one that is missed closes or loses a request.
  - A table `approval_holds` - a second place that must be cleaned up wherever a request is closed.
  - Columns on the request's own row, with `state` unchanged.
- **Choice**: columns `held_body BLOB`, `held_sig TEXT`, `held_key TEXT`, `held_at INTEGER`, `held_until INTEGER` on `approval_requests`. A request is held when `held_until` is not `NULL`. `close_request`, `withdraw_requests` and `retire_requests` set the five to `NULL` in the statement they already run.
- **Rationale**: design D1. The request is still open, so every existing rule for an open request stays right.

### D2: Where the decision is diverted

- **Options considered**: in `grant::approve::commit` and `grant::deny_with` (they also serve the terminal and orchestrators, which must not be held); in `approval::apply::decision`, between `check_decision` and `commit`.
- **Choice**: `apply::decision`. After `check_decision` accepts: `SignedBy::OwnerKey`, or a box with `hold = 0`, goes on to `commit` as today. `SignedBy::Device` is stored as held and the outcome is the new `Outcome::Held { grant }`.
- **Rationale**: one branch, on the one path only signed decisions take (design, point 3).

### D3: How the end is applied

- **Options considered**: a timer or a service (a box has no process that stays); lazily in `grant::sweep`, which every command that reports or decides grants already runs.
- **Choice**: a new `approval::settle(app)` that `grant::sweep` calls first. It reads the rows with `held_until <= now` or `now < held_at`, runs `check_decision` again for each (with `pending: true` and `now` set to `held_at`, so the deadline is judged as of the taking), and clears the five columns and applies the decision through the existing `commit` in one write transaction. A refusal at this point is recorded with `apply::refuse` as today and leaves the request pending.
- **The lock**: `settle` takes the approval lock without waiting (`fsutil::try_lock` on the file of `store::lock`). When someone holds it, this process included (`result` runs `sweep` while `apply::decide` holds the lock), it does nothing and the next look settles. `sync_in` calls the inner form at the start of its locked block, before decisions and commands.
- **Rationale**: spec "A held answer becomes final by time alone". `sweep` is called by `look`, `sync_out`, `approve_here` and `deny_here`, so every path that could meet a held request settles it first; the one that comes a moment too early gets `approval.held` from `decide_pending` and no harm is done.

`decide_pending` gets one more check: a request with `held_until` set is refused with `approval.held` (exit code as `approval.not_pending`), with `final_in_ms` in the error's data. `commit` called from `settle` passes the held decision's digest, and `decide_pending` then skips that check and the deadline check, and fails with `approval.not_pending` when the row is no longer held with that digest. The `OVERDUE` query excludes grants whose request has `held_until` set (through `request_id`'s table check, so a box without approval tables runs the query it runs today).

### D4: The commands

- **Options considered**: a second struct for commands about decisions; one `Command` with optional fields.
- **Choice**: `CommandKind` gains `DecisionUndo` and `DecisionHold`. `Command.grant` becomes `Option<String>`; `request`, `decision` and `hold_ms` are added as `Option`, all four with `skip_serializing_if`. `validate` enforces per kind which are present (contract 4.3) and the range of `hold_ms`. `known` accepts the three names. `check_command` is unchanged; a new `check_decision_command(accepted, request, held)` holds the rest: the device's tiers cover `request.tier`, the digest equals the held one, the kind fits the verb.
- **Rationale**: the vectors of `grant.end` keep their bytes; hub and box share the check.

### D5: When a box applies them

- **Options considered**: in the loop that applies `grant.end` (it runs after the decision lock is released, takes the command lock, and may talk to GitHub); in the block that applies decisions.
- **Choice**: in `sync_in`, inside the `store::lock` block, right after the decisions: `apply::decision_command` for every command in `answer.commands` whose claimed name starts with `decision.`. The later loop skips those. `settle` runs first in that function, so a hold that is over is applied before its undo is looked at. Results go into `approval_commands` as today, with a new nullable column `request`.
- **Rationale**: an undo must not wait behind a `grant.end` that is talking to GitHub, and it must be ordered against decisions under the same lock (design, "Replay and races").

Results: `applied`; `expired` when the request has no held decision and was decided, or the command ran out; `refused` with a message otherwise. No new value of `CommandState`.

### D6: How a held decision is reported

- **Options considered**: `ResolutionState::Held` (an older hub reads the enum strictly and would refuse the whole body); optional fields on a `pending` resolution.
- **Choice**: `Resolution.held: Option<Held>` and `Resolution.undone: Option<Undone>` with `skip_serializing_if`. `store::resolution` returns a `Pending` resolution when a decision is held or the last thing that happened was a take-back (a column `undone` on the request row holds the digest, the device and the time until the hub acknowledged it). Taking a decision into hold and taking it back both set `resolution_sent = 0`.
- **Rationale**: design D6.

### D7: Staying until the end

- **Options considered**: the hub wakes the box at the end (works only for the box on the hub's machine); the sync that took the decision stays.
- **Choice**: `SyncReport` gains `held: Vec<String>` (request ids), counted in `has_news`. After its second call, `sync_with` and `Carry::sync` loop while the box has a hold that ends within ten seconds: one call with `wait = (request, seconds until the end, rounded up)`, then `settle` through `sync_in`'s `sweep`, then the reporting call. `sync_out` fills `Wait.holding` from the row and caps `seconds` at the time left, on the privileged side too, so a job's `cy` needs to know nothing about the hold. `grant::wait` needs no change beyond that: its loop already syncs and looks.
- **Rationale**: design, point 2. The hub's runner for the local box allows a sync thirty seconds; the stay is at most ten plus the calls.

### D8: The hub's side of the wait

- **Choice**: in `api_box::sync`, the wait ends when the request's state is neither `pending` nor `submitted`, or it is `submitted` and the stored decision's digest differs from `wait.holding` (absent `holding`: any stored decision, as today), or a `queued` command names the request. `deliveries` adds the queued decision commands to a scoped answer when their `request` is among the named ones.
- **Options considered**: answer at once whenever the request is `submitted` (today's rule) - the staying box would call in a tight loop for six seconds.
- **Rationale**: spec "A take-back reaches a waiting box at once".
- **Changed while building**: for a body without `scope` that names `holding`, any other queued command and any decision that its box did not report as held ends the wait as well. The plan's rule let the second of two answers in a row wait for the end of the first (`answers_in_a_row_are_each_held_at_once`).

### D9: What the hub stores

- **Options considered**: a hub state `held`; columns beside the wire state.
- **Choice**: `requests.held_until INTEGER` (hub clock: `now + (held.until - body.time)`) and `requests.held_decision TEXT`, set from a resolution with `held`, cleared by any other resolution. `commands.request TEXT`; for these commands `grant_id` holds the request's `subject.grant`. A table `undone (request, decision)` keeps the digests that were taken back. `Store::open` adds missing columns (`pragma_table_info`, then `ALTER TABLE … ADD COLUMN`), the first such step in the hub.
- **Rationale**: design D5. `sweep` skips rows with `held_until`; `view` writes `resolution.held.left_ms = max(0, held_until - now)`.

On a resolution with `undone` whose digest is the stored decision's: state `pending`, the decision row deleted, `resolution` `NULL`, one `request` event. The command row changes only from the command's own result.

### D10: The second denial

- **Choice**: `check_decision` is unchanged. Callers decide what `pending` means: the hub passes `pending = true` when the state is `submitted`, the stored decision is a `deny` of the posting device and the posted one is a `deny`; the box does the same against its held row. Both then replace what they hold; the box sets `held_at = now`, `held_until = now + hold`, and audits `approval.held` with `replaces`.
- **Options considered**: a field in the decision that marks it as a replacement - a box refuses decisions with unknown fields, and nothing needs it.
- **Rationale**: spec "A note can follow a denial"; the signed decision that ends up in the record carries its own note.

### D11: The setting

- **Choice**: `[grants] hold` in `GrantsConfig`, read by `Config::hold()`: default `6s`; `0` (any unit) is off; otherwise from `1s` to `30s`, else `config.invalid`. `approval::request::build` writes `hold_ms` when it is not `0`. On a box with `cy-priv` the value comes from the root-owned config like the other lifetimes.
- **Options considered**: a constant - the apps' tests against the real hub and the VM test would each wait six real seconds per answer.
- **Rationale**: design D8.

### D12: The apps

- **Choice**: in `ApproverUI/Answering.swift`, `Outcome.Stage` becomes `undo` (sent, can be taken back), `takingBack`, `sent`. `settle` sends first and then adds the outcome; `recall` becomes asynchronous and returns the card only on `applied`. `ApproverCore/DecisionFlow.swift` gets `undo()`, `hold(ms:)` and `denyAgain(note:)`; `HubClient` gets the two commands, `features.undo`, `resolution.held` and `not_held`; `ApprovalProtocol` gets `hold_ms`, the command bodies and the decision digest. `FakeHub` holds decisions the way `cy-hub dev box` does. The code that sends a held-back denial when the app is left (`Deck`, `Inbox`) is removed.
- **Options considered**: keep the unsigned stage for older boxes (design D7, rejected).
- **Rationale**: spec `approver-undo`; one way an answer leaves the app.

### D13: What the build added to the plan

Found while building; each closes a way in which an answer could count that should not, or get lost.

- **A decision that was taken back is remembered for good**, not only until the hub acknowledged it. The hub hands a decision out until it heard the result, and on a box with `cy-priv` a job carries the hub's answers and can keep an old one. Without the memory such a box would hold the decision anew, find its take-back handled already, and grant it. The digests stay in `approval_commands` (new column `decision`).
- **A second denial must be the later one** (`decided_at`), so that the first, handed over again, neither drops the note nor starts the hold anew without end (`Decision::follows`).
- **A second denial is judged by the deadline at the time of the first**, as a held answer is. Else a note written over `expires_at` would be lost.
- **A denial that another one replaced is remembered too** (`approval_requests.replaced`). Else a job that kept the first denial could bring it back after the owner took the second one back.
- **The hub remembers what was taken back** and what is final. Two calls of one box can arrive in the wrong order, and a late "held" must not close a request that waits again.
- **The hub never shows a note that did not count.** When the first denial was final before the second arrived, the hub drops the second, answers `409 already_decided`, and `resolution.signed` is `null`.
- **A device that leaves the hub** (`DELETE /v1/devices/self`) reopens only requests its box does not hold, and its queued take-backs still go out.
- **`decision.undo` lives 24 hours** and not ten minutes: a box that was away for an hour would else refuse the take-back and apply the answer that lies beside it.

## File / Module Layout

- `crates/cylinder-approval/src/command.rs`, `check.rs`, `request.rs`, `sync.rs` (modified); `tests/generate.rs`, `tests/vectors.rs` (modified); `vectors/v1/request-grant-hold.json`, `command-decision-undo.json`, `command-decision-hold.json` (new), `negative.json` (modified).
- `src/approval/store.rs` (columns, `hold`, `held`, `drop_hold`), `apply.rs` (`Outcome::Held`, holding, `settle`, `decision_command`), `sync.rs` (`Wait.holding`, results in scoped bodies, staying, order of an answer), `request.rs` (`hold_ms`), `mod.rs` (`settle`) (all modified).
- `src/grant/mod.rs` (`decide_pending`, `OVERDUE`, `sweep`), `approve.rs` and the deny path (the `approval.held` error text), `wait.rs` (unchanged in logic; a test) (modified).
- `src/privileged/approvals.rs`, `carry.rs` (staying, scoped results) (modified); `src/config.rs` (`hold`) (modified).
- `crates/cylinder-hub/src/store.rs` (columns), `api_client.rs` (`features.undo`, the second denial, commands, `not_held`, `resolution.held`, the wait of a decision), `api_box.rs` (wait, deliveries, `held`, `undone`, command results), `feed.rs` (two actions), `dev/box_.rs`, `dev/device.rs`, `dev/world.rs` (holding, `undo`, `hold`) (all modified).
- `apps/CylinderApproverKit/Sources/ApprovalProtocol`, `HubClient`, `ApproverCore`, `ApproverUI`, `FakeHub` (modified), based on the branch `apps-mac-calm`.
- `nix/tests/linux-priv.nix`, `docs/guide.md`, `SECURITY.md`, `docs/approval-contract.md`, `openspec/changes/remote-approval/contract.md` (modified).

## Data & Migrations

- **Box:** `approval_requests` gains `held_body`, `held_sig`, `held_key`, `held_at`, `held_until`, `undone`; `approval_commands` gains `request`. `create_tables` adds them when missing, the way `src/state.rs` adds columns to `grants`. Every read of them goes through `store`, which treats a table without the columns as "nothing held". An older `cy` on the same file ignores the columns: for it a held request is a waiting one, which is true. If it decides the request meanwhile, the newer `cy` finds the grant decided and refuses the held decision at its end (`decided`).
- **Hub:** the columns of D9, added on open. The hub's file can be deleted at any time; boxes send open requests again, and a held one comes back as `submitted` from the `held` report.
- **Rollback:** `[grants] hold = "0"` on a box stops holding at once; held decisions already stored are applied by `settle` when their time is over. Nothing is dropped.

## Build Steps

| Piece | What | Depends on | Agent time |
|---|---|---|---|
| 1 | Contract 1.14 in both files, objects, checks, vectors | - | 45 min |
| 2 | The box: holding, the end, take-back, note, expiry, the setting, `cy-priv`, staying | 1 | 2 h |
| 3 | The hub: commands, the second denial, wait, reports, feed, development tools | 1 | 1 h 30 min |
| 4 | The whole way: real `cy` and real hub, the VM test, guide and `SECURITY.md` | 2, 3 | 1 h, plus about 25 min of CI for the VM test |
| 5 | The apps: protocol, client, core, both UIs, `FakeHub` | 1 for the vectors; 3 for the tests against the real hub | 2 h 30 min, plus about 15 min of CI on a macOS runner |
| 6 | With the owner | 4, 5 | his time: ten minutes with phone and Mac |

Pieces 2, 3 and the part of 5 that needs only the vectors and `FakeHub` can run in parallel once piece 1 is merged into the working branch: they touch `src/`, `crates/cylinder-hub/` and `apps/` and share only `crates/cylinder-approval`. Piece 5 is a pull request of its own on top of `apps-mac-calm`; pieces 1 to 4 are one pull request.

1. **Contract and objects.** Done when both contract files are identical and say 1.14, the crate's tests pass and the three new vector files are generated by `tests/generate.rs`.
2. **The box.** Done when `tests/approvals.rs`, `tests/grants.rs` and `tests/priv.rs` pass with the tests named below. Existing tests in which a device decides get one line more (`w.settle()`, which advances the clock by the hold and syncs); none of them changes what it asserts.
3. **The hub.** Done when `crates/cylinder-hub/tests` pass with the tests named below and `cy-hub dev` can play a held answer and its undo.
4. **The whole way.** Done when `tests/approval_flow.rs` and `tests/remote_approvals.rs` pass, the VM test takes an approval back on the enforced box, and the guide's commands run as written.
5. **The apps.** Done when the package's tests pass, including the tests against the real hub with `[grants] hold = "1s"`, and the UI tests show the new bars.
6. **With the owner.** Deny and undo, approve and undo, approve and leave the app, a note after a denial, on the Mac's own box and on the remote one.

## Test Plan

Unit and vector tests in `crates/cylinder-approval`; box tests with the fake clock and the hub in memory (`tests/approvals.rs`, `World`); hub tests against the real hub in process; the whole way with the real `cy` binary; Swift tests in the package.

| Spec | Scenario | Test |
|---|---|---|
| `decision-undo` | The default; Holding turned off | `tests/approvals.rs`: `a_request_says_how_long_its_box_holds`, `a_box_with_hold_zero_applies_at_once` |
| | A time that is too long | `src/config.rs` unit test `hold_is_zero_or_one_to_thirty_seconds` |
| | An approval is held; A denial is held | `tests/approvals.rs`: `a_devices_approval_is_held_and_nothing_is_issued`, `a_devices_denial_is_held` |
| | The requester cannot tell | `tests/priv.rs`: `a_job_sees_a_held_request_as_waiting` |
| | Nobody takes it back; The app is gone | `tests/approvals.rs`: `a_held_approval_counts_after_six_seconds`, `a_held_denial_counts_after_six_seconds` |
| | The hub goes away after it passed the answer on | `tests/approvals.rs`: `a_held_answer_needs_no_hub_to_count` |
| | The box restarts in the middle | `tests/approval_flow.rs`: `a_held_answer_survives_a_new_process` |
| | The sync stays until the end | `tests/approval_flow.rs`: `the_sync_that_took_an_answer_applies_it` |
| | A clock that was set back | `tests/approvals.rs`: `a_clock_set_back_does_not_keep_an_answer_held` |
| | The device was removed meanwhile | `tests/approvals.rs`: `a_removed_device_decides_nothing_at_the_end` |
| | An orchestrator in the six seconds; The owner at the box | `tests/approvals.rs`: `an_orchestrator_cannot_answer_a_held_request`, `the_owner_at_the_box_is_told_an_answer_is_held` |
| | Another device | `tests/approvals.rs`: `a_second_device_cannot_answer_a_held_request`; `crates/cylinder-hub/tests/decide.rs`: `a_second_device_gets_already_decided` |
| | An approval taken back; A denial taken back | `tests/approvals.rs`: `an_approval_taken_back_waits_again`, `a_denial_taken_back_waits_again` |
| | Signed without presence; Another device takes it back; A device that may not decide this tier; A key that is no device's | `crates/cylinder-approval/src/check.rs` unit tests `an_undo_*`; `tests/approvals.rs`: `any_device_that_may_decide_takes_back`, `a_word_device_cannot_take_back_strong`, `a_strangers_undo_is_refused_once` |
| | Too late; It names another decision; The same command twice | `tests/approvals.rs`: `an_undo_after_the_end_is_expired`, `an_undo_names_its_decision`, `an_undo_applies_once` |
| | The decision is handed over again; A box that was away | `tests/approvals.rs`: `a_decision_taken_back_never_counts_again`, `an_undo_of_a_box_that_was_away_still_counts` |
| | Taken back after the request ran out | `tests/approvals.rs`: `taken_back_after_the_deadline_expires` |
| | Approved two seconds before the end; An answer after the end | `tests/approvals.rs`: `a_held_request_does_not_run_out`, and the existing `an_expired_request_is_not_decided` |
| | Only this run | `tests/approvals.rs`: `once_counts_from_the_end_of_the_hold` |
| | A partial approval taken back; A partial approval that stands | `tests/approvals.rs`: `a_partial_approval_taken_back_narrows_nothing`, `a_held_partial_approval_narrows_at_the_end` |
| | Ended in the six seconds; Ended afterwards | `tests/approvals.rs`: `ending_a_held_request_drops_the_answer`, and the existing `a_device_ends_a_grant_and_its_children` with `w.settle()` |
| | Say why; The app goes away while the note is written; The note comes too late | `tests/approvals.rs`: `a_note_follows_a_held_denial`, `a_denial_held_longer_counts_without_a_note`, `a_note_after_the_end_is_refused` |
| | The first denial is handed over again; The note is written over the request's deadline | `tests/approvals.rs`: `an_older_denial_does_not_replace_a_newer_one`, `a_note_may_come_after_the_deadline` |
| | An approval cannot be held longer; An approval over a held denial | `tests/approvals.rs`: `an_approval_is_not_held_longer`, `no_approval_over_a_held_denial` |
| | Longer than two minutes | `crates/cylinder-approval/tests/vectors.rs`: `negative_cases` |
| | The app sees a held answer; Taken back through the hub; The box has not fetched the answer yet | `crates/cylinder-hub/tests/decide.rs`: `a_held_decision_is_submitted_with_time_left`, `an_undo_goes_through_the_hub`, `an_undo_waits_with_its_decision` |
| | Nothing is held any more; A box that does not hold | `crates/cylinder-hub/tests/decide.rs`: `an_undo_of_a_final_request_is_not_held`, `an_undo_for_a_box_that_does_not_hold_is_invalid` |
| | A held request at its deadline | `crates/cylinder-hub/tests/sync.rs`: `the_hub_does_not_expire_a_held_request` |
| | A waiting box | `crates/cylinder-hub/tests/sync.rs`: `a_waiting_box_gets_the_undo_at_once` |
| | Answers in a row | `tests/approval_flow.rs`: `answers_in_a_row_are_each_held_at_once`; `crates/cylinder-hub/tests/sync.rs`: `the_next_answer_does_not_wait_for_the_one_that_is_held` |
| | Reports in the wrong order; A note that came too late | `crates/cylinder-hub/tests/decide.rs`: `late_and_repeated_reports_change_nothing`, `a_note_that_came_too_late_is_already_decided` |
| | A job carries it; A job gets no other command | `tests/remote_approvals.rs`: `a_job_carries_the_undo_of_its_own_request`; `crates/cylinder-hub/tests/sync.rs`: `a_scoped_answer_holds_only_its_own_undo` |
| | The activity after a take-back | `crates/cylinder-hub/tests/feed.rs`: `a_take_back_is_notable_and_names_the_device` |
| | An older hub (record) | `crates/cylinder-approval/src/sync.rs` unit test `a_held_report_reads_as_pending_without_the_new_fields`; `crates/cylinder-hub/tests/sync.rs`: `a_pending_report_without_held_changes_nothing` |
| | An older box | `crates/cylinder-hub/tests/decide.rs`: `an_undo_for_a_box_that_does_not_hold_is_invalid`; `tests/approvals.rs`: `a_box_with_hold_zero_applies_at_once` (such a box makes the requests an older one makes) |
| | An older box is handed a take-back anyway; An older hub (undo) | the negative case `unknown_command` of 1.13 in `negative.json`, kept with a name no version knows: it is what a 1.13 box and hub do with the two new names. `HubClientTests/CallTests.swift`: `anOlderHubHasNoUndo` for the app's side |
| | An older app | `tests/approval_flow.rs`: `an_app_that_knows_nothing_of_holding_still_decides` |
| | The owner at a terminal; An orchestrator; An automatic grant | the existing `the_owner_key_decides_through_the_same_check`, `a_local_approval_closes_the_request`, `an_orchestrators_approval_closes_the_request` and `an_auto_grant_has_no_request` in `tests/approvals.rs`, unchanged and without `w.settle()` |
| `approver-undo` | Denied and left; Quit in the six seconds | `ApproverUITests/DeckTests.swift`: `aDenialIsSentOnTheSwipe`, `leavingSendsNothing`; `ApproverCoreTests/RealHubTests.swift`: `anApprovalCountsWithoutTheApp` |
| | After a no; After a yes; A partial yes; The answer is not at the box yet | `ApproverUITests/DeckTests.swift` and `PanelTests.swift`: `undoAfterANo`, `undoAfterAYesThenEndIt`, `undoAfterAPartialYes`, `undoWhileTheBoxHasNotGotIt`; pictures in `DeckRenderTests.swift` and `PanelRenderTests.swift` |
| | An older box; An older hub | `ApproverUITests/DeckTests.swift`: `noUndoWithoutHoldMs`, `noUndoWithoutTheHubsFeature` |
| | Taken back; Too late for a yes; Too late for a no; The box has not answered; It could not be sent | `ApproverUITests/DeckTests.swift` and `PanelTests.swift`: `takenBackOnlyWhenApplied`, `tooLateForAYesOffersEndIt`, `tooLateForANo`, `takingBackWaitsForTheBox`, `undoThatCouldNotBeSent`; `WordingTests.swift` for each text |
| | A note in time; The note was too late; Left while writing | `ApproverCoreTests/DecisionFlowTests.swift`: `aNoteHoldsAndDeniesAgain`, `aNoteThatCameTooLate`; `ApproverUITests/DeckTests.swift`: `leavingWithTheNoteOpenSendsNothing` |
| | A denial with VoiceOver; An approval with VoiceOver | `ApproverUITests/PanelTests.swift`: `voiceOverHoldsADenialThirtySeconds`, `voiceOverLeavesAYesAlone` |
| Vectors | every new object | `crates/cylinder-approval/tests/vectors.rs` (`positive_cases`, `negative_cases`), `ApprovalProtocolTests/VectorTests.swift` |
| Manual, with the owner | the six cases of build step 6 | task 6.1 |

## Verification

- `cargo fmt --check`: no output.
- `cargo clippy --workspace --all-targets -- -D warnings`: no warnings.
- `cargo test --workspace`: green, including the tests named above.
- `diff openspec/changes/remote-approval/contract.md docs/approval-contract.md`: no output, both at 1.14.
- `cargo test -p cylinder-approval --test generate` leaves the checked-in vectors unchanged.
- In `apps/CylinderApproverKit`: `swift test` green; the apps' CI workflow green.
- The NixOS VM test in CI: green, with the new subtest.
- `openspec validate decision-undo --strict`: valid.
- By hand with `cy-hub serve --dev`, `cy-hub dev box` and `cy-hub dev device`: approve, `cy-hub dev device undo`, and the request is listed as `pending` again.
