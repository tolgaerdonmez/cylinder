# secret-identities Specification

## Purpose
Defines the three keys the secrets path uses - this box's age identity, the owner's signing key and the owner's age identity in 1Password - where each lives and who may use it.

## Requirements

### Requirement: Box identity
`cy box identity` SHALL generate this box's age X25519 identity for the user running `cy` if none exists, store it in a `0600` file in a `0700` directory under the state directory, and print only its public recipient. An identity file readable or writable by group or others SHALL be refused. The identity SHALL never be printed or placed in an argument list.

#### Scenario: Identity created once, only the recipient printed
- **WHEN** `cy box identity --json` runs twice
- **THEN** both runs print the same `age1…` recipient, the identity file has mode `0600`, and no output contains `AGE-SECRET-KEY`

#### Scenario: Loose permissions refused
- **WHEN** the identity file's mode is changed to `0644`
- **THEN** reading secrets fails naming the file and its permissions

### Requirement: SSH host key only as root
The `ssh-host-key` identity mode, which decrypts with the machine's SSH host key, SHALL be refused unless `cy` runs as root, because it couples host-key exposure to cylinder compromise.

#### Scenario: Host key mode as an ordinary user
- **WHEN** the owner config selects `identity = "ssh-host-key"` and a non-root `cy` reads secrets
- **THEN** the read fails saying the mode needs root

### Requirement: Owner signing key
`cy secret owner-key init` SHALL generate an ed25519 signing key, seal it with a passphrase read from the terminal (or from `--passphrase-file`), store the sealed key in a `0600` file and print its public key for the owner config's `owner_key` on every box. Each owner write SHALL unseal it once; without a terminal and without `--passphrase-file` the command SHALL exit 3 (pending) and change nothing.

#### Scenario: No terminal means pending
- **WHEN** `cy secret set agent bedesten` runs with no terminal and no passphrase file
- **THEN** it exits 3 and no file in `.cylinder/` changes

#### Scenario: Wrong passphrase
- **WHEN** the passphrase does not unseal the key
- **THEN** the command fails and no file in `.cylinder/` changes

### Requirement: Owner identity from 1Password, once
The owner's age identity SHALL be read only through the configured `op` program (`op read <reference>`), at most once per command, and only by `cy box add`, `cy box remove`, and `cy secret set`/`allow` when this box's identity cannot decrypt the file. The job read path SHALL never run `op`.

#### Scenario: One 1Password read per box command
- **WHEN** the owner runs `cy box add devbox --file agent --file other` and later `cy box remove devbox`, with a fake `op` counting calls
- **THEN** each command calls `op` exactly once

#### Scenario: Agents never reach 1Password
- **WHEN** a job reads its granted secrets and the owner sets a value in a file this box can decrypt
- **THEN** `op` is not called
