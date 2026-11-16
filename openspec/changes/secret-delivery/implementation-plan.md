# Implementation Plan

## Technical Decisions

### D1: Profile shape

- **Options considered**:
  - `cy run --secret-env NAME=<key>` flags - per call, but every caller must repeat them and they are not part of what was approved.
  - A `secret_env` table on the profile, copied into the grant.
- **Choice**:
  ```toml
  [profiles.acme-deploy]
  capabilities = [
    "secret:acme/ops/agent/sops-age-key#read",
    "secret:acme/ops/agent/openai-api-key#read",
  ]
  secret_env = { OPENAI_API_KEY = "acme/ops/agent/openai-api-key" }
  ```
  `Profile.secret_env: BTreeMap<String, String>` (`#[serde(default)]`); `grant::Request.secret_env` with `#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]`, so old request records read as empty and records without a mapping serialize as before.
- **Rationale**: Named environment variables requirement; the mapping is fixed with the grant.

### D2: Validation at request time

- **Choice**: `delivery::check_env_name(name)` → `[A-Z_][A-Z0-9_]{0,127}` and not in `RESERVED` (`PATH`, `HOME`, `SHELL`, `TMPDIR`, `USER`, `LOGNAME`, `IFS`, `ENV`, `BASH_ENV`, `GITHUB_TOKEN`) and no `RESERVED_PREFIXES` (`CYLINDER_`, `GIT_`, `GH_`, `LD_`, `DYLD_`). Each value must equal the resource of a canonical `secret:` capability of the request. Failures are `grant.bad_secret_env`, exit 2, before anything is recorded.
- **Rationale**: Named environment variables requirement (reserved and ungranted names).

### D3: Reading

- **Choice**: `delivery::refs(grant)` → `Vec<(Capability, SecretRef)>` from `grant.request.parsed()`; grouped by `SecretRef.project` in a `BTreeMap`; one `host.secrets().read(project, caps)` per project. A missing service is `run.secrets` ("no plugin provides `secrets`"); a read error is `run.secrets` with the service's message (which names keys and files, never values).
- **Rationale**: Delivery at run start; reuses V5's verified read path.

### D4: Directory and files

- **Choice**: `delivery::Dir::create(workspace)`: `remove_dir_all(<ws>/secrets)` (ignore `NotFound`), `fsutil::private_dir`, then `rustix::fs::statfs` (read on every platform so the code is compiled and run everywhere) and, on Linux, require `f_type` `TMPFS_MAGIC` (`0x0102_1994`) or `RAMFS_MAGIC` (`0x8584_58f6`); else `run.secrets_disk` naming the hex type with the hint "put workspaces on tmpfs: set XDG_RUNTIME_DIR, CYLINDER_WORKSPACE_DIR or [workspace] root". Files: parents created with `private_dir`, file opened `create_new` with mode `0o400`, `write_all`, `sync_all`. The directory is created only when at least one key is file-delivered.
- **Rationale**: Files by default; tmpfs on Linux.

### D5: Child environment and cleanup

- **Choice**: the child's `Command` gets `CYLINDER_SECRETS_DIR` (when files exist) and `cmd.env(name, value.expose())` for each mapped key; values are never collected into owned `String`s. A guard struct removes `<ws>/secrets` on drop and is dropped right after `child.wait()` and on every early return, including spawn failure. The `SecretSet`s are dropped (zeroized) right after spawning.
- **Rationale**: Lifetime of delivered secrets.

### D6: Audit

- **Choice**: one row `grant.secrets.delivered`, subject the grant, detail `{ "keys": [{ "key": "<owner>/<repo>/<file>/<key>", "as": "file" | "<NAME>", "commit": "<sha>" }] }`, written before spawning.
- **Rationale**: Values never leave the delivery channels (names only).

### D7: GitHub only with repositories

- **Choice**: in `grant::issue_inner`, call `host.github()`, `installation_for` and `user_token` only when `grant.request.repos` is not empty.
- **Rationale**: Secrets-only grants without GitHub.

### D8: Agent tier

- **Choice**: in `policy::orchestrator()`, replace `("secret:agent/*#read", Auto)` with `("secret:*/*/agent/*#read", Auto)` and add `("secret:*/*/*/agent/*#read", Word)`; keep `("secret:*#read", Word)`.
- **Rationale**: Agent secret tier; specificity (literal characters) makes the nested rule win over the agent rule.

## File / Module Layout

- `src/delivery.rs` (new): env name checks, secret refs of a grant, the secrets directory (prepare, tmpfs check, file writes, removal guard).
- `src/commands/run.rs` (modified): read, deliver, audit, spawn, clean up.
- `src/config.rs` (modified): `Profile.secret_env`.
- `src/grant/mod.rs` (modified): `Request.secret_env`, request-time validation, GitHub only with repositories.
- `src/policy.rs` (modified): agent tier patterns.
- `src/lib.rs` (modified): `pub mod delivery`.
- `Cargo.toml` (modified): `rustix` feature `fs`.
- `tests/secret_delivery.rs` (new), `tests/secret_fixture/mod.rs` (modified: top-level config lines), `tests/policy.rs` (modified).
- `README.md` (modified): "Agent secrets" gains the delivery paragraph and the profile example.

## Data & Migrations

None - the grant request JSON gains an optional field that defaults to empty; no table or journal schema change, no backfill.

## Build Steps

1. Policy tier - `src/policy.rs`, `tests/policy.rs` - the tier scenarios pass.
2. Profile and grant - `src/config.rs`, `src/grant/mod.rs`, `src/delivery.rs` (name checks) - a secrets-only grant issues without GitHub; bad `secret_env` entries exit 2.
3. Delivery in `cy run` - `src/delivery.rs`, `src/commands/run.rs`, `Cargo.toml` - files, variables, cleanup and audit work end to end.
4. Tests and docs - `tests/secret_delivery.rs`, fixture, `README.md`.

## Test Plan

- Unit (`src/delivery.rs`): env name acceptance and reserved names/prefixes → Named environment variables.
- `tests/policy.rs`: `secret:acme/app/agent/openai#read` auto, `secret:acme/app/ops/hetzner#read` and `secret:acme/app/ops/agent/x#read` word → Agent secret tier.
- `tests/secret_delivery.rs` (real sops, local git origin, no GitHub App):
  - `planted_secrets_reach_the_job_and_nowhere_else` → Delivery at run start, Files by default, Named environment variables, Lifetime (exit status passed through, directory gone), Values never leave the delivery channels (greps every `cy` stdout/stderr, the sops argument log, and every file under the state, config and workspace directories), Secrets-only grants without GitHub.
  - `bad_secret_env_is_refused_before_anything_is_recorded` → Variable names checked at request time.
  - `failed_read_starts_nothing` → Secret read fails.
  - `killed_wrapper_leaves_secrets_until_the_grant_ends` → Killed wrapper.
- Existing `tests/workspace.rs`, `tests/grants.rs`: unchanged behaviour for grants without secrets → Grant without secrets.
- The Linux `tmpfs` refusal is covered by code review and by the test using a `tmpfs` workspace (`/dev/shm`) when it exists; macOS has no `tmpfs` to test against.

## Verification

- `cargo fmt --check` → no diff.
- `cargo clippy --all-targets -- -D warnings` → no warnings.
- `cargo test` → all pass (needs `sops` on `PATH`, as before).
- `npx -y @fission-ai/openspec@1.14.3 validate secret-delivery --strict` → valid.
