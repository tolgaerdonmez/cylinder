# Tasks

Each numbered group is one piece of implementation-plan.md. Times are agent time. Group 1 comes first. Groups 2, 3 and tasks 5.1 to 5.4 can then run in parallel (they share only `crates/cylinder-approval`). Group 4 needs 2 and 3; tasks 5.5 and 5.6 need 3; group 6 needs 4 and 5. Groups 1 to 4 are one pull request; group 5 is one of its own on top of the branch `apps-mac-calm`.

The card `cylinder-undo-terminal` asks whether `cy approve` and `cy deny` at the owner's terminal are held too. These tasks are written for "no". If the answer is "yes", update design.md (point 3) and the requirement "Decisions made at the box count at once" before group 2 starts.

## 1. Contract and objects (45 min)

- [x] 1.1 Put the text of `contract.md` of this change into `openspec/changes/remote-approval/contract.md` and `docs/approval-contract.md` as 1.14; verify `diff` of the two files prints nothing
- [x] 1.2 Add `Request.hold_ms` (1000 to 30000, left out when absent), the command kinds `decision.undo` and `decision.hold` with `request`, `decision` and `hold_ms`, and which fields belong to which kind; verify the unit tests of `command.rs` and `request.rs` pass and the bytes of `command-grant-end.json` do not change
- [x] 1.3 Add `check_decision_command` (tier, digest, a hold only for a denial) and the digest of a decision; verify the unit tests `an_undo_*` in `check.rs` pass
- [x] 1.4 Add `Wait.holding`, `Resolution.held` and `Resolution.undone`; verify `a_held_report_reads_as_pending_without_the_new_fields` passes
- [x] 1.5 Generate `request-grant-hold.json`, `command-decision-undo.json` and `command-decision-hold.json` and add the negative cases of the contract; verify `positive_cases` and `negative_cases` pass and `generate` leaves the checked-in files unchanged

## 2. The box (2 h)

- [x] 2.1 Add `[grants] hold` and write `hold_ms` into requests; verify `hold_is_zero_or_one_to_thirty_seconds` and `a_request_says_how_long_its_box_holds` pass
- [x] 2.2 Add the held columns and `Outcome::Held`: a device's decision is stored and audited, the grant stays `pending`; add `w.settle()` to the test world and to the existing tests in which a device decides; verify `a_devices_approval_is_held_and_nothing_is_issued`, `a_devices_denial_is_held`, `a_box_with_hold_zero_applies_at_once` and the existing tests of `tests/approvals.rs` pass
- [x] 2.3 Add `approval::settle`, called from `grant::sweep` and at the start of `sync_in`, with the second check against the roster and the deadline judged at the taking; keep held grants out of the expiry; verify `a_held_approval_counts_after_six_seconds`, `a_held_denial_counts_after_six_seconds`, `a_held_answer_needs_no_hub_to_count`, `a_clock_set_back_does_not_keep_an_answer_held`, `a_removed_device_decides_nothing_at_the_end` and `a_held_request_does_not_run_out` pass
- [x] 2.4 Refuse every other decision for a held request (`approval.held` locally, `decided` for a signed one); verify `an_orchestrator_cannot_answer_a_held_request`, `the_owner_at_the_box_is_told_an_answer_is_held` and `a_second_device_cannot_answer_a_held_request` pass, and that the four existing tests of local decisions pass without `w.settle()`
- [x] 2.5 Apply `decision.undo` under the decision lock, after decisions and before other commands; report `held`, `undone` and the command's result; verify the tests named `taken_back` and `undo` in `tests/approvals.rs` pass (implementation-plan.md, Test Plan)
- [x] 2.6 Carry scope, part and lifetime to the end, and drop a held decision wherever a request is closed; verify `once_counts_from_the_end_of_the_hold`, `a_partial_approval_taken_back_narrows_nothing`, `a_held_partial_approval_narrows_at_the_end` and `ending_a_held_request_drops_the_answer` pass
- [x] 2.7 Add `decision.hold` and the second denial of the same device; verify `a_note_follows_a_held_denial`, `a_denial_held_longer_counts_without_a_note`, `a_note_after_the_end_is_refused`, `an_approval_is_not_held_longer` and `no_approval_over_a_held_denial` pass
- [x] 2.8 Fill `wait.holding`, cap the wait at the time left, and let a sync that took an answer stay until its end (ten seconds at most), in `sync_with` and in `Carry::sync`; put the results of decision commands into a job's body; verify `a_job_sees_a_held_request_as_waiting` in `tests/priv.rs` passes and a sync in `tests/approvals.rs` returns with the answer applied

