# Spec Delta

## Purpose

Says who an installed plugin is in a grant, what it may see, why it can never widen what anyone gets, what fails closed when it breaks, and how much of this holds on each kind of box.

## ADDED Requirements

### Requirement: Three declared ways into a grant
An installed plugin SHALL take part in grants only through what its manifest declares: a guard, kinds of capabilities, and asking. `cy plugin add` and `cy plugin upgrade` SHALL show each of them (for a kind: every access with its words, its lowest level, what a run receives and the secrets it needs) before the owner approves, and an upgrade SHALL show what changed in them. A plugin that declares none of them SHALL NOT be started by `cy grant`, `cy approve`, `cy run` or the credential helper.

#### Scenario: Shown before approval
- **WHEN** `cy plugin add` runs on a plugin with a guard and a kind `tailscale` with the access `join`
- **THEN** its output names the guard, the kind, the words of `join`, its variables and its secrets, whatever the outcome of the approval

#### Scenario: A plugin without a part stays out
- **WHEN** a plugin that only adds a command is installed and `cy grant` runs
- **THEN** its process was never started

#### Scenario: An upgrade that adds a kind
- **WHEN** a new version adds an access to a kind
- **THEN** the upgrade output names the added access and its words, and the pin moves only once the owner approved

### Requirement: Built-in names are reserved
A plugin's name SHALL NOT be a built-in provider name, the name of a built-in plugin, or one character away from either. Each kind's provider name SHALL be the plugin's name or start with it and a hyphen, and SHALL NOT be claimed by another installed plugin. A plugin that breaks this SHALL be refused at `add`, `upgrade`, `enable` and `sync`, and nothing changes.

#### Scenario: A plugin calls its kind github
- **WHEN** a manifest of the plugin `mirror` declares the kind `github`
- **THEN** `cy plugin add` exits 1, names the kind and the rule, and nothing is installed or pinned

#### Scenario: Every built-in name
- **WHEN** a plugin is named `github`, `secret`, `k8s`, `ssh-keys`, `policy` or `cylinder`
- **THEN** `cy plugin add` refuses it

#### Scenario: A look-alike name
- **WHEN** a plugin is named `githab`
- **THEN** `cy plugin add` refuses it and names `github`

### Requirement: A plugin cannot stand in for a part of cylinder
A plugin SHALL NOT provide a service that the host or a built-in plugin provides, and no setting SHALL allow it. A manifest that names such a service SHALL be refused like a reserved name.

#### Scenario: A host service
- **WHEN** a manifest provides the service `project-source`
- **THEN** `cy plugin add` refuses it

### Requirement: A plugin never widens a grant
With any set of installed plugins, the verdict of every capability of a request SHALL be at least as strict as without them, the request SHALL hold exactly the capabilities, repositories, mode and requester it would hold without them, and its lifetime SHALL be no longer. Nothing a plugin answers SHALL approve a request, lower a level, add a capability, lengthen a lifetime, widen a scope or change who is recorded as asking.

#### Scenario: A looser answer changes nothing
- **WHEN** a guard answers `auto` for a capability whose level is `strong`
- **THEN** the request is pending at `strong`

#### Scenario: An answer that names another capability
- **WHEN** a guard's answer names a capability the request does not have
- **THEN** the request is refused as the guard's failure, and nothing was added to it

### Requirement: No plugin acts through another
The host SHALL ask each guard by itself, with the same request, and SHALL NOT let one guard's answer keep another from being asked. A kind SHALL be asked to issue only capabilities of its own provider name. No plugin SHALL be able to call another plugin's guard or kind, and no plugin listener SHALL see or change an approval prompt, a signed request, a grant result or an audit record.

#### Scenario: One guard cannot silence another
- **WHEN** two guards are installed, the first answers that it has no objection, and the second denies
- **THEN** the request is denied and names the second plugin

#### Scenario: A kind is never asked for another kind
- **WHEN** a grant holds `tailscale:agent-ci#join` and `github:acme/app#contents=read`
- **THEN** the plugin `tailscale` is asked for the first capability only and never learns the second

