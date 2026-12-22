# Tasks

Each group is one build step of `implementation-plan.md`. Times are agent time.
Order: 1 first. 2 after 1 and after task 2.5 of `remote-approval` is merged. 3 after 2 and after task 8.1 of `remote-approval`. 4 after 1, next to 2. 5 after 3 and 4. 6 after 2, because both touch `src/grant/approve.rs`; its last task after 3.
In sequence about three hours, with 4 next to 2 about two and a half, plus 20 to 40 minutes of waiting for CI and the VM test. Run only the named tests on a Mac; the full suite and the VM test run in CI.

## 1. Objects (`crates/cylinder-approval`), about 20 minutes

- [x] 1.1 Add `Scope` and `Constraints.scope`, and `Subject.command`, `Subject.scopes` and `Subject.once_ttl_ms` with the command limits of `contract-1.9.md`; verify `a_scope_round_trips` passes
- [x] 1.2 Make `check_decision` refuse a scope the request did not offer; verify `a_scope_the_request_did_not_offer_is_refused` and `an_unknown_scope_is_refused` pass
- [x] 1.3 Write `request-grant-job.json` and `decision-approve-scope.json` from the generator test, add `scope-not-offered` and `scope-unknown` to `negative.json`, and list the files in the crate README; verify `cargo test -p cylinder-approval` passes with `positive_cases` and `negative_cases`

## 2. Grant core (`src/grant/`, `src/commands/`), about 50 minutes

- [x] 2.1 Add the columns `scope`, `command` and `run_started_at` and `[grants] once_ttl`; accept `cy grant … -- <command>` from inside a grant and store the command; verify `a_named_command_is_stored` and `a_command_with_a_line_break_is_refused` pass in `cargo test --test grants`
- [x] 2.2 Add `Applied.scope`: store it, take `once` when a child is approved without one, cut a `once` grant's lifetime to `once_ttl`, refuse a scope on a grant that is not a child; add `cy approve --scope` with the terminal question and the scope in the owner's prompt; verify `cy_approve_takes_the_scope`, `cy_approve_without_a_terminal_takes_once` and `a_once_grant_is_capped` pass
- [x] 2.3 Add `src/grant/scope.rs` with the rules of a `once` grant and use them in `cy run` and at the three places that mint: one run, end on exit whatever the caller asked, tokens only while the run lock is held; verify `a_once_grant_runs_once`, `a_once_grant_ends_with_its_run` and `a_once_grant_mints_only_while_it_runs` pass
- [x] 2.4 Make `cy run` start the stored command of a `once` grant, refuse another before the run is used, and audit the command that was started; verify `a_once_grant_runs_the_named_command` and `another_command_is_refused` pass
- [x] 2.5 Add `grant::covering` and use it where a token is minted for a lease, with the parent named in the child's `lease.minted` record; verify `an_extension_is_served_through_the_parents_lease`, `an_extension_leaves_the_parent_unchanged` and `a_once_child_is_not_an_extension` pass
- [x] 2.6 Show `scope` and `command` in the result, `cy grant show` and `cy grant list`, with the help line for each scope, and add the end of a grant for one run to the scenario "A child never outlives its parent" in `remote-approval`; verify `the_result_says_how_to_run_a_once_grant` passes and `openspec validate remote-approval --strict` is valid

## 3. Box side and `cy-priv` (`src/approval/`, `src/privileged/`), about 40 minutes

