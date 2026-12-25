<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/brand/logo-on-dark.svg">
    <img src="docs/assets/brand/logo-on-light.svg" width="280" alt="cylinder">
  </picture>
</p>

<p align="center">
  <img src="docs/assets/cylinder-dark.png" width="800" alt="Cylinder's 3D Kolon object">
</p>

<h3 align="center">Give your agents access, not your keys.</h3>

<p align="center"><strong>Agent Access Management</strong> (AAM) for coding agents: short-lived, approved access to GitHub, secrets and Kubernetes.</p>

<p align="center">Cylinder works best with a coordinator, superagent, or captain that manages access for your workers, subagents, and remote agents.</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#the-apps">Apps</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#commands">Commands</a> ·
  <a href="#security-model-and-limits">Security</a> ·
  <a href="docs/guide.md">Guide</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/architecture-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/architecture-light.svg">
    <img alt="How cylinder hands an agent a GitHub token: orchestrator, cy, agent job, GitHub App and project repository, in six numbered steps" src="docs/assets/architecture-light.svg" width="900">
  </picture>
</p>

<h2 id="give-this-to-your-agent">Give this to your agent</h2>

<p>cylinder is a tool for agents, so an agent sets it up. Paste this into your coding agent on the machine that will run agent jobs:</p>

```text
Set up cylinder (https://github.com/tolgaerdonmez/cylinder) on this machine.
Follow the Quick start in its README: do every "Agent" step yourself
and ask me only for the "You" steps.
```

cylinder is a command-line tool, `cy`, that stands between your coding agents and your credentials.
An agent job asks for a grant; `cy` decides it against rules you wrote, gives the job short-lived GitHub access to the repositories it named and the secrets it may read, and takes it back when the job ends.
You are asked only when your rules say so.

