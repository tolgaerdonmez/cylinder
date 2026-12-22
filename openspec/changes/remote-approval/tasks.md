# Tasks

Each group is one piece of `implementation-plan.md` with its own files. Groups 1, 2 and 3 start at once; 4 starts when 3.1 compiles; 5 after 1; 6 after 2; 7 after 2 and 5; 8 after 2 (8.4 and 8.5 after 5); 9 after 7. Run only the narrow tests named in a task on a Mac; the full suite and the VM tests run in CI.

## 1. Piece A: approval objects (`crates/cylinder-approval`)

- [x] 1.1 Create the crate and add both new workspace members (`crates/cylinder-approval`, `crates/cylinder-hub`) to the root `Cargo.toml`; verify `cargo check -p cylinder-approval` passes
- [x] 1.2 Implement key strings, fingerprints, `Signed`, the domains and the request, decision, command and roster bodies as in `contract.md` section 3 and 4; verify the round-trip unit tests in each module pass
- [x] 1.3 Implement `check_decision` (device and owner key), `check_command` and `accept_roster` with typed refusal reasons; verify the unit tests `a_word_only_device_cannot_approve_strong`, `a_foreign_owner_key_is_refused`, `a_wider_constraint_is_refused`, `roster_only_forwards_and_only_from_the_owner` pass
- [x] 1.4 Implement pairing (claim bytes, MAC, six words with the embedded BIP-39 English list), the client auth string and the box sync body, and the software signers behind the `soft` feature; verify their unit tests pass
- [x] 1.5 Write `vectors/v1/*.json` (the files named in `contract.md` section 7) from a generator test and add `tests/vectors.rs`; verify `cargo test -p cylinder-approval` passes with `positive_cases` and `negative_cases`
- [x] 1.6 Accept both forms of the P-256 `s` value and add a vector with a non-normalized `s` to `decision-approve.json`; add a crate README that lists the vector files and how to regenerate them; verify the vector test passes

## 2. Piece B: grant coordination (`src/grant/`, `src/kernel/`)

- [x] 2.1 Add the grant columns and `[grants] approved_ttl`; add `grant::sweep` for overdue pending and unused approved grants and call it from list, show, approve, resume and `maintain`; verify `an_overdue_pending_grant_is_expired_by_list` and `an_unused_approval_expires` pass in `cargo test --test grants`
- [x] 2.2 Let `word` accept an owner factor in `Kernel::check_approval`; verify `word_accepts_an_owner_factor` passes in `cargo test --test kernel`
- [x] 2.3 Store the prompt and the explanation with the grant, add `access`, `severity`, a plain `text` per capability and risk `level`, add `--what` and `--why` and require both for `word` and `strong`; verify `an_explanation_is_stored_and_shown_last`, `an_unexplained_request_is_refused`, `an_auto_grant_needs_no_explanation`, `capabilities_have_plain_words`, `admin_access_is_high_and_danger` and `an_explanation_cannot_forge_risk_lines` pass
- [x] 2.4 Extract `approve::apply_factor` (note, shortened lifetime, `decided_by`, device) and add `grant::deny` and `cy deny`; verify `deny_moves_to_denied` and `a_job_cannot_deny` pass
- [x] 2.5 Add child-grant limits (depth one, three open, active parent), the lifetime cap and the cascade on end and expiry, each refusal audited; verify `a_job_asks_for_a_child_grant`, `a_fourth_open_request_is_refused`, `a_child_cannot_ask`, `ending_a_parent_ends_its_children` and `a_child_is_capped_by_its_parent` pass
- [x] 2.6 Add the pending result fields (`request`, `wait`) and `src/grant/wait.rs` with `cy grant wait` on a no-op syncer; verify `a_pending_result_names_the_wait_command`, `wait_shows_the_owners_note` and `wait_times_out_pending` pass
- [x] 2.7 Update the grants section of `docs/guide.md` for `--what` and `--why`, `cy deny`, `cy grant wait` and the two expiry rules; verify the commands shown match `cy --help`

## 3. Piece C1: hub core (`crates/cylinder-hub`)

