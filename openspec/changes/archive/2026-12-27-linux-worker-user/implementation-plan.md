# Implementation Plan

## Technical Decisions

### D1: Where the worker is configured

- **Options considered**:
  - A `[priv.worker]` table with its own fields.
  - Flat `[priv] worker`, `worker_path` and `worker_command` next to `orchestrators`, `path` and `command`.
- **Choice**: flat fields in `PrivConfig`.
- **Rationale**: the same shape as the existing `[priv]` fields; `worker_command` mirrors `command` (an override for tests and unusual sudo setups).

### D2: The launch command

- **Options considered**:
  - `sudo -n -u <worker> VAR=value … <cmd>` - values visible in the process list.
  - `sudo -n -u <worker> --preserve-env=<names> -- <cmd>` with the child's environment cleared and rebuilt.
- **Choice**: `--preserve-env`, the names sorted; `[priv] worker_command` replaces the whole prefix (used verbatim, the environment still rebuilt).
- **Rationale**: design - "A rebuilt environment"; values stay out of argv; the rule's `ALL` command implies `SETENV`, which sudo requires for both forms.

### D3: Who the caller is on the client

- **Options considered**:
  - Ask `cy-priv` (a new op that answers the caller's role).
  - Read `[priv]` and `/etc/passwd` locally (`getuid`, then the name).
- **Choice**: local, with the same `is_orchestrator` rule `cy-priv` uses.
- **Rationale**: the client check only picks the launch and gives a clear error; `cy-priv` and sudo remain the enforcement, so no new op is needed.

### D4: The runtime refusal

- **Options considered**:
  - Leave it to the module assertion.
  - `PrivConfig::is_orchestrator` returns false for the worker's name.
- **Choice**: both.
- **Rationale**: spec - "The worker is never an orchestrator" covers hand-written configs.

### D5: Doctor's report

- **Options considered**:
  - Change `separation` (`cylinder-user`) to a combined value.
  - A new `jobs` field (`worker-user` / `shared-user`) plus `worker` and warnings.
- **Choice**: the new field; `separation` keeps its meaning (root material vs agents).
- **Rationale**: existing consumers (`cy axi doctor`, tests) read `separation`; the job split is a separate fact.

### D6: Proving the module assertion

- **Options considered**:
  - A VM test with a broken config (cannot boot what does not evaluate).
  - A flake check that evaluates a NixOS system with the worker as orchestrator and asserts the failed assertion message.
- **Choice**: the evaluation check `checks.<linux>.worker-not-orchestrator`.
- **Rationale**: assertions are evaluation-time; the check is cheap and also runs as `nix eval` on a Mac.

## File / Module Layout

- `src/privileged/mod.rs` (modified) - `PrivConfig` gains `worker`, `worker_path`, `worker_command`; `is_orchestrator` excludes the worker; `user_id`; `jobs` (doctor's view).
- `src/privileged/worker.rs` (new) - `Launch` (direct or as the worker), the caller check, the job environment and the worker command.
- `src/commands/run.rs` (modified) - picks the launch before `start_privileged` and builds the child through it.
- `src/cli.rs` (modified) - doctor's `jobs`, `worker` and warnings on a privileged box.
- `nix/module.nix` (modified) - `worker` option, the user, assertions, rules, `[priv] worker*`.
- `nix/tests/linux-priv.nix` (modified) - jobs as the worker.
- `nix/tests/worker-not-orchestrator.nix` (new), `flake.nix` (modified) - the evaluation check.
- `tests/priv.rs`, `tests/priv_support/mod.rs` (modified) - worker launch, refusal and doctor tests; helpers for `[priv]` lines and the test `etc/passwd`.
- `README.md` (modified) - the worker user in "Linux boxes and remote boxes".

## Data & Migrations

None - no state change. Existing boxes get the worker user on their next `nixos-rebuild switch`; an orchestrator listed only in `users` keeps working.

## Build Steps

1. `[priv]` fields, `is_orchestrator`, `user_id`, `jobs` in `src/privileged/mod.rs` with unit tests.
2. `src/privileged/worker.rs` and the launch in `src/commands/run.rs`; unit tests for the environment and command; integration tests in `tests/priv.rs`.
3. Doctor's `jobs` in `src/cli.rs`; integration test.
4. Module, VM test, evaluation check, flake; `nix eval` of both checks and `nix flake check --no-build`-style evaluation on the Mac.
5. README; fmt, clippy, tests, `openspec validate --strict`; the VM test and the eval check on a temporary x86_64 Hetzner server.

## Test Plan

Unit (`cargo test`):

- `privileged::tests::the_worker_is_never_an_orchestrator` - The worker is never an orchestrator / hand-written config.
- `privileged::tests::jobs_report` - Doctor / worker configured, no worker, missing user, listed as orchestrator.
- `privileged::worker::tests::default_command_preserves_the_job_env`, `job_env_keeps_only_terminal_and_locale` - Orchestrators start jobs / environment.

Integration (`tests/priv.rs`, test root, a fake worker command that records its arguments and environment):

- `an_orchestrator_starts_the_job_as_the_worker` - The orchestrator starts a job (environment, PATH, `--end-on-exit`).
- `the_worker_runs_its_job_directly` - The worker runs a job itself.
- `other_users_cannot_start_jobs` - Neither orchestrator nor worker (grant not slid).
- `the_worker_is_refused_orchestrator_operations` - Hand-written config lists the worker.
- `doctor_reports_the_job_split` - Doctor / worker configured, no worker.

NixOS (x86_64-linux):

- `checks.x86_64-linux.linux-priv` - Module evaluates with a worker; Only orchestrators may become the worker; The orchestrator starts a job (real sudo: user, `HOME`, `PATH`, environment); A job cannot call orchestrator operations; Doctor / worker configured.
- `checks.x86_64-linux.worker-not-orchestrator` - Module refuses an orchestrator worker.

## Verification

- `cargo fmt --check` - clean.
- `cargo clippy --all-targets -- -D warnings` - clean.
- `cargo test --workspace` - all pass.
- `npx -y @fission-ai/openspec@1.14.3 validate linux-worker-user --strict` - valid.
- `nix eval .#checks.x86_64-linux.worker-not-orchestrator.drvPath` and `.#checks.x86_64-linux.linux-priv.drvPath` - evaluate on the Mac.
- On a temporary x86_64 Hetzner server: `nix build .#checks.x86_64-linux.linux-priv .#checks.x86_64-linux.worker-not-orchestrator -L` - pass; server and SSH key deleted afterwards.
