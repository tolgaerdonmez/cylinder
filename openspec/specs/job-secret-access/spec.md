# job-secret-access Specification

## Purpose
Enforces per-job separation inside a box: a job receives only the secret keys its grant names, even when other keys share the same file and the box can decrypt them.

## Requirements

### Requirement: Secret capabilities
A secret key SHALL be named by the capability `secret:<owner>/<repo>/<file>/<key>#read`, where the last resource segment is the key and the segments between the project and the key are the file name. Any other access, or a resource that does not split this way, SHALL be refused.

#### Scenario: Malformed secret capability
- **WHEN** a grant carries `secret:acme/app/bedesten#read` (no file) or `secret:acme/app/agent/bedesten#write`
- **THEN** the read fails naming the capability

### Requirement: Only granted keys are returned
The `secrets` service SHALL return, for one project, exactly the keys named by the granted secret capabilities for that project, and SHALL decrypt each granted key on its own, so values of other keys never enter the process. A granted key missing from its file SHALL be an error.

#### Scenario: Same file, other key
- **WHEN** a job is granted `secret:acme/app/agent/bedesten#read` and the file `agent` also holds `hetzner-read`
- **THEN** the job receives `bedesten` and not `hetzner-read`, and no sops call extracted `hetzner-read`

#### Scenario: Other project's capability ignored
- **WHEN** a grant for `acme/app` also carries `secret:acme/other/agent/key#read`
- **THEN** the read for `acme/app` returns only `acme/app` keys

### Requirement: Replaceable service
Secret reads SHALL go through a service named `secrets`, provided by default by the `secrets-sops` plugin, so a third-party plugin can replace the engine.

#### Scenario: Default provider
- **WHEN** `cy doctor` runs with no owner config
- **THEN** the plugin list includes `secrets-sops` as active
