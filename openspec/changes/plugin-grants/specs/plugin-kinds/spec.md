# Spec Delta

## Purpose

Lets an installed plugin offer capabilities of its own, so that a job reaches another system through the same request, approval, lifetime, clean-up and record as a GitHub token, and says where that system's secret lives and what a person sees.

## ADDED Requirements

### Requirement: A manifest declares each access of a kind
A kind SHALL be declared as `[providers.<name>]` with one entry per access. Each access SHALL give its words and how far it reaches (`read`, `write` or `admin`), and MAY give a lowest level (`word` or `strong`), the variables and files a run receives, and that it comes along with the other accesses of its resource. A manifest whose kind has no access, or whose words break the text rules, SHALL be refused.

#### Scenario: An access without words
- **WHEN** a manifest declares an access with no `words`
- **THEN** loading it fails naming the manifest file and the key

#### Scenario: Words that are too long or not plain
- **WHEN** an access has words of more than 120 characters, with a line break, or with a placeholder other than `{resource}`
- **THEN** the manifest is refused, naming the access

### Requirement: A manifest says how a kind hands out access
A kind SHALL say when it issues (`run`, `grant` or `command`; `run` when it delivers variables or files), whether what it hands out can be taken back, and which secrets it needs, by name. A kind that issues per grant or per command SHALL NOT declare variables or files.

#### Scenario: Variables without a run
- **WHEN** a kind that issues per grant declares a variable
- **THEN** the manifest is refused, naming the kind

#### Scenario: An access nobody declared
- **WHEN** a profile names `tailscale:agent-ci#admin` and the plugin declares only `join`
- **THEN** the request is refused with `grant.unknown_access`, naming the plugin and the accesses it has

### Requirement: Nobody stands behind it, nothing is granted
A request SHALL be refused with `grant.no_provider` when it names a capability whose provider is neither built in nor a kind of an enabled, approved plugin on this box. Nothing SHALL be stored for it but the audit record.

#### Scenario: A kind that is not installed
- **WHEN** a profile names `deploy:web#run` and no installed plugin has the kind `deploy`
- **THEN** `cy grant` exits 2 with `grant.no_provider` and no grant exists

#### Scenario: A disabled plugin
- **WHEN** the plugin behind a kind is disabled
- **THEN** a request for that kind is refused the same way

### Requirement: The owner sets the level, a plugin can only raise it
A plugin capability that no owner rule matches SHALL need the owner (`strong`). An owner rule SHALL set its level like for any capability. The lowest level the manifest declares SHALL then raise it and SHALL never lower it. `cy plugin add` SHALL print the rules the plugin suggests as text for `policy.toml` and SHALL apply none of them.

#### Scenario: No rule
- **WHEN** a plugin declares `join` with no lowest level and the owner has no rule for it
- **THEN** a request for it is pending at `strong`

#### Scenario: The plugin is stricter than the owner
- **WHEN** the owner's rule says `auto` and the manifest says the lowest level is `strong`
- **THEN** the request is pending at `strong`, and `cy policy check` says that the plugin raised it

#### Scenario: The plugin is looser than the owner
- **WHEN** the manifest says `word` and the owner's rule says `deny`
- **THEN** the request is denied

### Requirement: The plugin's words are shown as the plugin's
The words of a plugin capability SHALL come from the manifest of the pinned version, never from a running plugin. Wherever cylinder shows them, the text SHALL start with `Plugin <name>:` written by cylinder, and the exact capability SHALL be shown with it. The signed request SHALL carry `prompt.capabilities[].plugin` with the plugin's name and version, so that an app styles the words as not cylinder's.

#### Scenario: On the decision screen
- **WHEN** a request for `tailscale:agent-ci#join` is signed
- **THEN** its capability text is `Plugin tailscale: Join your tailnet as a device with the tag agent-ci`, and `plugin.name` is `tailscale`

#### Scenario: Everywhere else
- **WHEN** the same capability is shown by the terminal prompt, `cy grant show` and `cy policy check`
- **THEN** each shows the same text with the prefix and the exact capability

#### Scenario: Misleading words stay marked
- **WHEN** a manifest's words for a destructive access read like something harmless
- **THEN** the screen still shows the plugin's name before them, the exact capability, the level and the risk line, and the words are the ones the owner saw when he approved the installation

### Requirement: Cylinder writes the risk lines of a plugin capability
The risk lines of a request with a plugin capability SHALL say, in cylinder's words, that the capability comes from that plugin and that cylinder cannot check what the plugin does with it, and, for a kind that cannot be taken back, that the job keeps what it was handed. A plugin SHALL NOT be able to add, change or remove a risk line.

#### Scenario: The plugin is named
- **WHEN** a request for `tailscale:agent-ci#join` is signed
- **THEN** a risk line names the plugin `tailscale` and its version

#### Scenario: What cannot be taken back
- **WHEN** a kind says it cannot take back what it hands out
- **THEN** the request has a risk line of level `danger` that says so

### Requirement: Plugin capabilities can be approved in part and for one run
Each plugin capability SHALL be one that an approver can leave out, except an access the manifest marks as coming along, which is allowed exactly when another access of its resource is. A job's request for a plugin capability SHALL offer `once` and `job` like any other request of a job.

#### Scenario: One of two left out
- **WHEN** a request names a GitHub capability and a plugin capability and the owner switches the plugin capability off
- **THEN** the grant holds the GitHub capability only, and no run ever asks the plugin

