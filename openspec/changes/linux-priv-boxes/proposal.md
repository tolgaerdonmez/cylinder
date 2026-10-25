# Proposal

## Why

On Linux, cylinder's root material, state database and token cache still belong to the user that runs the agents, so any worker subprocess can read the App key or forge grants (adversarial review AR-3).
Remote boxes such as the devbox also have no way to get their own GitHub App, their age identity or their grants without someone logging in and copying files, and removing a box leaves its App and live grants untouched.
This is phase V6 `linux-priv-boxes` of the build order (requirements v3 §17) and covers K-3, K-3a, B-1 to B-3, H-2, H-5 and H-6.

## What Changes

- **`cylinder` user and `cy-priv`.** A new binary `cy-priv` is the single privileged entry point. It runs as the dedicated `cylinder` user through one sudo rule that allows it only without arguments; every request is one schema-validated JSON document on stdin. Under it cylinder reads only `/etc/cylinder` and `/var/lib/cylinder` (state) and writes grant workspaces and run locks under `/run/cylinder`, ignores every environment variable except the `SUDO_UID` sudo itself sets, never resolves anything against the caller's working directory, runs child programs with a cleared environment and a fixed `PATH`, and refuses symlinked or loosely owned state.
- **Operations and roles.** `cy-priv` ops with their caller roles: `grant`, `resume`, `list`, `show`, `run`, `approve` with a quote, `panic` (orchestrator, a configured user list); `mint`, `decrypt`, `pushed` (job, proven by its grant's lease); `end` (orchestrator, or the job for its own grant); `gc` and `doctor` (any caller); `approve` without a quote and `accept` (owner, passphrase read from the terminal); `receive`, `rotate-key` and remote `panic` (owner, a request signed with the owner signing key, sent over SSH).
- **Privileged client mode.** On a Linux box with `/etc/cylinder/cylinder.toml`, the ordinary `cy` (run by the orchestrator or a job) forwards the state-touching commands to `cy-priv` through the configured command (default `sudo -n -u cylinder /run/current-system/sw/bin/cy-priv`): the git credential helper, the `gh` shim and `cy token`, the pre-push hook, `cy run`, `cy grant …`, `cy approve`, `cy gc`, `cy doctor`, `cy box identity`, `cy github status` and `cy policy accept`. Commands not yet routed refuse with a clear error instead of touching a private state directory.
- **Workspaces on Linux.** Created by `cylinder` under `/run/cylinder/workspaces` (tmpfs) readable by the agents group and not writable by the job; the job's `cy run` lock lives under `/run/cylinder/run`.
- **NixOS module.** The flake exports `nixosModules.cylinder` (also `default`): the `cylinder` system user and group, an agents group, the state and runtime directories, `/etc/cylinder/cylinder.toml` from module options, the sudo rule naming the stable path `/run/current-system/sw/bin/cy-priv` with no wildcards and no `SETENV`, and a boot-time `gc`. A NixOS VM test (`checks.<linux>.linux-priv`) proves the agent user cannot read the key file and re-mints through sudo.
- **Remote boxes over SSH (`boxes-ssh` plugin).** New first-party plugin providing `boxes`: a box registry on the owner's machine and an SSH transport that streams one signed request to the box's `cy-priv` over SSH stdin.
  - `cy box add <name> --ssh <host>`: the box generates its age identity as `cylinder` and returns its recipient, which is registered and allowed on the given secret files, re-encrypting them (B-1).
  - `cy box remove <name>`: removes the recipient from every secret file and rotates them (as before), ends the box's live grants over SSH when it is reachable, and lists its App for the owner to delete (B-3).
  - Each box grants, renews and ends locally with no path to the owner's machine (B-2).
- **Headless GitHub App per box.** `cy github setup --box <name> --ssh <host>` runs the manifest flow on the owner's machine and streams the converted App straight into the box's root store; `cy github login --box <name> --ssh <host>` runs the device flow there and streams the user token; nothing of either is written on the owner's machine (H-2, H-5). `cy github rotate --box <name> --key <pem>` installs a new key on that box (local or over SSH) after GitHub accepts it, removes the `.pem` it was read from, and tells the owner which old key to delete (H-6).

## Capabilities

### New Capabilities

- `privileged-interface`: the `cylinder` user, the `cy-priv` entry point, its request schema, roles, fixed paths and the NixOS module (K-3, K-3a).
- `remote-boxes`: the box registry, the signed SSH transport, `box add/remove --ssh` and box-local grants (B-1 to B-3).
- `headless-github-app`: per-box App setup, device-flow login and key rotation for headless boxes over SSH (H-2, H-5, H-6).

### Modified Capabilities

None - `openspec/specs/` is still empty because no earlier change is archived yet.

## Impact

- Code: new `src/privileged/` (roots, request schema, server, client), `src/boxes.rs`, `src/bin/cy-priv.rs`; changes to `src/app.rs`, `src/state.rs`, `src/config.rs`, `src/cli.rs`, `src/workspace.rs`, `src/commands/*`, `src/grant/mod.rs`, `src/github/{mod,oauth}.rs`, `src/rootstore.rs`, `src/secret_cli.rs`, `src/secrets/{sops,owner}.rs`, `src/project/git.rs`, `src/plugins/native.rs`, `src/policy.rs` (built-in config).
- Nix: `nix/module.nix`, `nix/tests/linux-priv.nix`, `flake.nix` (`nixosModules`, `checks`), `nix/package.nix` (installs `cy-priv`, runs the tests in a debug build so the test hooks exist).
- State: on the owner's machine a host table `boxes`; on a box a host table `priv_nonces` (replay protection for signed requests). No core schema change.
- Out of scope: wiring the module into the devbox's own nix configuration and activating it; any change on the real devbox; GitHub App creation, installation or key deletion clicks; `cy panic` for the owner's machine and installation suspension (L-8); routing `cy secret`, `cy k8s`, `cy ssh-keys`, `cy plugin` and `cy policy status|check` through `cy-priv`; a separate worker user (orchestrator and jobs sharing one Unix user stay cooperative with each other).
