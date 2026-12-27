# secret-leftovers Specification

## Purpose
Secret files a killed `cy run` left in a grant workspace do not stay there unnoticed: `cy gc` removes them and `cy doctor` points at them.

## Requirements

### Requirement: cy gc removes leftover secrets directories
`cy gc` SHALL remove every `<workspace>/secrets` directory under the workspace root whose grant's run lock is free or missing, holding that lock while it removes the directory. It SHALL NOT remove a directory whose run lock is held, and SHALL NOT follow a `secrets` entry that is a symbolic link. The JSON report SHALL list the removed directories in `secrets.removed` and the ones it could not remove, with the reason, in `secrets.failed`; any failure SHALL make the report not `clean`.

#### Scenario: A killed wrapper left secret files
- **WHEN** a `cy run` without `--end-on-exit` is killed while its command runs, and the owner then runs `cy gc`
- **THEN** the grant's `secrets` directory is gone, `secrets.removed` names the grant, the grant and its workspace stay, and the next `cy run` of the grant delivers its secrets again

#### Scenario: A run is live
- **WHEN** `cy gc` runs while a `cy run` of a grant holds its run lock
- **THEN** that grant's `secrets` directory and its files stay

#### Scenario: A link in place of the directory
- **WHEN** a workspace's `secrets` entry is a symbolic link to another directory
- **THEN** `cy gc` removes neither the link nor what it points to

### Requirement: cy doctor reports leftover secrets directories
`cy doctor` SHALL list the `secrets` directories `cy gc` would remove in `leftover_secrets` (grant and path) and, when there is one, add a warning that names their grants and says to run `cy gc`. Doctor SHALL NOT remove them.

#### Scenario: Doctor after a killed run
- **WHEN** `cy doctor` runs after a killed `cy run` left a grant's secrets directory
- **THEN** `leftover_secrets` names the grant, a warning says to run `cy gc`, and the directory still exists

#### Scenario: Nothing left
- **WHEN** `cy doctor` runs with no leftover secrets directory
- **THEN** `leftover_secrets` is empty and there is no such warning
