# cylinder

`cy` grants AI agents scoped keys, secrets and permissions, so a human does not have to approve every password-manager prompt.

Status: phases V2 (`github-slice`), V4 (`core-rest`), V5 (`secrets-sops`), V6 (`linux-priv-boxes`), V7 (`k8s-ssh`), V8 (`plugin-protocol`) and V9 (`plugin-sources`).
The workspace has the generic plugin runtime (`crates/cylinder-core`), its macros (`crates/cylinder-core-macros`), the plugin protocol crates and the `cy` binary: the kernel rules, grants with policy tiers, the `github-app` plugin (one GitHub App per box), grant workspaces with a git credential helper and a `gh` shim, per-project policy, sops-encrypted agent secrets, third-party plugins, and `cy gc` / `cy doctor` / `cy policy status|check|accept` / `cy box identity|add|remove` / `cy secret init|owner-key init|set|allow|list|verify`, `cy k8s manifest|import|check|kubeconfig` (view-only cluster access minted from a credential verified to do nothing else), `cy ssh-keys generate|register` (the box's own SSH keys, registered on the owner's GitHub as a `strong` action) and `cy plugin`.
On Linux (NixOS), root material and state belong to a dedicated `cylinder` user behind one argument-less entry point, `cy-priv`; remote boxes are provisioned from the owner's machine over SSH (see [Linux boxes](#linux-boxes-and-remote-boxes)).

## Plugins

Third-party plugins are any executable speaking the `cylinder-plugin/1` protocol (JSON-RPC 2.0 over stdio, one message per line), or plain scripts (`kind = "script"`).
A plugin directory holds a `cylinder-plugin.toml` manifest; `cy plugin schema` prints the protocol's JSON Schema.

- `crates/cylinder-plugin-sdk`: protocol types, manifests and the Rust SDK.
- `crates/cylinder-plugin-host`: runs protocol and script plugins on the runtime, started only when used.
- `crates/cylinder-plugin-conformance`: the conformance suite and a prebuilt Rust sample.
- `sdk/ts`, `sdk/python`: the TypeScript and Python SDKs; a plugin vendors the SDK file next to itself.
- `plugins/samples`: conformance samples in TypeScript and Python, and the `deploy-box-ssh` script plugin.

`cy plugin add <source>` shows the manifest and installs only with the approval the kernel asks for (`strong` by default; the owner may lower `cylinder:plugins/<name>#install` in `policy.toml`).
A source is a directory, `github:owner/repo[/subdir][@tag]` (the release asset for this OS and architecture, else the repository tree), an `https://` `.tar.gz`/`.tgz`/`.zip`, `npm:<package>[@version]`, `pypi:<package>[==version]`, or a plugin name from an index (`cy plugin index add <name> <source>`, `cy plugin search`).
Installs run no plugin code: npm lifecycle scripts never run, PyPI installs only pure-Python wheels, and a package must ship its dependencies (bundled npm dependencies, vendored Python modules).
Mirrors for GitHub, npm and PyPI go under `[sources]` in the owner config.

Installed plugins are pinned by content hash in the owner config (`$CYLINDER_CONFIG_DIR`, else `$XDG_CONFIG_HOME/cylinder`, else `~/.config/cylinder`), which is the lockfile, and refuse to run when their stored copy changes.
Each machine also records which pins it approved and the interpreter a plugin runs under (its path and version); a pin this machine did not approve does not load, and a changed interpreter stops the plugin until it is approved again.
On a new machine, copy the owner config and run `cy plugin sync`: every pin is fetched, checked against its hash and installed after one install decision.

## Build

Requires the Rust toolchain pinned in `rust-toolchain.toml` (rustup picks it up automatically).

```sh
cargo build
cargo run -- --help
```

