# plugin-trust Specification

## Purpose
Replaces a sandbox with a deliberate, recorded trust decision: plugins run fully trusted, so installing, upgrading, disabling and removing them is explicit, pinned, tiered and audited.

## Requirements

### Requirement: Installation shows the manifest
`cy plugin add <path>` SHALL validate the plugin's manifest and show it - name, version, kind, command, services, events, commands, providers, compensators and intents - whatever the outcome of the approval.

#### Scenario: Manifest shown
- **WHEN** `cy plugin add` runs on a valid plugin
- **THEN** its output names the plugin's services, listened events and intents

### Requirement: Installation is tiered and audited
Installing SHALL be decided as the capability `cylinder:plugins/<name>#install` through the kernel, `strong` by default. Without the approval the verdict needs nothing SHALL be installed and the command SHALL exit 3 (pending), or 4 for `deny`. Every install, upgrade, disable, enable and removal SHALL be audited with the plugin's name.

#### Scenario: Install pending without a factor
- **WHEN** `cy plugin add` runs with the default policy and no owner factor
- **THEN** it prints the manifest, exits 3 and installs nothing

#### Scenario: Install with the tier lowered by the owner
- **WHEN** the owner policy sets the install capability to `auto` and `cy plugin add --unsigned` runs
- **THEN** the plugin is installed, pinned and an audit record names it

### Requirement: Only plugins that are called
`cy plugin add`, `upgrade`, `enable` and `sync` SHALL refuse a plugin (`plugin-never-called`, nothing changes) whose manifest declares a capability provider that hands out access per command, a capability provider that needs a secret of its own (until task 2.4 of the change `plugin-grants`), or a listener on an event that no command of this version dispatches to installed plugins; the events that are dispatched are `render/output` and `state/changed`.

#### Scenario: Listener refused
- **WHEN** `cy plugin add` is given a plugin that listens to an event nothing fires, to take part in a decision
- **THEN** it exits 1, names the listener, and nothing is installed or pinned

#### Scenario: Provider with a secret refused
- **WHEN** `cy plugin add` is given a plugin whose capability provider names a secret it needs
- **THEN** it exits 1, names the provider and the secret, and nothing is installed or pinned

### Requirement: Plugins and grants
Installed plugins take part in grants only as `plugin-boundary`, `plugin-guards` and `plugin-kinds` (change `plugin-grants`) say: `cy grant` and `cy policy check` ask the guards, `cy run` and an issued grant ask the plugins whose capabilities the grant holds, and `cy approve` SHALL NOT depend on any plugin. `cy plugin doctor` SHALL report an installed plugin with a part that is never called.

#### Scenario: Installed before
- **WHEN** a plugin with a capability provider that is never called was installed by an older version and `cy plugin doctor` runs
- **THEN** it reports the plugin and names the provider

### Requirement: Content-addressed store and pins
An installed plugin SHALL be copied into a read-only, content-addressed store under the state directory and pinned in the owner config with its source, version, tree hash, manifest hash and whether it was signed. Symbolic links in a plugin tree SHALL be refused. Before a plugin's code runs, the host SHALL verify the stored tree against the pinned hash and refuse a plugin that does not match until it is re-approved.

#### Scenario: Tampered plugin refuses to start
- **WHEN** a file of an installed plugin is changed in the store
- **THEN** calling the plugin fails with a hash-mismatch error and its code never runs

#### Scenario: Pin written
- **WHEN** a plugin is installed
- **THEN** the owner config holds its source, version and `sha256:` tree hash, and the rest of the file is unchanged

#### Scenario: Running a plugin leaves its stored tree unchanged
- **WHEN** an installed Python plugin runs, is stopped and is started again
- **THEN** its stored tree still matches its pin (no bytecode cache or other file was added)

### Requirement: Upgrade shows the manifest diff
`cy plugin upgrade <name> <path>` SHALL show what changed in the manifest (version, command, services, events, commands, providers, compensators, intents) before re-pinning, and SHALL be decided through `cylinder:plugins/<name>#install` like an install.

#### Scenario: Diff shown
- **WHEN** a new version adds a listener on `render/output`
- **THEN** the upgrade output names the added listener and the pin moves to the new hash once approved

### Requirement: Optional signatures
The owner config SHALL be able to list trusted publisher SSH keys. A plugin carrying a `cylinder-plugin.sig` SSH signature over its tree hash (`cy plugin hash` prints it) SHALL install only if the signature verifies against a trusted publisher; an unsigned plugin SHALL install only with `--unsigned`.

#### Scenario: Valid signature
- **WHEN** a plugin is signed by a trusted publisher
- **THEN** it installs without `--unsigned` and its pin records the publisher

#### Scenario: Untrusted signature refused
- **WHEN** a plugin is signed by a key the owner does not trust
- **THEN** the install is refused

#### Scenario: Unsigned needs the flag
- **WHEN** an unsigned plugin is added without `--unsigned`
- **THEN** the install is refused with a hint naming the flag

### Requirement: Kill switch and removal with open effects
`cy plugin disable <name>` SHALL stop the plugin from loading on the next run, and `cy plugin enable` SHALL undo it. `cy plugin remove` and `cy plugin disable` SHALL refuse while durable effects of the plugin's compensator kinds are open, unless `--abandon` is given, which is decided through `cylinder:plugins/<name>#abandon` (default `strong`). For a plugin with a guard, `plugin-boundary` (change `plugin-grants`) says more.

#### Scenario: Remove with open effects refused
- **WHEN** a plugin's compensator kind has an open effect and `cy plugin remove` runs without `--abandon`
- **THEN** it refuses, naming the open effects, and the plugin stays installed

#### Scenario: Disabled plugin does not load
- **WHEN** a plugin is disabled
- **THEN** the next run registers none of its services or commands

### Requirement: Repositories only request plugins
A project's `.cylinder/cylinder.toml` MAY list `requires = [...]`; cylinder SHALL only report missing requested plugins with an install hint and SHALL never install or enable anything because of it.

#### Scenario: Requires reported, never installed
- **WHEN** a project requires a plugin that is not installed and `cy plugin doctor` runs there
- **THEN** it reports the missing plugin with an install hint and the store and owner config are unchanged
