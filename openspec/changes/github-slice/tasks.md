# Tasks

## 1. Foundations

- [x] 1.1 Add `redact.rs` (redactor, `Secret`, panic hook, `RLIMIT_CORE`), `output.rs` (`CyError`, `Outcome`, rendering), `clock.rs`, `fsutil.rs`, `config.rs`; verify unit tests for redaction, duration parsing and atomic writes pass
- [x] 1.2 Move the CLI into `cli.rs` with a global `--json`, exit codes 0/1/2/3/4 and the non-hot reaper hook; verify `tests/cli.rs` passes unchanged in behaviour

## 2. State and policy

- [x] 2.1 Add the app tables and schema version to `state.rs`; verify a newer app schema is refused
- [x] 2.2 Add `Requester` to kernel rules and the built-in tables plus grant-level escalation in `policy.rs`; verify `tests/policy.rs` passes

## 3. Root store

- [x] 3.1 Implement `rootstore.rs` (protected files, JWT signing, sealing, passphrase hash and permission checks); verify its unit tests pass

## 4. GitHub plugin

- [x] 4.1 Implement the fake GitHub + git smart-HTTP server in `tests/support`; verify a smoke test serves an API route and a clone
- [x] 4.2 Implement `github/api.rs` (JWT skew retry, installations, coverage, mint, revoke, user, PR body/labels) and `github/mod.rs` (plugin, modes, allowlist, box check); verify the skew, downscope, allowlist and box tests in `tests/github.rs` pass
- [x] 4.3 Implement `cy github import|status|login|setup` and refresh in `github/oauth.rs`; verify import, login-once, manifest conversion and rotation tests pass

## 5. Grants, cache and workspace

- [x] 5.1 Implement `workspace.rs` (layout, env, shim, hooks, stable `cy` path, compensator); verify layout, permission and upgrade tests in `tests/workspace.rs` pass
- [x] 5.2 Implement `cache.rs` (per-grant cache, locks, mint coordination, slide); verify `tests/cache.rs` passes
- [x] 5.3 Implement `grant/*` (request, decide, pending, approve, resume, issue, end, reap) and the `grant`, `approve`, `passphrase` commands; verify `tests/grants.rs` passes

## 6. Hot path and wrappers

- [x] 6.1 Implement `git-credential`, `git-hook`, `gh-shim`, `token` and `run`; verify `tests/git.rs` and the shim tests in `tests/workspace.rs` pass
- [x] 6.2 Extend `cy doctor` (GitHub section, separation and broad `gh` warnings) and `cy gc` (grant reconciliation); verify the doctor tests pass

## 7. CLI contract and source checks

- [x] 7.1 Add `tests/cli_contract.rs`, `tests/ui/secret_debug.rs` and `tests/source.rs`; verify they pass

## 8. Packaging and docs

- [x] 8.1 Update `nix/package.nix` and README (setup, import, grants, macOS caveats, `word` against a compromised orchestrator); verify `nix build` succeeds

## 9. Integration checks

- [x] 9.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and `openspec validate github-slice --strict`; verify all pass
- [x] 9.2 Run the live read-only check against the real App and record the results outside the repository; verify every step succeeds and the log has no secret values