#### Scenario: Only this run
- **WHEN** the owner approves a job's request for a plugin capability with `once`
- **THEN** one `cy run` receives the access, and a second run is refused

### Requirement: Access is handed out for one run
A kind that issues per run SHALL be asked when `cy run` starts, after the host wrote the intent to the journal and before the command starts. What it returns SHALL go to that run only, as variables or as files in the run's secret directory. When the run exits, the host SHALL ask the plugin to take back what that run received.

#### Scenario: A run gets its variable
- **WHEN** `cy run --grant g -- env` runs under a grant with `tailscale:agent-ci#join`
- **THEN** the command sees `TS_AUTHKEY`

#### Scenario: A second run gets its own
- **WHEN** two runs of one grant start one after the other
- **THEN** the plugin was asked twice, and each run's take-back step got its own handle

### Requirement: A credential from a plugin is never stored
What a kind hands out SHALL NOT appear in argv, the workspace's `env` file, the journal, the audit log or `cy` output. The journal SHALL keep only the handle the plugin needs to take the access back, and a handle SHALL NOT be a credential.

#### Scenario: Nothing at rest
- **WHEN** a run received `TS_AUTHKEY` and still runs
- **THEN** neither the journal, the audit log, the workspace's `env` file nor any file outside the run's secret directory holds its value

### Requirement: What a run received is taken back
When a run exits, the effects of that run SHALL be closed by the plugin's take-back step. A run that could not do it SHALL leave them open for the grant's end and `cy gc`.

#### Scenario: Taken back at exit
- **WHEN** a run that received `TS_AUTHKEY` exits
- **THEN** the plugin's take-back step ran with the handle of that run, and the journal has no open effect of it

#### Scenario: The run crashed
- **WHEN** `cy run` is killed before it could take the access back
- **THEN** the effect stays open, and the grant's end or `cy gc` takes it back

### Requirement: Access that is the grant itself
A kind that issues per grant SHALL be asked when the grant becomes active and asked to take it back when the grant ends. It SHALL NOT deliver variables or files. Its failure SHALL keep the grant from becoming active and SHALL roll back what was done for it.

#### Scenario: A deploy session
- **WHEN** a grant for `deploy-box:web-1#run` is issued through the sample `deploy-box-ssh` and then ended
- **THEN** the issue script ran once when the grant became active and the revoke script once when it ended

### Requirement: A kind can keep its credential to itself
A kind that issues per command SHALL hand nothing to the job. When a job runs a command of that plugin, the host SHALL check the job's lease itself and tell the plugin which capabilities of the plugin's kinds the job's live grants cover. The plugin's command SHALL get the mapped secrets for that call. A job without a live grant SHALL get an empty list.

#### Scenario: A job with the capability
- **WHEN** a job whose grant holds `hetzner:prod#servers=read` runs `cy hetzner servers`
- **THEN** the plugin is told that the caller holds that capability, and the cloud token is in the call, not in the job's environment

#### Scenario: A job without it
- **WHEN** a job without a `hetzner:` capability runs the same command
- **THEN** the plugin is told that the caller holds nothing

### Requirement: The other system's secret is a cylinder secret
The owner config SHALL map each secret a kind needs to a secret key of a project (`[plugins.<name>.secrets]`). The host SHALL read it as it reads any secret, from the default branch and only when the owner-signed manifest covers its ciphertext. A missing mapping or an unreadable secret SHALL fail the call. No grant gets that secret through this mapping.

#### Scenario: An unsigned secret
- **WHEN** the mapped secret's ciphertext is not covered by the owner-signed manifest
- **THEN** the call fails and the plugin was not started

#### Scenario: No job gets it
- **WHEN** a job's grant holds a capability of the kind and nothing else
- **THEN** no run of that job receives the mapped secret

### Requirement: A plugin gets its secret for one call
The host SHALL hand a mapped secret to the plugin over its pipe, for the call that needs it. It SHALL NOT be put into the plugin's environment, argv, config, `state`, a log or the audit log. Each hand-over SHALL be audited with the plugin, the key's name and the grant.

#### Scenario: Handed over for one call
- **WHEN** a kind is asked to issue and the owner config maps its `oauth_client_secret`
- **THEN** the call carries the secret's value, an audit record names the plugin and the key, and the value is in no file cylinder wrote

#### Scenario: No mapping
- **WHEN** the manifest names a secret and the owner config maps nothing to it
- **THEN** `cy plugin doctor` reports it, and an issue fails with `plugin.secret_missing` before the plugin starts

### Requirement: A grant is over only when the plugin took its access back
Ending a grant SHALL ask every kind to take back each open effect of that grant. When a plugin cannot (it fails, it is gone, its pin does not match), the grant SHALL stay `end_incomplete`, `cy grant end` SHALL exit non-zero and show the kind and the handle, and `cy gc` SHALL try again. `cy plugin remove` SHALL refuse while such effects are open, `disable` SHALL keep the take-back steps, and an upgrade SHALL be refused when it drops a kind with open effects.

#### Scenario: The other system does not answer
- **WHEN** a grant ends and the plugin's take-back step fails
- **THEN** the grant is `end_incomplete`, the output names the kind and the handle, and a later `cy gc` that succeeds ends it

### Requirement: The agent is told how to use it
The result of an active grant with a plugin capability SHALL name, per capability, the plugin, the variables and files a run receives or the command to call, and SHALL say that the access exists only inside `cy run`.

#### Scenario: Told the variable
- **WHEN** a grant with `tailscale:agent-ci#join` becomes active
- **THEN** its result names `TS_AUTHKEY` and `cy run`
