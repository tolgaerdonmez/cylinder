# Design

## Context

See proposal.md - Why. What this design starts from:

- Every request is decided by one `Decider` (owner rules for whoever asks, tightened by the policy of each project it touches). `cy grant` and `cy policy check` both use it.
- The built-in plugins load in the host of each command. Installed plugins load in a separate session that today serves clean-up and `cy plugin` only, and `cy plugin add` refuses a plugin with a capability provider or a listener nothing calls.
- A grant holds capabilities from a profile. Credentials are made late: a GitHub token when the helper is asked, a secret when `cy run` starts. A capability whose provider cylinder does not know is recorded and gives nothing.
- A plugin is a process (or scripts) started on demand, pinned by tree hash, approved per machine with `strong`, with no sandbox. It runs as whoever runs `cy`.
- A request for the owner is signed by the box. Its words, levels and risk lines are cylinder's; the explanation is the agent's and is marked so (contract 4.1, rule 6).
- On a box with `cy-priv`, decisions and root material belong to the `cylinder` user. `cy-priv` loads no plugin.

## Goals / Non-Goals

**Goals:**

- A plugin cannot make any grant wider, by any of its parts, alone or with another plugin. This must follow from what the host accepts, not from what a plugin promises.
- One place where plugins are asked about a request, and one answer shape that can only tighten.
- New kinds of capabilities that go through the existing request, approval (levels, partial, `once`/`job`), lifetime, clean-up and audit, without a second mechanism beside them.
- Honest words about what holds where.

**Non-Goals:**

- Protecting cylinder or the owner from the code of an installed plugin on a Mac. It runs as the owner's user; see Risks.
- Checking what a plugin does at the other system. cylinder controls when it is asked, with which capability and secret, and that it is asked to take access back.
- Letting a guard end or change a grant that is already active.
- Plugins as a way to replace cylinder's own parts.

## Approach

### Who a plugin is in a grant

A plugin is code the owner installed. In a grant it has up to three parts, each named in the manifest, shown at installation, and called by the host directly (not through an event other plugins can listen to):

```
request ─► owner rules + project policies ─► guards (all, at once) ─► strictest ─► store / sign / prompt
                 (the Decider)                 may only raise                         │
                                                                                      ▼
approval (owner, device, orchestrator for `word`) ── no plugin is asked ──► grant active
                                                                                      │
cy run starts ─► per capability of a plugin kind: journal intent ─► kind issues ─► checked ─► variables/files of this run
cy run exits  ─► kind takes back what this run got            (grant end / cy gc: the same, as backstop)
```

| Part | Manifest | Called when | May return |
|---|---|---|---|
| Guard | `[guard]` | every new request, `cy policy check` | stricter levels, a shorter lifetime, one reason |
| Kind | `[providers.<name>]` with `access` entries | `cy run` start and exit, or grant issue and end, or its own command | variables and files it declared, a handle for the take-back step |
| Asking | `ask = true` | when the plugin calls the host | nothing: the host files a request |

### Why none of the parts can widen a grant

| Route | What stops it |
|---|---|
| A guard answers something looser | Its answer is combined with "strictest". A looser level is ignored; a capability the request does not have fails the guard. |
| Through another plugin | Guards are asked side by side, not in a chain, so none can keep another from being asked. No plugin can call another's guard or kind. Plugins get no listener on prompts, signed requests, results or audit. |
| Through its own kind | A kind is asked only for capabilities of its own provider name. What it returns is data: only declared variable names that are not reserved and do not clash, only declared files. A kind never touches the grant's record. |
| A name like a built-in | Provider names start with the plugin's name. Built-in names, and names one character away, cannot be plugin names. Host services cannot be provided by a plugin. So `github:` is always cylinder's own code. |
| Misleading text | Words come from the pinned manifest, which the owner approved with `strong`; a running plugin cannot change them. Cylinder puts `Plugin <name>:` in front, shows the exact capability, and writes the risk lines itself. A guard's reason and a plugin's explanation are shown like agent text. |
| Hanging or crashing | A guard has five seconds; failure refuses the request. A kind that fails keeps the run from starting. A failed take-back keeps the grant `end_incomplete`. Nothing is granted because a plugin was silent. |
| An update after approval | The request records the plugin's tree hash. Issue and every run check it against the pin; an upgrade expires waiting requests and stops new access under active grants. |
| Approving its own request | The host has no call for it. A plugin's own request is `strong`, which a reason cannot approve. On a box with `cy-priv` the plugin user has no role that decides. |
| Turning a guard off | `cy plugin disable` of a plugin with a guard needs the owner. Guards are not asked about `cylinder:` capabilities, so a broken guard cannot block this. |

### What fails closed, what it costs, and the way back

