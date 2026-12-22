# Security

cylinder (`cy`) hands AI agents scoped GitHub tokens, secrets, Kubernetes credentials and SSH keys, so a person does not approve every password-manager prompt by hand.
This document says what it defends against, what it does not, and how to report a vulnerability.
The README's "Security model and limits" section is a shorter, partial version; this file is the full one.

## Reporting a vulnerability

Please report vulnerabilities privately, through GitHub's private vulnerability reporting: open the repository's **Security** tab and choose **Report a vulnerability**.
Do not open a public issue for a vulnerability.
Include the version or commit, the platform (macOS, NixOS with the module, other Linux), what an attacker needs, and what they gain.
cylinder is a young project maintained in spare time: expect an acknowledgement within a week, and a fix or a documented limit in this file afterwards.

Reports are most useful when they break one of the boundaries below, or show that one of them is weaker than stated here.
A behavior this document already lists under "What cylinder does not protect" is known; a report that it is worse than described is still welcome.

## Actors

- **Owner**: the person who sets cylinder up. Holds the owner signing key (on a Mac in the Keychain root, used after a Touch ID or account-password prompt; elsewhere sealed by the owner passphrase), the owner passphrase where one is used, and the owner's age identity (read from 1Password with `op`), and decides policy.
- **Orchestrator**: the program that asks for grants and starts agent jobs, usually another agent acting for the owner. It decides `word` requests in its own name and can never approve `strong` ones.
- **Job**: one agent process started with `cy run --grant …`, with the workspace of its grant.
- **Box**: one machine running `cy`, with its own GitHub App, age identity and SSH keys.
- **Project**: a GitHub repository whose default branch carries `.cylinder/` policy, secrets and a signed manifest.
- **Plugin**: code installed with `cy plugin add`, loaded into `cy` on demand.
- **Remote parties**: GitHub, a Kubernetes API server, plugin sources (GitHub releases, npm, PyPI, archives), and anyone who can push to a project.

## Trust boundaries

What crosses each boundary, and what cylinder checks there:

