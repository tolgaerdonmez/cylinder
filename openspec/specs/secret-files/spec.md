# secret-files Specification

## Purpose
Defines where a project's agent secrets live, which boxes each secret file is encrypted to, and how the owner adds values, allows boxes and removes a box, so per-box confidentiality is cryptographic and production secrets stay owner-only.

## Requirements

### Requirement: Repository layout
A project's secrets SHALL live in its repository under `.cylinder/`: `recipients.toml` (the project name, the owner's age recipient, named box recipients and, per secret file, the boxes it is encrypted to), a `.sops.yaml` generated from `recipients.toml`, one sops-encrypted JSON file per secret file at `.cylinder/secrets/<name>.sops.json`, and the owner-signed manifest. Owner commands SHALL work on a checkout and SHALL NOT commit, push or touch files outside `.cylinder/`.

#### Scenario: Files written by an owner command
- **WHEN** the owner runs `cy secret set agent bedesten` in a checkout
- **THEN** only `.cylinder/.sops.yaml`, `.cylinder/secrets/agent.sops.json`, `.cylinder/secrets.manifest` and `.cylinder/secrets.manifest.sig` change, and no commit is made

### Requirement: Secret and key names
Secret file names SHALL be one or more `/`-separated segments of `[a-z0-9._-]` that do not start with `.` or `-`; key names SHALL be `[A-Za-z0-9._-]`, at most 128 characters, and not `sops`.

#### Scenario: Invalid names refused
- **WHEN** the owner runs `cy secret set ../escape key` or `cy secret set agent 'a"b'`
- **THEN** the command fails with exit 2 naming the invalid name and nothing is written

### Requirement: Per-box recipients
Every secret file SHALL be encrypted to the owner's recipient plus the recipients of exactly the boxes `recipients.toml` lists for it. A recipient SHALL be an age X25519 recipient (`age1…`) or an `ssh-ed25519` public key; any other text is refused before it reaches `.sops.yaml`.

#### Scenario: Boxes decrypt the files they are allowed
- **WHEN** `agent` lists boxes `mac` and `devbox`, `prod/deploy` lists none, and values are set in both
- **THEN** the `mac` and `devbox` identities decrypt `agent`, the `mac` identity cannot decrypt `prod/deploy`, and the owner identity decrypts both

#### Scenario: Recipient injection refused
- **WHEN** the owner runs `cy box add evil --recipient "age1x\n  - path_regex: .*"`
- **THEN** the command fails and `recipients.toml` and `.sops.yaml` are unchanged

### Requirement: Production files are owner-only
A secret file whose first name segment is `prod` SHALL never be encrypted to a box.

#### Scenario: Allowing a box on a production file
- **WHEN** the owner runs `cy secret allow prod/deploy --box mac`
- **THEN** the command fails and the file's recipients are unchanged

### Requirement: Allowing boxes
`cy secret init --project <owner/repo> --owner <recipient>` SHALL create `recipients.toml`. `cy secret allow <file> --box <name>` and `cy box add <name> --recipient <r> [--file <f>]…` SHALL add registered boxes to files, regenerate `.sops.yaml`, re-encrypt existing files for the new recipient lists and re-sign the manifest.

#### Scenario: Allowed box decrypts an existing file
- **WHEN** `agent` holds a value, `devbox` is not a recipient, and the owner runs `cy box add devbox --recipient <r> --file agent`
- **THEN** the `devbox` identity decrypts `agent` and the manifest covers its new ciphertext

### Requirement: Setting and listing values
`cy secret set <file> <key>` SHALL read the value from stdin (or from the terminal with echo off), create the file if needed, set the key and re-sign the manifest. `cy secret list` SHALL print file names, key names and recipient names only.

#### Scenario: Setting a value never prints it
- **WHEN** the owner pipes a value into `cy secret set agent bedesten`, then runs `cy secret list --json`
- **THEN** neither command's stdout or stderr contains the value, and the list names the file `agent`, its key `bedesten` and its boxes

### Requirement: Removing a box
`cy box remove <name>` SHALL remove the box from every file that lists it, update each such file's keys and rotate its data key, remove the box from `recipients.toml`, re-sign the manifest and report every value (file and key) the box could read so the owner can rotate it at its source.

#### Scenario: Removed box cannot decrypt anything
- **WHEN** `devbox` is a recipient of `agent` (keys `bedesten`, `hetzner-read`) but not of `prod/deploy`, and the owner runs `cy box remove devbox`
- **THEN** the `devbox` identity can decrypt no file, the `mac` identity still decrypts `agent`, the data key of `agent` changed, and the rotate list is exactly `agent/bedesten` and `agent/hetzner-read`
