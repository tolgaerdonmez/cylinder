# Tasks

## 1. Config and roles

- [x] 1.1 Add `[priv] worker`, `worker_path`, `worker_command`; make `is_orchestrator` refuse the worker; add `user_id` and the doctor view `jobs`; verify the unit tests in `src/privileged/mod.rs` pass

## 2. Starting jobs as the worker

- [x] 2.1 Add `src/privileged/worker.rs` (launch, caller check, job environment, worker command) with unit tests; verify `cargo test --lib worker` passes
- [x] 2.2 Start the job through the launch in `src/commands/run.rs`; add `tests/priv.rs` tests for the orchestrator, the worker and other callers; verify `cargo test --test priv` passes
- [x] 2.3 Refuse orchestrator operations to the worker in `cy-priv`; verify `the_worker_is_refused_orchestrator_operations` passes

## 3. Doctor

- [x] 3.1 Report `jobs` and `worker` with warnings in `cy doctor` on a privileged box; verify `doctor_reports_the_job_split` passes

## 4. NixOS

- [x] 4.1 Add the `worker` option, the user, assertions and sudo rules to `nix/module.nix`; verify `nix eval` of the VM test's derivation
- [x] 4.2 Extend `nix/tests/linux-priv.nix` with jobs started as the worker; add `nix/tests/worker-not-orchestrator.nix` and its flake check; verify both evaluate on the Mac
- [x] 4.3 Document the worker user in `README.md`

## 5. Checks

- [x] 5.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` and `openspec validate linux-worker-user --strict`
- [x] 5.2 Run both NixOS checks on a temporary x86_64 Hetzner server and delete the server and its SSH key afterwards
