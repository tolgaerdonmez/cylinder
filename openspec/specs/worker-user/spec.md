# worker-user Specification

## Purpose
On a Linux box with cylinder's NixOS module, agent jobs run as a dedicated worker user that is never an orchestrator, so a job cannot use the orchestrator operations of the privileged interface.

## Requirements

### Requirement: Worker user in the NixOS module
The module SHALL create a system user for agent jobs, named by `services.cylinder.worker` (default `cylinder-worker`), with its own home directory, a login shell and membership in `cylinder-agents`, allowed to run `cy-priv` as `cylinder`. It SHALL write the name to `[priv] worker` and the job `PATH` to `[priv] worker_path` in `/etc/cylinder/cylinder.toml`.

#### Scenario: Module evaluates with a worker
- **WHEN** a NixOS configuration enables the module with `orchestrators = [ "orch" ]`
- **THEN** the system has the `cylinder-worker` user in `cylinder-agents`, `[priv] worker = "cylinder-worker"`, and the worker may run `cy-priv` without arguments as `cylinder`

### Requirement: Orchestrators reach cy-priv without being listed as users
The module SHALL let every orchestrator run `cy-priv` and join `cylinder-agents` even when it is not listed in `services.cylinder.users`.

#### Scenario: Orchestrator only in orchestrators
- **WHEN** `orch` is listed in `orchestrators` but not in `users`
- **THEN** `orch` can grant through `cy-priv` and read its grants' workspaces

### Requirement: The worker is never an orchestrator
Module evaluation SHALL fail when `services.cylinder.orchestrators` names the worker user, or when the worker is `root` or `cylinder`. Under `cy-priv`, a caller whose user name is `[priv] worker` SHALL be refused every orchestrator operation with `priv.role`, even when `[priv] orchestrators` lists it.

#### Scenario: Module refuses an orchestrator worker
- **WHEN** a configuration sets `orchestrators = [ "cylinder-worker" ]` with the default worker
- **THEN** evaluation fails with an assertion that the worker must not be an orchestrator

#### Scenario: Hand-written config lists the worker as an orchestrator
- **WHEN** `[priv] orchestrators` names the worker and the worker sends `grant`
- **THEN** `cy-priv` refuses it with `priv.role`

### Requirement: Only orchestrators may become the worker
The module SHALL add one more sudo rule: the orchestrators may run commands as the worker user without a password. No other user SHALL be allowed to run anything as the worker.

#### Scenario: Sudo to the worker (NixOS VM)
- **WHEN** a user that is not an orchestrator runs `sudo -n -u cylinder-worker id`
- **THEN** sudo refuses it, while the orchestrator's same command succeeds

### Requirement: cy run starts the job as the worker
On a box with `[priv] worker`, `cy run` called by an orchestrator SHALL start the command as the worker through `[priv] worker_command` (default `sudo -n -u <worker> --preserve-env=<names> --`). `cy run` called by the worker SHALL start the command directly. Any other caller SHALL be refused with `run.worker` before the grant is slid or its run lock is taken. The run lock, `--end-on-exit` and signal forwarding SHALL behave as for a job started directly.

#### Scenario: The orchestrator starts a job
- **WHEN** an orchestrator runs `cy run --grant <g> --end-on-exit -- <job>`
- **THEN** the job runs as the worker user with its home and `CYLINDER_GRANT` set, and the grant ends when the job exits

#### Scenario: The worker runs a job itself
- **WHEN** the worker user runs `cy run --grant <g> -- <cmd>`
- **THEN** the command starts directly, without the worker command

#### Scenario: Neither orchestrator nor worker
- **WHEN** a user that is neither an orchestrator nor the worker runs `cy run` on a box with a worker
- **THEN** it fails with `run.worker`, nothing starts, and the grant is not slid

### Requirement: The job's environment
A job started as the worker SHALL get exactly the grant's workspace environment, `PATH` with the workspace `bin/` first followed by `[priv] worker_path` (else the caller's `PATH`), and the caller's `TERM`, `COLORTERM`, `LANG`, `LANGUAGE`, `TZ` and `LC_*`. Nothing else of the caller's environment SHALL reach the job.

#### Scenario: Orchestrator variables stay behind
- **WHEN** an orchestrator with `GH_TOKEN` and other variables of its own starts a job
- **THEN** the job sees none of them, its `PATH` starts with the workspace `bin/`, and `TERM` is kept

### Requirement: Jobs use cy-priv only through their lease
A job started as the worker SHALL keep getting its grant's credentials through its lease (`mint`, `decrypt`, `pushed`, and `end` and `show` of its own grant) and SHALL be refused every orchestrator operation.

#### Scenario: A job cannot call orchestrator operations (NixOS VM)
- **WHEN** a job started by the orchestrator with `cy run` tries `cy grant`, `cy grant list`, `cy grant resume`, `cy approve --quote` and `cy grant end` of another grant
- **THEN** each is refused with `priv.role`, while the job's git credential helper mints a token for its own grant

### Requirement: Doctor reports whether jobs share the orchestrator's user
On a privileged box `cy doctor` SHALL report `jobs`: `worker-user` with the worker's name when `[priv] worker` names an existing user that is not listed as an orchestrator, else `shared-user` with a warning that names the cause (no worker configured, the worker user does not exist, or the worker is listed in `[priv] orchestrators`).

#### Scenario: Worker configured
- **WHEN** `cy doctor` runs on a box whose `[priv] worker` names an existing non-orchestrator user
- **THEN** it reports `jobs: worker-user` and the worker's name, with no job warning

#### Scenario: No worker
- **WHEN** `cy doctor` runs on a privileged box without `[priv] worker`
- **THEN** it reports `jobs: shared-user` and warns that jobs and the orchestrator share a user
