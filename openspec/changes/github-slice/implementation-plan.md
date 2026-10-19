# Implementation Plan

## Technical Decisions

### D1: HTTP client

- **Options considered**:
  - `ureq` (blocking) - small, but a second client stack next to the async runtime and not covered by the N-6 spike.
  - `reqwest` 0.13 async with rustls - proven in the N-6 nix spike on macOS and Linux.
- **Choice**: `reqwest` (no default features; `json`, `rustls`, `http2`), created only on paths that talk to GitHub.
- **Rationale**: N-6 spike result; the cached helper path never builds a client, keeping it fast.

### D2: JWT signing and root material

- **Options considered**:
  - Hand-rolled RS256 with `aws-lc-rs` - fewer crates, more code to get wrong.
  - `jsonwebtoken` 11 with `aws_lc_rs` and `use_pem` - proven in spike §15.5.
- **Choice**: `jsonwebtoken`; the PEM is read only inside `rootstore::RootStore::sign_app_jwt`, which returns the signed JWT.
- **Rationale**: K-2 (sign through the root store, no raw export); spike §15.5.

### D3: Root store format

- **Options considered**:
  - One encrypted file - needs a key from somewhere; on macOS v1 that key would sit next to it.
  - Protected files: `state/root/` (`0700`) with `app-<box>.json`, `user-<box>.json`, `box.key`, `passphrase` (all `0600`), written to a temp file and renamed.
- **Choice**: protected files, atomic writes, permissions verified on read.
- **Rationale**: K-4/O1 (protected file in v1); atomic rename is what L-10's refresh rotation needs.

### D4: Sealing journaled tokens

- **Options considered**:
  - Store the token reference only - revocation (`DELETE /installation/token`) needs the token itself.
  - ChaCha20-Poly1305 with a 32-byte box key from the root store; handle = hex nonce + ciphertext.
- **Choice**: `chacha20poly1305`, key `root/box.key` generated with `getrandom`; hex keeps journal strings free of `/`.
- **Rationale**: L-5 (token-revoke rows store the token encrypted to the box); V1's untrusted-string check refuses leading `/`, which base64 can produce.

### D5: Passphrase hash

- **Options considered**:
  - scrypt - fine, but P-9 names argon2.
  - `argon2` (argon2id, PHC string, default parameters).
- **Choice**: `argon2`; terminal input through `rustix::termios` (echo off) on `/dev/tty`.
- **Rationale**: P-9; `rustix` keeps the crate free of `unsafe`.

### D6: Locks and atomic writes

- **Options considered**:
  - `fs4`/`fd-lock` crates - extra dependency.
  - `std::fs::File::lock`/`try_lock` (stable since 1.89) plus write-to-temp, `sync_all`, `rename`.
- **Choice**: std file locks; lock files are separate from the data files they guard.
- **Rationale**: L-10; the pinned toolchain is 1.99.

### D7: Times

- **Options considered**:
  - `chrono` - larger API.
  - `jiff` for RFC 3339 (`expires_at`) and RFC 2822 (`Date` header) parsing; unix milliseconds everywhere else.
- **Choice**: `jiff`; a `Clock` trait (`SystemClock`, test clocks) passed to grant and token logic.
- **Rationale**: H-8 needs the `Date` header; L-2 tests need an injectable clock.

### D8: App schema in the shared database

- **Options considered**:
  - Bump `cylinder-core`'s schema - the core would learn about grants (D13 forbids it).
  - Root-crate tables (`grants`, `pushes`, `app_meta`) created in the same SQLite file by `state::open`, with their own version in `app_meta`.
- **Choice**: root-crate tables, `CREATE TABLE IF NOT EXISTS`, version 1; a newer version is refused.
- **Rationale**: keeps `cylinder-core` generic; audit appends stay in the same transactions.

### D9: Output and errors

- **Options considered**:
  - `anyhow` errors printed with `{:#}` - no stable codes.
  - One `CyError { code, message, hint, exit }` plus an `Outcome` (`Ok(json, text)`, `Pending`, `Denied`) rendered by `output`.
- **Choice**: `CyError` with `&'static str` codes (`grant.not_found`, `github.not_imported`, …); `--json` is a global flag; clap usage errors keep exit 2.
- **Rationale**: C-1.

### D10: Policy tables and requester roles

- **Options considered**:
  - A separate rule engine for roles - duplicates V1's layering.
  - Extend V1 `Rule` with an optional `requester` and select the built-in `RuleSet` by role.
- **Choice**: `Rule.requester: Option<Requester>`; `policy::builtin(role)`; `Layers::for_role(role)` filters owner rules by role; grant-level rules in `grant::decide`.
- **Rationale**: P-2 defaults per role; reuses V1 floor/lock semantics and `Kernel::decide`.

### D11: Word codes

