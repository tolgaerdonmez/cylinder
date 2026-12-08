# Proposal

## Why

On a Linux box with cylinder's NixOS module, `cy-priv` already tells orchestrators and jobs apart by Unix user, but nothing makes a job run as a different user than its orchestrator: `cy run` starts the job as whoever called it, so a job started by the orchestrator could call `grant`, `approve --quote` or `end` for other grants.
The owner asked to enforce the split on Linux boxes (roadmap issue #19); the design of `linux-priv-boxes` left it as "a separate worker user later makes the role split real".

## What Changes

- **A dedicated worker user.** The NixOS module creates a system user for agent jobs (`services.cylinder.worker`, default `cylinder-worker`) with its own home, a member of `cylinder-agents` (it reads its grant's workspace and lease) and allowed to run `cy-priv` (it mints, decrypts and records pushes with its lease). The module writes it to `[priv] worker` with the job `PATH` in `[priv] worker_path`.
- **Orchestrators are never the worker.** Module evaluation fails when `services.cylinder.orchestrators` names the worker user (or `root`/`cylinder` is chosen as the worker); at run time `cy-priv` refuses every orchestrator operation to the worker user even if a hand-written config lists it.
- **Orchestrators start jobs as the worker.** A second sudo rule lets the orchestrators (and only them) run commands as the worker user. On a box with `[priv] worker`, `cy run` called by an orchestrator starts the job as the worker (`sudo -n -u <worker> --preserve-env=<names> -- <cmd>`) with only the workspace environment, the job `PATH` and terminal/locale variables; nothing else of the orchestrator's environment reaches the job. A `cy run` by the worker itself runs directly; any other caller is refused (`run.worker`) before the grant is touched. Jobs keep getting credentials through their grant's lease, as before.
- **`cy doctor` reports the split.** On a privileged box doctor says `jobs: worker-user (<name>)` or `jobs: shared-user` with a warning when no worker is configured, the worker user is missing, or the worker is listed as an orchestrator.
- **Tests.** Unit and integration tests for the launch, the runtime refusal and doctor; the NixOS VM test now runs a job started by the orchestrator and proves it runs as the worker, cannot grant, list, approve, resume or end another grant, and still mints through its lease; a flake check proves the module refuses a worker that is an orchestrator.

## Capabilities

### New Capabilities

- `worker-user`: the dedicated worker user on a privileged Linux box, how orchestrators start jobs as it, the runtime refusal of orchestrator operations to it, and doctor's report of the split.

### Modified Capabilities

None - `openspec/specs/` is still empty (`linux-priv-boxes` is not archived). This change amends two of its requirements in effect: the module now adds a second sudo rule (orchestrators may run commands as the worker), and the worker user is never an orchestrator even when listed. Archiving both changes should fold that into `privileged-interface`.

## Impact

- Code: `src/privileged/mod.rs` (`[priv] worker`, `worker_path`, `worker_command`; the worker is never an orchestrator; job separation for doctor), new `src/privileged/worker.rs` (how `cy run` launches a job), `src/commands/run.rs` (start the job through the launch), `src/cli.rs` (doctor's `jobs` field and warnings).
- Nix: `nix/module.nix` (worker option and user, assertions, second sudo rule, orchestrators and worker added to the `cy-priv` rule), `nix/tests/linux-priv.nix` (jobs as the worker), new `nix/tests/worker-not-orchestrator.nix` and its `flake.nix` check.
- Docs: README "Linux boxes and remote boxes".
- Out of scope: separating jobs from each other (every job runs as the one worker user and every `cylinder-agents` member can read every grant's lease; issue #19 keeps it as the next step); secret delivery through `cy-priv` (`cy run` still refuses `secret:` grants there); non-NixOS Linux.
