# Design

## Context

See proposal.md - Why.
`linux-priv-boxes` gave a NixOS box a `cylinder` user, `cy-priv` behind one sudo rule, and role checks by Unix user: orchestrators are listed in `[priv] orchestrators`, jobs prove their grant with its lease, read from their workspace in `/run/cylinder/workspaces` (group `cylinder-agents`).
`cy run` on such a box asks `cy-priv` for the workspace environment and the run lock, then starts the job as the calling user.

## Goals / Non-Goals

**Goals:**

- Jobs started by an orchestrator never run as the orchestrator's user, on every box with the module.
- A job cannot call orchestrator operations, even if the config was written by hand.
- The owner can see in `cy doctor` whether the split is in place.

**Non-Goals:**

- Separating jobs from each other. Every job runs as the one worker user, and every `cylinder-agents` member can read every grant's lease. Handing the lease over a file descriptor would not help while jobs share a uid (one job can read another's memory and environment), so it does not fall out of this change; a user or group per grant is the next step, tracked on issue #19.
- A per-job sandbox (namespaces, systemd units, resource limits).
- Changing who may call which `cy-priv` operation; the role table stays as it is.

## Approach

```
orchestrator (orch)                          worker (cylinder-worker)                 cylinder
  cy run --grant g -- job
    │ is the caller an orchestrator? (config + /etc/passwd)
    ├─ sudo cy-priv {"op":"run", lease}  ───────────────────────────────────────────►  slide, run lock, workspace env
    │ hold the run lock (read-only flock)
    └─ sudo -n -u cylinder-worker --preserve-env=… -- job
                                               job: workspace env, PATH = ws/bin:worker_path
                                               git / gh / cy ──► sudo cy-priv {"op":"mint", lease} ──►  lease checked
                                               cy grant …   ──► sudo cy-priv {"op":"grant"}       ──►  priv.role (worker)
    wait, forward TERM/HUP, end the grant on exit (--end-on-exit)
```

- **The module** owns the identities: it creates the worker system user (home, shell, `cylinder-agents`), refuses at evaluation an orchestrator that is the worker, adds the orchestrators and the worker to the `cy-priv` rule, and adds one rule `orchestrators ALL=(worker) NOPASSWD: ALL`. It writes `[priv] worker` and `[priv] worker_path`.
- **`cy run` (client)** decides how to start the job before touching the grant: as the worker it starts the job directly; as an orchestrator it starts it through the worker command with a rebuilt environment; anyone else is refused. Everything else about `cy run` (the `run` op, the run lock, `--end-on-exit`, signal forwarding) is unchanged; the wrapper stays the orchestrator's process, and `sudo` relays signals to the job.
- **`cy-priv`** refuses the orchestrator role to the worker user and reports the split in `doctor`, from `[priv]` and `/etc/passwd`.

## Design Decisions

- **sudo to the worker, not a new `cy-priv` op.** Alternatives: a `cy-priv` op that starts the job (the `cylinder` user would need to switch to the worker, which needs root or a sudo rule for `cylinder`, and the job would become a child of the privileged process); `systemd-run --uid` (needs root or a polkit rule and loses the terminal). A sudo rule from orchestrators to the worker keeps `cy-priv` free of process management, keeps the terminal and exit code, and grants orchestrators nothing beyond what they already decide (which command an agent runs).
- **A rebuilt environment, not the orchestrator's.** The orchestrator's environment can carry its own tokens; the job gets only the workspace environment (paths and settings), a `PATH` for the worker, and terminal/locale variables. sudo sets `HOME`, `USER` and `SHELL` from the worker's account. Variables reach sudo through `--preserve-env=<names>`, not on the command line, so they do not show in the process list; the rule's `ALL` command is what allows them.
- **Enforced in two places.** The module refuses a worker orchestrator at evaluation, and `cy-priv` refuses the orchestrator role to the worker at run time, so a hand-edited `/etc/cylinder/cylinder.toml` cannot undo the split.
- **Doctor is read from the config and the user database.** `cy-priv` cannot see who started a running job; the config and `/etc/passwd` say whether jobs can run as a separate user, which is what the owner needs to know.

## Risks / Trade-offs

- [Every orchestrator can run any command as the worker] → intended: the orchestrator already chooses the agent's command; the worker holds no more than what a grant's lease gives a job.
- [Jobs share one user] → one job can read another's lease and act under that grant; documented as the next step on issue #19.
- [sudo policy differences, e.g. `secure_path` or `use_pty`] → the NixOS VM test runs the real sudo of the module and checks the job's user, `HOME`, `PATH` and environment.
- [A job started from a directory the worker cannot read] → it starts there and fails on relative paths; the README says to run jobs from a directory the worker can use.
