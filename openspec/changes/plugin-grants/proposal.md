# Proposal

## Why

Installed plugins take no part in grants today: `cy plugin add` refuses a plugin that guards or provides capabilities, because nothing would call it.
The owner wants them in, with four rules: a plugin can never widen what anyone gets, it can deny or tighten a request, it can ask for permissions itself, and it can offer new kinds of permissions, so that agents reach other systems (a tailnet, a cloud account) under the same requests, approvals, limits and records as everything else.

## What Changes

- **A plugin has exactly three ways into a grant, each declared in its manifest and shown when it is installed:** a *guard* (it is asked about every request and may only make the answer stricter), *kinds* (capabilities of its own, `<plugin>:<resource>#<access>`, which it issues and takes back), and *asking* (it files a request like a job does). Nothing else of a plugin is consulted for a grant.
- **Deny and tighten.** Every guard is asked after the owner's rules and the projects' policies, all of them, none through another. The result is the strictest answer. A guard that hangs, crashes or answers nonsense refuses the request, and the refusal names the plugin.
- **New kinds.** A manifest declares each access of a kind: its words for the approval screen, how far it reaches, a lowest level, the variables a run receives, and whether it can be taken back. With no owner rule a plugin capability needs the owner (`strong`). A plugin can raise that, never lower it.
- **Access is handed out per run** and taken back when the run exits, at the latest when the grant ends. A credential never rests in cylinder's state. A kind that cannot hand out a narrow credential (a static cloud token) works as a *broker*: the job calls the plugin's command, and the credential never reaches the job.
- **The other system's secret is an ordinary cylinder secret** the owner config points the plugin at. The plugin receives it over its pipe for one call.
- **Asking.** A plugin may file a request for the job that called it (counted and decided as that job's) and, in the last piece, for itself (always the owner's level). It can never approve one.
- **BREAKING: built-in names are reserved.** A plugin can no longer provide `github`, `secret`, `k8s`, `ssh-keys`, `policy` or `cylinder` capabilities, nor a service the host provides. The promise that a plugin can replace the GitHub plugin goes away, with `[kernel] allow_policy_replacement`, `policy_provider` and `approvals_provider`.
- **BREAKING: a capability nobody stands behind is refused.** A profile that names `deploy:web#run` with no installed kind `deploy` no longer becomes an active grant that gives nothing.
- **BREAKING: turning off or removing a plugin that has a guard needs the owner** (`cylinder:plugins/<name>#disable`, `strong` by default).
- **Contract 1.12** (piece 1, built), additions only: `decided_by: "plugin"` with `plugin`. **Contract 1.13 and later**, additions only: `prompt.capabilities[].plugin`, `requester.via_plugin`, and (last piece) `requester.role: "plugin"`.
- **On a box with `cy-priv`** plugins run under a user of their own, started by `cy-priv`. Until that piece exists, such a box refuses plugins with a guard or kinds, and requests that name a plugin kind.
- Not in this change: a sandbox for plugins on a Mac, plugins written by a project (repositories still only request them), a marketplace of kinds, plugin kinds in project policy files.

## Capabilities

### New Capabilities

- `plugin-boundary`: who a plugin is in a grant, what it may see, why it cannot widen anything, what fails closed, and what holds on which kind of box.
- `plugin-guards`: how a plugin denies or tightens a request, and how everyone is told.
- `plugin-kinds`: how a plugin declares, issues, delivers and takes back capabilities of its own, where the other system's secret lives, and what the apps show.
- `plugin-requests`: how a plugin asks for permissions, as whom, and the limits on it.

### Modified Capabilities

None. `openspec/specs/` is empty. The rules this change replaces are in the unarchived change `plugin-protocol` and are edited there when each piece lands:

- `plugin-trust`: "Only plugins that are called" and "Plugins and grants" (replaced by `plugin-boundary`), "Kill switch and removal with open effects" (gains the owner's approval for a guard).
- `plugin-protocol`: "No privileged first-party plugin" (removed), "Kernel invariants hold for protocol plugins" and "Lazy start and eager security listeners" (the event list shrinks to `render/output`; guards are called directly), "Plugin commands and providers" (providers become kinds).
- `script-plugins`: "Script provider issue" and "Script provider revoke" (gain the run and the secrets on standard input).

## Impact

- `src/plugins/` (session in the grant path, guards, kinds, secrets, limits), `src/grant/` (request, issue, end), `src/scope.rs` (`Decider`), `src/kernel/` (prompt words, the removed replacement guard), `src/delivery.rs`, `src/commands/` (`cy run`, `cy policy check`), `src/privileged/` (the plugin user), `src/approval/request.rs`.
- `crates/cylinder-plugin-sdk` (manifest, protocol), `crates/cylinder-plugin-host`, `crates/cylinder-plugin-conformance`, `sdk/ts`, `sdk/python`, `plugins/samples`, a new sample `plugins/samples/tailscale`.
- `crates/cylinder-approval` and `crates/cylinder-hub` (contract 1.12 and 1.13), `apps/` (the plugin's words and name on the decision screen), `plugins/axi`.
- `SECURITY.md`, `README.md`, `docs/guide.md`, the NixOS module (one more user).
- Latency: every `cy grant` starts each enabled guard once (a process start each).
