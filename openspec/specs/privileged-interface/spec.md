# privileged-interface Specification

## Purpose
On Linux, root material and cylinder's state belong to a dedicated `cylinder` user, and every operation that crosses into it goes through one argument-less entry point whose only input is a validated request on stdin.

## Requirements

### Requirement: One argument-less entry point
`cy-priv` SHALL accept no command-line arguments; any argument SHALL be refused with exit 2 before anything is read or written. Its only input SHALL be one JSON request on stdin of at most 1 MiB, with a version `v = 1`, an `op` and only the fields that op defines.

#### Scenario: Forged state directory
- **WHEN** `cy-priv --state-dir /tmp/x` runs
- **THEN** it exits 2 and nothing is created or read under `/tmp/x`

#### Scenario: Unknown field or op
- **WHEN** a request carries an unknown field, an unknown op or more than 1 MiB
- **THEN** it is refused with `priv.bad_request` and no state is touched

### Requirement: Fixed roots, no environment, no working directory
Under `cy-priv`, cylinder SHALL read its config only from `/etc/cylinder`, keep its state only in `/var/lib/cylinder`, and create workspaces and run locks only under `/run/cylinder`. It SHALL ignore every environment variable except `SUDO_UID`, change its working directory to the state directory before reading the request, and run child programs (sops, git) with a cleared environment and the fixed `PATH` from the config (`[priv] path`, default `/run/current-system/sw/bin`).

#### Scenario: Environment injection
- **WHEN** a caller sets `HOME`, `CYLINDER_STATE_DIR`, `CYLINDER_CONFIG_DIR`, `XDG_*`, `SOPS_AGE_KEY`, `SOPS_AGE_KEY_FILE` and a `PATH` whose `sops` and `git` record that they ran
- **THEN** `cy-priv` uses only the fixed roots, the attacker directories stay untouched, and neither recording program runs

#### Scenario: Working-directory injection
- **WHEN** `cy-priv` runs in a directory holding a `cylinder.toml`, `.cylinder/policy.toml` and `.sops.yaml` that would change the box name and loosen policy
- **THEN** the results reflect only `/etc/cylinder`

### Requirement: No paths and no symlinks
Request fields SHALL be typed values that are never used as filesystem paths; a string that looks like a path (absolute, starting with `~`, or with a `..` segment) SHALL be refused in every field. The state directory SHALL be a real directory owned by the running user and closed to group and others, root files SHALL be regular files (never symlinks), and a workspace or run directory SHALL only be created inside a real (not symlinked) root, and only when nothing exists at its path yet.

#### Scenario: Path in a request
- **WHEN** a request names the grant `/etc/passwd` or the subject `../x`
- **THEN** it is refused with `priv.bad_request`

#### Scenario: Symlinked state
- **WHEN** the state directory, a root file or the workspace root is a symlink
- **THEN** the operation is refused and nothing is written through the link

### Requirement: Orchestrator operations
`grant`, `resume`, `list`, `show`, `run`, `approve` with a reason and `panic` SHALL need a caller in `[priv] orchestrators` (user names, or `uid:<n>`), where the caller is the user in `SUDO_UID` when present, else the real user id.

#### Scenario: A job cannot grant
- **WHEN** a caller that is not an orchestrator sends `grant`, even with a valid lease
- **THEN** it is refused with `priv.role`

### Requirement: Job operations
`mint` and `pushed` SHALL need the grant's lease, whose sha256 must match the grant's recorded lease hash, and SHALL act only on that grant; `end` SHALL need an orchestrator or the grant's own lease.

#### Scenario: Wrong lease
- **WHEN** `mint` names a live grant with another grant's lease
- **THEN** it is refused and nothing is minted

### Requirement: Owner operations
`approve` without a reason and `accept` SHALL need the owner's passphrase read from the terminal; `receive`, `rotate-key` and a remote `panic` SHALL need a request signed by the owner signing key; `gc`, `doctor`, `identity` and `status` SHALL be open to any caller.

#### Scenario: Unsigned receive
- **WHEN** a `receive` arrives with a bad signature
- **THEN** it is refused with `priv.signature` and the root store is unchanged

### Requirement: Guessing the owner's passphrase
`approve` without a reason and `accept` SHALL be refused with `priv.role` for the worker, and on a box without a worker for everyone who is not an orchestrator. A wrong passphrase SHALL be audited (`approval.passphrase.wrong`). After three in a row by one user, that user's next try SHALL wait, at most 30 seconds.

#### Scenario: A job guesses the passphrase
- **WHEN** the worker sends `approve` without a reason
- **THEN** it is refused with `priv.role` before any prompt

#### Scenario: The owner after wrong tries
- **WHEN** many wrong passphrases were entered and the owner enters the right one
- **THEN** it counts after at most 30 seconds

### Requirement: Privileged client mode
On a Linux box whose `/etc/cylinder/cylinder.toml` exists, `cy` SHALL send the git credential helper, the `gh` shim and `cy token`, the pre-push hook, `cy run`, `cy grant …`, `cy approve`, `cy gc`, `cy doctor`, `cy box identity`, `cy github status` and `cy policy accept` to `cy-priv` through `[priv] command` (default `sudo -n -u cylinder /run/current-system/sw/bin/cy-priv`).

#### Scenario: A worker pushes through the privileged path
- **WHEN** an orchestrator grants on such a box and the worker pushes inside the workspace
- **THEN** the helper's token came from `cy-priv`, the push succeeds, and the client never opened the state directory

### Requirement: Unrouted commands refused
In privileged client mode every other command that would touch cylinder's state SHALL be refused with `priv.unsupported`, and a token SHALL reach the client only on the credential path.

#### Scenario: Secret owner command on a privileged box
- **WHEN** `cy secret list` runs on a privileged box
- **THEN** it fails with `priv.unsupported` and creates no state directory

### Requirement: Workspaces owned by cylinder
In privileged mode the workspace SHALL be created by `cylinder` with directories `0750`, files `0640` and scripts `0750`, so the agents group can read and run them but the job cannot write them; its environment file SHALL not name the state or config directory.

#### Scenario: Layout
- **WHEN** a grant is issued through `cy-priv`
- **THEN** the workspace, its `bin/` and hooks exist with those modes and its `env` has no `CYLINDER_STATE_DIR`

### Requirement: NixOS module
The flake SHALL export `nixosModules.cylinder` (and `default`) that creates the `cylinder` system user and group and an agents group, `/var/lib/cylinder` (`0700`), setgid `/run/cylinder/workspaces` and `/run/cylinder/run` owned by the agents group, `/etc/cylinder/cylinder.toml` from options, installs the package, and runs `gc` once at boot as `cylinder`.

#### Scenario: Module evaluates
- **WHEN** a NixOS configuration imports the module with the service enabled
- **THEN** it evaluates with the user, the directories, the config file and the boot service

### Requirement: One sudo rule
The module SHALL add exactly one sudo rule: the configured users may run `/run/current-system/sw/bin/cy-priv ""` (no arguments) as `cylinder` without a password, with no wildcard and no `SETENV`.

#### Scenario: Agent cannot read the key, re-mint works (NixOS VM)
- **WHEN** the VM test boots a machine with the module, a stored App key and an agent user
- **THEN** the agent cannot read the key file or write the state database, `sudo` refuses `cy-priv` with any argument, the agent's `grant` is refused, and the orchestrator's grant lets the agent's credential helper mint a token through sudo