- A broken guard refuses every new request on that box until it is fixed or turned off. Active grants, tokens and runs go on: guards are not on that path.
- A broken kind stops runs that hold its capabilities. Other capabilities of the same grant are not affected in other runs, but one run is one unit: it does not start with part of its access.
- A plugin that cannot take access back leaves the grant `end_incomplete`. The output shows the handle (for Tailscale, the key's id), so the owner can remove it at the other system by hand.
- The way back is one owner action: `cy plugin disable <name>` (Touch ID, a paired device is not enough because it is decided at the box). The refusal text of every failed request and `cy doctor` give that exact command. It only edits the owner config and the audit log: it starts no plugin, so it works with every guard broken and with the plugin's files missing. A failing guard must never be a way to stop the owner's own work for longer than that one command.
- Cost in time: each `cy grant` starts every guard once. A Python or TypeScript guard adds roughly a tenth to a third of a second.

### Levels

The level of a plugin capability is `strictest(owner rule or strong, lowest level in the manifest, every guard)`. So when plugin and owner disagree, the stricter one wins, in both directions: the owner can always deny or raise, a plugin can always raise, and neither a plugin's manifest nor its guard can go below what the owner's rules say. The manifest's level is a floor and never a default: without an owner rule the answer is `strong`, also when the manifest says `word`.

### Handing out, ending and cleaning up

- **Per run (the default).** At `cy run`, for each plugin capability of the grant: journal the intent on the grant's fiber with the run's id, read the mapped secrets, ask the kind, check the answer, commit the handle, put the variables and files into the run. At exit, compensate the effects of that run. A crash leaves the effects open, and the grant's end or `cy gc` compensates them.
- **Per grant.** For access that is an effect at the other system and not a credential (a deploy session, a firewall rule): asked when the grant becomes active, taken back when it ends. This is what the sample `deploy-box-ssh` does.
- **Per command (broker).** For systems whose credentials cannot be narrowed (see the Hetzner note below): nothing is handed out. The job calls the plugin's command, the host checks the job's lease and tells the plugin which of its capabilities the job holds.
- `once` and `job` need nothing new: `once` is one run, so one issue and one take-back.

### The other system's secret

A kind names the secrets it needs. The owner config maps each to a secret key in one of the owner's projects. It is then an ordinary cylinder secret: encrypted for the box, read from the default branch, covered by the owner-signed manifest, protected against rollback. The host decrypts it for one call and writes it to the plugin's pipe. Scripts get it in the JSON on standard input. On a Mac with the Keychain root, the box identity that decrypts it is readable only by the hardened `cy`.

### On a box with cy-priv

`cy-priv` gains the two steps that need plugins (asking guards while deciding, issuing and taking back for a run) and starts each plugin under a third user, `cylinder-plugin`: empty environment, the stored tree as working directory, no group that can read cylinder's state. The store is owned by `cylinder` and read-only to that user. Installing there is an owner-signed box request, like the other owner actions on such a box. There the table above is enforced by the system: a plugin sees what the pipe carries and nothing else, and it cannot decide.

Until that piece exists, a box with `cy-priv` refuses plugins with a guard or a kind and refuses requests that name a plugin kind.

### What the apps show (contract, additions only)

Contract 1.12 came with piece 1: `decided_by: "plugin"`, `plugin` on grants and events, and the refusals of a kubeconfig. What follows for kinds is the next version, 1.13, again additions only.

- `prompt.capabilities[].plugin = { "name", "version" }` for a plugin capability. `text` already starts with `Plugin <name>:`, so an app that does not know the field still shows where the words come from. An app that knows it shows the words as the plugin's and not as cylinder's; how that looks is the owner's choice (D9).
- Risk lines by cylinder: "from the plugin tailscale 1.0.0; cylinder cannot check what it does", "raised to strong by plugin <name>" with the reason, "cannot be taken back".
- `requester.via_plugin` when a plugin filed the request for a job.
- Activity and grants: `decided_by: "plugin"` with `plugin` for a refusal by a guard (in 1.12, built).
- Last piece only: `requester.role: "plugin"`. An app that does not know a role offers deny only; this needs a new app version before it is useful.

### One example: Tailscale

The owner wants a job to reach a database that is only on the tailnet, for one test run.

1. **Once, at Tailscale:** he creates an OAuth client that may only create auth keys for the tag `tag:agent-ci`, and writes the tailnet's access rules so that this tag reaches the test database and nothing else. This is the real limit; see Risks.
2. **Once, at cylinder:** he puts the client secret into a secret file of his ops project and signs the manifest, installs the plugin (`cy plugin add`, which shows the kind `tailscale`, the access `join` with its words, `TS_AUTHKEY`, and the secret it needs; Touch ID), and writes

   ```toml
   [plugins.tailscale.config]
   tailnet = "example.ts.net"
   client_id = "k123…"
   [plugins.tailscale.secrets]
   oauth_client_secret = "tolga/ops/plugins.yaml/tailscale_oauth"
   [profiles.tailnet-ci]
   capabilities = ["tailscale:agent-ci#join"]
   ```

3. **The job asks:** `cy axi request --profile tailnet-ci --what "run the integration tests against the staging database" --why "it is only reachable on the tailnet" -- ./integration.sh`.
4. **Decided:** no owner rule matches, so `strong`. Guards are asked. The phone shows: `Plugin tailscale: Join your tailnet as a device with the tag agent-ci`, the exact capability, the risk line about the plugin, the job's explanation, and "only this run / until the job ends".
5. **He approves "only this run".**
6. **`cy run` starts:** the host journals the intent, decrypts the client secret, and asks the plugin. The plugin asks Tailscale for a key that can be used once, makes an ephemeral device, carries the tag and expires with the run's longest lifetime. It returns `TS_AUTHKEY` and the key's id as handle. The host checks the name and starts `./integration.sh` with it.
7. **The run exits:** the host asks the plugin to take it back; the plugin deletes the key. The ephemeral device leaves the tailnet when it goes offline. The grant is over, and the audit log has the request, the approval, the delivery of the client secret to the plugin, the issue and the take-back, without any value.

**Hetzner is the other case.** A Hetzner Cloud token is made by hand in the console, for a whole project, as read or read-write. No API narrows it or makes a short-lived one. A plugin that handed it to a job would hand out the same long-lived token every time and could not take it back. So a Hetzner plugin is a broker (per command): `cy hetzner server create …` under `hetzner:prod#servers=write`, with the token only inside the plugin's call. Its accesses are the plugin's own promise about which API calls it makes, and say so on the screen.

## Design Decisions

### D1: Guards are called directly and side by side, not as a waterfall event

- **Alternatives**: keep `policy/decide` as the waterfall it is specified as; a new collecting event mode in the core.
- **Choice**: one host-to-plugin call per guard, all at once, combined by the host.
- **Why**: in a waterfall a listener that does not call `next` keeps the listeners behind it from being asked, so one plugin can silence another's denial. A direct call also gives one clear time limit per plugin and one name for the refusal.

### D2: Per request, not per capability

- **Alternatives**: ask per capability, as `policy/decide` does.
- **Choice**: the guard gets the whole request once and answers per capability.
- **Why**: one process round trip per request; and what a guard wants to judge is often the combination (who asks, for how long, with which command).

### D3: A broken guard refuses

- **Alternatives**: turn the request into one only the owner can approve, with a warning.
- **Choice**: refuse, and name the way to turn the plugin off.
- **Why**: otherwise whoever can make a guard fail (for instance with a crafted explanation) turns its "no" into a prompt the owner may confirm. The existing rule for hung policy listeners is the same. The cost is the stop described above.

### D4: Built-in names are reserved, and built-in parts cannot be replaced

- **Alternatives**: keep "no privileged first-party plugin" with a `strong` approval for a replacement.
- **Choice**: remove it.
- **Why**: a plugin that provides `github` receives what mints tokens for every repository of the App. That is the widest possible grant, and no request screen would show it. Nobody has asked for a replacement since the protocol was built.

### D5: The level is the strictest of owner and plugin, `strong` without a rule

- **Alternatives**: the manifest's level as the default when the owner has no rule; the owner's rule wins in both directions.
- **Choice**: see Approach - Levels.
- **Why**: a default from the manifest would let a plugin make its own capability easier to get than the kernel's fallback. An owner who could go below the manifest's floor would gain little: the same plugin can raise the level through its guard anyway.

### D6: Credentials are made per run and never stored

- **Alternatives**: issue when the grant becomes active and keep the lease for later runs (what the protocol specifies today).
- **Choice**: issue at `cy run`, take back at exit; per grant only for effects that carry no credential.
- **Why**: a stored lease is a credential at rest in cylinder's state, which a Mac cannot protect. Per run also makes `once` exact and gives every run its own record.

### D7: The other system's secret goes through the secrets pipeline *(waits for card `cylinder-plugin-secrets`)*

- **Alternatives**: a store of its own per box (`cy plugin secret set`, in the Keychain root on a Mac); read from 1Password with `op` at each call.
- **Choice (recommended, assumed in the specs)**: a mapped cylinder secret.
- **Why**: no new store, signed and rollback-protected like every secret, works on boxes without a person. A store of its own is simpler to fill but a second place for secrets; 1Password asks the owner at each session and does not work on a box.
- **If the owner picks another**: only the requirement "The other system's secret is a cylinder secret" and build step 2.4 change.

### D8: Plugin kinds work on a Mac, as advisory *(the owner's choice, 2026-12-23, card `cylinder-plugin-mac`)*

- **Alternatives**: allow plugin kinds only on boxes with `cy-priv` until the Mac has separation.
- **Choice**: allowed, with the warning on every such grant and in `cy doctor`.
- **Why**: it is the same standing as GitHub tokens and secrets on a Mac today, and the Mac is where the owner works. The real limit then sits at the other system (the narrow OAuth client).
- **So**: the order of the pieces stays: kinds (piece 2) before boxes with `cy-priv` (piece 4).

### D9: The plugin's words are shown, marked as the plugin's *(the owner's choice, 2026-12-23, card `cylinder-plugin-words`)*

- **Alternatives**: never show plugin text on a decision screen; show only a sentence by cylinder ("Access through the plugin tailscale") and the capability string.
- **Choice**: show them, from the pinned manifest, behind `Plugin <name>:`.
- **Why**: `tailscale:agent-ci#join` alone does not tell a person what he allows. The words were approved by him at installation and cannot change without a new approval.
- **The look is not decided.** The owner said yes to showing the words and no to the sketch on the card (a coloured tag and coloured, slanted words): "evet ama tasarım böyle olmasın". What is fixed is what the screen must make clear: whose words they are, the exact capability, and cylinder's own risk line. How it looks is chosen by the owner from pictures of the real screens, in the apps' own style, before the app part of piece 2 is built (task 2.10).

### D10: A plugin's own request is always the owner's

- **Alternatives**: decide it by the owner's rules like a job's, with a role `plugin` in rules.
- **Choice**: `strong`, without exception.
- **Why**: where agents and plugins run as one user, a plugin can start `cy approve --reason`. Only the owner's factor is out of its reach, so only `strong` makes "never approves its own request" true there.

### D11: On a box with cy-priv, plugins get a user of their own

- **Alternatives**: run plugins inside `cy-priv` as the `cylinder` user; run them as the caller.
- **Choice**: a third user, started by `cy-priv`.
- **Why**: as `cylinder` a plugin could read every key and write every grant. As the caller, a job would run the guard that judges it. A third user is the only place where "what a plugin may see" means something.

## Risks / Trade-offs

- **[On a Mac, none of the limits on a plugin are enforced.]** A plugin there runs as the owner's user. It can read cylinder's state, write the grant database, read what other plugins and jobs get, and call the other system with its secret whenever it likes. Agents are the same user: they can run a plugin's program themselves, edit its pin in the owner config, or write a grant for `tailscale:…` into the database and run `cy run`. What still holds: `strong` approvals and installing a plugin need the owner's factor, and the client secret cannot be decrypted without the hardened `cy`. But `cy` will decrypt it for a grant an agent forged. → Said in `cy doctor`, on every such grant and in `SECURITY.md`. Give the plugin a credential of the other system that is narrow in itself: for Tailscale an OAuth client for one tag whose access rules reach little. Then the worst case on a Mac is "a device with that tag", not "the tailnet".
- **[cylinder cannot see what a plugin does at the other system.]** It may hand out more than the words say, or not take it back. → The words are marked as the plugin's, the risk line says so, and the installation is `strong`. Install only plugins you would run as yourself.
- **[The words of a kind can mislead.]** → They are fixed at installation and shown then; the exact capability and the level are always beside them. This does not help an owner who does not read the installation screen.
- **[A plugin's secret is in the plugin's memory during a call.]** Another process of the same user may be able to read it there (on a Mac with developer tools enabled). → Same answer as the first risk; on a box with the plugin user, jobs cannot.
- **[Tailscale: a device that joined stays until it goes offline.]** Deleting the key stops new joins, not the node that already runs. → The key is ephemeral and single-use, so the node disappears with the job's process; the tag's access rules bound what it reaches meanwhile. A plugin that also removes devices needs a second permission at Tailscale.
- **[A static credential (Hetzner) cannot be scoped by cylinder.]** → Broker only, and the request says in a risk line that the limit is the plugin's promise.
- **[A broken guard stops all new work on a box.]** → One owner action turns it off; the message names it.
- **[Guards add a process start to every `cy grant`.]** → Asked at the same time, five seconds at most; a command that needs no decision starts none.
- **[An upgrade while jobs run takes their plugin access at the next run.]** → Said by `cy plugin upgrade` with the number of grants it touches.
- **[Requests can still tire the owner.]** A plugin has three open requests and ten per hour; with five plugins that is fifty an hour. → The hub's limit of fifty open requests per box stays the last line.
- **[A profile with `deploy:` or another unknown provider stops working.]** → `cy doctor` names such profiles before the piece that refuses them lands.

## Open Questions

- Whether the plugin user on a box should be one per plugin instead of one for all. One for all is planned; it can be split later without changing the protocol.
- Whether plugin kinds may appear in a project's `policy.toml` (a project that tightens `tailscale:`). Rules are text, so it works today; whether labels for them make sense can wait for a first real use.