- [x] 3.1 Put `command`, `scopes` and `once_ttl_ms` into the signed request of a child grant and nothing into others; verify `a_child_request_carries_command_and_scopes` and `a_first_grant_offers_no_scopes` pass in `cargo test --test approvals`
- [x] 3.2 Pass `constraints.scope` of a verified device or owner-key decision to the approval, and let `cy approve --scope` sign it into the owner-key decision; verify `a_device_extends_the_job`, `a_device_approval_without_a_scope_is_for_one_run` and `a_scope_that_was_not_offered_stays_pending` pass
- [x] 3.3 Add `command` to the `request` operation and `scope` to `approve`, and apply the `once` rules and `covering` in the `run` and `mint` operations; verify `a_worker_names_a_command`, `a_worker_cannot_run_a_once_grant_twice`, `a_once_grant_mints_nothing_before_its_run` and `a_worker_mints_for_an_extension_with_its_own_lease` pass in `cargo test --test priv`
- [x] 3.4 Extend `nix/tests/linux-priv.nix`: a worker asks with a command, a device approves for one run, a second run is refused, a second request is approved until the job ends and the worker's own lease reaches the repository; verify the VM test passes in CI

## 4. Hub (`crates/cylinder-hub`), about 20 minutes

- [x] 4.1 Take and list `scope` and `command` on grants and add `features.scope` to `GET /v1/info`; verify `a_grant_reports_its_scope` and `info_names_the_scope_feature` pass
- [x] 4.2 Let `cy-hub dev box request` take a parent and a command and `cy-hub dev device decide` take `--scope`, and add the two steps to the crate README; verify `dev_device_decides_with_a_scope` passes

## 5. `cy axi`, docs and contract, about 20 minutes

- [x] 5.1 Pass a command through `cy axi request … -- <command>` and say in the skill text when to name one and what each scope gives the agent; verify `request_passes_the_command` passes in `cargo test --test axi`
- [x] 5.2 Apply `contract-1.9.md` to `openspec/changes/remote-approval/contract.md` and `docs/approval-contract.md` (status, sections, change list); verify the two files are identical and say 1.9
- [x] 5.3 Describe both scopes in `docs/guide.md`, and in `SECURITY.md` what a grant for one run does not limit (the command is recorded and not checked, the `user` mode token, every limit on a Mac); verify the commands shown match `cy --help` and each row of the table under "What only this run means" in `design.md` is stated

## 6. Approval levels (design D6), about 40 minutes

- [x] 6.1 Let `cy approve --reason` approve a `word` grant as `decided_by: orchestrator`, without a code, with `--quote` as its old name, and refuse a reason for `strong`; verify `an_orchestrator_approves_a_word_grant_in_its_own_name`, `quote_is_recorded_as_the_orchestrators`, `strong_request_stays_pending_without_a_terminal_and_checks_the_passphrase` and `a_reason_is_not_enough_for_strong` pass
- [x] 6.2 Record an orchestrator's denial the same way, with a reason; verify `an_orchestrator_denies_in_its_own_name` passes
- [x] 6.3 Let the owner approve a `word` grant with `cy approve <id>` on every box; verify `the_owner_decides_a_word_grant_too` passes
- [x] 6.4 Take the reason in `cy-priv` from orchestrators only; verify `an_orchestrator_decides_word_and_never_strong` and `a_worker_cannot_approve_or_deny` pass in `cargo test --test priv`
- [x] 6.5 Move `workflows=write` and secrets outside `agent/` to `strong`; verify `orchestrator_defaults` passes in `cargo test --test policy`
- [x] 6.6 Add the value `orchestrator` to the wire format, the hub's levels and its development tools; verify `an_orchestrators_approval_closes_the_request` and `an_orchestrators_decisions_are_notable` pass
- [x] 6.7 Use `--reason` in every hint, `cy axi`, the guide, `README.md` and `SECURITY.md`, and update the requirements about quotes in the other changes; verify `cargo test --test axi` passes and `openspec validate --strict` is valid for each changed change
- [x] 6.8 Let an orchestrator pick `--scope` for a `word` request through `cy-priv`, once group 3 is merged; verify `an_orchestrator_picks_the_scope_through_cy_priv` passes in `cargo test --test priv`

## 7. Integration

- [ ] 7.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, the full suite and the VM tests in CI, and `openspec validate grant-scope --strict`; verify all are green
- [ ] 7.2 Try it with the owner on a `cy-priv` box and on his Mac: a job asks with a command, he approves once from a device and once with "until the job ends"; verify the first grant is ended after its run and the second is listed under the job
