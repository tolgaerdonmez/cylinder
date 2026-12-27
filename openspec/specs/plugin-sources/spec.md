# plugin-sources Specification

## Purpose
Lets an owner install plugins from GitHub, archives, npm, PyPI and indexes without running any plugin code before approval, and reproduce the same pinned, approved plugin set on another machine with `cy plugin sync`.

## Requirements

### Requirement: Plugin sources
`cy plugin add <source>` SHALL accept a local directory, `github:owner/repo[/subdir][@tag]`, an `https://` URL of a `.tar.gz`, `.tgz` or `.zip` archive, `npm:<package>[@version]`, `pypi:<package>[==version]` and `[<index>/]<name>[@version]`. The plugin is the fetched tree's root when it holds `cylinder-plugin.toml`, else the given subdirectory, else the one top-level directory that holds a manifest.

#### Scenario: Install from an archive URL
- **WHEN** `cy plugin add https://host/plugin.tar.gz` runs
- **THEN** the archive's plugin is installed with its files' executable bits

### Requirement: GitHub sources
A `github:` source SHALL install the release asset whose name carries this machine's OS and architecture when the release (the tag's, or the latest without a tag) has one, and the repository tree at the tag otherwise.

#### Scenario: Install from a GitHub repository tree
- **WHEN** `cy plugin add github:acme/deploy-box-ssh@v1.0.0` runs and the release has no asset for this machine
- **THEN** the repository tree at `v1.0.0` is installed and its pin records the source and the resolved commit

#### Scenario: Install a GitHub release asset
- **WHEN** the release of the tag has assets for several platforms
- **THEN** the asset named for this machine's OS and architecture is installed and the others are ignored

### Requirement: Upgrade from a source
`cy plugin upgrade <name> [source]` SHALL accept the same sources as `add`; without one it SHALL use the newest index entry for the plugin, else its pinned source.

#### Scenario: Upgrade without a source
- **WHEN** an index lists a newer version of an installed plugin and `cy plugin upgrade <name>` runs with the install tier lowered
- **THEN** the pin moves to the index entry's version and hash

### Requirement: Installs run no plugin code
Fetching and installing SHALL NOT run code from the plugin or its package: npm package lifecycle scripts SHALL NOT run, PyPI packages SHALL install only from a pure-Python wheel (a package with only an sdist or platform wheels SHALL be refused), and a package that declares dependencies it does not bundle SHALL be refused, naming them. npm tarballs and wheels SHALL be checked against the registry's published digest.

#### Scenario: postinstall does not run
- **WHEN** an npm package whose `package.json` has `preinstall` and `postinstall` scripts is installed
- **THEN** it is installed and pinned, and neither script ran

#### Scenario: sdist refused
- **WHEN** a PyPI package publishes only an sdist
- **THEN** the install is refused with a message that only wheels are installed

#### Scenario: Unbundled dependencies refused
- **WHEN** an npm package depends on a package it does not bundle
- **THEN** the install is refused, naming the dependency

#### Scenario: Digest mismatch refused
- **WHEN** a downloaded package does not match the registry's digest
- **THEN** the install is refused and nothing is stored

### Requirement: Safe fetching
Archives SHALL be unpacked only as regular files and directories inside the target: absolute paths, `..` components, links and devices SHALL be refused, and an archive above the size cap SHALL be refused. A source carrying credentials in its URL SHALL be refused without echoing them, and `http://` SHALL be refused except for loopback hosts. The hosts used for `github:`, the GitHub API, npm and PyPI SHALL default to the public services and be configurable under `[sources]` in the owner config.

#### Scenario: Path traversal refused
- **WHEN** an archive contains an entry `../escape`
- **THEN** the install is refused and nothing is written outside the staging directory

#### Scenario: Credentials refused and never printed
- **WHEN** a source URL carries a user and password
- **THEN** the install is refused and the output does not contain the password

### Requirement: Resolved pins
A pin SHALL record, besides V8's fields, the `resolved` form of its source: the git repository and commit (and subdirectory) for a repository tree, the asset or archive URL, or the package tarball or wheel URL. `cy plugin sync` SHALL fetch the resolved form when present.

#### Scenario: Resolved commit recorded
- **WHEN** a plugin is installed from a `github:` repository tree
- **THEN** its pin's `resolved` names the repository and the full commit id

