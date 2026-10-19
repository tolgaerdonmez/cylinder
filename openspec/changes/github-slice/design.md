# Design

## Context

See proposal.md - Why.
V1 left the root crate with a kernel skeleton (capability parsing, rule layers, `decide`, approval checks, the replacement guard) and `cylinder-core` with the durable journal, audit and runtime.
Constraints: no daemon, every `cy` call is a short-lived process, `cy git-credential get` is on the hot path of every push, macOS v1 has no separation between agents and cylinder state (K-4), and an owner may already have a GitHub App, so setup must also accept imported credentials.

## Goals / Non-Goals

**Goals:**

- One end-to-end path: orchestrator grants → worker pushes and opens a PR as the developer via the box App → grant ends on worker exit.
- Everything a grant acquires is a durable effect, so any later process can undo it.
- No secret ever appears in an environment, an argv, an audit record or any `cy` output.

**Non-Goals:**

- Real privilege separation (V6); on macOS tiers and role checks are advisory and say so.
- The project policy layer, resolved-commit reads and acceptance (V4); secrets (V5); `cy panic` and box management (V6).
- Branch-protection reporting (H-7) and rate-limit buckets per installation in user mode.

## Approach

```
cy (main → cli)
 ├─ output        typed results, CyError {code,message,hint}, exit codes, --json; all printing via redact
 ├─ redact        process-wide secret registry; Secret type (no Debug/Display, zeroized)
 ├─ config        owner cylinder.toml (box, identity, profiles, [kernel], [plugins.*]) + policy.toml
 ├─ host          builds the runtime per command: kernel guard, journal + rootstore services,
 │                first-party plugins (policy-layers, github-app, workspace-fs) unless disabled
 ├─ policy        built-in tables per requester role; grant-level rules (multi-repo write, max_ttl)
 ├─ grant         grants table + journal fiber per active grant; request → decide → pending/issue;
 │                approve (word code / strong passphrase), resume, end, slide, reaper for dead runners
 ├─ rootstore     protected files under state/root: App key (signs JWTs), user token, box seal key,
 │                passphrase hash; atomic writes; no raw export
 ├─ github        plugin providing the `github` service: API client (JWT, skew retry), import,
 │                manifest setup, device login, refresh, installation lookup/coverage, mint, revoke
 ├─ cache         per-grant token cache (flock + atomic rename) and the box-wide refresh lock
 ├─ workspace     plugin providing the `workspace` service: layout, env, gh shim, hooks; compensator
 └─ commands      git-credential, gh-shim, git-hook, token, run
```

- **Grant = durable fiber.** An active grant is a journal fiber of kind `grant` whose record holds the grant id, subject, repositories, mode, box and lifetimes; its expiry is the sliding idle deadline capped by `max_ttl`. The `grants` table holds the request record and its state machine (`pending → approved → active → ended | expired`, `denied`). Issuing journals one effect per resource: the workspace (and token cache) removal, and in `app-bot` mode one revocation per minted installation token. `cy grant end`, `cy gc` (expiry) and rollback all dispose the fiber through the V1 journal, so they work from any process.
- **Decision.** `grant` asks the V1 kernel for each capability with the requester's role (orchestrator, or job when the request carries a valid lease); the kernel floor comes from the built-in table for that role and the owner layer. The grant verdict is the strictest capability verdict raised by grant-level rules. `word` produces a code; `strong` waits for `cy approve` at a terminal.
- **Tokens.** The helper and the shim call one function: load grant → check live and covered → read the per-grant cache → if fewer than 10 minutes remain, take the grant's lock, re-read, and mint (user mode: copy of the box user token, refreshed under the box lock when needed; `app-bot`: a downscoped installation token, journaled before use) → write atomically → slide the grant. The mint path is the only one that writes the database; the cached path only reads.
- **Workspace.** Built at issue time from the grant: `env` (sh-sourceable), `bin/gh` (execs `cy gh-shim --grant <id>`), `hooks/*` (one wrapper per git hook name: the cylinder step for `prepare-commit-msg`/`pre-push`, then the repository's own hook), `lease` (random; its hash is stored with the grant). `cy run` computes the same environment from the grant, never from the file, and prepends `bin/` to `PATH`.
- **Lifecycle cleanup.** `cy run --end-on-exit` holds an exclusive `flock` on `state/run/<grant>.lock` while the worker runs and ends the grant when `wait` returns. A wrapper killed before it ends the grant releases its lock with the process; every non-hot `cy` command first runs a reaper that ends grants marked `end_on_exit` whose lock it can take, then `journal.gc`. Boot-time `cy gc` is the same code.
- **Redaction.** Every `Secret` registers its value with a process-wide redactor when created; `output` scrubs every string before writing to stdout or stderr, and a panic hook prints a scrubbed message.

## Design Decisions

- **User-mode tokens are copied per grant, not served raw from the root store.** Alternative: the helper returns the box user token directly. Copying it into the grant's cache with a lifetime of at most one hour makes "mint" a per-grant event, so the sliding lifetime (L-2), the one-mint-per-grant rule (L-10) and the audit trail work the same in both modes; the refresh still happens once per box.
- **The grant record lives in two places.** Alternative: only the journal fiber. Pending and denied grants have no resources and no fiber, and the request record must survive approval by another process (L-11); the fiber is opened only when the grant issues, so expiry and disposal stay journal-owned.
- **A dead `cy run` is detected by an advisory lock, not a pid.** Alternatives: storing the pid (reuse), polling (forbidden by L-7). The kernel releases a `flock` when its holder dies, so "can I take the lock?" is an exact liveness test at the moment of the next call.
- **Requester role from the lease.** Alternative: separate orchestrator credentials (P-7, later). A job's environment carries its lease; a request presenting a lease that matches an active grant is a job request. On macOS this is cooperative only, as K-4 states.
- **The GitHub base URLs are configuration.** Tests point the plugin, the helper's host scope and the shim at local fake servers through the owner config, with no test-only code path in the binary.
- **Installation tokens are sealed with a root-store box key** (ChaCha20-Poly1305) before they are journaled. The box age identity arrives with V5; the journal row never holds a usable token in clear.

## Risks / Trade-offs

- [In user mode the token is the box's user token: ending a grant cannot revoke it at GitHub without breaking every other grant on the box] → per-job narrowing is enforced by the helper and the shim; the token's 8-hour life and the App's selected-repository installation bound the exposure; `app-bot` mode remains available for strict revocation.
- [macOS: any same-user process can read the root store, the cache and the database, and forge the passphrase hash] → stated in `cy doctor` (`separation: none`) and on every grant result; Mac separation is a follow-up (Q1).
- [`word` approval is only as honest as the orchestrator relaying the quote] → documented; the code binds the quote to one request so stale or generic "yes" answers cannot approve another.
- [Device flow polls GitHub while the owner enters the code] → that wait is the OAuth protocol, bounded by the code's lifetime, and is not part of any cleanup path.
- [A wrapper hook for every git hook name adds a shell start per hook] → the wrapper only `exec`s when the repository has that hook; `fsmonitor-watchman` is left out.
