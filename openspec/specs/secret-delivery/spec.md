# secret-delivery Specification

## Purpose
Hands the secret keys a grant carries to the command `cy run` starts for that grant, as private files or named environment variables that live only while the job runs, so an agent never needs the owner's password manager at run time.

## Requirements

### Requirement: Delivery at run start
When the grant passed to `cy run --grant <id>` carries `secret:` capabilities, `cy run` SHALL read exactly those keys through the `secrets` service before starting the command, and SHALL start the command only when every key was read. A grant without `secret:` capabilities SHALL run exactly as before: no secrets directory and no secret variables.

#### Scenario: Secret read fails
- **WHEN** a granted key cannot be read (for example the signed manifest is missing)
- **THEN** `cy run` exits 1 with an error naming the key and the reason, and the command is not started

#### Scenario: Grant without secrets
- **WHEN** `cy run` runs a grant that carries only `github:` capabilities
- **THEN** the child environment has no `CYLINDER_SECRETS_DIR` and the workspace has no `secrets` directory

### Requirement: Files by default
Every granted key the profile does not map to a variable SHALL be written to `<workspace>/secrets/<owner>/<repo>/<file>/<key>` with mode `0400`, inside directories of mode `0700`, and the child SHALL get `CYLINDER_SECRETS_DIR=<workspace>/secrets`. The file SHALL hold exactly the value's bytes.

#### Scenario: File delivery
- **WHEN** a grant carries `secret:acme/app/agent/age-key#read` and its profile has no `secret_env` entry for it
- **THEN** the command can read the value from `$CYLINDER_SECRETS_DIR/acme/app/agent/age-key`, the file mode is `0400` and the directory mode is `0700`

### Requirement: Named environment variables
A profile MAY carry a `secret_env` table mapping a variable name to a granted key `<owner>/<repo>/<file>/<key>`; each mapped key SHALL be delivered only as that variable in the child's environment and not as a file. The mapping SHALL be recorded in the grant when it is requested.

#### Scenario: Variable delivery
- **WHEN** the profile maps `OPENAI_API_KEY = "acme/app/agent/openai"` and the grant carries that key
- **THEN** the command sees the value in `OPENAI_API_KEY` and no file for that key exists

### Requirement: Variable names checked at request time
A `secret_env` entry SHALL refuse the grant request with exit 2, recording nothing, when its name is not `[A-Z_][A-Z0-9_]*` of at most 128 characters, when it is a name cylinder sets or relies on, or when it points at a key the grant does not carry. The reserved names are `PATH`, `HOME`, `SHELL`, `TMPDIR`, `USER`, `LOGNAME`, `IFS`, `ENV`, `BASH_ENV`, `GITHUB_TOKEN` and every name starting with `CYLINDER_`, `GIT_`, `GH_`, `LD_` or `DYLD_`.

#### Scenario: Reserved or ungranted name
- **WHEN** a profile maps `PATH` or maps a key its capabilities do not grant
- **THEN** `cy grant` exits 2 naming the entry, and no grant is recorded

### Requirement: Lifetime of delivered secrets
The secrets directory SHALL be created fresh by each `cy run` (removing anything left by an earlier run of the grant first), SHALL be removed when the command exits however it exits, and SHALL be removed with the workspace when the grant ends or expires, so a killed wrapper leaves it no longer than the grant.

#### Scenario: Removed when the command exits
- **WHEN** the command exits with status 7
- **THEN** `cy run` exits 7 and the secrets directory no longer exists

#### Scenario: Killed wrapper
- **WHEN** the `cy run` wrapper is killed with SIGKILL while the command runs, and the grant is then ended
- **THEN** the secrets directory exists until the grant ends and is gone afterwards

### Requirement: tmpfs on Linux
On Linux `cy run` SHALL write secret files only to a directory on `tmpfs` or `ramfs`; when the grant's workspace is on another filesystem it SHALL refuse with a hint to put workspaces on `tmpfs` and SHALL not start the command. Variable-only delivery needs no directory.

#### Scenario: Disk-backed workspace on Linux
- **WHEN** the workspace root is on `ext4` and the grant has a file-delivered key
- **THEN** `cy run` exits 1 naming the filesystem, writes no secret file and does not start the command

### Requirement: Values never leave the delivery channels
A delivered value SHALL appear only in its `0400` file or the child's environment variable: never in any process's argv, the workspace `env` file, the journal, audit, error messages, or the stdout or stderr of any `cy` command. `cy run` SHALL record an audit row `grant.secrets.delivered` naming each delivered key, how it was delivered (`file` or the variable name) and the commit it was read from.

#### Scenario: Planted value
- **WHEN** a granted key holds a planted value and the job runs, fails, and its grant ends
- **THEN** the planted value appears in no `cy` output, in no file under the state, config or workspace directories after the run, and in no argument list recorded by the sops wrapper

### Requirement: Secrets-only grants without GitHub
Issuing a grant that names no repository SHALL make no GitHub call and SHALL not need the GitHub App.

#### Scenario: Box without an App
- **WHEN** a box with no imported GitHub App requests a grant whose profile has only `secret:` capabilities
- **THEN** the grant is issued and `cy run` delivers its keys

### Requirement: Agent secret tier
The built-in orchestrator rules SHALL make `secret:*/*/agent/*#read` `auto`, SHALL keep a secret whose file only contains an `agent` segment below its first segment at `word` (`secret:*/*/*/agent/*#read`), and SHALL keep every other secret at `word` (`secret:*#read`).

#### Scenario: Agent file
- **WHEN** the orchestrator requests `secret:acme/app/agent/openai#read` with no owner rule
- **THEN** the verdict is `auto`

#### Scenario: Other files
- **WHEN** the orchestrator requests `secret:acme/app/ops/hetzner#read` or `secret:acme/app/ops/agent/x#read`
- **THEN** the verdict is `word`
