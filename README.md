<h1 align="center">cylinder</h1>

<h3 align="center">Give your agents access, not your keys.</h3>

<p align="center">Agent access management (AAM) for coding agents: short-lived, approved access to GitHub, secrets and Kubernetes, extended with plugins.</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#commands">Commands</a> ·
  <a href="#security-model-and-limits">Security</a> ·
  <a href="docs/guide.md">Guide</a>
</p>

cylinder is a command-line tool, `cy`, that stands between your coding agents and your credentials.
An agent job asks for a grant; `cy` decides it against rules you wrote, gives the job short-lived GitHub access to the repositories it named and the secrets it may read, and takes it back when the job ends.
You are asked only when your rules say so.

> [!NOTE]
> cylinder is young (0.1.0) and runs on macOS and Linux.
> Agents are kept apart from cylinder's own keys only on NixOS boxes with the bundled module; on a Mac, the rules guide well-behaved agents but do not stop a hostile one.
> Read [Security model and limits](#security-model-and-limits) before you rely on it.

## The problem

Coding agents need credentials: a GitHub token to push a branch and open a pull request, an API key for a deploy script, a kubeconfig to read logs.
Today there are two common answers, and both are bad:

- **Hand the agent a long-lived, all-powerful token.** Your `gh` login or a personal access token works on every repository, for months. Whatever the agent runs (a dependency's install script, a command planted in an issue it read) gets all of it.
- **Do it by hand every time.** Approve every password-manager prompt, paste every key, mint a fine-grained token per task. Safe enough, but you become the bottleneck for agents that are meant to work without you.

## What cylinder does

- **Short-lived, narrowly scoped grants.** A grant names one job, the repositories it may touch and the access it needs, such as `github:acme/app#contents=write`. By default it lapses 24 hours after its last use and after 7 days at most, and `cy run --end-on-exit` ends it when the job exits.
- **GitHub App tokens instead of your login.** Each machine (a *box*) has its own GitHub App, installed on the repositories you choose. Inside a job, git and `gh` get tokens from cylinder's credential helper and `gh` shim, which check the grant on every request; the job's environment holds no `GH_TOKEN`. In the default `user` mode the work shows as you with the App's badge, and every commit and pull request names the agent. `app-bot` mode mints installation tokens limited to the grant's repositories and revokes them when the grant ends.
- **Approval levels.** Each capability gets a verdict from your rules: `auto` (granted at once), `word` (your orchestrator relays a summary and a code to you, and your reply must contain the code), `strong` (your passphrase, typed at a terminal) or `deny`. Anything no rule matches is `strong`, and writing to more than one repository or asking for a longer lifetime raises a grant to at least `word`.
- **Encrypted secrets, signed by you.** Agent secrets live in the project repository as [sops](https://github.com/getsops/sops) files encrypted to each box's [age](https://age-encryption.org) key, listed in a manifest you sign. `cy` reads them only from the default branch and only when your signature covers the exact ciphertext, then gives a job just the keys its grant names, as `0400` files or environment variables.
- **Secrets bound to one program (macOS).** `cy bind` ties secret keys to a program's code hash (cdhash). `cy exec` starts the program, checks the running process's code and hands it the secrets over a pipe; a rebuilt or different program gets nothing. The box's keys move into a Keychain item that only the current `cy` can read.
- **An audit log.** Grants, approvals, token mints, pushes and secret deliveries go into a hash-chained log, never with their values.

- **Modular.** Each kind of access comes from a provider: GitHub access is itself a built-in plugin, and Kubernetes kubeconfigs (view-only or owner-declared roles) and per-box SSH keys sit beside it. Plugins add providers and commands, in any language that speaks the `cylinder-plugin/1` protocol (SDKs for Rust, TypeScript and Python); each is pinned by content hash and installed only with your approval.

It also honors per-project policy and provisions remote boxes over SSH. The [guide](docs/guide.md) covers each.

## How it works

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/architecture-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/architecture-light.svg">
    <img alt="How cylinder hands an agent a GitHub token: orchestrator, cy, agent job, GitHub App and project repository, in six numbered steps" src="docs/assets/architecture-light.svg" width="900">
  </picture>
</p>

One token request, start to finish:

1. The orchestrator (the agent or script that hands out work) asks for a grant: `cy grant fix-123 --repo acme/app`.
2. cylinder's kernel decides each capability against your `policy.toml`. `auto` is granted at once; `word` and `strong` wait for you.
3. The orchestrator starts the agent inside the grant: `cy run --grant g_… --end-on-exit -- claude`. Any secrets the grant names are decrypted from the project's default branch and written into the job's workspace.
4. The agent runs `git push`. git asks cylinder's credential helper, which checks that the grant is live and covers `acme/app`.
5. cylinder answers with a token from the box's GitHub App: in `user` mode your user token for that App, in `app-bot` mode an installation token restricted to the grant.
6. git pushes with it. When the agent exits, the grant ends: the workspace and its secret files are removed, `app-bot` tokens are revoked, and the pushed commits are recorded in the audit log.

## Quick start

cylinder is a tool for agents, so an agent sets it up.
Paste this into your coding agent on the machine that will run agent jobs:

```text
Set up cylinder (https://github.com/tolgaerdonmez/cylinder) on this machine.
Follow the Quick start in its README: do every "Agent" step yourself
and ask me only for the "You" steps.
```

On a fresh machine the agent does the work. Besides confirming its proposed config, you are needed three times, each for something an agent must not do for you: twice in the browser and once at a terminal.

| Step | Agent | You |
|---|---|---|
| 1. Install | installs `cy` with Nix (or cargo) | |
| 2. Configure | proposes a box name, your commit identity (from `git config`) and your GitHub accounts, then writes `cylinder.toml` | confirm |
| 3. GitHub App | runs `cy github setup` and gives you a local link | create the App, install it on your repositories, turn on the device flow |
| 4. Log in | runs `cy github login` and gives you a code | enter the code on github.com |
| 5. Passphrases | | type them at a terminal: `cy passphrase set`, and `cy secret owner-key init` |
| 6. Keychain (macOS) | adds your owner key to the config and runs `cy keychain migrate` | |
| 7. Check | runs `cy doctor` | |

The steps in detail:

**1. Install.** *Agent.* With Nix (aarch64-darwin, aarch64-linux, x86_64-linux):

```sh
nix profile install github:tolgaerdonmez/cylinder
```

The Nix build runs the test suite and, on macOS, signs `cy` with the hardened runtime that the Keychain features rely on.
Or with cargo (rustup picks up the toolchain pinned in `rust-toolchain.toml`):

```sh
git clone https://github.com/tolgaerdonmez/cylinder
cd cylinder
cargo install --locked --path .
```

> [!WARNING]
> On macOS a cargo-built `cy` is not signed with the hardened runtime, so other programs could inject code into it.
> It is fine for grants; for `cy keychain`, `cy bind` and `cy exec` use the Nix build or sign it with `scripts/sign-macos.sh` (see the [guide](docs/guide.md#build-state-and-configuration)): an unhardened `cy` refuses those commands.

cylinder also needs `git`, and [sops](https://github.com/getsops/sops) 3.10 or newer for secrets.

**2. Configure the box.** *Agent*, after *you* confirm its proposal: a name for this machine, the name and email agent commits should show, and the GitHub accounts `cy` may mint tokens for.
It writes `~/.config/cylinder/cylinder.toml`, with each account's numeric id from the `id` field of `https://api.github.com/users/<login>`:

```toml
box = "laptop"

[identity]                                # who agent commits show as
name = "Ada Lovelace"
email = "ada@example.com"

[plugins.github-app.config]
owner = "ada"                             # the App will be named ada-laptop
accounts = { ada = 1234567, acme = 7654321 }   # accounts cy may mint for: login = numeric id
```

**3. Create the box's GitHub App.** *Agent* runs:

```sh
cy github setup --box laptop
```

*You:* open the local link it prints and create the App on the page GitHub shows, install it on the repositories agents may use, and turn on "Enable Device Flow" in the App's settings.

**4. Log in.** *Agent* runs:

```sh
cy github login --box laptop
```

*You:* open the address it prints and enter the code. This happens once per box.

**5. Set your passphrases.** *You*, in a terminal (in Claude Code, prefix each with `!`):

```sh
cy passphrase set           # approves strong grants
cy secret owner-key init    # creates the key that signs agent secrets, sealed with a passphrase
```

`cy` reads passphrases only from a terminal, so what they guard stays yours.
`owner-key init` prints the owner key's public half as `owner_key = "…"`.

**6. Move the box's keys into the Keychain (macOS).** *Agent* adds that line under `[plugins.secrets-sops.config]` in `cylinder.toml` and runs:

```sh
cy keychain migrate
```

The box's age identity and the owner key now live in a Keychain item that only this `cy` can read, instead of a plain file.
After each `cy` update, *you* run `cy keychain trust` once and approve the Keychain prompt.

**7. Check the box.** *Agent* runs:

```sh
cy doctor
```

It checks the journal, the audit chain, the App, the plugins and where the box's keys live.

From here your orchestrator (the agent or script that hands out work) requests grants and runs agents in them.

**8. Grant a job and run an agent in it.** The default profile asks for contents, pull-request and issue write access, which your orchestrator gets at once for one repository:

```console
$ cy grant fix-123 --repo acme/app --harness claude
grant g_b685b53ee1188b39: active
grant for `fix-123` on box `laptop` (user mode): github:acme/app#contents=write, github:acme/app#pull-requests=write, github:acme/app#issues=write, github:acme/app#metadata=read
workspace: …/g_b685b53ee1188b39  (source …/g_b685b53ee1188b39/env)
expires: 2026-12-12T18:23:18Z

$ cy run --grant g_b685b53ee1188b39 --end-on-exit -- claude
```

Inside, `git push` and `gh pr create` work for `acme/app` and nothing else, each commit ends with `Agent: fix-123 (claude, laptop)`, and the grant ends when the agent exits.

**9. Approve a wider grant.** Two repositories need your word: the orchestrator relays a summary and a code to you, and your reply must contain the code.

```console
$ cy grant wide-1 --repo acme/app --repo acme/lib
grant g_04993b53f14b0e6a: pending
…; escalated: writes to 2 repositories
needs the owner's word: relay the summary and code 9YXUG7; then `cy approve g_04993b53f14b0e6a --quote "<their words>"` and `cy grant resume g_04993b53f14b0e6a`

$ cy approve g_04993b53f14b0e6a --quote "yes 9YXUG7"
$ cy grant resume g_04993b53f14b0e6a
grant g_04993b53f14b0e6a: active
```

Next: [secrets for agents](docs/guide.md#agent-secrets), [policy rules](docs/guide.md#grants), [Linux boxes](docs/guide.md#linux-boxes-and-remote-boxes) and the [`cy axi` agent interface](docs/guide.md#agent-interface-cy-axi).

## When to use it

| Where your agents run | What cylinder gives you |
|---|---|
| **Your own Mac**, agents running as you | Scoped, short-lived GitHub tokens, approval levels, encrypted secrets, attribution and an audit log. Separation is advisory: a same-user process can read cylinder's state, and `cy doctor` says `separation: none`. Secrets in the Keychain root, handed only to programs bound by code hash, are the exception. |
| **A NixOS box** with the bundled module | Real separation: cylinder's state belongs to a `cylinder` user behind one privileged entry point, `cy-priv`, and agent jobs run as a separate worker user that is never an orchestrator: it cannot request or approve grants, or end other jobs' grants. `cy run` does not deliver secrets on such a box yet. |
| **Other Linux** | The same as a Mac: one user, advisory separation (`separation: unknown`). |
| **Remote boxes** | Set them up from your machine over SSH: each box gets its own App, age key and SSH keys, and the setup requests you send it must be signed with your owner key. |
| **Agents outside CI** | Long-running or interactive agents on machines you control, which CI's own short-lived tokens do not cover. |

You do not need cylinder:

- in GitHub Actions, where the workflow's `GITHUB_TOKEN` and OIDC already give scoped, short-lived credentials;
- when your agents only read public code and use no secrets;
- to contain an agent you consider hostile on a Mac: use a separate user account or a VM;
- for a team's shared secrets: cylinder serves one owner and the boxes that owner runs.

## Commands

| Command | What it does |
|---|---|
| `cy grant <job> --repo <owner/repo>` | Request a grant (`--profile`, `--harness`, `--max-ttl`, `--mode user\|app-bot`); `cy grant list\|show\|resume\|end` manage it. |
| `cy approve <grant> [--quote "…"]` | Approve a pending grant: `--quote` with the owner's words for `word`, the passphrase at a terminal for `strong`. |
| `cy run --grant <grant> [--end-on-exit] -- <cmd>` | Run a command in the grant's workspace: credential helper, `gh` shim, secret files. |
| `cy bind add\|remove\|list`, `cy exec <owner/repo> <binding>` | Bind secret keys to one program by cdhash, then run it and hand it the secrets on a pipe (macOS). |
| `cy keychain migrate\|trust\|status` | Move the box's age identity and owner key into a Keychain item only this `cy` can read; re-trust after a `cy` update. |
| `cy secret init\|owner-key init\|set\|allow\|list\|verify`, `cy box identity\|add\|remove` | Manage sops-encrypted agent secrets, their signed manifest and which boxes can decrypt them. |
| `cy doctor [--offline]`, `cy gc` | Report health (journal, audit chain, GitHub, plugins, separation); undo what crashed or expired. |
| `cy github setup\|login\|import\|rotate\|status` | The box's GitHub App and user login. |
| `cy policy status\|check\|accept` | Inspect and accept a project's own `.cylinder/` policy. |
| `cy k8s`, `cy ssh-keys`, `cy plugin` | Kubernetes kubeconfigs, the box's SSH keys, plugins. |
| `cy axi` | An interface for agents, installed as a plugin: a home view of grants, approvals and health, with next steps ([guide](docs/guide.md#agent-interface-cy-axi)). |

Every command takes `--json`.
Exit codes: `0` done, `1` error, `2` usage, `3` waiting for approval, `4` denied.

## Security model and limits

cylinder narrows what each agent job can reach and keeps a record of it.
What it protects, on every platform:

- A job gets tokens only for the repositories its grant covers; the helper and the shim refuse the rest.
- Secrets come only from the default branch, only when your signature covers their exact ciphertext, and only the keys a grant names. Values never appear in argv, the workspace `env` file, audit records or `cy` output.
- Root material (the App key, tokens, the passphrase hash) is kept in `0600` files that `cy` will not read through a symlink, and nothing prints it.
- Every grant, approval, token mint and secret delivery is in the audit log.

What it does not protect today:

- **On macOS, and on Linux without the NixOS module, agents run as the same user as cylinder.** Tiers, role checks and audit are advisory: a same-user process can read the root store or forge the passphrase hash. Secrets in the Keychain root are the exception, but a same-user program can still delete or replace that item.
- **A job can read its own grant's token.** The credential helper answers anyone inside the workspace. In `user` mode that token is your user token for the box's App: valid for up to 8 hours on every repository the App is installed on and you can reach, and ending a grant cannot revoke it. Use `app-bot` mode when a job must hold no more than its repositories.
- **`word` trusts the relay.** Against a compromised orchestrator `word` is the same as `auto`; use `strong` for what an orchestrator must not approve alone.
- **Jobs on a NixOS box share one worker user**, so a job can read another grant's lease and act under it.
- **Plugins run with your user's rights.** Installs are pinned by content hash and run no plugin code, but there is no sandbox.
- **Signed manifests can be rolled back.** An older manifest with its older ciphertext, both genuinely signed by you, is still accepted. Protect the default branch.
- **On macOS, delivered secret files sit on disk** under `$TMPDIR` until the job exits; after a crash they stay until the grant's next `cy run` or until its workspace is removed.
- **Policy and secrets come from the default branch as last fetched** when the remote cannot be reached.

The full threat model, and how to report a vulnerability privately, is in [SECURITY.md](SECURITY.md).

## Roadmap

In progress:

- Refusing rolled-back secrets manifests, and refusing `cy exec` on a stale default branch.
- `cy gc` removing secret files a killed `cy run` left behind.

Planned:

- `cy` setup for Linux without NixOS (users, sudo rules, config).
- Isolating agent jobs from each other on Linux, and routing the remaining state-changing commands through `cy-priv`.
- The Keychain root by default on macOS, so a fresh box never keeps its keys in a plain file.
- Real agent separation and a tamper-proof Keychain item on macOS.
- Keeping delivered secret files off disk on macOS.
- Per-program secret binding on Linux, and allowing only approved code to start a bound program.
- A plugin sandbox.
- Approvals in a UI pop-up instead of the terminal, and `cy axi request` / `cy axi audit` for agents.
- A central audit server across boxes.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The tests run a fake GitHub on 127.0.0.1 and need `git`, `openssl`, `ssh-keygen`, `sops` 3.10 or newer, `bun` and `python3` on `PATH`; none needs the internet.
`nix build` builds and tests the package with the pinned toolchain.
Changes are planned with [OpenSpec](https://github.com/Fission-AI/OpenSpec) under `openspec/` (see [AGENTS.md](AGENTS.md)); the [guide](docs/guide.md#development) has the details.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.
Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in cylinder by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
