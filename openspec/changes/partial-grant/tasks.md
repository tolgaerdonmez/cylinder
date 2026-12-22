# Tasks

## 1. Contract and objects

- [x] 1.1 Add 1.11 to both contract files; verify they are identical
- [x] 1.2 Add `partial.rs`, `Subject.partial`, `Constraints.capabilities` and the check in `check_decision`; verify the crate's unit tests pass
- [x] 1.3 Generate `request-grant-partial.json` and `decision-approve-partial.json` and add the negative cases; verify `positive_cases` and `negative_cases` pass

## 2. Grant core

- [x] 2.1 Add the column `refused`; narrow capabilities, repositories, variables and mode in the approve transaction; audit what was refused; verify `cargo test --test grants partial` passes
- [x] 2.2 Mint per repository for such grants; verify `cargo test --test github partial` passes
- [x] 2.3 Hold a job's request for something refused at the level of the refusal; verify `a_refused_capability_is_not_given_to_the_job_by_a_rule` passes
- [x] 2.4 Add `cy approve --only`, locally, with the owner key and through `cy-priv`; verify the tests named `partial` in `approvals` and `priv` pass
- [x] 2.5 Tell the agent: result, text and `help`; verify `the_agent_is_told_what_was_refused` passes
- [x] 2.6 Offer a part only when the App can give it, and fail at the issue instead of using the user token; verify `a_part_is_offered_only_when_the_app_can_give_it` and `a_partial_grant_never_falls_back_to_the_user_token` pass

## 3. Hub

- [x] 3.1 Add `features.partial`, `refused` and `decided_at` on grants, and the activity; verify the hub's tests named `partial` pass
- [x] 3.2 Let `cy-hub dev box` offer it and `cy-hub dev device approve` take `--only`; verify `dev_device_approves_in_part` passes

## 4. Agents and docs

- [x] 4.1 Show it in `cy axi` and the skill; verify `a_partial_grant_names_what_was_refused` passes in `cargo test --test axi`
- [x] 4.2 Update the guide and `SECURITY.md`; verify the commands match `cy --help`

## 5. Integration

- [ ] 5.1 Run the full suite and the VM test in CI; verify they are green
- [ ] 5.2 Try it with the owner: one request, one switch off in the app; verify the job gets only the rest