> [!NOTE]
> cylinder is young (0.1.0) and runs on macOS and Linux.
> Agents are kept apart from cylinder's own keys only on NixOS boxes with the bundled module; on a Mac, the rules guide well-behaved agents but do not stop a hostile one.
> Read [Security model and limits](#security-model-and-limits) before you rely on it.

## The apps

### Mac menu bar app

[Download Cylinder for Mac](https://github.com/tolgaerdonmez/cylinder/releases/latest)

<p align="center">
  <img src="docs/assets/screens/cylinder-mac-interaction.webp" width="440" alt="Mac demo showing the menu bar panel opening a request, denying it, and returning to the queue">
</p>

<details>
<summary>Mac screenshot</summary>

<p align="center">
  <img src="docs/assets/screens/cylinder-mac-panel.webp" width="440" alt="Cylinder Mac menu bar panel reviewing a request to change code and open a pull request">
</p>

</details>

### iPhone app

**Coming soon to the App Store.**

<p align="center">
  <img src="docs/assets/screens/cylinder-iphone-interaction.webp" width="320" alt="iPhone demo showing the approval deck approving a request and undoing the approval">
</p>

<details>
<summary>iPhone screenshots</summary>

Swipe through the approval deck to review pending requests.

<p align="center">
  <img src="docs/assets/screens/cylinder-iphone-deck.webp" width="320" alt="Cylinder iPhone approval deck with a pending request and Deny and Approve buttons">
</p>

Open Access now to see which grants are active and end access when needed.

<p align="center">
  <img src="docs/assets/screens/cylinder-iphone-access.webp" width="320" alt="Cylinder iPhone Access now screen with two active grants and buttons to end them">
</p>

</details>

## The problem

Coding agents need credentials: a GitHub token to push a branch and open a pull request, an API key for a deploy script, a kubeconfig to read logs.
Today there are two common answers, and both are bad:

- **Hand the agent a long-lived, all-powerful token.** Your `gh` login or a personal access token works on every repository, for months. Whatever the agent runs (a dependency's install script, a command planted in an issue it read) gets all of it.
- **Do it by hand every time.** Approve every password-manager prompt, paste every key, mint a fine-grained token per task. Safe enough, but you become the bottleneck for agents that are meant to work without you.

## What cylinder does

- **Short-lived, narrowly scoped grants.** A grant names one job, the repositories it may touch and the access it needs, such as `github:acme/app#contents=write`. By default it lapses 24 hours after its last use and after 7 days at most, and `cy run --end-on-exit` ends it when the job exits.
- **GitHub App tokens instead of your login.** Each machine (a *box*) has its own GitHub App, installed on the repositories you choose. Inside a job, git and `gh` get tokens from cylinder's credential helper and `gh` shim, which check the grant on every request; the job's environment holds no `GH_TOKEN`. In the default `user` mode the work shows as you with the App's badge, and every commit and pull request names the agent. `app-bot` mode mints installation tokens limited to the grant's repositories and revokes them when the grant ends.
- **Approval levels.** Each capability gets a verdict from your rules: `auto` (granted at once), `word` (your orchestrator decides in its own name, with a reason that is recorded), `strong` (only you: on a Mac, Touch ID or your account password at a macOS prompt; on Linux, your passphrase typed at a terminal) or `deny`. Anything no rule matches is `strong`, and writing to more than one repository or asking for a longer lifetime raises a grant to at least `word`.
- **Encrypted secrets, signed by you.** Agent secrets live in the project repository as [sops](https://github.com/getsops/sops) files encrypted to each box's [age](https://age-encryption.org) key, listed in a manifest you sign. `cy` reads them only from the default branch and only when your signature covers the exact ciphertext, then gives a job just the keys its grant names, as `0400` files or environment variables.
- **Keys in the Keychain (macOS).** By default a Mac keeps the box's age identity and your owner signing key only in a Keychain item that only the current `cy` can read, never in a file, and you confirm owner actions with Touch ID instead of a passphrase.
- **Secrets bound to one program (macOS).** `cy bind` ties secret keys to a program's code hash (cdhash). `cy exec` starts the program, checks the running process's code and hands it the secrets over a pipe; a rebuilt or different program gets nothing.
- **An audit log.** Grants, approvals, token mints, pushes and secret deliveries go into a hash-chained log, never with their values.

- **Modular.** Each kind of access comes from a provider: GitHub access is itself a built-in plugin, and Kubernetes kubeconfigs (view-only or owner-declared roles) and per-box SSH keys sit beside it. Installed plugins add commands, services and output filters, in any language that speaks the `cylinder-plugin/1` protocol (SDKs for Rust, TypeScript and Python); each is pinned by content hash and installed only with your approval. A plugin can also guard your box: `cy` asks it about every new request, and it can refuse or tighten one, never loosen it ([guide](docs/guide.md#guards-plugins-that-can-refuse)). And it can offer new kinds of permissions for other systems, such as a deploy session on a server: `cy` decides them like its own and has them taken back ([guide](docs/guide.md#kinds-plugins-that-offer-new-permissions)).

- **Approve from your phone or Mac.** Pair a device, and requests that need you show up there; the box checks the device's signature itself, and the hub that carries it cannot approve anything. See [remote approvals](docs/guide.md#remote-approvals) and the [approval protocol](docs/approval-contract.md).

It also honors per-project policy and provisions remote boxes over SSH. The [guide](docs/guide.md) covers each.

## How it works

One token request, start to finish:

1. The orchestrator (the agent or script that hands out work) asks for a grant: `cy grant fix-123 --repo acme/app`.
2. cylinder's kernel decides each capability against your `policy.toml`. `auto` is granted at once; `word` waits for your orchestrator's decision, `strong` for yours.
3. The orchestrator starts the agent inside the grant: `cy run --grant g_… --end-on-exit -- claude`. Any secrets the grant names are decrypted from the project's default branch and written into the job's workspace.
4. The agent runs `git push`. git asks cylinder's credential helper, which checks that the grant is live and covers `acme/app`.
5. cylinder answers with a token from the box's GitHub App: in `user` mode your user token for that App, in `app-bot` mode an installation token restricted to the grant.
6. git pushes with it. When the agent exits, the grant ends: the workspace and its secret files are removed, `app-bot` tokens are revoked, and the pushed commits are recorded in the audit log.

## Quick start

On a fresh Mac the agent does the work. Besides confirming its proposed config, you are needed twice, both in the browser, for things an agent must not do for you. There is no passphrase: later, a `strong` approval asks for your Touch ID.

| Step | Agent | You |
|---|---|---|
| 1. Install | installs `cy` with Nix (or cargo) | |
| 2. Configure | proposes a box name, your commit identity (from `git config`) and your GitHub accounts, then writes `cylinder.toml` | confirm |
| 3. GitHub App | runs `cy github setup` and gives you a local link | create the App, install it on your repositories, turn on the device flow |
| 4. Log in | runs `cy github login` and gives you a code | enter the code on github.com |
| 5. Keys (macOS) | runs `cy keychain init` and adds the owner key it prints to the config | |
| 6. Check | runs `cy doctor` | |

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
> On macOS a cargo-built `cy` is not signed with the hardened runtime, so other programs could inject code into it and read the Keychain keys or skip the Touch ID check.
> It is fine for trying grants out; for the Keychain setup below, `cy bind` and `cy exec` use the Nix build or sign it with `scripts/sign-macos.sh` (see the [guide](docs/guide.md#build-state-and-configuration)): an unhardened `cy` refuses those commands.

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

**5. Create the box's keys in the Keychain (macOS).** *Agent* runs:

```sh
cy keychain init
```

It creates the box's age identity and the owner key that signs agent secrets inside a Keychain item that only this `cy` can read. Neither key is ever written to a file, and no passphrase is set.
It prints the owner key's public half as `owner_key = "…"`; the agent adds that line under `[plugins.secrets-sops.config]` in `cylinder.toml`.

From then on, the owner actions on this Mac (approving a `strong` grant, accepting a project policy, signing agent secrets) show a macOS prompt that you confirm with Touch ID or your account password.
The prompt names what it approves: read it before you confirm. No prompt can appear without a logged-in GUI session (over SSH, say), so those actions wait until you are at the Mac.
After each `cy` update, *you* run `cy keychain trust` once and approve the Keychain prompt.

> [!NOTE]
> On Linux and remote boxes owner actions use a passphrase instead: *you* run `cy passphrase set` and `cy secret owner-key init` at a terminal ([guide](docs/guide.md#the-keychain-on-macos)).
> A Mac set up with passphrases before keeps working as it is; `cy keychain migrate --owner-key` moves it to the Keychain, and `cy doctor` says so.

**6. Check the box.** *Agent* runs:

```sh
cy doctor
```

It checks the journal, the audit chain, the App, the plugins, where the box's keys live and how owner actions are confirmed.

From here your orchestrator (the agent or script that hands out work) requests grants and runs agents in them.

**7. Grant a job and run an agent in it.** The default profile asks for contents, pull-request and issue write access, which your orchestrator gets at once for one repository:

```console
$ cy grant fix-123 --repo acme/app --harness claude
grant g_b685b53ee1188b39: active
grant for `fix-123` on box `laptop` (user mode): github:acme/app#contents=write, github:acme/app#pull-requests=write, github:acme/app#issues=write, github:acme/app#metadata=read
workspace: …/g_b685b53ee1188b39  (source …/g_b685b53ee1188b39/env)
expires: 2026-12-12T18:23:18Z

$ cy run --grant g_b685b53ee1188b39 --end-on-exit -- claude
```

Inside, `git push` and `gh pr create` work for `acme/app` and nothing else, each commit ends with `Agent: fix-123 (claude, laptop)`, and the grant ends when the agent exits.

**8. Approve a wider grant.** Two repositories are `word`: the request must say what it is for and why, and your orchestrator decides it in its own name, with a reason.

```console
$ cy grant wide-1 --repo acme/app --repo acme/lib \
    --what "Rename the parser option in both repositories" \
    --why "The app breaks unless the library changes with it"
grant g_04993b53f14b0e6a: pending
…; escalated: writes to 2 repositories
needs an orchestrator, which decides in its own name: `cy approve g_04993b53f14b0e6a --reason "<why>"` or `cy deny g_04993b53f14b0e6a --reason "<why>"`; the owner may decide it too. Then `cy grant resume g_04993b53f14b0e6a`
to wait for the answer: cy grant wait g_04993b53f14b0e6a
requester says: "Rename the parser option in both repositories" - why: "The app breaks unless the library changes with it"

$ cy approve g_04993b53f14b0e6a --reason "the rename has to land in both"
$ cy grant resume g_04993b53f14b0e6a
grant g_04993b53f14b0e6a: active
```

A `strong` grant (anything no rule matches) waits for you instead: `cy approve g_…` shows the Touch ID prompt on the Mac.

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
| `cy grant <job> --repo <owner/repo>` | Request a grant (`--profile`, `--harness`, `--max-ttl`, `--mode user\|app-bot`; `--what` and `--why` when it needs your approval); `cy grant list\|show\|wait\|resume\|end` manage it. |
| `cy approve <grant> [--only <capability>] [--reason "…"]` | Approve a pending grant: with `--reason`, an orchestrator approves a `word` grant in its own name; without it you approve, `word` or `strong`, with Touch ID or the account password at a macOS prompt (on Linux, the passphrase at a terminal). `--only` (repeatable) allows a part and refuses the rest. |
| `cy deny <grant> [--note "…"\|--reason "…"]` | Deny a pending grant; the agent sees the note. With `--reason`, an orchestrator denies it in its own name. |
| `cy approvals init\|off\|status\|sync\|enable-box`, `cy device pair\|list\|remove`, `cy-hub serve` | Approve from paired devices: the roster of boxes and devices, pairing, and the hub between them ([guide](docs/guide.md#remote-approvals)). |
| `cy run --grant <grant> [--end-on-exit] -- <cmd>` | Run a command in the grant's workspace: credential helper, `gh` shim, secret files. |
| `cy bind add\|remove\|list`, `cy exec <owner/repo> <binding>` | Bind secret keys to one program by cdhash, then run it and hand it the secrets on a pipe (macOS). |
| `cy keychain init\|migrate\|trust\|status` | Keep the box's age identity and owner key in a Keychain item only this `cy` can read: `init` on a fresh Mac, `migrate [--owner-key]` for one set up with files and passphrases; re-trust after a `cy` update. |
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
- On a Mac set up with `cy keychain init`, the box identity and the owner signing key exist only in a Keychain item that only the current hardened `cy` can read, so another program cannot copy them. `cy` signs with the owner key, approves `strong` grants and accepts project policy only after you confirm a macOS prompt with Touch ID or your account password, and a program cannot answer that prompt for you.
- Every grant, approval, token mint and secret delivery is in the audit log.

What it does not protect today:

- **On macOS, and on Linux without the NixOS module, agents run as the same user as cylinder.** Tiers, role checks and audit are advisory: a same-user process can read the root store, forge the passphrase hash or write cylinder's journal, and so mark a grant approved without any passphrase or prompt.
- **The Keychain default does not separate agents from cylinder on a Mac.** It keeps your keys from being read and makes `cy` ask for Touch ID before it signs or approves, but a same-user program can still delete or replace the Keychain item (the box then stops working), change cylinder's state instead of asking `cy`, or run `cy` so that a prompt appears for something you did not start. The Touch ID check runs inside `cy`, so it holds only for a hardened `cy` (the Nix build, or one signed with `scripts/sign-macos.sh`). `cy doctor` says `separation: keychain-bound (secrets only)`.
- **The owner key in the Keychain has no backup.** It never leaves the item; if the item is lost, create a new owner key and sign each project's secrets again.
- **A job can read its own grant's token.** The credential helper answers anyone inside the workspace. In `user` mode that token is your user token for the box's App: valid for up to 8 hours on every repository the App is installed on and you can reach, and ending a grant cannot revoke it. Use `app-bot` mode when a job must hold no more than its repositories.
- **`word` is the orchestrator's own decision.** You are not asked, only told: the record names the orchestrator and its reason. Against a compromised orchestrator `word` is the same as `auto`; use `strong` for what only you may approve.
- **Pairing a phone does not make a Mac safer.** Agents that run as your user do not need it to approve themselves there; on a separated box, a device's approval counts only for what it showed you. Look at the six words on the device when you pair, `cy` asks for them: whoever you confirm can approve on every box. [SECURITY.md](SECURITY.md#remote-approvals) has the details.
- **Jobs on a NixOS box share one worker user**, so a job can read another grant's lease and act under it.
- **Plugins run with your user's rights.** Installs are pinned by content hash and run no plugin code, but there is no sandbox. A broken plugin with a guard stops every new request until you turn it off. `cy` cannot check what a plugin does with a permission it offers, so give it a narrow credential of the other system.
- **Rollback protection is per box.** Each box refuses a manifest older than the newest it accepted, but the first one a box sees is trusted, and deleting the box's record (on macOS any same-user program can delete the Keychain item) resets it. Protect the default branch.
- **On macOS, delivered secret files sit on disk** under `$TMPDIR` until the job exits; after a crash they stay until `cy gc` removes them, the grant's next `cy run`, or until its workspace is removed.
- **Policy and secrets come from the default branch as last fetched** when the remote cannot be reached; `cy run` then warns, and `cy exec` refuses.

The full threat model, and how to report a vulnerability privately, is in [SECURITY.md](SECURITY.md).

## Roadmap

Planned:

- `cy` setup for Linux without NixOS (users, sudo rules, config).
- Isolating agent jobs from each other on Linux, and routing the remaining state-changing commands through `cy-priv`.
- Real agent separation and a tamper-proof Keychain item on macOS.
- Keeping delivered secret files off disk on macOS.
- Per-program secret binding on Linux, and allowing only approved code to start a bound program.
- A plugin sandbox.
- Approvals in a pop-up on Linux too (macOS already uses a Touch ID prompt), and `cy axi audit` for agents.
- The approver apps for iPhone and Mac, and notifications while they are closed.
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

### Approver apps

[`apps/`](apps/README.md) holds a Mac menu bar app and an iPhone app for approving requests. They are in development and not needed to use cylinder.

```sh
apps/scripts/test.sh               # needs Xcode 26 or newer; no Apple account
apps/scripts/mac-build.sh adhoc
```

Who signs is set in a local file that git ignores: [apps/docs/signing.md](apps/docs/signing.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.
Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in cylinder by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
