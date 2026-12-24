# cylinder guide

The reference for `cy`: each feature in more detail than the [README](../README.md).
What cylinder protects and what it does not is in [SECURITY.md](../SECURITY.md).

- [Set up a box](#set-up-a-box)
- [Grants](#grants)
- [Agent secrets](#agent-secrets)
- [The Keychain on macOS](#the-keychain-on-macos)
- [Programs bound to secrets](#programs-bound-to-secrets)
- [Project policy](#project-policy)
- [Remote approvals](#remote-approvals)
- [Linux boxes and remote boxes](#linux-boxes-and-remote-boxes)
- [Kubernetes](#kubernetes)
- [Plugins](#plugins)
- [Agent interface: `cy axi`](#agent-interface-cy-axi)
- [Build, state and configuration](#build-state-and-configuration)
- [Development](#development)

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

Root material (the App key, the user token) lives in `state/root/` as `0600` files that `cy` will not open through a symlink. Jobs never see the App key; they get tokens minted from it through the credential helper and the `gh` shim, and in `user` mode that token is the box's user token itself (see the limits under [Grants](#grants)).

## Grants

```sh
cy grant caselaw-w1 --profile github-worker --repo acme/app --harness claude
cy run --grant g_… --end-on-exit -- claude …   # ends the grant when the worker exits
cy grant end g_…                                # or end it explicitly
```

A grant is `active`, `pending` (exit 3) or `denied` (exit 4).

A grant that needs an approval (`word` or `strong`) must explain itself. Without both flags it is refused (`grant.explanation_missing`) and nothing is stored; a grant that policy gives at once needs neither:

```sh
cy grant wide-1 --repo acme/app --repo acme/lib \
  --what "Rename the parser option in both repositories" \
  --why "The app breaks unless the library changes with it"
cy grant wait g_… --timeout 10m                 # returns the issued grant, or why there is none
cy deny g_… --note "use the reader profile"     # the owner or the orchestrator; a job cannot
```

`--what` (at most 160 characters) and `--why` (at most 400) are the requester's own words: they come last in a terminal prompt, quoted, after `requester says:`.
`cy grant wait` issues the grant as soon as it is approved (exit 0). It exits 4 with the note of whoever decided (`owner says:` or `orchestrator says:`) when it was denied, 3 when nobody answered before the timeout (default ten minutes; the grant stays pending), and fails with `grant.expired` or `grant.withdrawn` when it is over. `cy grant end g_…` withdraws a request.

A job can ask for more from inside its grant with the same command (`cy grant <name> --profile … --repo … --what … --why …`). It gets a child grant of its own, always decided for a job: an orchestrator may approve reading a repository (`word`), only the owner approves writing (`strong`), and administration is denied. An owner rule without `requester` can make that stricter, never looser; to loosen it, write a rule with `requester = "job"`. A job may have three open requests, a child cannot ask for more, a job whose grant is in `app-bot` mode cannot ask for `user` mode (without `--mode` it gets the mode of its own grant), and a refused request is audited (`grant.request.refused`). A child lives no longer than its parent and ends with it.

The job can name the command it needs the access for, and whoever approves picks how far the approval goes:

```sh
cy grant fix-1 --profile github-worker --repo acme/lib --what "…" --why "…" -- git push origin fix   # in the job
cy approve g_… --scope job                      # or `once`; without the flag a terminal asks, else it is `once`
```

- **`once`, only this run** (the default): one `cy run --grant g_…`, which starts the named command and refuses another. Without a named command the job picks one then. The grant gives out tokens only while that run lives and ends with it, after `[grants] once_ttl` (one hour by default) at the latest.
- **`job`, until the job ends:** the job goes on in its own workspace, and git and `gh` there now reach the new repository too, and keep what they had on a repository the job could already use. The job's first grant does not change; the new access is a grant of its own, listed under the first and ended with it.

What a rule gives a job at once (`auto`) is also for one run. An orchestrator picks the scope of a `word` request the same way, next to `--reason`.
**The command is recorded, not checked.** [SECURITY.md](../SECURITY.md#a-grant-for-one-run) says what `once` does and does not limit.

You can also allow only a part of what a grant asks for, on a device or at the box. What you leave out is refused:

```sh
cy approve g_… --only github:acme/app#contents=write                       # you
cy approve g_… --only github:acme/app#contents=write --reason "…"          # an orchestrator, for `word`
```

- `--only` can be repeated and takes a capability exactly as the request shows it. `metadata=read` of a repository comes along by itself, because GitHub adds it to every token. Without `--only` everything is allowed.
- The grant then holds only the allowed part: tokens, repositories, secret files and variables. The agent sees what was refused, with your note, and how to ask again with a better reason.
- **When you leave out GitHub access, the grant is issued in `app-bot` mode**, also when it asked for `user` mode: GitHub cannot narrow your user token. Pushes and pull requests of that job then come from the box's App. If the App cannot give what is left, the grant fails; your user token is never used instead.
- A choice is offered only when there are two things to pick from and the App is installed on every repository of the request with every permission it asks for. Otherwise approve or deny the whole.
- What was refused to a running job is not given to that job by a rule later; it is asked again. A new grant from an orchestrator follows your rules as always, so change the rule if you never want it.
- Part of a `strong` request is still `strong`. An orchestrator that needs only the harmless part can request that alone.

Requests do not wait forever. A pending grant that is not approved within `[grants] pending_ttl` and an approved grant that is not issued within `[grants] approved_ttl` (both one hour by default) become `expired`; the next `cy` command that is not on a hot path marks them.

Inside `cy run` (or after sourcing the workspace's `env`), git pushes through cylinder's credential helper and `gh` through a shim, and the job's environment holds no GitHub token (`GH_TOKEN` and `GITHUB_TOKEN` are removed). That keeps the token out of the environment, not out of the job's reach: the job can ask the helper for it.
In the default `user` mode the work shows on GitHub as the developer with the box App's badge, every commit carries an `Agent: <job> (<harness>, <box>)` trailer and the agent in the author name, and every pull request opened through the shim gets the same footer and an `agent:<job>` label.

In `app-bot` mode, repository-only grants restrict installation tokens to the granted repositories and permissions. An organization capability such as `github:acme#organization-self-hosted-runners=write` works without a repository capability, and `gh api orgs/acme/actions/runner-groups` selects that owner's token. One token has one set of permissions, so repositories with different permissions get a token each, and so does an organization capability: its token names no repository and has only the organization's permissions. A call that names no repository gets what all of the grant's repositories have in common. `--repo` may only name a repository the profile asks something for with a `github:` capability.

Policy tiers: `auto` grants at once; `word` is the orchestrator's level: it approves or denies in its own name, with a short reason that is stored and shown (`cy approve g_… --reason "…"` or `cy deny g_… --reason "…"`, then `cy grant resume g_…`), and the owner may decide first; `strong` is only the owner's and needs an owner factor: on a Mac whose owner key is in the Keychain, Touch ID or the account password at the macOS prompt `cy approve g_…` shows; elsewhere the owner's passphrase at a terminal (`cy passphrase set`, then `cy approve g_…`); `deny` is never granted.
Owner rules go in `~/.config/cylinder/policy.toml` (`[[rule]] capability = "github:*#workflows=write"`, `verdict = "auto"`).
Names in a rule match as GitHub compares them: `github:Acme/App#*` is also `acme/app`, and a trailing `.git` does not count. The file and the key of a `secret:` capability are told apart by case. cylinder shows GitHub names in capabilities in lower case and refuses a name that has no such form.
By default only the owner approves changing workflows (they can read the repository's CI secrets) and reading secrets outside `agent/`. A rule of yours that says `word` lets an orchestrator decide alone; write `strong` where you want to be asked.
Scripts that still pass `--quote` keep working for `word`: the text is recorded as the orchestrator's reason.

Limits that are true today (the threat model is in [SECURITY.md](../SECURITY.md)):

- A job can read its own grant's GitHub token in plain text: `cy git-credential get` answers anyone inside the workspace for the granted repositories. In `user` mode that token is the box's user token: it works on every repository the box App is installed on and the developer can reach, not only the granted ones, and only the helper and the shim enforce the grant's repositories. Use `app-bot` mode when a job must not hold more than its repositories.
- Separation on Linux needs the NixOS module (`cy-priv`, see [Linux boxes](#linux-boxes-and-remote-boxes)). Without it agents run as the same user as cylinder, as on macOS, and `cy doctor` says `separation: unknown`.
- Project policy and secrets come from the default branch as `cy` last fetched it: when the remote cannot be reached, or does not answer within 5 seconds, the last fetched commit is used.
- On macOS agents run as the same user as cylinder: tiers, role checks and audit are advisory (`cy doctor` says `separation: none`), and any same-user process can read the root store, forge the passphrase hash or write the journal (so the Touch ID prompt guards what `cy` does, not cylinder's state). Secrets are the exception once the box uses the Keychain root (`separation: keychain-bound (secrets only)`, see [Programs bound to secrets](#programs-bound-to-secrets)).
- Against a compromised orchestrator `word` is the same as `auto`: it decides these requests itself, and its reason is recorded, not checked.
- In `user` mode ending a grant cannot revoke the box's user token at GitHub without breaking every other grant; cylinder stops serving it to that job and the token expires within 8 hours. `app-bot` mode revokes each job's installation tokens.
- Plugins run fully trusted, with the owner's user rights; there is no sandbox. Installs are pinned by content hash and run no plugin code, but an installed plugin can do anything the user can.
- Rollback protection rests on each box's record of the highest manifest serial it accepted: the first serial a box sees is trusted, and deleting the record (or, on macOS, the Keychain item, which any same-user program can do) resets the box to first use. A box that never read a project accepts any manifest the owner signed. Protect the default branch anyway.
- On macOS, secret files delivered to a job sit on disk under `$TMPDIR` (Linux requires `tmpfs`). They are removed when the job exits; after a crash or `kill -9` they stay until `cy gc` removes them (`cy doctor` warns about them), the grant's next `cy run`, or until its workspace is removed.

Cleanup is driven by lifecycle events, never by a timer: `cy run --end-on-exit` ends the grant when the worker exits, and a killed wrapper is noticed by the next `cy gc` (run it at boot) or any other non-hot `cy` command.

## Agent secrets

Agent secrets live in the project under `.cylinder/`: `recipients.toml` (the owner's and each box's age recipient, and which boxes each secret file is encrypted to), a generated `.sops.yaml`, sops files in `secrets/` and a manifest signed with the owner key: on a Mac kept in the Keychain and used only after a Touch ID prompt (`cy keychain init`), elsewhere sealed with a passphrase (`cy secret owner-key init`). Its public key goes into `[plugins.secrets-sops.config] owner_key` on every box.
`cy` reads a secret only from the default branch and only when the signed manifest covers its exact ciphertext; a job gets just the keys its `secret:<owner>/<repo>/<file>/<key>#read` capabilities name.

`cy run` hands a grant's keys to its command: each as a `0400` file `$CYLINDER_SECRETS_DIR/<owner>/<repo>/<file>/<key>`, or as the variable the profile names in `secret_env`.
The directory is in the grant's workspace (on Linux it must be on `tmpfs`, as the default `$XDG_RUNTIME_DIR/cylinder` is), is created fresh for each run and removed when the command exits, and goes with the workspace when the grant ends.
If `cy run` is killed, the directory stays: `cy doctor` warns about it and `cy gc` removes it (it never touches one a live `cy run` still holds).
Values never appear in argv, the workspace `env` file, audit or `cy` output; audit records which keys went where (`grant.secrets.delivered`).
Files under `agent/` are `auto` for the orchestrator (`secret:*/*/agent/*#read`); other secrets need the owner (`strong`).

```toml
[profiles.deploy]
capabilities = ["secret:acme/ops/agent/age-key#read", "secret:acme/ops/agent/openai#read"]
secret_env = { OPENAI_API_KEY = "acme/ops/agent/openai" }   # the rest are files
```

```sh
cy grant deploy-1 --profile deploy          # no repository: no GitHub App needed
cy run --grant g_… --end-on-exit -- ./deploy.sh
```

Every manifest carries a serial, one higher than the manifest it replaces; every owner command that signs (`cy secret set`, `cy secret allow`, `cy box add|remove`, `cy bind add|remove`) moves it forward with no extra step.
Each box remembers the highest serial it has accepted per project (in the Keychain root when the box has one, else in `<state>/root/manifest-serials.json`; on a Linux privileged box in the `cylinder` user's state) and refuses an older manifest, even one the owner really signed: `rollback refused (secret.rollback): … has serial 5, older than serial 6 this box has already accepted`.
So reverting `.cylinder/` on the default branch cannot bring back an old value or an old binding. To really go back to an old value, set it again: that signs a newer serial.
The owner's commands also refuse a checkout whose manifest is older than what the box accepted (pull first). `cy secret verify` shows the serial and the highest the box accepted.
A manifest written before serials (version 1 or 2) still reads, as serial 0, until the box has seen a serial manifest for that project; run `cy secret sign` once (it signs again with the next serial and changes nothing else) and push, so boxes start remembering. An older `cy` refuses the new manifests (version 3) rather than ignore the serial.

`cy` reads the project's default branch, never the working copy. When it cannot fetch it, it falls back to the last fetched commit, which may be out of date: `cy run` then warns (`cy: warning: the secrets of … may be out of date`) and records `stale` in `grant.secrets.delivered`, and `cy exec` refuses until the origin is reachable.

## The Keychain on macOS

On a Mac the box's age identity and the owner signing key live in one Keychain item whose access list trusts only the current `cy` (by its code hash), and owner actions are confirmed in person instead of with a passphrase.

```sh
cy keychain init                          # fresh Mac: both keys created in the item; prints owner_key
cy keychain migrate --owner-key           # Mac set up with files: moves age.key and the sealed owner key in (asks its passphrase once)
cy keychain status                        # root, owner key (keychain/file/none), owner factor (presence/passphrase)
cy keychain trust                         # after each cy update: one Keychain prompt (owner, on a terminal)
```

On such a box `cy approve` for a `strong` grant, `cy policy accept`, `cy ssh-keys register` and every use of the owner key (`cy secret set|allow`, `cy box add|remove`, `cy bind add|remove`, requests to remote boxes) show a LocalAuthentication prompt, `"cy" is trying to <action>`, that the owner confirms with Touch ID or the account password; the audit records the factor `macos-presence`.
Without a GUI session, with `CYLINDER_NO_TTY` set, or after two minutes without an answer, nothing happens: approvals stay pending (exit 3) and owner writes change nothing. `--passphrase-file` is refused there.
`cy keychain migrate` without `--owner-key` keeps a box on its passphrase, and nothing switches by itself; `cy doctor` reports the owner factor and, on a passphrase Mac, the command that moves it.
A Mac that moved can still run `cy passphrase set`: the hash is then only sent to remote boxes it sets up, which keep the passphrase.

What it does and does not do:

- No other program can read or copy the keys, and no program can answer the prompt for the owner.
- The check runs in `cy`'s own code (a file-based keychain item cannot demand Touch ID itself, and an ad-hoc signed `cy` cannot use the data-protection keychain), so it holds only for a hardened `cy` (the Nix build, or one signed with `scripts/sign-macos.sh`).
- It is not agent separation: a same-user program can still write cylinder's journal, delete or replace the Keychain item, or run `cy` so that a prompt appears for something the owner did not start. Read the prompt before confirming it.
- The owner key never leaves the item, so it has no backup: if the item is lost, create a new owner key and sign each project's manifest again.

## Programs bound to secrets

On macOS some keys can be given to exactly one program, by the hash of its code (cdhash): a changed build or any other program gets nothing, and the grant path refuses those keys.
This rests on three things together: the box's age identity and the owner key live in a Keychain item only the current `cy` can read ([the Keychain on macOS](#the-keychain-on-macos)), `cy` starts the program itself and checks the running process before handing secrets over a pipe (`cy exec`), and both programs are signed with the hardened runtime (the nix build signs `cy`; a cargo build needs `scripts/sign-macos.sh`, see [Build, state and configuration](#build-state-and-configuration)).
On a `cy` that is not hardened, `cy keychain init|migrate|trust`, `cy bind add|remove` and `cy exec` refuse to run, and `cy doctor` reports it as a problem once the box has a Keychain root.
The refusal stops the owner from trusting or relying on a `cy` that can be injected; what stops the injection itself is the signature.

```sh
cy keychain init                          # once per box (or cy keychain migrate on an existing one)
cy bind add portal-login --program ./result/bin/portal-login-helper \
  --secret portal-login/username --secret portal-login/password   # shows the signature, then Touch ID
git commit -am "bind portal-login" && git push
cy exec acme/app portal-login                # the helper reads {"<file>/<key>": "<value>"} on fd 3
cy keychain trust                         # after each cy update: one Keychain prompt (owner)
```

A bound program reads one JSON object from the descriptor in `CYLINDER_SECRETS_FD` (3, or 0 with `--stdin`); its environment is only `PATH`, `HOME` and that variable.
A changed program is killed before it runs: `program changed: cdhash X, approved Y` (exit 4); approve the new build with `cy bind add` again.
What the program prints belongs to whoever ran `cy exec`.
Any same-user program can still delete the Keychain item or replace it with its own. The replacement cannot hold the box's identity, so the box stops decrypting (denial of service) and nothing is revealed; but `cy` cannot tell a replaced item from its own, so never register a box whose recipient changed for a reason you do not know.
Debugger attach is left to macOS (both programs are hardened without `get-task-allow`, and `cy exec` refuses a debugged process); attaching was not tested. Linux has no equivalent yet.

## Project policy

A project's own `.cylinder/policy.toml` and `.cylinder/cylinder.toml` are read only from its default branch, fetched by `cy` itself.
They make a grant for that project stricter, never looser. Removing a rule or label counts only after you accept the new content with `cy policy accept owner/repo` (Touch ID on a Mac whose owner key is in the Keychain, else your passphrase at a terminal); before the first acceptance it counts at once.

`cy` reads a project's policy when you list it (`[projects."owner/repo"]` in `cylinder.toml`), accepted it, or looked at it once with `cy policy status owner/repo`. It does not fetch other repositories for a grant.
Several projects are asked at the same time, each for at most 5 seconds; a changed branch then has 20 seconds to download.
Offline or after that, the last fetched version counts; a policy that is known but broken denies.
A listed project that `cy` could never read does not stop a grant; the grant's audit record names it (`unread_policies`).

`cy policy check <capability>… [--project owner/repo]` says what a grant gets, for you or, with `--as job`, for a running job. An owner rule without `requester = "job"` never loosens anything for a job.
That holds for `cy k8s kubeconfig` too: called from inside `cy run` it needs such a rule, called outside it does not.

## Remote approvals

With remote approvals on, a grant that waits for you also shows up on your approver devices (an iPhone or a Mac), and you approve or deny it there.
Nothing else changes: `cy approve` and `cy deny` still work at the box, and a box without this setup behaves as before.

Three parts take part:

- **The box** signs each request with its approval key. It checks every decision itself against the roster, the owner-signed list of your boxes and approver devices.
- **The hub**, `cy-hub`, carries requests and decisions and keeps a view of what the boxes reported. It holds no key that can approve anything and never reads cylinder's state.
- **A device** shows the signed request and signs your answer.

A `word` request shows up there too, but your orchestrator may decide it first, in its own name; only `strong` always waits for you.

What this protects and what it does not is in [SECURITY.md](../SECURITY.md#remote-approvals); read it before you pair a device.
The protocol is in the [approval contract](approval-contract.md).

### Turn it on (macOS)

You need the owner key on this Mac (`cy keychain status` says `owner key: keychain`, or `file` when it is sealed with a passphrase) and, for a phone or remote boxes, [Tailscale](https://tailscale.com) on all of them.

**1. Pick the hub's address.** The hub listens on this machine only (`127.0.0.1:7717`); Tailscale Serve makes it reachable inside your tailnet.
Look at what is served already and pick an HTTPS port that is not in the list:

```sh
tailscale serve status
tailscale serve --bg --https=<free port> http://127.0.0.1:7717
tailscale serve status                              # the old entries are still there, and one new
```

`tailscale serve` replaces an entry without asking when the port is taken, so never reuse one.
Never use `tailscale funnel`: it puts the hub on the public internet.
`cy` does not change Tailscale's settings itself.

**2. Create the roster.** You confirm with Touch ID (or your passphrase):

```sh
cy approvals init --hub-url https://<mac>.<tailnet>.ts.net:<port> --local-url http://127.0.0.1:7717
```

It prints your owner key as `ed25519:…`, which the hub needs next.
Run it again with another `--hub-url` to move the hub; paired devices learn the new address while the old one still answers.

**3. Start the hub as a login service.** `cy-hub` comes with the Nix package, next to `cy`; with cargo, install it with `cargo install --locked --path crates/cylinder-hub`.
`--local-box` is the `box` name from `cylinder.toml`; with it the hub runs `cy approvals sync` here as soon as you decide something.
Try it in a terminal first:

```sh
cy-hub serve --local-box laptop --owner-key ed25519:…
```

With nix-darwin, where `cylinder` is the flake's package:

```nix
launchd.user.agents.cylinder-hub.serviceConfig = {
  Label = "cylinder-hub";
  ProgramArguments = [ "${cylinder}/bin/cy-hub" "serve" "--local-box" "laptop" "--owner-key" "ed25519:…" ];
  EnvironmentVariables.PATH = "/run/current-system/sw/bin:/usr/bin:/bin";
  RunAtLoad = true;
  KeepAlive = true;
  StandardErrorPath = "/Users/ada/Library/Logs/cylinder-hub.log";
};
```

Without nix, write the same as `~/Library/LaunchAgents/cylinder-hub.plist` and load it with `launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/cylinder-hub.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>cylinder-hub</string>
  <key>ProgramArguments</key><array>
    <string>/path/to/cy-hub</string><string>serve</string>
    <string>--local-box</string><string>laptop</string>
    <string>--owner-key</string><string>ed25519:…</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardErrorPath</key><string>/Users/ada/Library/Logs/cylinder-hub.log</string>
</dict></plist>
```

The hub keeps its own folder, `~/.local/state/cylinder-hub`.
`--on-pending '<command>'` runs a command for each new request, for example to show a notification; [the hub's README](../crates/cylinder-hub/README.md) has the other options.

**4. Check it.**

```sh
cy approvals status                                 # every hub address must say `answers`
```

It also says that approvals on a Mac are advisory, and lists the devices and boxes, and anything the hub did not take.

**When you update cylinder, update `cy-hub` before the boxes, or together with them.** A newer box reports things an older hub does not know, such as a decision by an orchestrator, and such a hub refuses the whole sync until it is updated: no request and no decision gets through, and requests wait at their box. A newer hub works with older boxes.

### Pair a device

```sh
cy device pair                                      # a link and a QR code, good for ten minutes and one use
cy device pair --hub http://127.0.0.1:7717          # for the Mac app on this machine
cy device list
cy device remove <name>
```

Open the link on the device, or scan the code.
The device then shows six words, and this Mac asks you for them.
A prompt says `add an approver device`, the device's name and six words. **Confirm it only when the device shows exactly these words. Otherwise cancel, and `cy` asks again with other words,** up to three times.
Some words are wrong on purpose, the first ones always, so that you look at the device: strange words are no sign of an attack.
Each prompt waits three minutes.
If you confirm wrong words or cancel all three, nothing is added and the link is used up; start again.
If the words on the device never came up, another program opened your link: find out which before you pair again.
Take the words only from the device's own screen, never from a terminal, a chat or an agent.

When your owner key is behind a passphrase, `cy` shows four lines in the terminal instead, and asks for the passphrase after you choose the right one.
It does so with `--passphrase-file` too. A script that pairs a test device sets `CYLINDER_NO_TTY=1`; then nobody compares the words.
Whoever holds a paired device can approve for every box on the roster, so decline a prompt you did not start.

`--tiers word` limits a device to `word` requests.
A Mac device that approves without Touch ID or a password is refused unless you pass `--allow-no-presence`, and then it decides `word` only.
Pairing a device under the name of an old one replaces it.

### Push to your iPhone

Without push, your iPhone hears of a request while the app is open, and otherwise when iOS lets the app look, which can take hours. With push the hub tells it within seconds, also when the app is closed. The app's settings say which of the two applies.

You need a paid Apple team, because Apple gives push to nobody else. The Mac app needs none of this.

**1. Make a key.** In your [Apple developer account](https://developer.apple.com/account/resources/authkeys/list), as Account Holder or Admin: Keys, "+", "Apple Push Notifications service (APNs)", "Configure".

| Choose | Because |
|---|---|
| Key restriction: **Topic Specific**, with the bundle id of the iPhone app | A key for the whole team can push to every app of the team |
| Environment: **Sandbox** for an app you installed with development signing, **Production** for one with distribution signing | Such a key works in one of them only. Make a second one when you need both |

Apple lets you download the file once. Keep its name, `AuthKey_<key id>.p8`: the hub reads the key id from it.

**2. Put it where only you can read it.** The hub refuses a file that others can read. Never put it into a repository, the Nix store or a command line.

```sh
mv ~/Downloads/AuthKey_*.p8 ~/.local/state/cylinder-hub/
chmod 600 ~/.local/state/cylinder-hub/AuthKey_*.p8
```

**3. Tell the hub.** Add these to what starts it (`ProgramArguments` above), with whole paths, and start it again. The team id and the key id are no secrets.

```text
--push-team          <the ten characters of your team>
--push-sandbox-key   /Users/ada/.local/state/cylinder-hub/AuthKey_<key id>.p8
```

For a build with distribution signing it is `--push-production-key`; both can be there. With nix-darwin:

```nix
ProgramArguments = [ "${cylinder}/bin/cy-hub" "serve" "--local-box" "laptop" "--owner-key" "ed25519:…"
  "--push-team" "<team id>"
  "--push-sandbox-key" "/Users/ada/.local/state/cylinder-hub/AuthKey_<key id>.p8" ];
```

Write the path as text in quotes. A Nix path without quotes would copy the key into the store, where everybody can read it.

**4. Build the app with push** and install it: [apps/docs/signing.md](../apps/docs/signing.md#push). Open it once, so that it registers.

**5. Check it.** `cy approvals status` says `answers, push is on`. If it says `off`, the hub's log has the reason. The app's settings say that a new request arrives within seconds.

A push carries a fixed sentence and the request's id, nothing about the request. The iPhone fetches the rest from your hub over the tailnet and checks it before it says more. When it cannot, "A request is waiting" stays, and a tap opens the app.

### What happens to a request

A decision reaches this Mac within moments, because the hub starts the sync.
On another box it takes effect when an agent waits for it (`cy grant wait`), at the timer's next minute, or at the next `cy` command there.
You can add a note for the agent, shorten the lifetime and, when a running job asked, pick `once` or `job` (see [Grants](#grants)); you can also end a running grant from a device.
Whatever happens first counts: a request that was answered at the box is closed on the devices, and the other way round.

**An answer from a device can be taken back for six seconds.** The box holds it for that long, whichever way it went, and only then grants or denies:

- The app may be closed at once. The box needs neither it nor the hub to finish.
- Until then the agent sees the request as `pending`, with no hint that an answer exists. So an approval from a device reaches the agent six seconds later than one with `cy approve`, which counts at once.
- Nobody else can answer meanwhile, an orchestrator included. `cy approve` and `cy deny` at the box fail with `approval.held` and say when the answer counts.
- After `Undo` the request waits as before, with the same deadline. The activity shows that an answer was taken back, and from which device.
- An Undo that reaches the box too late changes nothing, and the app says so. After an approval you can still end the grant.

`[grants] hold` in `cylinder.toml` sets the time: `1s` to `30s`, or `0s` to let answers count at once, without Undo. It applies to requests made from then on.

When the hub is away, requests wait at the box until their deadline and you can decide there.

Only grants can be decided on a device today.
Accepting a project policy, a Kubernetes role, registering an SSH key and installing a plugin show up as waiting, with the box to go to.

### Try it

Use a throwaway profile that reaches nothing outside cylinder. In `cylinder.toml`:

```toml
[profiles.try-word]
capabilities = ["k8s:try#view"]
[profiles.try-strong]
capabilities = ["deploy:try#run"]
```

```sh
cy grant try-1 --profile try-word --max-ttl 8d --what "Try remote approvals" --why "First run"
cy grant wait g_…                                   # approve on the device: the grant is issued here
cy grant try-2 --profile try-strong --what "Try a strong request" --why "First run"
cy grant wait g_…                                   # deny it with a note: exit 4 and `owner says:`
cy grant list                                       # end what is left with `cy grant end g_…`, or on the device
```

Without an app, `cy-hub dev device --dir <folder>` plays a phone: `pair '<link>'`, `requests`, `approve`, `deny`, `undo`, `grants`, `end <box> <grant>`.
**Its keys lie in clear in that folder, and any program of yours can approve with them.** Remove the device (`cy device remove "dev phone"`) and the folder when you are done, and before you turn on a remote box.

Then try a remote box: [turn it on there](#approve-a-remote-box-from-your-devices), ask for a grant on it and approve it from the device.

### Turn it off

```sh
cy approvals off                                    # while the hub still runs; you confirm in person
tailscale serve --https=<port> off                  # only the hub's own port
```

It removes this box's roster and approval key. Paired devices lose access, so it stops and names them unless you add `--remove-devices`.
Grants that wait stay pending and you decide them here; issued grants and the audit log stay as they are.
Then stop the hub's service and delete its folder, `~/.local/state/cylinder-hub`. It holds copies only, except for your push key if you put it there: move that out, or revoke it in your Apple account.

Other boxes on the roster hold one of their own. `cy approvals off` hands the hub a last roster without devices, and each box takes it at its next sync; keep the hub running for a few minutes, then remove `/var/lib/cylinder/roster.json` there as root.
When the hub does not answer, the command removes the devices here but leaves approvals on, because those boxes would still take their approvals. Start the hub and run it again, or use `--without-hub` and go to each box at once.

`cy approvals init` turns approvals on again. It goes on from the last roster version, so a hub that kept its folder and boxes with an older roster take the new one; pair your devices again.

## Linux boxes and remote boxes

On a NixOS box, import the module the flake exports and run `nixos-rebuild switch`:

```nix
# flake inputs: cylinder.url = "github:tolgaerdonmez/cylinder";
imports = [ cylinder.nixosModules.cylinder ];
services.cylinder = {
  enable = true;
  box = "devbox";                    # its own GitHub App is <owner>-devbox
  orchestrators = [ "ada" ];         # may grant, end, run, approve with a quote, and start jobs as the worker
  users = [ ];                       # more users who may run cy-priv through sudo (your SSH user)
  # worker = "cylinder-worker";      # the user agent jobs run as (the default; created by the module)
  ownerKey = "<64 hex>";             # from `cy secret owner-key init` on your machine
  settings = {
    identity = { name = "Ada Lovelace"; email = "ada@example.com"; };
    plugins.github-app.config = { owner = "ada"; accounts = { ada = 1234567; }; };
  };
};
```

The module creates the `cylinder` user (state and root material in `/var/lib/cylinder`, `0700`), the worker user agent jobs run as (`cylinder-worker`, home `/var/lib/cylinder-worker`), `/etc/cylinder/cylinder.toml` from the options, workspaces under `/run/cylinder` readable by the `cylinder-agents` group, and a `gc` at boot.
It adds two sudo rules: the orchestrators, the worker and the listed users may run `/run/current-system/sw/bin/cy-priv` without arguments as `cylinder` and nothing else; the orchestrators may run commands as the worker.
The worker is never an orchestrator: the module refuses to evaluate if `orchestrators` names it, and `cy-priv` refuses it orchestrator operations even if a hand-edited config lists it.
`cy-priv` reads one JSON request from stdin, ignores the caller's working directory, decides nothing from the caller's environment but the `SUDO_UID` sudo sets (sudo's default `env_reset` replaces the rest), and checks the caller per operation: orchestrators by user, jobs by their grant's lease, the owner by the passphrase at a terminal or a request signed with the owner key.
On such a box `cy grant`, `cy run`, `cy approve`, `cy deny`, `cy approvals sync`, `cy gc`, `cy doctor`, `cy box identity`, `cy github status`, `cy policy accept`, the git credential helper and the `gh` shim go through `cy-priv`; other commands that would touch the state refuse (`priv.unsupported`).
When an orchestrator runs `cy run --grant g_… -- <agent>`, the agent starts as the worker (`sudo -n -u cylinder-worker`) with only the workspace environment, a `PATH` with the workspace `bin/` first, and the terminal and locale variables; nothing else of the orchestrator's environment, so give the worker its own agent login in its home. Start jobs from a directory the worker can read, such as a checkout shared through a group.
The job reaches its grant's credentials through its lease. Approving, denying, listing and resuming grants are refused (`priv.role`), and so is any grant the job did not ask for (`priv.lease`). A job can ask for more access with `cy grant … --what … --why …`: it proves itself with its lease, and the request carries the name of its own job, whatever name it gives. It can show, wait for and withdraw what it asked for. It cannot ask for a profile with `secret:` capabilities here (`grant.request.secrets`), because `cy run` cannot deliver secrets through `cy-priv` yet; such a request is refused at once, so that you never approve something that cannot work. The worker's own `cy run` starts directly; any other user's is refused (`run.worker`).
`cy doctor` says `jobs: worker-user (worker cylinder-worker)`, or `jobs: shared-user` with a warning when jobs could run as the orchestrator.
All jobs share the one worker user, so a job can still read another grant's lease and act under it; separating jobs from each other is on the roadmap.

From the owner's machine, over SSH (`[plugins.boxes-ssh.config] ssh`, `remote`):

```sh
cy box add devbox --ssh devbox --file agent        # the box makes its age identity; re-encrypts `agent` for it
cy github setup --box devbox --ssh devbox          # manifest flow here; the App goes into the box's root store
cy github login --box devbox                        # device flow here; the user token goes to the box
cy github rotate --box devbox --key ~/Downloads/ada-devbox.*.private-key.pem   # then delete the old key on the App page
cy box remove devbox                                # recipient out of every file, off the approvals roster, its grants ended, its App listed for deletion
```

Each of these is signed with the owner key (Touch ID on a Mac whose owner key is in the Keychain, else your passphrase), checked by the box against `ownerKey`, and accepted once within ten minutes; nothing of the App key or token is written on your machine.
Each box grants, renews and ends on its own.
The VM test `nix build .#checks.x86_64-linux.linux-priv` checks the module on a Linux builder.

### Approve a remote box from your devices

When [remote approvals](#remote-approvals) are on for your machine, turn them on for a box too:

```sh
cy approvals enable-box devbox                      # the SSH host from `cy box add`, or --ssh <host>
```

It asks you to confirm twice: once to reach the box, and once to put the box's approval key on the roster (the owner-signed list of your boxes and approver devices).
The box makes that key itself and sends only its public half.
It takes the roster only because `ownerKey` in its root-owned config signed it, so neither the hub nor a user of the box can give it another one.
Run the command again if the box could not be reached; what is done already is not signed again.
Devices you pair or remove later reach the box by themselves.

The box must reach the hub under one of the roster's addresses (`--hub-url` of `cy approvals init`).
It syncs with the hub when a request is made or decided there, while someone runs `cy grant wait`, and every minute from the timer `cylinder-sync.timer`:

```sh
systemctl status cylinder-sync.timer                # does nothing until the box holds a roster
journalctl -u cylinder-sync                         # what each sync did
systemctl --failed                                  # lists cylinder-sync when a sync went wrong; a hub that is away is no failure
cy approvals sync                                   # sync now (orchestrators)
```

The timer runs as `cylinder-sync`, a user that may only hand over what `cy-priv` signed and bring the answer back; `cy-priv` never calls the hub itself.
So an ended grant takes effect within about a minute, and at once when an agent waits there; an approval or a denial six seconds after the box took it.
The six seconds count from there, not from your tap. An answer that still lies at the hub can be taken back until the box fetches it: the box then gets both together, and the request goes on waiting.
A job that waits carries only its own requests, and the hub tells it nothing about anyone else's.

When the hub is away, for example because your Mac sleeps, the box goes on: grants that need nobody are issued, requests stay pending on the box until their deadline, and everything is handed over at the next sync.
You can still decide at the box with `cy approve` or `cy deny`.
A command tries the hub for at most two seconds and then leaves it alone for five minutes, unless a request waits.

`cy box remove devbox` also takes the box off the roster, so the hub and your devices stop taking its requests.
To turn remote approvals off on such a box, remove `/var/lib/cylinder/roster.json` there as root; `cy approvals off` works only on your own machine and is refused there.

## Kubernetes

`cy k8s manifest <cluster>` prints the RBAC objects the owner applies once; `cy k8s import <cluster>` stores a minter token only after the cluster's own rules review shows it can mint the declared tokens and nothing else in the checked namespaces; `cy k8s kubeconfig <cluster> --out <file>` writes a short-lived view kubeconfig (`k8s:<cluster>#view`).
Run control needs more than `view`, so the owner can declare named roles, each one namespace with explicit rules:

```toml
[plugins.k8s.config.roles.dagster-operator]
namespace = "dagster"
rules = [
  { api_groups = [""], resources = ["pods"], verbs = ["get", "list", "watch", "create", "delete"] },
  { api_groups = [""], resources = ["pods/log"], verbs = ["get"] },
  { api_groups = [""], resources = ["pods/portforward"], verbs = ["create"] },
  { api_groups = [""], resources = ["services"], verbs = ["get"] },
  { api_groups = ["batch"], resources = ["jobs"], verbs = ["get", "list", "watch", "create", "delete"] },
]
```

The manifest then adds an `agent-dagster-operator` service account and a `Role` with exactly those rules; import and `cy k8s check` mint a short token for every role and refuse anything the cluster says it can do beyond its declaration.
The checked namespaces are the role's, the minter's, `kube-system` and `default` (rules from cluster-wide bindings show up in each); a RoleBinding in any other namespace is not seen, so keep other namespaces' bindings away from these service accounts.
`cy k8s kubeconfig <cluster> --role dagster-operator --out <file>` is decided as `k8s:<cluster>#dagster-operator` (`strong` until an owner rule says otherwise), re-checks the freshly minted token the same way before writing the file, and records `k8s.role.mint` in audit.
The guards of installed plugins are asked about both kinds of kubeconfig (see [Guards](#guards-plugins-that-can-refuse)).
Declarations may not use `*`, Secrets, token requests, RBAC objects, `escalate`/`bind`/`impersonate` or `kube-system`.
A role that can create pods can still start a pod that mounts any Secret or runs as any service account of its namespace, so give such a role a namespace that holds nothing else it should not reach.

## Plugins

Third-party plugins are any executable speaking the `cylinder-plugin/1` protocol (JSON-RPC 2.0 over stdio, one message per line), or plain scripts (`kind = "script"`).
A plugin directory holds a `cylinder-plugin.toml` manifest; `cy plugin schema` prints the protocol's JSON Schema.

- `crates/cylinder-plugin-sdk`: protocol types, manifests and the Rust SDK.
- `crates/cylinder-plugin-host`: runs protocol and script plugins on the runtime, started only when used.
- `crates/cylinder-plugin-conformance`: the conformance suite and a prebuilt Rust sample.
- `sdk/ts`, `sdk/python`: the TypeScript and Python SDKs; a plugin vendors the SDK file next to itself.
- `plugins/samples`: conformance samples in TypeScript and Python, and two you can install: `office-hours`, a guard, and `deploy-box-ssh`, which offers a new permission. `tailscale` is a third, which [does not work yet](#the-tailscale-example-not-usable-yet).

Installed plugins add commands, services, filters for what plugin commands print (`render/output`), guards and new kinds of permissions (both below). None is ever asked to approve anything.
`cy plugin add`, `upgrade`, `enable` and `sync` refuse a plugin with a part that nothing calls (`plugin-never-called`): a listener on another event, or a `[providers.…]` entry with `per = "command"` or `secrets`. `cy plugin doctor` reports one that was installed before. The conformance samples have such parts for the protocol's tests, so they cannot be installed as they are.
They also refuse a name that is cylinder's own or one character away from it, such as `github` or `githab`, and a service of the host (`plugin-reserved-name`).

`cy plugin add <source>` shows the manifest and installs only with the approval the kernel asks for (`strong` by default; the owner may lower `cylinder:plugins/<name>#install` in `policy.toml`).
A source is a directory, `github:owner/repo[/subdir][@tag]` (the release asset for this OS and architecture, else the repository tree), an `https://` `.tar.gz`/`.tgz`/`.zip`, `npm:<package>[@version]`, `pypi:<package>[==version]`, or a plugin name from an index (`cy plugin index add <name> <source>`, `cy plugin search`).
Installs run no plugin code: npm lifecycle scripts never run, PyPI installs only pure-Python wheels, and a package must ship its dependencies (bundled npm dependencies, vendored Python modules).
Mirrors for GitHub, npm and PyPI go under `[sources]` in the owner config.

Installed plugins are pinned by content hash in the owner config (`$CYLINDER_CONFIG_DIR`, else `$XDG_CONFIG_HOME/cylinder`, else `~/.config/cylinder`), which is the lockfile, and refuse to run when their stored copy changes.
Each machine also records which pins it approved and the interpreter a plugin runs under (its path and version); a pin this machine did not approve does not load, and a changed interpreter stops the plugin until it is approved again.
On a new machine, copy the owner config and run `cy plugin sync`: every pin is fetched, checked against its hash and installed after one install decision.

### Guards: plugins that can refuse

A plugin with a `[guard]` in its manifest is asked about every new request, from `cy grant`, from a running job and from `cy k8s kubeconfig`, after your rules and the projects' rules have spoken and before anything is stored. It can do three things:

- raise the level of a capability to `word`, `strong` or `deny`; one denied capability denies the request;
- shorten the lifetime, to five minutes at the least;
- give a reason: one plain line of at most 200 characters, always shown in quotes as the plugin's words.

It cannot approve, lower a level, add a capability or lengthen anything. With several guards all are asked at once and the strictest answer counts. `cy policy check` asks them too and gives the same answer as a grant.

The sample `plugins/samples/office-hours` refuses write access outside office hours. Its guard is a script that gets the request as JSON on standard input and prints its answer as JSON (`{}` for "no objection"). From a checkout of this repository:

```sh
cy plugin add plugins/samples/office-hours --unsigned
cy policy check 'github:acme/app#contents=write'
```

Settings go into the entry `cy plugin add` wrote in `cylinder.toml`:

```toml
[plugins.office-hours]
guard_timeout = "10s"          # optional: how long it has for its answer, 1s to 30s; 5s without it
[plugins.office-hours.config]  # the plugin's own settings
from = 8
to = 20
```

A refused request exits 4 with the code `grant.denied_by_plugin`, and the audit log has the plugin and its reason:

```
refused by plugin office-hours: "no writes outside 08:00-20:00"
```

A guard that does not answer in time, crashes, writes more than 1 MiB, answers something else or no longer matches its pin refuses too, with `grant.plugin_failed`. **A broken guard stops every new request on the box**; grants that are active go on. The refusal and `cy doctor` name the command that turns it off:

```sh
cy plugin disable office-hours
```

That is for you to confirm (`strong`, as `cylinder:plugins/<name>#disable`), like `cy plugin remove` and an upgrade to a version without the guard. It starts no plugin and needs none of the plugin's files, so it works however broken a guard is. Give `disable` a rule in `policy.toml` if orchestrators may do it.

A guard gets what an approver's device would show of the request, and no lease, token or variable of the caller. It has no sandbox: on a Mac it runs as your user like every plugin. A box with `cy-priv` runs no plugins yet; it refuses every new request while its config enables a plugin with a guard.
Without an installed plugin nothing is looked up or started for a request.

`cy k8s kubeconfig` gives access at once and without a grant, so a guard decides more there:

- A shorter lifetime shortens the token. Kubernetes gives none for less than ten minutes, so a guard that allows less refuses.
- A level raised to `word` or `strong` means no kubeconfig, as when your own rules say so: nobody can approve one.
- The audit log has `k8s.view.refused` or `k8s.role.refused` with the plugin and its reason.

Guards are not asked where access goes out that you confirmed yourself:

- `cy ssh-keys register` always needs you in person, whatever the rules say, and a registered key has no lifetime to shorten.
- `cy exec` gives a program only the secrets you bound to exactly that program, and you confirmed the binding. It is no request, and schedulers call it often.
- Active grants go on: running a command, minting a token or resuming an approved grant asks no guard again. End a grant with `cy grant end`.

### Kinds: plugins that offer new permissions

A plugin can stand behind capabilities of its own, so that a job reaches another system through the same request, approval, lifetime, clean-up and audit log as GitHub. The manifest of the sample `plugins/samples/tailscale` says:

```toml
[providers.tailscale]            # the kind: capabilities `tailscale:<resource>#<access>`
secrets = ["oauth_client_secret"]  # a secret it needs for itself: not possible yet

[providers.tailscale.access.join]  # one entry per access
words = "Join your tailnet as a device with the tag {resource}"
reach = "write"                  # read, write or admin
variables = ["TS_AUTHKEY"]       # what a run gets; `files` works the same way
```

**Deciding.** Such a capability goes into a profile like any other and is decided by your rules. Without a rule for it, it is always yours (`strong`). The manifest can raise a level (`lowest = "strong"`) and never lower one, and guards are asked about it too. Whatever shows it, such as `cy policy check` here, shows the exact capability and the plugin's words behind `Plugin <name>:`; a request also has cylinder's own line that it cannot check what the plugin does.

```
strong  tailscale:agent-ci#join
        Plugin tailscale: Join your tailnet as a device with the tag agent-ci
```

A capability nobody on the box gives is refused with `grant.no_provider`, an access the plugin does not have with `grant.unknown_access`. You can leave a plugin's capability out of an approval, and allow it for one run only or until the job ends.

**Handing out.** The plugin is asked at every `cy run`, and what it gives reaches that run and nothing else: as variables, or as files in `$CYLINDER_SECRETS_DIR`. Exactly what the manifest declares gets through; an answer with something else in it starts no command (`grant.plugin_answer`). When the command exits, the plugin takes it back. A kind with `per = "grant"` is asked once, when the grant becomes active, and takes it back when the grant ends; `plugins/samples/deploy-box-ssh` opens a deploy session on a host that way.

**When taking back fails**, `cy` says so, with what the plugin calls it at the other system. The end of the grant and `cy gc` try again, also after a crash or `kill -9`. Until it worked, `cy grant end` fails with `grant.end_incomplete` and the grant does not count as ended. If you cannot wait, remove it at the other system yourself.

**Another version is another decision.** A grant belongs to the version of the plugin you saw. `cy plugin upgrade`, `disable` and `remove` expire the requests that wait, and an active grant hands out nothing more (`grant.plugin_changed`); what is out already is still taken back. `remove` refuses while something is out.

**What holds.** On a Mac, and on Linux without `cy-priv`, a plugin runs as your user, like your agents, so cylinder's limits on it are advisory there; `cy doctor` and every such grant say so. The limit that holds is the one at the other system: give the plugin a credential that is narrow in itself. A box with `cy-priv` refuses these plugins.

**Not possible yet: a kind that needs a secret of its own.** Many systems hand out short-lived access only to someone who holds a long-lived key, and `cy` cannot keep such a key for a plugin yet. `cy plugin add` refuses a plugin whose kind names `secrets`, before anyone is asked (`plugin-never-called`). This follows. Until then a kind works when it needs no such key from `cy`, like `deploy-box-ssh`, which uses your SSH configuration.

#### The Tailscale example (not usable yet)

This is how it will work. `cy plugin add` still refuses the sample, because it needs the secret of an OAuth client, and the step that says where you keep that secret is missing below.

A job needs a database that can only be reached on your tailnet, for one test run.

1. **At Tailscale, once.** Give a tag to such jobs and let it reach little; this is the limit that holds. In the access rules of your tailnet:

   ```json
   "tagOwners": { "tag:agent-ci": ["autogroup:admin"] },
   "grants": [{ "src": ["tag:agent-ci"], "dst": ["tag:staging-db"], "ip": ["tcp:5432"] }]
   ```

   Rules that let everything through (`"src": ["*"]`) also let this tag through. Then create an OAuth client on the [Trust credentials](https://login.tailscale.com/admin/settings/trust-credentials) page of the admin console, with the scope `auth_keys` and only the tag `tag:agent-ci`.

2. **At cylinder, once.** Install the plugin and write its settings and a profile into `cylinder.toml`:

   ```sh
   cy plugin add plugins/samples/tailscale --unsigned
   ```

   ```toml
   [plugins.tailscale.config]
   client_id = "k123…"            # of the OAuth client; not a secret

   [profiles.tailnet-ci]
   capabilities = ["tailscale:agent-ci#join"]
   ```

3. **The job asks**, and you decide on your phone or at the box:

   ```sh
   cy axi request --profile tailnet-ci --what "run the integration tests against the staging database" \
     --why "it can only be reached on the tailnet" -- ./integration.sh
   ```

4. **The run** gets `TS_AUTHKEY`: a key that works once, for a device with that one tag, and that ends with the grant at the latest. `./integration.sh` joins with it, for example with `tailscaled --tun=userspace-networking` and `tailscale up`.

5. **After the run** the plugin deletes the key. That stops new devices, not one that joined: it is ephemeral, and Tailscale removes it 30 to 60 minutes after it was last seen. A script that ends with `tailscale logout` removes it at once.

`cy audit` has the request, the decision, the key's hand-over and its end, without the key.

## Agent interface: `cy axi`

`plugins/axi` is a plugin that adds `cy axi`, an interface for agents that follows the [axi](https://axi.md) conventions: TOON output, a home view with live state, counts and explicit empty states, `help[]` next steps and structured errors on stdout (exit 1, or 2 for usage errors and unknown flags).
It is a Rust binary (the workspace member `cylinder-axi`, built on the plugin SDK), installed like any other plugin; it reads cylinder only through `cy --json` and needs no interpreter such as `python3`.

Build it and install the bundle `cy-axi bundle` writes (the manifest, the `cy-axi` binary, the skill and the TOON notice):

```sh
cargo build --release -p cylinder-axi
target/release/cy-axi bundle ~/.local/share/cylinder/axi
cy plugin add ~/.local/share/cylinder/axi
```

With nix, `nix build` puts the same bundle in `result/share/cylinder/plugins/axi`: `cy plugin add ./result/share/cylinder/plugins/axi` (install a copy outside the nix store if it should survive garbage collection; `cy plugin add` stores its own copy either way).
`plugins/axi` itself is the source, not an installable directory: it has no binary.

```sh
cy axi                               # home view: grants, approvals waiting, health (or the current grant inside a workspace)
cy axi grants --state all            # count, then id,state,subject,expires_in per grant
cy axi grant w1 --repo acme/app      # idempotent: a live grant with the same subject, profile and repos is returned
cy axi grant view|resume|end g_…
cy axi request --profile github-reader --repo acme/lib --what "…" --why "…" [-- <command>]   # a job asks for more access
cy axi grant g_… --wait              # up to 15 seconds for an answer
cy axi whoami | secrets | doctor     # secrets lists names only
cy axi setup hooks                   # session-start hook for Claude Code, Codex and OpenCode; asks which at a terminal
cy axi setup hooks --yes             # no questions: every agent whose config directory exists (--agent <a> names them)
cy axi setup skill                   # the cy-axi skill (also shipped in plugins/axi/skills)
```

A pending approval is a normal result (exit 0) whose `help[]` lines say what the owner or orchestrator must do.
`cy axi request` works only inside a grant and asks for a grant of its own for the same job; what a job may ask for is decided by your rules, and refusals are passed on with their reason. A job names the command after `--` when one command needs the access; the approved grant then says in `scope` and `help[]` how to use it.
A plugin command may run for 30 seconds, so `--wait` waits in short rounds: run it again while the grant is pending, or use `cy grant wait g_… --timeout 10m`.
After you update `cy`, update the plugin too, with `cy plugin upgrade axi <directory>`: an older one has no `--what` and `--why` and so cannot ask for a grant that needs you.
The plugin runs the `cy` on `PATH`, or the one named by `cy = "/path/to/cy"` under `[plugins.axi.config]`.
`cy axi setup hooks` writes `~/.claude/settings.json`, `~/.codex/hooks.json` with `~/.codex/config.toml`, and the OpenCode plugin `~/.config/opencode/plugins/cy-axi.js` (under `$XDG_CONFIG_HOME` when set), which adds the home view to each OpenCode session's context.
In the foreground of a terminal it asks which agents to set up (an agent whose directory exists defaults to yes); agents, scripts and `--yes` never get a question, and `--agent` names the agents outright.
It keeps every other hook and setting, leaves a file it cannot parse (or an OpenCode plugin it did not write) untouched, and never writes through a symlink: in a home-manager setup it prints the hook command to add there instead.

## Build, state and configuration

Requires the Rust toolchain pinned in `rust-toolchain.toml` (rustup picks it up automatically).

```sh
cargo build
cargo run -- --help
```

With nix, `nix build` builds `cy` with the same pinned toolchain and runs the test suite; on macOS it also signs `cy` with the hardened runtime.

On macOS without nix, build and sign `cy` with the script, which runs `cargo build --release`, signs `target/release/cy` ad hoc with the hardened runtime as the nix build does, checks the signature and that `cy` links only system libraries, and prints where the signed `cy` is (pass a path to sign an existing `cy` instead):

```sh
scripts/sign-macos.sh
```

A `cy` that is not hardened refuses `cy keychain init|migrate|trust`, `cy bind add|remove` and `cy exec` with a message pointing at the script, and `cy doctor` reports `cy: not hardened`; the other commands work as before.
`cy` keeps its state in `$CYLINDER_STATE_DIR`, else `$XDG_STATE_HOME/cylinder`, else `~/.local/state/cylinder`, and reads its config from `$CYLINDER_CONFIG_DIR`, else `$XDG_CONFIG_HOME/cylinder`, else `~/.config/cylinder`: `cylinder.toml` (`box`, `[identity]`, `[grants]`, `[profiles.*]`, `[kernel]`, `[plugins.*]`, `[projects."owner/repo"] url`, `[[label]]`) and `policy.toml` (`[[rule]]`).

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The tests run a fake GitHub (REST, OAuth and git smart HTTP through `git http-backend`) and plugin-source fixtures on 127.0.0.1 and real plugins, and need `git`, `openssl`, `ssh-keygen`, `sops` 3.10 or newer, `bun` and `python3` on `PATH`; no test needs the internet.
`CYLINDER_TEST_OLD_CY=/path/to/older/cy cargo test --test old_version` checks that an older `cy` and this one can use one database in turn; run it after changing what is stored.
After changing the protocol types or the SDKs, `CYLINDER_REGENERATE=1 cargo test -p cylinder-plugin-sdk --test generated` rewrites the generated SDK constants and the samples' vendored SDK copies.
Changes are planned with [OpenSpec](https://github.com/Fission-AI/OpenSpec) under `openspec/`; see [AGENTS.md](../AGENTS.md).