### Requirement: What a guard sees of a request
A guard SHALL receive what the signed request of that grant would show, with the explanation marked as the requester's text, and nothing else. It SHALL NOT receive a lease, a token, a secret or a decision's signature.

#### Scenario: The same as a device
- **WHEN** a guard is asked about a request
- **THEN** it holds the box, the requester with what the box observed, the job, the profile, the repositories, the mode, the lifetimes, the scopes, the command, each capability with its level and labels, and the explanation

#### Scenario: A guard gets no credential
- **WHEN** a guard is asked about a request of a running job
- **THEN** what it receives holds neither the job's lease nor any token

### Requirement: What a kind sees of a grant
A kind SHALL receive, for one call, its own capability, the grant's id, the job's name, the box, the run, the time the access ends, and the secrets the owner config maps to it. It SHALL NOT receive another capability of the grant, a lease, a token of another provider or another plugin's secrets.

#### Scenario: A kind gets one capability
- **WHEN** a kind is asked to issue for a grant with five capabilities
- **THEN** the call names one capability, and the other four are not in it

### Requirement: What a kind returns is checked
The host SHALL treat everything a kind returns as untrusted data. A variable or file SHALL reach a run only if the manifest declares its name for that access, the name passes the rules for secret variables, and no other capability of the grant delivers the same name. Anything else SHALL fail the issue, and what was already handed out for that run SHALL be taken back.

#### Scenario: A reserved variable
- **WHEN** a manifest declares `PATH`, `HOME`, `GH_TOKEN`, or a name that starts with `GIT_`, `LD_`, `DYLD_`, `CY_` or `CYLINDER_` as a variable of an access
- **THEN** the manifest is refused, naming the variable

#### Scenario: A file outside the run's directory
- **WHEN** a kind returns a file name with a path separator
- **THEN** the issue fails and nothing was written

#### Scenario: An undeclared variable
- **WHEN** a kind returns `PATH` next to its declared `TS_AUTHKEY`
- **THEN** the issue fails with `grant.plugin_answer`, the run does not start, and the kind's take-back step ran

#### Scenario: Two capabilities, one variable
- **WHEN** a profile maps a secret to `TS_AUTHKEY` and a plugin access declares the same name
- **THEN** the request is refused before anything is decided, naming both

### Requirement: A broken plugin refuses
A guard that cannot be started, exits, does not answer in time or answers something the host does not accept SHALL refuse the request (`grant.plugin_failed`), naming the plugin and how the owner turns it off. A kind that fails while issuing SHALL keep the run from starting. A plugin whose stored tree does not match its pin SHALL count as broken.

#### Scenario: A guard that hangs
- **WHEN** a guard does not answer within its time limit
- **THEN** `cy grant` exits 4 with `grant.plugin_failed`, the text names the plugin and `cy plugin disable <name>`, and the audit log has the refusal

#### Scenario: A kind that crashes
- **WHEN** a kind's process exits while it issues for a run
- **THEN** the command of that run was not started, and what the run had already received was taken back

#### Scenario: A changed tree
- **WHEN** a file of an installed guard is changed in the store
- **THEN** the next request is refused with `grant.plugin_failed` and the guard's code did not run

### Requirement: Only the owner turns a guard off
`cy plugin disable <name>` and `cy plugin remove <name>` for a plugin with a guard SHALL be decided as `cylinder:plugins/<name>#disable`, `strong` by default, and audited. Guards SHALL NOT be asked about `cylinder:` capabilities, so that no plugin can refuse its own removal.

#### Scenario: The owner turns the guard off
- **WHEN** the owner runs `cy plugin disable <name>` and confirms with his factor
- **THEN** the next `cy grant` is decided without that plugin, and an audit record names who turned it off

#### Scenario: An agent cannot turn a guard off with a reason
- **WHEN** an orchestrator runs `cy plugin disable <name>` for a plugin with a guard and gives a reason
- **THEN** it exits 3 and the plugin stays enabled

