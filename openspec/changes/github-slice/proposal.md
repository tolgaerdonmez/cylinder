# Proposal

## Why

Agents still push, sign and open pull requests through the owner's personal credentials.
Phase V1 built the runtime, the durable journal, audit and the kernel skeleton; nothing yet gives a job its own narrow, short-lived GitHub identity.
This is phase V2 `github-slice` of the build order (requirements v3 §17): the thin vertical slice that lets an orchestrator grant a worker GitHub access through the box's own GitHub App, with the work shown as the developer and the acting agent named on every commit and pull request.
It covers H-1–H-4, H-8–H-10, L-1–L-4, L-7, L-10, L-11, P-1, P-2, P-8, P-9, W-1–W-3 and C-1–C-3, C-5, C-6 (C-4, `cy axi`, is phase V10 by its own text).

## What Changes

- **Grants.** `cy grant <subject> --profile P --repo owner/name…` returns a structured `active`, `pending` or `denied` result. A grant is a durable journal fiber with a sliding idle lifetime capped by a maximum lifetime. Pending grants are persisted request records that `cy approve` (another process) advances and `cy grant resume` issues. `cy grant end` revokes, wipes and audits. `cy run --grant <id> --end-on-exit -- <cmd>` ends the grant when the worker exits; a killed wrapper is reaped by the next non-hot `cy` call or the boot-time `cy gc`. No timer or polling loop drives cleanup.
- **Policy tiers.** Built-in default tables for the orchestrator and job requester roles (`auto`, `word`, `strong`, `deny`), an owner rule layer (`policy.toml`), grant-level escalation for multi-repo writes and lifetimes past the policy maximum, `word` approvals bound to a cylinder-generated code that the relayed quote must contain, and `strong` approvals verified against an argon2 passphrase hash read from `/dev/tty`.
- **GitHub App plugin (`github-app`).** One App per box. `cy github import` stores an existing App's credentials (App key, metadata, device-flow user token) in the box's root store (protected files in v1). `cy github setup` runs the manifest flow without launching a browser; `cy github login` runs the device flow once per box. JWTs are signed inside the root store, with one retry on a clock-skew error using GitHub's `Date` header. Default mode `user` (dual identity) serves the box App's user access token, refreshed under a lock with the rotated refresh token persisted atomically before use; mode `app-bot` mints installation tokens downscoped to the grant's repositories and permissions and revokes them at grant end. Only allowlisted numeric account ids and covered repositories are served.
- **Git and `gh` integration.** Each grant gets a 0700 workspace with an `env` file (paths and settings only, no secret values), a `gh` shim and git hooks. Git is configured only through `GIT_CONFIG_*` environment entries: a credential helper scoped to the configured GitHub host with `useHttpPath`, the developer's identity with the agent in the author name, ssh signing with the box's agent key, and a hooks directory whose `prepare-commit-msg` adds an `Agent:` trailer and whose hooks chain to the repository's own hooks. Pushed SHAs are recorded and audited at grant end. The `gh` shim runs the real `gh` with the grant's token, refuses ambiguous multi-account calls and, after `gh pr create`/`gh pr edit`, adds an `Agent:` footer and an `agent:<job>` label.
- **Token cache.** The helper and the shim share one per-grant cache written under `flock` with atomic rename; at most one mint per grant is in flight, and at most one user-token refresh per box.
- **CLI contract.** Typed results rendered as text or `--json`; errors with a stable code, message and hint; exit codes 0 ok, 1 error, 2 usage, 3 pending approval, 4 denied. Orchestrator and job paths never prompt. Every byte `cy` writes to stdout or stderr passes through a redactor that knows every secret the process handled. No command launches a browser unless stdin is a TTY and `--open` is given. `cy token` answers only the shim; secret values use a type with no `Debug`/`Display`; token-handling processes set `RLIMIT_CORE=0`.
- `cy doctor` gains the GitHub section (clock skew, rate limit, App and user-token status), the macOS `separation: none` warning and the broad `gh` login warning.

## Capabilities

### New Capabilities

- `grants`: grant requests, results, lifetimes, pending approval records, ending, lifecycle-driven cleanup (L-1, L-2, L-4, L-7, L-11).
- `policy-tiers`: verdict tiers, default tables per requester role, the owner layer, code-bound `word` and passphrase `strong` approvals (P-1, P-2, P-8, P-9).
- `github-app`: per-box App identity, import, setup, device-flow login, JWT signing and clock skew, user and installation tokens, downscoping, allowlist and coverage, revocation (H-1, H-2, H-3, H-8, H-9).
- `git-integration`: the credential helper, environment-only git configuration, re-minting, agent attribution on commits, hook chaining, pushed-SHA audit (H-4, H-10, L-3).
- `workspace`: grant workspaces, secret-free environment, the `gh` shim and pull-request attribution (W-1, W-2, W-3, H-10).
- `token-cache`: the shared, locked, atomically written token cache and refresh-token rotation (L-10).
- `cli-contract`: typed output, error codes, exit codes, no prompts, redaction, browser and token rules (C-1, C-2, C-3, C-5, C-6).

### Modified Capabilities

None - `openspec/specs/` is still empty (V1 `core-min` is not archived); this change adds requester-aware rule matching on top of V1's kernel without changing its requirements.

## Impact

- Code: new modules in the root crate (`cli`, `output`, `redact`, `config`, `rootstore`, `grant`, `policy`, `github`, `workspace`, `cache`, commands); `src/main.rs` becomes a thin entry point; `src/kernel/rules.rs` gains an optional requester on rules. `cylinder-core` is unchanged.
- Dependencies (root crate): `reqwest` (rustls), `jsonwebtoken` (aws-lc-rs), `argon2`, `chacha20poly1305`, `getrandom`, `zeroize`, `jiff`, `rustix`; `tokio` gains `process`, `time`, `net`, `io-util`, `fs`. `nix/package.nix` gains `cacert` for the check phase (V1 spike finding).
- State on disk: new tables in the existing SQLite database (`grants`, `pushes`, app schema version), a `root/` directory of protected files, a `tokens/` cache directory, per-grant workspaces under `$TMPDIR` (macOS) or `$XDG_RUNTIME_DIR` (Linux).
- External systems: GitHub REST API and OAuth endpoints (configurable base URLs for tests), the system `git` and `gh`.
- Out of scope: project policy layer and resolved-commit reads (V4), sops secrets (V5), Linux privilege separation, box add/remove and rotation (V6), `cy panic`, kubeconfig, protocol plugins, `cy axi` (C-4), branch-protection reporting (H-7) and per-grant partial-failure guarantees beyond rollback of what this slice issues.