- **Options considered**:
  - Numeric 6-digit code - easy to mistype as part of other numbers.
  - 6 characters from an unambiguous alphabet (`ABCDEFGHJKMNPQRSTUVWXYZ23456789`), matched case-insensitively as a substring of the quote.
- **Choice**: the alphabet code.
- **Rationale**: P-8; easy to read aloud in chat.

### D12: Git hook set

- **Options considered**:
  - Only `prepare-commit-msg` and `pre-push` in the hooks directory - every other repository hook would silently stop running under `core.hooksPath`.
  - A wrapper for each standard client hook name; the repository hook directory is resolved with `env -u GIT_CONFIG_COUNT git rev-parse --git-path hooks`.
- **Choice**: wrappers for all client hook names except `fsmonitor-watchman`; `pre-push` buffers stdin so both cylinder and the repository hook read it.
- **Rationale**: H-10 chain requirement (husky keeps working).

### D13: Fake GitHub for tests

- **Options considered**:
  - `wiremock`/`httpmock` - no git smart-HTTP, extra dependency tree.
  - A small threaded HTTP/1.1 server in `tests/common` that routes API calls to handlers and smart-HTTP requests to `git http-backend` (CGI), checking Basic credentials against the tokens it minted.
- **Choice**: the in-repo server; `Connection: close`, `Content-Length` and chunked bodies.
- **Rationale**: L-3 needs a real git push path; spike §15.2 used the same shape.

### D14: Stable `cy` path and workspace root

- **Options considered**:
  - `std::env::current_exe()` - points into `/nix/store`, dies on garbage collection.
  - First `cy` on `PATH` whose canonical path equals the running binary's, else `current_exe`; `[workspace] cy` in the owner config overrides.
- **Choice**: the `PATH` lookup with the override; the workspace root likewise defaults per platform (`$XDG_RUNTIME_DIR` on Linux, `$TMPDIR` on macOS) and `[workspace] root` overrides it.
- **Rationale**: W-1 survives nix upgrade and GC through the profile symlink; an explicit root keeps tests and multi-home setups off the shared temporary directory.

## File / Module Layout

- `Cargo.toml` (modified) - new dependencies; dev: `trybuild`, `jsonwebtoken`.
- `nix/package.nix` (modified) - `cacert` in `nativeCheckInputs`, `SSL_CERT_FILE`, `git`/`openssl` for tests.
- `src/main.rs` (modified) - calls `cylinder::cli::main()`.
- `src/lib.rs` (modified) - module list.
- `src/cli.rs` (new) - clap definitions, dispatch, reaper/gc on non-hot commands, exit codes.
- `src/output.rs` (new) - `CyError`, `Outcome`, text/JSON rendering, redacted printing.
- `src/redact.rs` (new) - redactor registry, `Secret`, panic hook, `RLIMIT_CORE`.
- `src/clock.rs` (new) - `Clock`, `SystemClock`, durations parsing.
- `src/config.rs` (new) - owner config types, profiles, identity, loading with file:line errors.
- `src/fsutil.rs` (new) - private dirs, atomic writes, permission checks, lock helpers.
- `src/rootstore.rs` (new) - protected root files, JWT signing, sealing, passphrase hash.
- `src/policy.rs` (new) - built-in tables per role, grant-level escalation.
- `src/kernel/rules.rs`, `src/kernel/mod.rs` (modified) - `Requester`, role-filtered layers.
- `src/state.rs` (modified) - app tables, workspace root, roots.
- `src/grant/mod.rs` (new) - grant records, state machine, request/decide/issue/end/slide/reap.
- `src/grant/approve.rs` (new) - word codes, strong passphrase via `/dev/tty`.
- `src/github/mod.rs` (new) - `github-app` plugin and `GitHub` service; modes.
- `src/github/api.rs` (new) - REST client, JWT skew retry, rate limit, errors.
- `src/github/oauth.rs` (new) - device flow, refresh, manifest setup server.
- `src/cache.rs` (new) - per-grant token cache, mint coordination.
- `src/workspace.rs` (new) - layout, env, shim, hooks, compensator, stable `cy` path.
- `src/commands/mod.rs` (new) - live-grant check and the `pre-push` hook step.
- `src/commands/credential.rs` (new) - the git credential helper.
- `src/commands/gh.rs` (new) - the `gh` shim and `cy token`.
- `src/commands/run.rs` (new) - `cy run`.
- `src/app.rs`, `src/host.rs` (new) - the per-command context and the plugin host.
- `tests/support/{mod,fake_github}.rs` (new) - fake GitHub + git smart-HTTP server, the test box harness.
- `tests/{grants,policy,github,git,workspace,cache,cli_contract,source}.rs` (new), `tests/cli.rs` (unchanged; passes through the new CLI).
- `tests/ui/secret_debug.rs` (new) - compile-fail: `Secret` has no `Debug`.
- `README.md` (modified) - status, setup and grant usage, macOS caveats.