## 3. The hub (1 h 30 min)

- [x] 3.1 Add the columns on open, `features.undo`, `resolution.held.left_ms`, and answer a posted decision when its box holds it; keep a held request out of the hub's expiry; verify `a_held_decision_is_submitted_with_time_left` and `the_hub_does_not_expire_a_held_request` pass
- [x] 3.2 Take `decision.undo` and `decision.hold` in `POST /v1/commands` with the checks and codes of the contract, and put a request back to `pending` only on the box's `undone`; verify `an_undo_goes_through_the_hub`, `an_undo_waits_with_its_decision`, `an_undo_of_a_final_request_is_not_held`, `an_undo_for_a_box_that_does_not_hold_is_invalid` and `a_pending_report_without_held_changes_nothing` pass
- [x] 3.3 Take the second denial of the same device for a `submitted` request and refuse every other decision as before; verify `a_second_device_gets_already_decided` and a test of the replaced denial in `decide.rs` pass
- [x] 3.4 End a box's wait for a new decision or a command about the request, and hand decision commands to a scoped sync for its own requests only; verify `a_waiting_box_gets_the_undo_at_once` and `a_scoped_answer_holds_only_its_own_undo` pass
- [x] 3.5 Add `approval.held` (`routine`) and `approval.undone` (`notable`) to the feed; verify `a_take_back_is_notable_and_names_the_device` passes
- [x] 3.6 Let `cy-hub dev box` hold decisions (`--hold-ms`) and add `cy-hub dev device undo` and `hold`; update `crates/cylinder-hub/README.md`; verify a test in `tests/dev.rs` approves, takes back and finds the request `pending`

## 4. The whole way and the docs (1 h, plus about 25 min of CI)

- [x] 4.1 Add to `tests/approval_flow.rs`: `a_held_answer_survives_a_new_process`, `the_sync_that_took_an_answer_applies_it`, `an_app_that_knows_nothing_of_holding_still_decides`; verify they pass against the real `cy` and hub
- [x] 4.2 Add `a_job_carries_the_undo_of_its_own_request` to `tests/remote_approvals.rs`; verify it passes
- [ ] 4.3 Extend `nix/tests/linux-priv.nix`: an approval taken back on the enforced box leaves the grant `pending`, and one that is not taken back is issued after the hold (with `[grants] hold = "4s"`: the take-back comes from another machine); verify the VM test is green in CI
- [x] 4.4 Update `docs/guide.md` (what an agent sees, `[grants] hold`, the error `approval.held`) and `SECURITY.md` (what a take-back is worth, the job that carries, the auth key and a denied `word` request); verify the guide's commands run as written

## 5. The apps (2 h 30 min, plus about 15 min of CI)

- [ ] 5.1 `ApprovalProtocol`: `hold_ms`, the two command bodies, the digest of a decision; verify `VectorTests` pass with the three new vector files
- [ ] 5.2 `HubClient`: `features.undo`, `resolution.held`, the commands, `not_held`; verify `CallTests`, `ErrorMappingTests` and `anOlderHubHasNoUndo` pass
- [ ] 5.3 `FakeHub`: hold decisions, take them back, answer too late on request; verify `FakeHubTests` pass
- [ ] 5.4 `ApproverCore` and `ApproverUI`: send every answer at once, remove the sending on leave, the stages `undo`, `takingBack` and `sent`, Undo after a yes followed by `End it`, the texts of design.md point 7, "Say why" with `decision.hold` and the second denial, thirty seconds with VoiceOver on the Mac, no Undo without `hold_ms` or `features.undo`; verify the tests of `DeckTests`, `PanelTests`, `DecisionFlowTests` and `WordingTests` named in implementation-plan.md pass
- [ ] 5.5 Run the apps' tests against the real hub with a box that holds for one second; verify `anApprovalCountsWithoutTheApp` and the existing `RealHubTests` pass
- [ ] 5.6 Take the pictures of both bars (after a yes, taking back, too late) with `DeckRenderTests` and `PanelRenderTests` and put the small choices that are the owner's (the three "too late" and "taking back" texts) on one review card, with what was built selected; verify the card is answered and the pictures match

## 6. With the owner

- [ ] 6.1 Try it on his phone and Mac, on the Mac's own box and on the remote one: deny and undo, approve and undo, approve and leave the app, a note after a denial, an undo that is too late; verify the agent gets its access only after six seconds and never after an undo

## 7. Integration

- [x] 7.1 Run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`; verify they are clean and green
- [x] 7.2 Run `openspec validate decision-undo --strict`; verify it is valid
