# Proposal

## Why

A job can be granted `secret:<owner>/<repo>/<file>/<key>#read`, and the `secrets` service can read exactly those keys, but nothing hands them to a running job: `cy secret` only has owner commands, and `cy run` exports paths and settings only.
An agent that deploys or runs paid model calls therefore still reads its keys from a password manager on every run and waits for its approval prompt, which defeats the point of granting them once.
The built-in `auto` tier for agent secrets is also written as `secret:agent/*#read`, which no real secret capability matches (the resource starts with the project), so every agent secret falls to `word`.

## What Changes

- `cy run --grant <id>` reads the grant's `secret:` keys through the `secrets` service before starting the command and hands each one over in one of two ways:
  - as a file `<owner>/<repo>/<file>/<key>` (mode `0400`) under a fresh `0700` directory `secrets/` in the grant's workspace, named by `CYLINDER_SECRETS_DIR` in the child's environment;
  - as an environment variable the grant's profile names in its new `secret_env` table (`OPENAI_API_KEY = "<owner>/<repo>/<file>/<key>"`).
- The directory is removed when the command exits, wiped again before the next `cy run` of the grant, and removed with the rest of the workspace when the grant ends, so a killed wrapper leaves it at most until the grant ends.
- On Linux the directory must be on `tmpfs` (the default workspace root `$XDG_RUNTIME_DIR/cylinder` is); `cy run` refuses to write secret files to a disk-backed directory.
- A secret value never appears in argv, the workspace `env` file, audit, error messages or any `cy` output; `cy run` records which keys it delivered and how (`grant.secrets.delivered`), never their values.
- `secret_env` names are checked when the grant is requested: each must be a plain variable name that cylinder does not set or rely on (`PATH`, `HOME`, `CYLINDER_*`, `GIT_*`, `GH_*`, `GITHUB_TOKEN`, loader variables and similar are refused), and each must point at a key the grant carries. The mapping is recorded in the grant.
- A grant with no repositories no longer needs the GitHub App: issuing a secrets-only grant does not call GitHub.
- The built-in orchestrator tier for agent secrets becomes `secret:*/*/agent/*#read` = `auto`, matching files under `agent` in any project; a nested `…/<x>/agent/…` file stays `word` (`secret:*/*/*/agent/*#read`), and every other secret stays `word` (`secret:*#read`).

## Capabilities

### New Capabilities

- `secret-delivery`: how granted secret keys reach a job started by `cy run`, how long they live, and where they may never appear.

### Modified Capabilities

None in `openspec/specs/` (still empty; `job-secret-access` lives in the unarchived `secrets-sops` change). This change builds on its `secrets` service unchanged.

## Impact

- Code: `src/commands/run.rs` (delivery), new `src/delivery.rs` (directory, files, env validation), `src/config.rs` (`secret_env` on profiles), `src/grant/mod.rs` (record and validate `secret_env`, GitHub only with repositories), `src/policy.rs` (agent tier), `Cargo.toml` (`rustix` `fs` feature for the Linux `tmpfs` check).
- State: the grant request JSON gains an optional `secret_env` table; old records read as empty. No table changes.
- Tests: `tests/secret_delivery.rs` (planted-secret grep over every output channel), `tests/policy.rs` (tier shapes), unit tests for name validation.
- Out of scope: delivering k8s kubeconfigs or GitHub tokens through the secrets directory, per-command subsets of a grant's keys, and hiding environment variables from same-user processes (on macOS separation is advisory, see README "Limits").