## Data & Migrations

- New tables in `cylinder.db`, created idempotently by `state::open`:
  - `app_meta(key TEXT PRIMARY KEY, value TEXT)` with `schema = 1`.
  - `grants(id TEXT PRIMARY KEY, subject, profile, requester, state, request TEXT, verdict, summary, code, quote, factor, fiber_id, lease_hash, created_at, decided_at, pending_until, issued_at, max_expires_at, last_used_at, end_on_exit INTEGER DEFAULT 0, ended_at)`.
  - `pushes(id INTEGER PRIMARY KEY, grant_id, local_ref, local_sha, remote_ref, at)`.
- Root store files under `state/root/`; token cache under `state/tokens/<grant>/`; run locks under `state/run/`.
- Migration: none needed (no deployed V1 state with these tables). A database whose `app_meta.schema` is newer than 1 is refused.
- Rollback: delete the tables (`DROP TABLE grants, pushes, app_meta`) and `state/root`, `state/tokens`, `state/run`; V1 tables are untouched.

## Build Steps

1. Foundations - `redact.rs`, `output.rs`, `clock.rs`, `fsutil.rs`, `config.rs`, `cli.rs`, `main.rs`: done when `cy doctor`/`cy gc` behave as in V1 through the new output layer and `tests/cli.rs` passes.
2. State and policy - `state.rs` tables, `kernel/rules.rs` requester, `policy.rs` tables: done when `tests/policy.rs` passes.
3. Root store - `rootstore.rs`: done when sealing, JWT signing and passphrase tests pass.
4. GitHub plugin - `github/*`: import, status, JWT skew retry, device login, refresh, installations/coverage, mint, revoke, manifest setup; done when `tests/github.rs` passes against the fake.
5. Grants - `grant/*` and `workspace.rs`, `cache.rs`: request/decide/pending/approve/resume/issue/end/slide; done when `tests/grants.rs` and `tests/cache.rs` pass.
6. Hot path and wrappers - `commands/*`: helper, shim, hooks, token, run, reaper; done when `tests/git.rs`, `tests/workspace.rs` pass.
7. CLI contract - snapshot, redaction, browser, token and rlimit tests in `tests/cli_contract.rs`; trybuild case.
8. Packaging and docs - `nix/package.nix`, README; done when `nix build` passes.
9. Live check against a real App (read-only, no refresh), recorded outside the repository.

## Test Plan

- `tests/policy.rs` - policy-tiers: strictest wins; orchestrator defaults; job defaults; multi-repository write; owner moves a capability to auto; malformed policy file located.
- `tests/grants.rs` - grants: auto request active; denied request; re-minted grant stays active, unused grant expires, maximum lifetime holds (fake clock); approved by another process then resumed; expired pending request; end revokes, wipes and audits; worker exit and `SIGKILL` end the grant; killed wrapper reaped; no gc on the hot path; policy-tiers: quote with/without code, strong without terminal, wrong passphrase, loose hash file.
- `tests/github.rs` - github-app: another box's App refused; non-allowlisted account and uncovered repository refused; import (status, nothing printed); manifest conversion; login once; clock ahead by 90 s; token type logged; downscoped body; rotation persisted first.
- `tests/cache.rs` - token-cache: 20 parallel gets → 1 mint; parallel refresh → 1 refresh; parallel gc disposes once.
- `tests/git.rs` - git-integration: no repository files touched; other host; two owners; revoked grant fails fast; three pushes / two mints; commit with `-m`; husky-style hook; repository without hooks; SHAs listed at end.
- `tests/workspace.rs` - workspace: layout and permissions; survives an upgrade; planted token absent; token overrides keyring; ambiguous call; PR attribution; broad gh login warning and separation warning.
- `tests/cli_contract.rs` - cli-contract: error shape; usage error; strong request without terminal; planted secret on stdout and stderr (error path and panic path); non-terminal open; direct `cy token`; core dumps off. `tests/ui/secret_debug.rs` - `Secret` has no `Debug`.
- `tests/source.rs` - G-1 (no owner names in `src/`) and L-7 (no sleep/interval/timer in the grant, cache, workspace and command modules).
- Manual: live read-only check with the real App (import, status, doctor, user-mode grant, `git ls-remote` and `gh api user` through the workspace, app-bot mint + revoke); the owner's H-2 click-through is not run (App already exists).

## Verification

- `cargo fmt --check` - no diff.
- `cargo clippy --all-targets -- -D warnings` - no warnings.
- `cargo test` - all tests pass (live checks are not part of it).
- `npx -y @fission-ai/openspec@1.14.3 validate github-slice --strict` - valid.
- `nix build` - builds `cy` and runs the test suite in the sandbox.
- Live check log, kept outside the repository, shows each step's result with no secret values.
