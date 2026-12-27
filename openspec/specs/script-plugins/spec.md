# script-plugins Specification

## Purpose
Lets a user extend cylinder with plain shell scripts - a capability provider with its undo step, observers and commands - without writing a protocol program.

## Requirements

### Requirement: Script plugin manifest
A manifest with `kind = "script"` SHALL map a capability provider's `issue` and `revoke`, observer listeners and commands to scripts inside the plugin directory. The host SHALL speak the protocol on the scripts' behalf. A script manifest that declares services, injected services, dispatched events or a listener in a mode other than `emit` or `parallel` SHALL be rejected, naming the key.

#### Scenario: Unsupported mode rejected
- **WHEN** a script manifest declares a `waterfall` listener
- **THEN** loading it fails naming the listener and explaining that it needs the full protocol

### Requirement: Script provider issue
For a script provider, the host SHALL journal an intent before running the `issue` script, pass the request as JSON on standard input and `CY_*` variables in the environment, read the lease and handle as JSON from its standard output, and commit the handle. A failing script (non-zero exit or invalid output) SHALL fail the call with its exit status and standard error.

#### Scenario: Failing issue script
- **WHEN** the issue script exits non-zero
- **THEN** the issue fails with the script's exit status and standard error, and its intent is compensated on rollback

### Requirement: Script provider revoke
The `revoke` script SHALL be registered as the compensator of the provider's intents and receive the payload, the handle and the grant record as JSON on standard input.

#### Scenario: deploy-box-ssh sample
- **WHEN** a grant for `deploy-box:web-1#run` is issued through the `deploy-box-ssh` sample and then ended
- **THEN** the issue script ran `ssh` against `web-1`, the grant carries its lease, and ending the grant ran the revoke script with the issued handle

### Requirement: Script observers and commands
A script listener on an `emit` or `parallel` event SHALL run its script with the event arguments as JSON on standard input. A script command SHALL run its script with the remaining arguments and print its standard output.

#### Scenario: Observer script runs
- **WHEN** a parallel event with a script listener is dispatched
- **THEN** the script ran with the event arguments on standard input

#### Scenario: Script command
- **WHEN** `cy <command> x` runs for a script command
- **THEN** the script's output is printed and its exit status is the command's