| Boundary | Checked by cylinder |
|---|---|
| Owner to cylinder | `strong` actions need the owner's presence at a macOS prompt (Touch ID or the account password) on a Mac whose owner key is in the Keychain, else the owner passphrase at a terminal (or, on a NixOS box, a request signed with the owner key); `word` actions need an orchestrator's reason, recorded as its own decision, or the same proof of the owner. On a NixOS box `cy-priv` checks the caller's user before it takes a reason. |
| Orchestrator to cylinder | Each grant is decided by the kernel against the owner's `policy.toml` and the project's accepted policy (`auto`, `word`, `strong`, `deny`). |
| Job to cylinder | The credential helper and the `gh` shim answer only for the job's grant and only for the repositories it covers; secrets arrive only for the keys the grant names. |
| Project repository to cylinder | Policy and secrets are read only from the default branch, fetched by `cy` itself (the caller's checkout, remotes and `GIT_*` variables are ignored). A project policy can loosen a verdict only after the owner accepted its exact content; a secret is read only when a manifest signed by the owner key covers its exact ciphertext. |
| Plugin source to cylinder | Installs run no plugin code (no npm lifecycle scripts, pure-Python wheels only), archives with unsafe paths or links are refused, and each install is pinned by content hash in the owner config and approved per machine. |
| Cylinder to Kubernetes | A minter token is stored, and a role token handed out, only after the cluster's own rules review shows it can do no more than declared in the checked namespaces. |
| Unprivileged user to `cy-priv` (NixOS) | One argument-less entry point reached through sudo, one JSON request on stdin, the caller identified by `SUDO_UID`, and a per-operation role check (orchestrator, job lease, owner). |

## What cylinder protects

- **Narrow credentials per job.** A grant names repositories and permissions; in `app-bot` mode the installation tokens themselves are restricted to them, and each job's tokens are revoked when the grant ends. Cleanup follows lifecycle events (`cy run --end-on-exit`, `cy grant end`, `cy gc`), not a timer.
- **No GitHub token in the job's environment.** `GH_TOKEN` and `GITHUB_TOKEN` are removed; git and `gh` get tokens through the helper and the shim. This keeps tokens out of environment dumps and child processes that do not ask for them.
- **Secrets only from what the owner signed.** `cy` decrypts a secret only from the default branch and only when the owner-signed manifest covers its exact ciphertext; a pushed file the owner did not sign is refused. Values never appear in argv, the workspace `env` file, audit records or `cy` output.
- **Secret files on Linux stay in memory.** On Linux `cy run` refuses to write secret files to a directory that is not `tmpfs` or `ramfs`; files are `0400` and removed when the command exits.
- **Root material at rest.** App keys, tokens and the passphrase hash are `0600` files that `cy` refuses to read through a symlink or with loose permissions.
- **Separation on NixOS boxes.** With the NixOS module, root material and state belong to a dedicated `cylinder` user that orchestrators and jobs cannot read; jobs run as a separate worker user that is never an orchestrator and cannot grant, approve or end other grants.
- **Owner key and owner actions on macOS.** With the Keychain default (`cy keychain init`, or `cy keychain migrate --owner-key`) the owner signing key exists only in the Keychain item, and `cy` signs manifests and remote-box requests, approves `strong` grants and accepts project policy only after a LocalAuthentication prompt (Touch ID or the account password) that names the action. A same-user program can neither read the key nor answer the prompt. The check runs in `cy`'s own code, so it needs a hardened `cy` (the Nix build, or a cargo build signed with `scripts/sign-macos.sh`).
- **Programs bound to secrets on macOS.** Once the box uses the Keychain root (`cy keychain init` or `cy keychain migrate`), the box identity and owner key live in a Keychain item only the current hardened `cy` can read, and a bound secret is handed, over a pipe, only to a running program whose code hash the owner approved. This relies on `cy` running with the macOS hardened runtime, which the Nix build gives it. A `cy` built with plain `cargo build` is not hardened until it is signed with `scripts/sign-macos.sh`; an unhardened `cy` refuses `cy keychain init|migrate|trust`, `cy bind add|remove` and `cy exec`, and `cy doctor` reports it.
- **Kubernetes roles that stay narrow.** Declarations may not use `*`, Secrets, token requests, RBAC objects, `escalate`, `bind`, `impersonate` or `kube-system`, and every role token is re-checked against its declaration before its kubeconfig is written.
- **An audit trail.** Grants, approvals, token mints, secret deliveries and plugin installs are recorded without values.

## What cylinder does not protect

### macOS: one user, advisory separation

On macOS agents run as the same user as cylinder.
Any same-user process can read the state directory, the root store and the database, forge the passphrase hash, and so act as the owner for anything outside the Keychain root: policy tiers, role checks and audit are advisory there.
`cy doctor` says `separation: none`, and every grant result carries that warning.
The exception is secrets once the box uses the Keychain root (`separation: keychain-bound (secrets only)`): a same-user program cannot read the Keychain item, but it can delete it or replace it with its own.
Either one stops the box from decrypting (denial of service) and reveals nothing; but `cy` cannot tell a replaced item from its own, so a box whose recipient changed for an unknown reason must not be registered again.
The Keychain default does not change this: its Touch ID prompt guards what `cy` itself does with the owner key and approvals. A same-user process can still write the journal to approve a grant, rewrite the Keychain marker so that `cy` falls back to a passphrase whose hash it also wrote, or run `cy` so that a prompt appears that the owner did not start; the prompt names the action, and an owner who confirms it without reading is out of scope. The owner key has no copy outside the Keychain item, so deleting the item also destroys the key.
Debugger attach to the hardened `cy` is left to macOS and was not tested.

### Linux: separation needs the NixOS module

Without the NixOS module (and so without `cy-priv`), Linux is like macOS: agents run as the same user as cylinder and `cy doctor` says `separation: unknown`.
With the module, all jobs share one worker user, so a job can read another grant's lease and act under it.
Separating jobs from each other is not done yet.

### Jobs hold real credentials

- A job can read its own grant's GitHub token in plain text by running the credential helper (`cy git-credential get`).
- In `user` mode that token is the box's user token: valid for up to 8 hours, usable on every repository the box App is installed on and the developer can reach, not only the granted ones. The grant's repository list is enforced by the helper and the shim, not by GitHub. Ending a grant stops serving the token to that job but cannot revoke it without breaking every other grant. Use `app-bot` mode when a job must not hold more than its repositories.
- Secrets delivered to a job are the job's: cylinder controls which keys a job gets, not what the job does with them. The same holds for what a bound program prints: it belongs to whoever ran `cy exec`.

### Secret files on disk on macOS

macOS has no `tmpfs` for unprivileged users, so secret files delivered to a job sit on disk in the grant's workspace under `$TMPDIR`.
They are removed when the job exits; after a crash or `kill -9` they stay on disk until `cy gc` removes them, the grant's next `cy run`, or until its workspace is removed when the grant ends. `cy doctor` warns about them; nothing removes them automatically (#18).

### Plugins run with full authority

There is no plugin sandbox.
Installs are pinned by content hash, approved per machine, `strong` by default and run no plugin code, but a plugin that is installed and loaded can do anything the owner's user can, including reading cylinder's state.
Install only plugins you would run as yourself.

### Manifest rollback and the default branch

Every manifest carries a serial, and each box remembers the highest serial it accepted per project (in the Keychain root when the box has one, else in its state) and refuses an older manifest, even one the owner really signed.
The first serial a box sees is trusted, so a box that never read a project accepts any manifest the owner signed, and deleting that record (on macOS any same-user program can delete the Keychain item) resets the box to first use. Protect the default branch of every project that holds secrets.
When the default branch cannot be fetched, `cy` uses the last commit it fetched, for policy as well as secrets: `cy run` warns and records `stale`, and `cy exec` refuses.

### What an orchestrator may approve

`word` is the orchestrator's level: it approves or denies such a request itself, and the audit log says `decided_by: orchestrator` with its reason. Nothing claims that the owner agreed, and nothing checks the reason: against a compromised orchestrator `word` is the same as `auto`.
`strong` is the owner's level: a paired device, Touch ID or the account password, or the passphrase. No reason approves it.
By default `word` covers a grant that writes to several repositories or asks for a longer lifetime, and a job that asks to read more. Changing workflows (they can read the repository's CI secrets) and reading secrets outside `agent/` are `strong`.
Use `strong` in `policy.toml` for whatever an orchestrator must not be able to approve alone.

### Kubernetes reviews cover the checked namespaces only

Import and `cy k8s check` review a token's rules in the role's namespace, the minter's, `kube-system` and `default`.
Rules granted through cluster-wide bindings appear in each of them; a RoleBinding in any other namespace is not seen.
A role that can create pods can still start a pod that mounts any Secret or runs as any service account of its namespace, so give such a role a namespace that holds nothing else it should not reach.

### Out of scope

- An attacker with root on the box, or with the owner's user account on macOS (see above).
- A compromised GitHub, Kubernetes API server, sops, git, `op` or other program cylinder runs from `PATH` outside `cy-priv`.
- A malicious owner, or an owner who approves a `strong` request (or confirms a Touch ID prompt) without reading it.
- Denial of service by a same-user process (deleting state or the Keychain item).