### Requirement: Machine-local approval records
Every install, upgrade and approved sync SHALL write an approval record for the plugin (its tree hash, its interpreter pin and the verdict) in the cylinder state database, in the same transaction as the audit record. A pinned plugin SHALL load only when its approval record's tree hash equals its pin's; otherwise it SHALL be reported as not approved on this machine. `cy plugin remove` SHALL delete the record.

#### Scenario: Pin added by hand does not load
- **WHEN** a pin is added to the owner config without `cy plugin add` and its tree is in the store
- **THEN** none of its commands are registered and `cy plugin doctor` reports it as not approved on this machine

### Requirement: Interpreter pin
When a process plugin's command starts with a program found on `PATH` (or an absolute path), installing it SHALL record the program's resolved path, and for Python, Bun, Node and Deno its version, in the approval record. The host SHALL start the recorded path and SHALL refuse to start the plugin when the path is gone or the version differs, until `cy plugin upgrade` or `cy plugin sync` re-approves it.

#### Scenario: Changed interpreter refused
- **WHEN** the pinned interpreter reports a different version
- **THEN** the plugin's command fails with an interpreter-changed error and no plugin code runs

#### Scenario: PATH shim ignored
- **WHEN** another program of the same name is placed earlier on `PATH` after the install
- **THEN** the plugin still runs under the recorded interpreter

### Requirement: Interpreter hardening
The host SHALL run Python interpreters with `-I` and `-B` and Bun with `--no-install`, adding them when the manifest's command lacks them.

#### Scenario: Python runs isolated
- **WHEN** a Python plugin's manifest command omits `-I`
- **THEN** the plugin process runs with Python's isolated mode and without writing bytecode

### Requirement: Reproduce the plugin set with sync
`cy plugin sync` SHALL, for every pin in the owner config, fetch its tree unless the store already holds it, refuse it when the fetched tree hash, manifest hash or (for a signed pin) signature does not match the pin, and otherwise install it. A pin whose approval record matches its tree hash and current interpreter SHALL install without a new decision.

#### Scenario: Fresh machine reproduces the set
- **WHEN** a box with an empty state directory gets the owner config of a box with plugins installed from a path, `github:`, an archive URL, npm and PyPI, and `cy plugin sync` runs with the install tier lowered
- **THEN** every plugin is stored with its pinned hash, approved, and its commands run

#### Scenario: Mismatching tree refused
- **WHEN** a pin's source now serves a tree with a different hash
- **THEN** sync refuses that plugin, naming both hashes, and exits 1

### Requirement: Sync approves only once
The pins `cy plugin sync` finds without a matching approval record SHALL be decided as their `cylinder:plugins/<name>#install` capabilities, with one approval check for the strictest verdict among them. Without that approval they SHALL NOT be stored or approved and SHALL be reported; the command SHALL exit 3, or 4 when denied, or 1 when a pin failed verification.

#### Scenario: Hand-added pin not installed by sync
- **WHEN** an approved plugin and a pin added by hand are in the owner config and `cy plugin sync` runs with the default `strong` install tier and no owner factor
- **THEN** the approved plugin stays installed, the hand-added pin is reported as needing approval, nothing of it is stored, and the command exits 3

### Requirement: Plugin indexes
`cy plugin index add <name> <source>` SHALL record an index (a directory, `github:` repository or archive holding `cylinder-index.toml`) under `[indexes.<name>]` in the owner config and audit it; `cy plugin index remove` and `cy plugin index list` SHALL manage them. An index entry lists a plugin's description, optional publisher, and versions with their source and tree hash; an entry whose source is an index name or a relative path SHALL be rejected.

#### Scenario: Index listed
- **WHEN** `cy plugin index add local <dir>` runs and then `cy plugin index list`
- **THEN** the list names the index and its source

### Requirement: Install through an index
Installing a name SHALL use the newest version (or the requested one), refuse a name found in several indexes unless qualified as `<index>/<name>`, and refuse a fetched tree whose hash differs from the index entry. `cy plugin search [term]` SHALL list matching plugins with their newest version and index.

#### Scenario: Install through an index
- **WHEN** an index lists `conformance-py` and `cy plugin add conformance-py` runs with the install tier lowered
- **THEN** the version's source is installed and pinned with the index entry's hash

#### Scenario: Index hash mismatch refused
- **WHEN** the index entry's hash differs from the fetched tree
- **THEN** the install is refused naming both hashes

#### Scenario: Search
- **WHEN** `cy plugin search conf` runs
- **THEN** it lists `conformance-py` with its newest version, its index and description
