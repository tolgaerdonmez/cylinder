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
- **Approver device**: an iPhone or Mac the owner paired, which may approve grants with a key of its own. **Hub**: `cy-hub`, which carries requests and decisions between boxes and devices and is not trusted with either.
- **Project**: a GitHub repository whose default branch carries `.cylinder/` policy, secrets and a signed manifest.
- **Plugin**: code installed with `cy plugin add`, loaded into `cy` on demand.
- **Remote parties**: GitHub, a Kubernetes API server, plugin sources (GitHub releases, npm, PyPI, archives), and anyone who can push to a project.

## Trust boundaries

What crosses each boundary, and what cylinder checks there:

| Boundary | Checked by cylinder |
|---|---|
| Owner to cylinder | `strong` actions need the owner's presence at a macOS prompt (Touch ID or the account password) on a Mac whose owner key is in the Keychain, else the owner passphrase at a terminal (or, on a NixOS box, a request signed with the owner key); `word` actions need an orchestrator's reason, recorded as its own decision, or the same proof of the owner. On a NixOS box `cy-priv` checks the caller's user before it takes a reason. |
| Orchestrator to cylinder | Each grant is decided by the kernel against the owner's `policy.toml` and tightened by the policy of each project it touches (`auto`, `word`, `strong`, `deny`). |
| Job to cylinder | The credential helper and the `gh` shim answer only for the job's grant and only for the repositories it covers; secrets arrive only for the keys the grant names. |
| Project repository to cylinder | Policy and secrets are read only from the default branch, fetched by `cy` itself (the caller's checkout, remotes and `GIT_*` variables are ignored). A project policy only makes verdicts stricter, and removing a rule counts only after the owner accepted the new content; a secret is read only when a manifest signed by the owner key covers its exact ciphertext. |
| Plugin source to cylinder | Installs run no plugin code (no npm lifecycle scripts, pure-Python wheels only), archives with unsafe paths or links are refused, and each install is pinned by content hash in the owner config and approved per machine. |
| Guard of a plugin to cylinder | It is asked about a new request and can only make it stricter. Its answer is data: unknown fields, other capabilities, a looser level or text with control or direction characters do not get through, and any failure refuses the request. |
| Kind of a plugin to cylinder | A plugin that stands behind a capability is told that one capability, its run and its deadline, and never another capability, a lease or a token. What it hands out is data: only the variables and files its approved manifest declares get through, a variable that would steer programs or cylinder is refused when the plugin is installed, and an answer whose handle holds a credential is refused. It is asked only under a grant that was decided for exactly its version and tree. |
| Cylinder to Kubernetes | A minter token is stored, and a role token handed out, only after the cluster's own rules review shows it can do no more than declared in the checked namespaces. |
| Hub and approver devices to a box | A decision, command or roster counts only with a valid signature: a roster under the pinned owner key and newer than the held one, a decision under the decide key (or, to deny, the auth key) of a device on it, over the exact request bytes, for this box, before the deadline, and once. A device decides only the tiers the roster gives it. A refused one changes nothing and is audited. |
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
- **The passphrase cannot be guessed at speed.** Every wrong owner passphrase is audited, and after three in a row a user waits before each further try, at most 30 seconds. On a NixOS box the worker user is not asked for it at all.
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
A plugin can declare a guard. Then `cy` asks it about every new request, `cy k8s kubeconfig` included, and it can refuse the request, raise the level of a capability or shorten the lifetime, never the opposite.
What it answers is checked as untrusted data, and its reason is shown in quotes as the plugin's words. A guard that hangs, crashes, writes too much, answers something else or no longer matches its pin refuses the request; only the owner turns it off (`cy plugin disable <name>`, `strong` by default).
`cy` starts a guard without the caller's environment and tells it neither a lease nor a token. On a Mac, and on Linux without `cy-priv`, that is a courtesy and no boundary: the guard runs as the same user and could read cylinder's state itself. For the same reason a guard there stops no agent that goes around `cy` or edits the owner config.
A box with `cy-priv` runs no plugins yet: it refuses every new request while a plugin with a guard is enabled in its config, and every request for a capability of a plugin.
Guards are not asked where the owner confirmed the access in person: `cy ssh-keys register` (always `strong`, and a registered key has no lifetime) and `cy exec` (only secrets the owner bound to exactly that program). They are not asked again for what an active or approved grant already covers, so a guard installed later does not stop it: end the grant.
A plugin can also stand behind capabilities of its own (kinds). No plugin can take the name of a built-in part, replace one or stand behind one of cylinder's own capabilities, and no answer of a plugin adds to what the owner's rules and the approval gave. For its own kinds this holds:

- Without a rule of the owner they are `strong`, and a plugin can only raise that. The words on the approval screen come from the manifest the owner approved, always behind `Plugin <name>:`, beside the exact capability and cylinder's own risk line.
- **Cylinder cannot check what a plugin does with an approval.** It could hand out more at the other system than its words say. The words were yours to read when you installed it; the limit that holds is the credential you gave it, so make that one narrow.
- What a run received is taken back when it exits, else at the grant's end or by `cy gc`; until the plugin confirms it the grant is not reported as ended. A job can copy a value or keep a connection it opened, so taking back stops only what the other system stops: a deleted key for a tailnet, for example, would admit no new device, and one that joined would stay until it goes offline.
- A kind cannot have a long-lived secret of the other system from `cy` yet. A plugin that names one is refused when it is installed; where such a secret is kept, and that it never reaches the job, follows. The sample `plugins/samples/tailscale` needs one and is not usable until then.
- What a plugin hands out stands in no log, no audit record, no journal and no `env` file. The journal keeps the handle for the take-back step, which is refused when it holds one of the values.
- On a Mac, and on Linux without `cy-priv`, all of this is advisory like everything else there: a job that runs as your user can start the plugin's program itself, read what another run received or write a grant into cylinder's state. `cy doctor` and every such grant say so.

### Manifest rollback and the default branch

Every manifest carries a serial, and each box remembers the highest serial it accepted per project (in the Keychain root when the box has one, else in its state) and refuses an older manifest, even one the owner really signed.
The first serial a box sees is trusted, so a box that never read a project accepts any manifest the owner signed, and deleting that record (on macOS any same-user program can delete the Keychain item) resets the box to first use. Protect the default branch of every project that holds secrets.
When the default branch cannot be fetched, `cy` uses the last commit it fetched, for policy as well as secrets: `cy run` warns and records `stale`, and `cy exec` refuses.

### What an orchestrator may approve

`word` is the orchestrator's level: it approves or denies such a request itself, and the audit log says `decided_by: orchestrator` with its reason. Nothing claims that the owner agreed, and nothing checks the reason: against a compromised orchestrator `word` is the same as `auto`.
`strong` is the owner's level: a paired device, Touch ID or the account password, or the passphrase. No reason approves it.
By default `word` covers a grant that writes to several repositories or asks for a longer lifetime, and a job that asks to read more. Changing workflows (they can read the repository's CI secrets) and reading secrets outside `agent/` are `strong`.
Use `strong` in `policy.toml` for whatever an orchestrator must not be able to approve alone.
Outside a NixOS box with `cy-priv`, who is an orchestrator is what the caller says, so there any agent of your user can decide a `word` request.

### A grant for one run

What a running job asks for can be approved for one run (`once`) or until the job ends (`job`).

| What `once` limits | On a box with `cy-priv` | On a Mac, and on Linux without the module |
|---|---|---|
| Repositories and permissions | checked by the box; in `app-bot` mode also by GitHub | advisory |
| One `cy run`, never a second | checked | advisory |
| Tokens only while that run lives | checked | advisory |
| Its end: when the run exits or its wrapper dies, after `once_ttl`, or with the job's grant | checked | advisory |
| **That the run is the named command** | **recorded, not checked** | advisory |

- **The command is the job's word.** `cy run` starts the named command and refuses another, but it runs as the job's user. A job that does not use it can still use the grant's lease while its one run lives, and other programs of that user can read the token the command got. The request, the audit log and the apps show the command as the agent's text.
- **A command can do whatever the grant allows** while its token is valid, not only what its name suggests.
- **In `user` mode the token outlives the run.** It is the box's user token: not revoked at the end, and good for more than the grant's repositories. In `app-bot` mode it is restricted and revoked.
- `job` limits less: the access lasts as long as the job's own grant, for every command of the job.

### A grant approved in part

Whoever approves can allow some of the capabilities and refuse the rest. The list is part of what a device signs, the box checks it against the request it signed itself, and a list that is empty, names something else or leaves out what comes along is refused with the request still pending.

- **From the approval on, the grant's record holds only the allowed part.** Every token, secret and `cy-priv` call reads that record.
- **It never uses the box's user token** when GitHub access was left out, because GitHub cannot narrow that token. Each repository gets a token of the App with its own permissions.
- **It does not take back what the job has otherwise.** A job whose first grant is in `user` mode still holds that token, which reaches every repository the App and the developer share. Use `app-bot` mode where a refusal must bind a running job.
- On a Mac, and on Linux without the module, this is advisory for other programs of the same user, like everything else there.
- Capabilities that cylinder only records (`deploy:`, `k8s:` in a grant) have nothing behind them to narrow.

### Remote approvals

Remote approvals ([guide](docs/guide.md#remote-approvals)) let paired devices approve grants. What a box accepts rests on signatures alone: the hub in between can drop, delay or repeat messages, and a repeated one fails because it expired or was already decided.

**On a Mac, pairing a device does not make the Mac safer.** Agents there run as your user:

- They do not need the device: they can write the grant database and approve themselves. Remote approvals make a Mac more convenient and leave a signed record.
- They can read the Mac's approval key and so ask anything in the Mac's name, with any title, risk and reason. Such an approval applies only on the Mac. The apps show boxes without separation as advisory (`enforced: false`).
- They can forge a roster only for the Mac itself. Separated boxes pin the owner key in root-owned config, and devices pin it when they are paired; both refuse a roster signed with another key.

**On a box with `cy-priv` a device approves only what it showed you.** The box signs the request with a key only the `cylinder` user can read, the device signs the digest of those bytes, and the box compares.

**What taking an answer back is worth.** A box holds a device's answer for six seconds before it counts, and `Undo` in that time leaves the request as it was.

- The time is the box's own. No app, hub or agent can shorten it, and nothing is handed out before it ends. Nobody else can decide while an answer is held.
- "Taken back" is shown only when the box said so. An answer that was taken back never counts again, however often somebody sends it.
- **An Undo is carried, not guaranteed.** When the hub is away or drops it, the answer counts after its time, and the app says that it was too late. End the grant then.
- On a box with `cy-priv` a waiting job carries the hub's answers about its own requests. It could leave your Undo out and so keep an approval you gave. It cannot approve anything itself, and it cannot make the app say that the answer was taken back.
- Undo needs no Face ID, because it gives no access. Someone with your unlocked phone can undo a denial within its six seconds; the request then waits again, and for `word` your orchestrator may approve it. A `strong` request still needs you.
- On a Mac this is advisory like the approval itself: agents there run as your user.

**The six words are the one check everything rests on.**

- An agent on your Mac can start `cy device pair` so that a prompt appears, or race your own pairing with its own keys. None of the words the prompts offer then match your device. If you confirm them anyway, the agent can end up with an approver for every box on the roster.
- So `cy` makes you look. It asks up to three times with different words, and only one set is the device's. The first is always wrong, so confirming at once adds nothing, and confirming a wrong set ends the pairing. `cy` never prints the right words: trust only the screen of the device, not a terminal, a chat or an agent that reads them out.
- **What is left:** if you cancel once and then confirm without looking, you are right half the time. Someone who claimed your link then has an approver.
- The prompt is the one of macOS, which a program of your user cannot answer. With an owner key behind a passphrase, `cy` offers a list in the terminal and asks for the passphrase after it. If you hand the passphrase over with `--passphrase-file` and there is no terminal (or `CYLINDER_NO_TTY` is set), nobody compares anything: whoever has that file has your owner key.
- `cy-hub dev device` keeps its keys in clear in a folder. Never leave one paired.

**Lists are reports, not proof.** Activity, active grants and counts come from the hub and are not signed for the device. A program of your user can stop the hub, imitate it, invent activity or hide a grant. Decisions do not depend on these lists.

**`presence` is what a device said when it was paired.** The box cannot check that an approval really needed Face ID, Touch ID or a passcode, nor how long ago it was; you vouch for the device by confirming it.

**A stolen, unlocked phone** can read everything, deny requests, take an answer back in its six seconds and end grants. It cannot approve without your face, finger or passcode, as declared when it was paired, except in the minutes after your last Face ID (next paragraph). Remove it with `cy device remove`; a box refuses it as soon as it has the new roster.

**One Face ID can count for five minutes on an iPhone.** After you approve with Face ID, the app may approve further requests without asking again.

- **The risk:** whoever holds your unlocked phone in that time can approve what is waiting, `strong` requests included, for up to five minutes after your last Face ID. Lock the phone before you hand it over, or tap "ask again" in the app.
- It is bound to the key, not to a clock in the app: the system's proof of your Face ID is kept and then destroyed, and without it the Secure Enclave does not sign. Approving does not extend the time.
- It ends when the phone locks. iOS tells an app in the background about a lock only for about half a minute, so it also ends about that long after you leave the app. It ends with the pairing too.
- Each approval is still its own signature over exactly one request, and the app then asks for a held touch instead of a tap. That guards against a slip, not against a person.
- **Never on a Mac.** There a program of your user could click for you, so every approval asks for Touch ID. A passcode is never remembered on any device.

**Requests can flood you.** The hub keeps at most fifty open requests per box and announces each once, but many real requests can still tire you into approving. One job can have three open requests at a time.

**Push goes through Apple.** With a push key on the hub, Apple carries "a request is waiting" to your iPhone.

- **Apple learns** when a request begins to wait and that it is over, a request id that means nothing to it, and which device gets the push. It never gets a title, a box, a job or an agent's words. The iPhone fetches those from your hub and checks the signatures before it shows any.
- **The key is a file that programs of your user can read,** like the hub's other data. Whoever has it, and your device's token from the hub's folder, can make your iPhone show any text as if it came from the app. They cannot approve with it: that takes the signed request in the app and your face or finger.
- **Use a topic-specific key.** It works only for this app. A team-scoped key can push to every app of your team.
- The hub refuses a key file that others can read. If you think somebody has the key, revoke it in your Apple account and make another.

**The hub runs where you run it.** While that Mac sleeps or is off the tailnet, devices see nothing, and decisions and `end` commands do not reach other boxes; requests wait at their box, where you can still decide. A decision takes effect at the box's next sync, so an ended grant can go on for up to a minute on a box with the timer, and until the next `cy` command on one without.

**Some owner actions are never remote:**

| Action | From a device | Why |
|---|---|---|
| Approving, denying and ending grants | yes | |
| Accepting a project policy, a named Kubernetes role, registering an SSH key, installing a plugin | shown as waiting, decided at the box | a device would have to show the exact content first |
| Changing the owner config or policy | no | not a request yet |
| `cy bind`, signing secrets, requests to remote boxes, key rotation | no | needs the owner key, which stays in the Mac's Keychain (or sealed on disk) |
| `cy keychain init`, `migrate`, `trust` | no | macOS itself asks |
| Pairing or removing a device, turning on a box | no | it decides who may approve |

### Kubernetes reviews cover the checked namespaces only

Import and `cy k8s check` review a token's rules in the role's namespace, the minter's, `kube-system` and `default`.
Rules granted through cluster-wide bindings appear in each of them; a RoleBinding in any other namespace is not seen.
A role that can create pods can still start a pod that mounts any Secret or runs as any service account of its namespace, so give such a role a namespace that holds nothing else it should not reach.

### Out of scope

- An attacker with root on the box, or with the owner's user account on macOS (see above).
- A compromised GitHub, Kubernetes API server, sops, git, `op` or other program cylinder runs from `PATH` outside `cy-priv`.
- A malicious owner, or an owner who approves a `strong` request (or confirms a Touch ID prompt) without reading it.
- Denial of service by a same-user process (deleting state or the Keychain item).
