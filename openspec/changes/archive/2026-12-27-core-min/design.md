# Design

## Context

See proposal.md - Why.
The repository holds only a `cy` skeleton (clap, no commands).
The design sources are the cylinder requirements v3 (X-1, L-5, A-1, P-11, N-6, build order §17) and the plugin-runtime design (Cordis-style runtime, durable effects, thin kernel).
Constraints that shape the approach: safe Rust only (`unsafe_code = "forbid"`), clippy pedantic, no daemon (every `cy` call is a short-lived process), and on Linux a later phase moves the state database under a dedicated user, so the journal must not trust its own rows.

## Goals / Non-Goals

**Goals:**

- A runtime generic enough to be extracted later (no cylinder types in `cylinder-core`).
- One durable mechanism for "undo later, from another process": the journal.
- Audit that cannot be skipped by a plugin or by a failing write.
- A kernel skeleton whose invariants later phases fill in, not re-architect.

**Non-Goals:**

- Grants, providers, GitHub, sops, root material, workspaces, approval factors (V2+).
- The full policy model: default tables (P-2), project policy from a resolved commit and acceptance (P-4, P-5), the full capability grammar and prompt rules (P-10).
- The plugin protocol and process plugins (V8); `emit` across a process boundary.
- Linux privilege separation (V6).
- Encrypting stored handles to the box identity (L-5's token rows): the handle is opaque to the journal; the GitHub phase seals it before committing it.

## Approach

```
cylinder (bin `cy` + lib)            kernel: verdicts, capability parser, rule layers,
  ├─ kernel::policy                  decide() = max(floor, policy waterfall), factor check,
  ├─ kernel::guard                   policy/approvals provide guard, account allowlist
  ├─ state (open DB, roots)          `cy gc`, `cy doctor`
  └─ main (clap)
        │ uses
cylinder-core (generic)
  ├─ registry + scopes               typed ServiceKey<T>, isolate()
  ├─ fiber + plugin + inject         Pending → Loading → Active → Unloading → Disposed | Failed
  ├─ effect                          in-memory disposers, reverse + sequential + once
  ├─ event                           Event { Mode }, five dispatchers, listener snapshots
  ├─ config                          TOML layers, merge, typed validation, file:line errors
  ├─ store (SQLite)                  one connection, WAL, busy_timeout, transactions
  │    ├─ journal                    durable fibers + two-phase effects, compensators, gc, report
  │    └─ audit                      hash chain appended inside the same transaction
  └─ path                            fixed roots + validated relative names
cylinder-core-macros                 #[derive(Inject)]
```

- **Runtime.** A `Runtime` owns an arena of scopes and fibers behind one mutex that is never held across an `await`. A `Ctx` is a cheap handle `(runtime, scope, fiber)`. Loading a plugin creates a fiber in the caller's scope; a single settle loop starts every pending fiber whose required services resolve, one at a time, until nothing changes. Providing a service, registering a listener and loading a child plugin each push a disposer onto the calling fiber. Removing a service unloads every active fiber that resolved it, which returns them to pending.
- **Events.** An event type implements `Event` with an associated `Mode` type; each dispatcher and listener registration is bounded on `Event<Mode = …>`, so a type can have only one mode and a mismatch is a type error. Listener lists are copy-on-write `Arc` slices.
- **Config.** Layers are parsed twice: into values for merging and into a span-preserving table for error locations. The merged table for each enabled plugin is deserialized into the plugin's config type with path tracking; on failure the highest-precedence layer that defines the failing path supplies the file and line.
- **Store, journal and audit.** One SQLite database holds three tables: fibers, effects, audit. Every journal transition is one transaction that also appends its audit record; host code uses the same transaction API to record its own operations. Effects carry a state (`intent → open → disposing → disposed`, or `failed`), a claim lease for the process working on them, an owner tag, a kind and version, a payload and an optional handle. Compensators are registered per kind in a process-local registry (as effects of the registering plugin, so unloading removes only the handler, never rows). Disposal and garbage collection claim one row at a time with a conditional update, call the compensator outside the transaction, then finish the row in a second transaction.
- **Kernel.** The kernel is host code in the `cylinder` crate, not a plugin. It installs a provide guard on the runtime before any plugin loads and wraps every policy decision: parse capability → allowlist → floor from rule layers → dispatch the `policy/decide` waterfall with the floor as the innermost default → `max(floor, result)`. Plugins only receive `Ctx`, which cannot remove the guard or change the floor.

## Design Decisions

- **Journal and audit live in `cylinder-core`, not in plugins.** Alternatives: first-party `store-sqlite`/`audit-sqlite` plugins (plugin-runtime §6.1). The requirements make them kernel (A-1: "audit is a kernel sink, not an event listener"; §7.1c: the journal is non-replaceable), and both are generic (no grant types), so they belong in the core next to the effects they make durable.
- **Kernel invariants are host code wrapping dispatch, not a privileged listener.** Alternative: an outermost waterfall listener that clamps the result. A listener can be pre-empted by a `prepend` listener; wrapping the dispatch cannot.
- **Garbage collection uses claim leases, not process liveness.** Alternatives: checking the writer's pid, or an advisory lock per process. A pid can be reused and a lock file adds a second store; a lease in the row is atomic with the claim, works across boxes sharing nothing, and is not a timer (gc is run by lifecycle events, L-7).
- **Compensators never take targets from payloads.** They receive the fiber record and the host's fixed roots, and payload strings that look like paths or expansions are refused before they are seen. Alternative: per-kind validation only. The generic check catches a forgotten field in any future kind; per-kind validation still applies on top through the typed payload.
- **Dependency waiting is driven by an explicit settle loop.** Alternative: spawning a task per pending plugin. The loop is deterministic, needs no multi-threaded runtime and gives reproducible diagnostics, which matters for a short-lived CLI and for tests.
- **Workspace keeps the root package.** Alternative: move `cy` into `crates/cylinder`. Keeping the root package leaves `cargo run -- --help` and the documented commands unchanged; `default-members` makes `cargo test` and `cargo clippy` cover every crate.

## Risks / Trade-offs

- [macOS same-UID processes can rewrite the database, including the audit chain] → documented as accident-evident only on macOS (K-4, A-3). On Linux the privileged user (V6) owns the database, so other users cannot write it. Rows are not signed: the key would belong to the same user as the database and protect nothing more.
- [A crashed intent whose side effect already happened is compensated without a handle] → compensators must be idempotent and must work from the fiber record and fixed roots; the GitHub token kind additionally relies on the 1-hour token expiry.
- [The generic "no path-like strings" payload check may reject a legitimate value] → kinds model such values as validated names, not paths; the check is part of the journal contract and documented on the payload trait.
- [A long-running side effect could outlive its intent lease and be compensated by a concurrent gc] → the lease defaults to 15 minutes and the holder can renew it; gc never touches a row whose lease is live.
- [Nix toolchain mismatch: nixpkgs ships an older rustc than the pinned 1.99.1] → the flake builds with the pinned toolchain through `rust-overlay` reading `rust-toolchain.toml`.

## N-6 build spike results

Run 2026-10-19 with `flake.nix` (nixpkgs-unstable + rust-overlay, toolchain from `rust-toolchain.toml` = rustc 1.99.1; nixpkgs' own rustc is 1.98.1, below `rust-version`, which is why the flake uses rust-overlay).
The spike tree is this change plus `reqwest = "0.13"` (default rustls + aws-lc-rs) and `jsonwebtoken = { version = "11", features = ["aws_lc_rs"] }` in the `cylinder` crate and a test that signs and verifies an HS256 JWT and builds a `reqwest::Client`; it ran in a scratch copy and is not committed.

| Tree | Platform | Command | Outcome |
|---|---|---|---|
| this change | aarch64-darwin (Mac) | `nix build .#default` | pass; whole workspace test suite ran in the sandbox, including the trybuild compile-fail cases; `cy --version` prints `cy 0.1.0` |
| this change | x86_64-linux (devbox, nix 2.34.8) | `nix build path:<copy>#default` | pass; same test suite; `cy --version` prints `cy 0.1.0` |
| spike | aarch64-darwin | `nix build .#default` | pass; aws-lc-sys builds; JWT and reqwest tests pass |
| spike | x86_64-linux | `nix build path:<copy>#default` | first run: compile and link pass, JWT test passes, the reqwest test fails with `No CA certificates were loaded from the system` (the Linux build sandbox has no CA store for rustls' platform verifier); with `nativeCheckInputs = [ cacert ]` and `SSL_CERT_FILE` set in the package: pass |

Consequence for V2: when `reqwest` is added, `nix/package.nix` gains `cacert` in `nativeCheckInputs` and `SSL_CERT_FILE` for the check phase (runtime on NixOS and macOS uses the system store).
Logs were kept outside the repository.
