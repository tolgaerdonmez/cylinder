# Implementation Plan

## Technical Decisions

### D1: Fixed roots and the test hook

- **Options considered**:
  - Read the roots from a config file whose path comes from the environment - defeats K-3a.
  - Constants (`/etc/cylinder`, `/var/lib/cylinder`, `/run/cylinder/workspaces`, `/run/cylinder/run`), with a debug-only `CYLINDER_PRIV_TEST_ROOT` that prefixes all four.
- **Choice**: constants plus the debug-only prefix, read once when privileged mode is entered (`privileged::enter`), kept in a `OnceLock`.
- **Rationale**: release builds read no environment for their roots; the tests need roots they can write without root. Same pattern as `CYLINDER_DEBUG_PANIC_WITH`.

### D2: Request schema

- **Options considered**:
  - One struct with optional fields - every op accepts every field.
  - `#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]` enum with one struct per op, `v` checked first.
- **Choice**: the enum. Before parsing, a recursive scan refuses any string that starts with `/` or `~`, contains a `..` path segment or a NUL; after parsing, each field is validated by type (grant `g_` + 16 hex, lease 64 hex, owner login, `owner/name` repository, `owner/repo` project, `Name` subject and harness, duration string, mode). Input is read up to 1 MiB + 1 byte; more is refused.
- **Rationale**: spec "One argument-less entry point", "No paths and no symlinks".

### D3: Response

- **Options considered**:
  - Print the report text and use the exit code.
  - `{"ok":true,"outcome":"ok|problems|pending|denied","data":…,"text":…}` or `{"ok":false,"error":{"code","message","hint"},"exit":n}` on stdout, exit code as the CLI's.
- **Choice**: the JSON envelope; the client turns it back into a `Report` or `CyError` and renders it, so `--json` and text output are unchanged. Responses that carry a token or secret values (`mint`, `decrypt`, `run` does not) are written with the unscrubbed secret writer; every other response goes through the redactor.
- **Rationale**: one rendering path for both modes; C-1 exit codes hold.

### D4: Caller and roles