#### Scenario: A guard is not asked about its own removal
- **WHEN** a guard that denies everything is installed and the owner disables it
- **THEN** the guard was not started for that decision

### Requirement: A guard can always be turned off
`cy plugin disable <name>` SHALL NOT start, read or wait for any plugin, and SHALL work when every guard is broken and when the plugin's stored files are changed or missing. The refusal of a request by a broken guard and `cy doctor` SHALL each give the exact command for each broken guard. For a plugin that still has open effects, `disable` SHALL turn the guard off and stop new access at once, and keep only its take-back steps.

#### Scenario: A guard with open effects
- **WHEN** a plugin with a guard and a kind has an open effect and the owner disables it
- **THEN** its guard is no longer asked, no run gets new access of its kind, and the grant's end still runs its take-back step

#### Scenario: Every guard is broken
- **WHEN** two guards are installed, both hang, and the owner disables one of them
- **THEN** the command finishes without waiting for either, and the next request is decided by the other guard alone

#### Scenario: The plugin's files are gone
- **WHEN** the stored tree of a plugin with a guard was deleted and the owner runs `cy plugin disable <name>`
- **THEN** the plugin is disabled, and the next request is decided without it

#### Scenario: The exact command
- **WHEN** the guard `office-hours` is broken
- **THEN** the refused request and `cy doctor` both hold the line `cy plugin disable office-hours`

### Requirement: A request is bound to the plugin version that was shown
A request that names a plugin capability SHALL record the plugin's name, version and tree hash. A grant SHALL be issued, and a run SHALL receive access of that kind, only while the installed pin equals the recorded hash; otherwise the step is refused with `grant.plugin_changed` and the grant keeps nothing new. `cy plugin upgrade`, `disable` and `remove` SHALL expire the pending and the approved, not yet issued requests that name the plugin's kinds, and SHALL say how many.

#### Scenario: An upgrade between approval and issue
- **WHEN** the owner approves a request for `tailscale:agent-ci#join` and the plugin is upgraded before the grant is issued
- **THEN** the grant is not issued, its state says the plugin changed, and the agent is told to ask again

#### Scenario: An upgrade under an active grant
- **WHEN** a plugin is upgraded while a grant with one of its capabilities is active
- **THEN** the next `cy run` under that grant is refused for that capability with `grant.plugin_changed`, and what an earlier run received is taken back by the new version's step

### Requirement: A box with cy-priv and no plugin user runs no such plugin
A box with `cy-priv` that has no user for plugins SHALL refuse to install or enable a plugin with a guard or a kind, and SHALL refuse a request that names a plugin kind (`grant.no_provider`).

#### Scenario: A box without the plugin user
- **WHEN** `cy plugin add` runs for a plugin with a kind on a box with `cy-priv` and no plugin user
- **THEN** it is refused, saying that this box cannot run such plugins yet

### Requirement: Plugins on a box with cy-priv run as their own user
On a box with `cy-priv`, guards and kinds SHALL run only when started by `cy-priv` under a user of their own that can read neither cylinder's state nor its root material, with an empty environment. A caller that `cy-priv` identifies as that user SHALL be neither an orchestrator nor a job: it can ask (see `plugin-requests`), and it SHALL NOT be able to grant, approve, deny or end.

#### Scenario: A plugin cannot read cylinder's state
- **WHEN** a kind's process on a box with the plugin user tries to read the grant database or the root store
- **THEN** the system refuses the read

#### Scenario: The plugin user cannot approve
- **WHEN** a process of the plugin user sends `approve` to `cy-priv`
- **THEN** it is refused and audited

### Requirement: Where the limits are only advisory is said
Where agents run as the same user as cylinder (a Mac, and Linux without `cy-priv`), `cy doctor`, `cy plugin doctor` and the result of every grant that names a plugin capability SHALL say that a plugin there runs as that user and that what it may see and do is not enforced. The signed request of such a box keeps `enforced: false`.

#### Scenario: Said on a Mac
- **WHEN** a grant with a plugin capability becomes active on a Mac
- **THEN** its result carries the warning that plugin limits are advisory on this box