With nix, `nix build` builds `cy` with the same pinned toolchain and runs the test suite.
`cy` keeps its state in `$CYLINDER_STATE_DIR`, else `$XDG_STATE_HOME/cylinder`, else `~/.local/state/cylinder`, and reads its config from `$CYLINDER_CONFIG_DIR`, else `$XDG_CONFIG_HOME/cylinder`, else `~/.config/cylinder`: `cylinder.toml` (`box`, `[identity]`, `[grants]`, `[profiles.*]`, `[kernel]`, `[plugins.*]`, `[projects."owner/repo"] url`, `[[label]]`) and `policy.toml` (`[[rule]]`).

## Set up a box

Each box has its own GitHub App, named `<owner>-<box>`, public so any account can install it, installed on selected repositories.

```toml
# ~/.config/cylinder/cylinder.toml
box = "laptop"

[identity]                                   # who agent commits show as
name = "Ada Lovelace"
email = "ada@example.com"
signing_key = "/home/ada/.ssh/id_ed25519_agent"   # optional ssh signing key

[plugins.github-app.config]
owner = "ada"                                # names the App `ada-laptop` in `cy github setup`
accounts = { ada = 1234567 }                 # login = numeric account id; nothing else is minted
# mode = "app-bot"                           # default "user": dual identity (see below)
```

Then either create the App (prints a local URL to open; `--open` launches a browser only at a terminal):

```sh
cy github setup --box laptop
cy github login --box laptop                 # device flow, once per box
```

or import an App that already exists (the source files are only read):

```sh
cy github import --box laptop --metadata app.json --key app.pem --user-token user-token.json
cy github status
```

Root material lives in `state/root/` as `0600` files; nothing prints it.

## Grants

```sh
cy grant caselaw-w1 --profile github-worker --repo acme/app --harness claude
cy run --grant g_… --end-on-exit -- claude …   # ends the grant when the worker exits
cy grant end g_…                                # or end it explicitly
```