- **Options considered**:
  - Separate sudo rules per role.
  - One rule; caller = `SUDO_UID` when set, else the real uid; names from `/etc/passwd` (the test root's `etc/passwd` first under the test hook); `[priv] orchestrators` entries are user names or `uid:<n>`.
- **Choice**: one rule; orchestrator ops check the list; job ops hash the given lease (sha256, hex) and compare with `grants.lease_hash`; owner ops verify the passphrase from `/dev/tty` (existing `approve::read_tty_passphrase` with `CYLINDER_NO_TTY` ignored in privileged mode) or the owner signature.
- **Rationale**: spec "Roles per operation"; design "Roles by user list, lease and factor".

### D5: Ops

| op | role | reuses |
|---|---|---|
| `grant` {subject, profile, repos, harness?, max_ttl?, mode?} | orchestrator | `grant::request` (requester passed in, not read from env) |
| `resume`, `show` {grant}; `list` {} | orchestrator | `grant::resume`, `grant::result`, `grant::list_report` |
| `end` {grant, lease?} | orchestrator or own lease | `grant::end` |
| `run` {grant, lease?, end_on_exit} | orchestrator or own lease | `grant::slide`, `mark_end_on_exit`, `commands::run::child_env`; returns env and the lock path |
| `mint` {grant, lease, owner} | job | `commands::live_grant`, `cache::token`; returns token, username, expiry and the grant's public request |
| `pushed` {grant, lease, refs} | job | `grant::record_pushes` |
| `decrypt` {grant, lease, project} | job | the `secrets` service with the grant's capabilities |
| `approve` {grant, quote?} | orchestrator with quote, owner factor without | `approve::approve` |
| `accept` {project} | owner factor | `commands::policy::accept` |
| `gc`, `doctor` {} | any | `grant::maintain`, the doctor report with `separation: cylinder-user` |
| `identity` {} | any | `identity::box_identity(state, true)`; returns the recipient only |
| `status` {} | any | `oauth::status` |
| `signed` {body, signature} | owner signature | `receive`, `rotate-key`, `panic` below |

Non-hot ops run the lifecycle backstop first, as the CLI does.

### D6: Signed requests

- **Options considered**:
  - Sign a re-serialized JSON value - fragile canonical form.
  - Sign the exact body bytes: the request carries `body` (standard base64 of the body JSON) and `signature` (ed25519 over those bytes, hex).
- **Choice**: exact bytes. Body: `{"box", "issued_at" (unix ms), "nonce" (32 hex), "action": {"receive": {app?, user_token?, passphrase_hash?, replace}} | {"rotate-key": {app_id, key_pem}} | {"panic": {reason}}}`. The box checks the signature against `[plugins.secrets-sops.config] owner_key`, `box` against its own name, `|issued_at - now| <= 10 min`, and records the nonce in `priv_nonces` (deleting rows older than an hour) in the same transaction as the action's audit row.
- **Rationale**: spec "Signed requests over SSH stdin".

### D7: Privileged client detection and routing

- **Options considered**:
  - A separate client binary.
  - In `cy`: on Linux, or under the test hook, if `<etc>/cylinder.toml` exists, build a `privileged::Client` from its `[priv]` section (`command`, default `["sudo","-n","-u","cylinder","/run/current-system/sw/bin/cy-priv"]`) before `App::from_env`.
- **Choice**: in `cy`; the client reads the job's lease from `<workspaces>/<grant>/lease`, sends the request, renders the response; for `cy run` it takes the returned lock (read-only open + `flock`), runs the child with the returned environment, and sends `end` on exit; the `gh` shim names the agent on pull requests with the returned token through `github::api` without a host. Unrouted commands return `priv.unsupported` (exit 1) with a hint.
- **Rationale**: the workspace already points git and `gh` at `cy`; nothing in the workspace changes between modes except paths.

### D8: Workspace and lock modes in privileged mode

- **Options considered**:
  - Keep `0700`/`0600` - the job could not read its workspace.
  - `0750` directories, `0640` files, `0750` scripts in setgid roots owned by `cylinder:cylinder-agents`; creation refuses a symlinked root and an existing target (`create_dir`, not recursive).
- **Choice**: the second; the run lock is created by `cy-priv` as `<run>/<grant>/lock` (`0640`).
- **Rationale**: spec "Workspaces owned by cylinder"; W-1.

### D9: Box registry and SSH transport (`boxes-ssh`)

- **Options considered**:
  - Store boxes in the owner config - mixes state into a hand-written file.
  - A host table `boxes (name PK, host, recipient, app JSON, added_at, updated_at)` created on first write, audit rows `box.add`, `box.app`, `box.remove`; the `boxes-ssh` plugin provides `boxes` with `call(host, request) -> response`.
- **Choice**: the table and plugin. The transport runs `<ssh> -T -o BatchMode=yes -o ConnectTimeout=<n> <host> -- <remote…>` with the owner's environment (their SSH agent), writes the request to stdin, reads stdout to the end, and maps a non-zero exit with no JSON to `boxes.unreachable`. `[plugins.boxes-ssh.config]`: `ssh`, `remote`, `connect_timeout_secs` (default 10).
- **Rationale**: everything that reaches other machines is a replaceable plugin (X-2).

### D10: Rotation check

- **Options considered**:
  - Mint an installation token with the new key - needs an installation and a revoke.
  - `GET /app` with a JWT signed by the new key; success and the stored App id prove GitHub accepts the key.
- **Choice**: `GET /app`; on success the key is replaced atomically and audited (`github.rotate`); the `.pem` file is then removed by the owner's `cy`.
- **Rationale**: H-6 "verifies a mint" in the cheapest form that proves the key; AR-21 (the `.pem` read from a path the owner gives, then removed).

## File / Module Layout

- `src/privileged/mod.rs` (new): `Roots`, fixed paths, test hook, `enter`/`active`, `PrivConfig` (`[priv]`), caller lookup, the hardened `Command` builder.
- `src/privileged/request.rs` (new): request enum, path scan, field validation, response envelope.
- `src/privileged/server.rs` (new): `cy-priv` main: argument and root checks, op dispatch with roles, signed actions.
- `src/privileged/client.rs` (new): detection, calling `cy-priv`, command routing for client mode.
- `src/boxes.rs` (new): `boxes-ssh` plugin, registry table, signing, `box add --ssh`, remote part of `box remove`, `github setup|login|rotate` for remote boxes.
- `src/bin/cy-priv.rs` (new): entry point.
- `src/app.rs`, `src/state.rs` (modified): privileged roots, run root.
- `src/config.rs` (modified): `[priv]`; no git fallback for the identity in privileged mode.
- `src/cli.rs` (modified): client mode, `--ssh` options, `github rotate`.
- `src/workspace.rs`, `src/commands/{run,gh,credential,mod}.rs` (modified): modes, run lock, client paths.
- `src/grant/mod.rs` (modified): requester passed in.
- `src/github/{mod,oauth,api}.rs`, `src/rootstore.rs` (modified): JWT signing with a given key, remote setup/login, rotation, PR attribution without a host.
- `src/secret_cli.rs`, `src/secrets/{sops,owner}.rs`, `src/project/git.rs` (modified): `--ssh`, hardened child environment.
- `src/plugins/native.rs`, `src/policy.rs` (modified): `boxes-ssh` in the catalog and built-in config.
- `Cargo.toml` (modified): `[[bin]] cy-priv`.
- `nix/module.nix`, `nix/tests/linux-priv.nix` (new); `flake.nix`, `nix/package.nix` (modified).
- `tests/priv_support/mod.rs` (new): a privileged test box and a fake SSH program.
- `tests/priv.rs`, `tests/remote_boxes.rs`, `tests/headless_github.rs` (new); `tests/support/fake_github.rs` (modified: more Apps, several keys per App, App deletion).

## Data & Migrations

- Owner machine: host table `boxes`, created on first write. Box: host table `priv_nonces (nonce PK, issued_at)`, created on first write. No core schema change; rollback = drop the tables.
- Box root store files are unchanged in format (`app.json`, `user.json`, `passphrase`, `age.key`).

## Build Steps

1. Privileged roots, request schema, server skeleton, `cy-priv` binary - `cy-priv` refuses arguments and bad requests; `tests/priv.rs` input cases pass.
2. Ops on the fixed roots (grant, mint, run, end, pushed, decrypt, approve, accept, gc, doctor, identity, status) and client mode - a grant, push and end through `cy-priv` pass.
3. Workspace modes, run lock, hardened child environment - layout and injection tests pass.
4. Signed requests, `boxes-ssh`, `box add/remove --ssh` - `tests/remote_boxes.rs` passes.
5. Headless setup, login and rotation - `tests/headless_github.rs` passes.
6. NixOS module, VM test, flake outputs, package - module and VM test evaluate; `nix build` passes.
7. README, final checks.

## Test Plan

- `tests/priv.rs` (integration, `cy-priv` and `cy` in client mode against a test root): forged `--state-dir` and any argument → exit 2, nothing created ("Forged state directory"); unknown field/op/oversized → `priv.bad_request` ("Unknown field or op"); env injection with marker `sops`/`git` and attacker dirs ("Environment injection"); cwd with hostile `cylinder.toml`/`.cylinder/` ("Working-directory injection"); `/etc/passwd` grant and `../x` subject ("Path in a request"); symlinked state dir, root file and workspace root ("Symlinked state"); non-orchestrator `grant` with a lease ("A job cannot grant"); other grant's lease ("Wrong lease"); grant + push + end through the client with no access to the state dir by the client ("A worker pushes through the privileged path"); workspace modes and env ("Layout").
- `tests/remote_boxes.rs` (fake SSH, fake GitHub, secrets fixture): replayed, foreign-key and foreign-box requests ("Replayed request", "Another key or another box"); `box add --ssh` ("Fake-SSH box add"); owner state removed, grant/push/re-mint/end on the box ("Owner machine gone"); two boxes and `box remove` ("Two fake boxes").
- `tests/headless_github.rs` (fake SSH, fake GitHub): setup without `--open` starts no browser ("No browser without --open"); key only through stdin, nothing on the owner's machine ("Key passes only through SSH stdin"); headless login ("One code per box"); rotation, old key deleted, other box minting ("Rotating one box"); App deleted ("Deleting one App stops one box"); wrong key ("Wrong key refused").
- `nix/tests/linux-priv.nix` (NixOS VM): "Agent cannot read the key, re-mint works" - evaluated locally, run on a Linux builder.
- Planted-secret check (N-4): the App key, client secret, user and installation tokens never appear in any output, fake-SSH argv or environment, or file on the owner's machine.

## Verification

- `cargo fmt --check` - no diff.
- `cargo clippy --all-targets -- -D warnings` - no warnings.
- `cargo test` - all suites pass.
- `nix build` - the package (with `cy-priv`) builds and its test run passes.
- `nix eval .#nixosModules.cylinder` and `nix eval .#checks.x86_64-linux.linux-priv.drvPath` - evaluate.
- `nix build .#checks.x86_64-linux.linux-priv` - on a Linux builder (the devbox); pending here.
- `openspec validate linux-priv-boxes --strict` - valid.
