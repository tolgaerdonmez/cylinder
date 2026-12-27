# headless-github-app Specification

## Purpose
A headless box gets its own GitHub App and user token from a browser session on the owner's machine, with the key passing once over SSH stdin into the box's root store, and each box's key rotates without touching any other box.

## Requirements

### Requirement: Headless App setup
`cy github setup --box <name> --ssh <host>` SHALL run the manifest flow on the owner's machine for the App `<owner>-<name>`, printing the local URL and starting a browser only with `--open` at a terminal.

#### Scenario: No browser without --open
- **WHEN** the setup runs without `--open` (or without a terminal)
- **THEN** no browser program is started

### Requirement: Key streamed into the box
The converted App (id, slug, client id, page, client secret and private key), with the owner's passphrase hash when one is set, SHALL go to the box as one signed `receive` request and be stored in the box's root store; the owner's machine SHALL keep only the App's public description in its box registry.

#### Scenario: Key passes only through SSH stdin
- **WHEN** the setup completes against a fake GitHub and a fake SSH target that records its arguments and environment
- **THEN** the box's root store holds the App, the private key appears in neither the recorded arguments nor the environment, and no file under the owner's state, config, home or temporary directory contains it

### Requirement: Headless login
`cy github login --box <name> --ssh <host>` SHALL run the device flow on the owner's machine with that box's client id from the registry and send the resulting user token to the box as a signed `receive` request; nothing of the token SHALL be written on the owner's machine.

#### Scenario: One code per box
- **WHEN** the owner logs in for `devbox`
- **THEN** the device flow ran once, the box holds the user token, and the owner's machine holds no copy

### Requirement: Per-box key rotation
`cy github rotate --box <name> --key <pem>` SHALL read the new private key from the path the owner gives, have the box (over SSH, or this box itself) check that GitHub accepts it for that box's App before replacing the stored key, remove the `.pem` file afterwards, and tell the owner to delete the old key on the App's page. Other boxes SHALL be unaffected.

#### Scenario: Rotating one box
- **WHEN** `devbox`'s key is rotated and its old key is then deleted at the fake GitHub
- **THEN** `devbox` still mints with the new key, the other box mints as before, and the `.pem` file is gone

#### Scenario: Deleting one App stops one box
- **WHEN** `devbox`'s App is deleted at the fake GitHub
- **THEN** `devbox` can no longer mint while the other box still does

#### Scenario: Wrong key refused
- **WHEN** the given key is not accepted by GitHub for that App
- **THEN** the stored key is unchanged and the command fails