- [x] 3.1 Create the crate with `cy-hub serve` (`--listen`, `--socket`, `--dir`, `--owner-key`, `--local-box`, `--cy`, `--on-pending`, `--dev`), the SQLite store and `GET /v1/info`; verify `starts_in_an_empty_folder` and `info_over_a_socket` pass
- [x] 3.2 Implement the roster endpoint with owner-key pinning, device call authentication (skew, nonce, revoked, the summary's longer validity with a repeatable nonce) and box body authentication; verify `a_foreign_roster_is_refused`, `a_removed_device_is_revoked` and `a_nonce_works_once` pass
- [x] 3.3 Implement `POST /v1/box/sync` (requests, resolutions, grants, audit, command results, wait, the 50-request limit) and the events table; verify `a_request_is_listed_and_announced`, `an_unknown_box_is_refused`, `a_waiting_sync_returns_on_a_decision` and `the_51st_request_is_refused` pass
- [x] 3.4 Implement the request list and detail, the decision call with every error of `contract.md` 5.2, retry safety, `last_refusal` and the hub-side expiry; verify `a_remote_decision_is_submitted_then_approved`, `already_decided_names_who`, `a_refusal_is_shown` and `a_silent_boxes_request_expires` pass
- [x] 3.5 Implement server-sent events with resume and reset, and `GET /v1/summary` with `since` and `wait`; verify `resume_has_no_gap_and_no_repeat` and `summary_counts_and_waits` pass
- [x] 3.6 Implement pairing relay (box side and client side), `GET /v1/devices`, `DELETE /v1/devices/self` and the push stub; verify `one_claim_per_offer` and `push_is_501` pass
- [x] 3.7 Implement the local sync trigger (one child at a time, on arrival and every 60 seconds) and the `on_pending` hook; verify `a_local_decision_triggers_the_local_sync` and `the_hook_gets_no_agent_text` pass

## 4. Piece C2: feed, grants and development tools (`crates/cylinder-hub`)

- [x] 4.1 Implement audit intake with the chain check, levels and `decided_by`, the default feed with hourly rollups, filters and the 90-day bound; verify `a_gap_is_flagged`, `levels`, `events_name_who_decided`, `routine_events_roll_up`, `a_rollup_opens`, `waiting_is_attention` and `old_activity_is_dropped` pass
- [x] 4.2 Implement `GET /v1/activity/stats`, the grants list and detail, and the commands endpoints with `queued`, `applied`, `already_ended`, `refused` and `expired`; verify `stats_per_day_and_box`, `sorted_by_tier_with_counts`, `a_local_command_is_applied` and `a_remote_command_is_queued_then_applied` pass
- [x] 4.3 Implement `cy-hub dev box` (init with a generated owner key, request, grants, activity, sync loop) and `cy-hub dev device` (pair, requests, decide, end, events) with software keys; verify `dev_box_and_dev_device_loop` passes
- [x] 4.4 Write `crates/cylinder-hub/README.md` with the Try 1 steps (two terminals, a temporary folder) and run them once by hand; verify a request created by the development box is approved by the development device and the box reports it

## 5. Piece D: box side (`src/approval/`, `cy approvals`, `cy device`)

- [x] 5.1 Add `src/approval/store.rs` (approval key, roster file, the two tables) and `request.rs` (build and sign a request from a grant, its stored prompt and what the box observed); verify `a_strong_grant_stores_a_signed_request`, `no_roster_no_request` and `observed_is_null_without_separation` pass in `cargo test --test approvals`
- [x] 5.2 Add `apply.rs` for decisions (device and owner key) and commands on top of piece B's `apply_factor`, `deny` and `end`, with `approval.refused` audit records; verify `a_device_approves_a_strong_request`, `a_device_approves_a_word_request`, `a_refused_decision_is_audited_and_stays_pending`, `a_request_is_decided_once`, `a_device_denies_with_a_note`, `a_constraint_shortens_the_lifetime`, `a_device_ends_a_grant_and_its_children` and `a_command_applies_once` pass
- [x] 5.3 Close requests on local resolutions (an orchestrator's reason, local factor, deny, withdraw, expiry); verify `an_orchestrators_approval_closes_the_request`, `a_local_approval_closes_the_request` and `ending_a_pending_grant_withdraws_the_request` pass
- [x] 5.4 Add `sync.rs` (build a signed body with scope, take an answer in the order roster, decisions, commands, acknowledgements) and `carrier.rs` (time limits, the five-minute breaker); verify `acknowledged_records_are_not_sent_again` and `a_newer_roster_is_taken_before_decisions` pass with an in-memory carrier
- [x] 5.5 Add `owner.rs` and `cy approvals init|status|sync`; verify `init_writes_roster_one`, `init_needs_the_owner_key` and `status_says_advisory_without_separation` pass in `cargo test --test devices`
- [x] 5.6 Add `cy device pair|list|remove` (offer, claim check, six words, prompt text "add an approver device", `--json` lines that end when standard input closes as in `contract.md` 5.3, `--allow-no-presence`, replace by name, tiers by presence); verify `pair_prints_a_link`, `an_offer_expires`, `closing_stdin_cancels_the_offer`, `a_device_is_paired`, `a_claim_with_a_wrong_mac_is_rejected`, `a_declined_prompt_rejects`, `a_mac_device_needs_presence`, `presence_none_gets_word_only`, `the_same_name_replaces` and `a_removed_device_is_refused` pass

## 6. Piece G: `cy axi request` (`plugins/axi`)

- [x] 6.1 Add `cy axi request` and `cy axi grant <id> --wait` as thin wrappers with `help` lines, and update the skill text; verify `request_prints_how_to_wait` passes in `cargo test --test axi request`

## 7. Piece E: wiring (root crate, runs alone on these files)

- [x] 7.1 Register `cy approvals`, `cy device`, `cy deny` and `cy grant wait` in `src/cli.rs`, add the crate dependencies, and store the request inside the pending-grant transaction; verify `cy grant show --json` on a pending grant with a roster shows `request`
- [x] 7.2 Sync after grant commands and in `maintain`, never on hot paths, and give `cy grant wait` the real syncer; verify `wait_returns_the_issued_grant`, `wait_notices_a_local_approval_without_a_hub`, `a_dead_hub_does_not_block_a_grant` and `an_auto_grant_shows_up_at_the_hub` pass in `cargo test --test approval_flow`
- [x] 7.3 Make `cy approve` (no reason) and `cy deny` sign a decision with the owner key on a machine whose Keychain root holds it; verify `cy_approve_signs_with_the_owner_key` and `a_forged_decision_from_the_hub_is_refused` pass
- [x] 7.4 Audit `approval.waiting` when policy acceptance, a Kubernetes role or SSH key registration ends as pending; verify `a_pending_acceptance_is_audited_as_waiting` passes in `cargo test --test policy_cli`

## 8. Piece F: `cy-priv` and NixOS (also touched by a later "Mac as a box" change)

- [x] 8.1 Add the operations `request`, `wait-state` and `deny` with handlers in `src/privileged/approvals.rs`, authenticated by the parent's lease for jobs, and let a job end its own pending child; verify `a_worker_requests_with_its_lease`, `another_grants_lease_is_refused`, `a_worker_cannot_approve_or_deny` and `a_job_request_records_what_the_box_observed` pass in `cargo test --test priv`
- [x] 8.2 Route `cy grant` from inside a grant, `cy grant wait` and `cy deny` through the `cy-priv` client; verify the same tests pass through the client path
- [x] 8.3 Add the owner-signed action `approvals` (store the roster, create the key, answer with the public key and separation) and `cy approvals enable-box`; verify `enable_box_installs_the_roster` passes in `cargo test --test remote_boxes` and `a_roster_from_another_key_is_refused` in `cargo test --test priv`
- [x] 8.4 Add `sync-out` and `sync-in` with the `syncer` role and the job scope, and make `cy approvals sync` use them on a `cy-priv` box; verify `a_job_gets_a_scoped_sync_body` passes
- [x] 8.5 Add the `cylinder-sync` user, service and one-minute timer to `nix/module.nix` and extend `nix/tests/linux-priv.nix` with a worker request, a device approval through a hub in the VM and an end-grant command; verify the VM test passes in CI
- [x] 8.6 Document remote boxes (enable, the timer, what a box does when the hub is away) in `docs/guide.md`; verify the commands match `cy --help`

## 9. Piece H: docs and packaging

- [x] 9.1 Copy `contract.md` to `docs/approval-contract.md` and link it from `README.md`; verify the two files are identical
- [x] 9.2 Write the setup section in `docs/guide.md` (init, starting `cy-hub` as a login service, Tailscale Serve: read `tailscale serve status`, pick a free HTTPS port, never replace an entry, never use Funnel; pairing, Try 2 and Try 3) and the limits in `SECURITY.md` (design D10, the Mac sleeps, reports are not signed, `presence` is declared); verify every limit of design D9 and D10 is stated
- [x] 9.3 Build and install `cy-hub` in `nix/package.nix`; verify the darwin `nix build` in CI contains `bin/cy-hub`
- [ ] 9.4 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` and the VM tests in CI, and `openspec validate remote-approval --strict`; verify all are green
- [ ] 9.5 Try 2 on the owner's Mac with him: `cy approvals init`, `cy-hub serve`, pair a device, approve one `word` and one `strong` grant, end a grant; verify `cy grant list` shows no grant pending past its deadline