A grant is `active`, `pending` (exit 3) or `denied` (exit 4).
Inside `cy run` (or after sourcing the workspace's `env`), git pushes through cylinder's credential helper and `gh` through a shim; no token is ever in the environment.
In the default `user` mode the work shows on GitHub as the developer with the box App's badge, every commit carries an `Agent: <job> (<harness>, <box>)` trailer and the agent in the author name, and every pull request opened through the shim gets the same footer and an `agent:<job>` label.

Policy tiers: `auto` grants at once; `word` returns a summary and a code that the owner's relayed answer must contain (`cy approve g_… --quote "…"`, then `cy grant resume g_…`); `strong` needs the owner's passphrase at a terminal (`cy passphrase set`, then `cy approve g_…`); `deny` is never granted.
Owner rules go in `~/.config/cylinder/policy.toml` (`[[rule]] capability = "github:*#workflows=write"`, `verdict = "auto"`).

Limits that are true today:

- On macOS agents run as the same user as cylinder: tiers, role checks and audit are advisory (`cy doctor` says `separation: none`), and any same-user process can read the root store or forge the passphrase hash.
- Against a compromised orchestrator `word` is the same as `auto`: whoever relays the quote could invent it. The code only binds one answer to one request.
- In `user` mode ending a grant cannot revoke the box's user token at GitHub without breaking every other grant; cylinder stops serving it to that job and the token expires within 8 hours. `app-bot` mode revokes each job's installation tokens.

Cleanup is driven by lifecycle events, never by a timer: `cy run --end-on-exit` ends the grant when the worker exits, and a killed wrapper is noticed by the next `cy gc` (run it at boot) or any other non-hot `cy` command.

## Linux boxes and remote boxes

On a NixOS box, import the module the flake exports and run `nixos-rebuild switch`:

```nix
# flake inputs: cylinder.url = "git+ssh://git@github.com/<owner>/cylinder";
imports = [ cylinder.nixosModules.cylinder ];
services.cylinder = {
  enable = true;
  box = "devbox";                    # its own GitHub App is <owner>-devbox
  users = [ "ada" ];                 # may run cy-priv through sudo (orchestrator, agents, your SSH user)
  orchestrators = [ "ada" ];         # may grant, end, run and approve with a quote
  ownerKey = "<64 hex>";             # from `cy secret owner-key init` on your machine
  settings = {
    identity = { name = "Ada Lovelace"; email = "ada@example.com"; };
    plugins.github-app.config = { owner = "ada"; accounts = { ada = 1234567; }; };
  };
};
```

The module creates the `cylinder` user (state and root material in `/var/lib/cylinder`, `0700`), `/etc/cylinder/cylinder.toml` from the options, workspaces under `/run/cylinder` readable by the `cylinder-agents` group, one sudo rule that lets the listed users run `/run/current-system/sw/bin/cy-priv` without arguments and nothing else, and a `gc` at boot.
`cy-priv` reads one JSON request from stdin, ignores the caller's environment (except the `SUDO_UID` sudo sets) and working directory, and checks the caller per operation: orchestrators by user, jobs by their grant's lease, the owner by the passphrase at a terminal or a request signed with the owner key.
On such a box `cy grant`, `cy run`, `cy approve`, `cy gc`, `cy doctor`, `cy box identity`, `cy github status`, `cy policy accept`, the git credential helper and the `gh` shim go through `cy-priv`; other commands that would touch the state refuse (`priv.unsupported`).
Jobs and an orchestrator that share one Unix user are kept out of root material and the database, but not from each other's operations.

From the owner's machine, over SSH (`[plugins.boxes-ssh.config] ssh`, `remote`):

```sh
cy box add devbox --ssh devbox --file agent        # the box makes its age identity; re-encrypts `agent` for it
cy github setup --box devbox --ssh devbox          # manifest flow here; the App goes into the box's root store
cy github login --box devbox                        # device flow here; the user token goes to the box
cy github rotate --box devbox --key ~/Downloads/ada-devbox.*.private-key.pem   # then delete the old key on the App page
cy box remove devbox                                # recipient out of every file, its grants ended, its App listed for deletion
```

Each of these is signed with the owner key (your passphrase), checked by the box against `ownerKey`, and accepted once within ten minutes; nothing of the App key or token is written on your machine.
Each box grants, renews and ends on its own.
The VM test `nix build .#checks.x86_64-linux.linux-priv` checks the module on a Linux builder.

## Project policy

A project's own `.cylinder/policy.toml` and `.cylinder/cylinder.toml` are read only from its default branch, fetched by `cy` itself, and can loosen a verdict only after the owner accepts their exact content (`cy policy status`, `cy policy check --project owner/repo …`, `cy policy accept owner/repo`, which needs the owner's passphrase at a terminal).

## Agent secrets

Agent secrets live in the project under `.cylinder/`: `recipients.toml` (the owner's and each box's age recipient, and which boxes each secret file is encrypted to), a generated `.sops.yaml`, sops files in `secrets/` and a manifest signed with the owner's passphrase-sealed key (`cy secret owner-key init`; its public key goes into `[plugins.secrets-sops.config] owner_key` on every box).
`cy` reads a secret only from the default branch and only when the signed manifest covers its exact ciphertext; a job gets just the keys its `secret:<owner>/<repo>/<file>/<key>#read` capabilities name.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The tests run a fake GitHub (REST, OAuth and git smart HTTP through `git http-backend`) and plugin-source fixtures on 127.0.0.1 and real plugins, and need `git`, `openssl`, `ssh-keygen`, `sops` 3.10 or newer, `bun` and `python3` on `PATH`; no test needs the internet.
After changing the protocol types or the SDKs, `CYLINDER_REGENERATE=1 cargo test -p cylinder-plugin-sdk --test generated` rewrites the generated SDK constants and the samples' vendored SDK copies.
Changes are planned with [OpenSpec](https://github.com/Fission-AI/OpenSpec) under `openspec/`; see `AGENTS.md`.
