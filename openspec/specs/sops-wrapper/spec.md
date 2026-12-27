# sops-wrapper Specification

## Purpose
Fixes how cylinder runs the sops program, so secret values never appear in process arguments or files cylinder writes, and no ambient configuration or key on the machine changes what sops does.

## Requirements

### Requirement: Values through pipes only
cylinder SHALL pass secret values to sops only on its stdin (`sops set --value-stdin`) and read decrypted values only from sops's stdout into memory. No secret value SHALL appear in the argument list of any process cylinder starts, and cylinder SHALL NOT write a secret value to any file.

#### Scenario: No secret in argv or on disk
- **WHEN** the owner sets two values with `cy secret set` and a job reads them through the `secrets` service, with every sops call recorded by a wrapper
- **THEN** no recorded argument list contains either value, and no file under the test's directories contains either value in plain text

### Requirement: Explicit configuration
Every sops invocation SHALL carry `--config` naming a `.sops.yaml` that cylinder generated, so sops never searches the directory tree for another one.

#### Scenario: Config always present
- **WHEN** any `cy` command runs sops
- **THEN** the recorded argument list contains `--config` followed by a cylinder-generated file

#### Scenario: Planted config ignored
- **WHEN** a `.sops.yaml` that adds an attacker recipient sits in a parent directory of the checkout and the owner runs `cy secret set`
- **THEN** the file is encrypted only to the recipients `recipients.toml` names

### Requirement: Clean environment
sops SHALL run with a cleared environment: `PATH`, an empty private `HOME` and, when it must decrypt, the one age identity cylinder chose (`SOPS_AGE_KEY`). Inherited `SOPS_*` variables and the user's default age and SSH key files SHALL NOT be used.

#### Scenario: Inherited key variables ignored
- **WHEN** `cy` runs with `SOPS_AGE_KEY_FILE` pointing at an identity that can decrypt a production file and reads secrets as a box that cannot
- **THEN** the production file is not decrypted

### Requirement: Missing or old sops is a clear error
A missing `sops` program, or one older than 3.10, SHALL fail with an error naming the program and the required version; `cy doctor` SHALL report the version it found.

#### Scenario: sops not installed
- **WHEN** the configured sops program does not exist and the owner runs `cy secret set`
- **THEN** the command fails naming the missing program
