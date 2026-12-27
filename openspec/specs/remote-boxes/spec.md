# remote-boxes Specification

## Purpose
The owner registers, provisions and removes remote boxes from their own machine over SSH, with every box keeping its own identity, App, grants and audit, and working on its own.

## Requirements

### Requirement: SSH transport
The `boxes-ssh` plugin SHALL reach a box by running the configured `ssh` program (`[plugins.boxes-ssh.config] ssh`, default `ssh`) with `-T`, batch mode and the box's host, followed by the configured remote command (default `sudo -n -u cylinder /run/current-system/sw/bin/cy-priv`), and SHALL send exactly one request on its stdin.

#### Scenario: Unreachable box
- **WHEN** the `ssh` program exits non-zero without a response
- **THEN** the command reports `boxes.unreachable` naming the host

### Requirement: Signed requests
Requests that change a box (`receive`, `rotate-key`, `panic`) SHALL be signed with the owner signing key (unsealed with the owner's passphrase) over the exact body bytes, naming the box, a time and a nonce.

#### Scenario: Another key or another box
- **WHEN** a request is signed by a key that is not the configured owner key, or names a different box
- **THEN** the box refuses it

### Requirement: Replay protection
The box SHALL verify the signature against its configured owner key and refuse a time more than ten minutes off or a nonce it has already accepted.

#### Scenario: Replayed request
- **WHEN** a captured signed request is sent to the box a second time
- **THEN** the box refuses it and nothing changes

### Requirement: Adding a remote box
`cy box add <name> --ssh <host> [--file <f>]…` SHALL make the box generate its age identity as `cylinder` (or report the existing one), register the returned recipient in the checkout's `recipients.toml`, allow it on the given files and re-encrypt them, and record the box (name, host, recipient) in the owner machine's box registry with an audit row.

#### Scenario: Fake-SSH box add
- **WHEN** the owner adds `devbox` over a fake SSH target with `--file agent`
- **THEN** the target's state holds a new `0600` age identity, the checkout lists the returned recipient, the identity decrypts the re-encrypted `agent` file, and the registry names `devbox` with its host

### Requirement: Boxes work alone
Each box SHALL keep its own grant store and audit, and its orchestrator SHALL grant, renew and end grants with no path to the owner's machine.

#### Scenario: Owner machine gone
- **WHEN** the owner machine's state directory is removed after the box received its App
- **THEN** on the box an orchestrator grant is issued, a worker pushes, a forced near-expiry push re-mints, and ending the grant revokes its token and wipes its workspace

### Requirement: Removing a box everywhere
`cy box remove <name>` SHALL, besides removing its recipient from every secret file and rotating them, end every live grant on that box over SSH when the registry has its host and it is reachable (reporting it when not), list the box's own App (its page) for the owner to delete, and drop the box from the registry, with an audit row.

#### Scenario: Two fake boxes
- **WHEN** the owner removes `devbox` while `nas` stays and `devbox` has a live grant
- **THEN** `devbox`'s recipient is gone from every file while `nas` still decrypts, `devbox`'s live grant is ended there, its App page is listed for deletion, and `nas` is untouched
