# Design

## Context

See proposal.md - Why.
V5 (`secrets-sops`) built the `secrets` service: given a project and granted `secret:` capabilities it verifies the owner-signed manifest on the default branch and extracts each granted key alone into a `secrets::Value` (zeroized, no `Debug`/`Display`/`Serialize`).
V2 built grants and `cy run`: a grant is a journal fiber whose `cylinder.grant-files` effect removes the grant's workspace, token cache and run lock when it ends or expires; `cy run` holds the grant's run lock while its child runs, so at most one `cy run` uses a grant at a time.
The only missing piece is the hand-over from the service to the child.

## Goals / Non-Goals

**Goals:**

- A job started with `cy run` gets its granted keys with no owner interaction and no password manager.
- Values exist outside cylinder's memory only in the child's environment or in `0400` files that live while the job runs.
- No new root material and no new journal effect kind: cleanup rides on the grant's existing workspace removal.

**Non-Goals:**

- Hiding a job's environment or files from other processes of the same user (macOS has no separation; on Linux V6's `cy-priv` provides it).
- Delivering secrets to a shell that sourced the workspace `env` file without `cy run` (that file stays free of secrets).
- Choosing a subset of a grant's keys per command; a grant is the unit of permission.

## Approach

```
cy run --grant g -- cmd
  live grant? run lock? ──no──> refuse (unchanged)
  grant secret refs (from its capabilities)
    none ──> spawn as today
    some ──> Host::start ─> secrets.read(project, caps) per project
             ─ any error ─> exit 1, nothing written, cmd not started
             ─> rm -rf <ws>/secrets; mkdir 0700 (tmpfs check on Linux)
             ─> file keys:  <ws>/secrets/<owner>/<repo>/<file>/<key>  (0400, create_new)
             ─> env keys:   child env NAME=value  (from the grant's recorded secret_env)
             ─> audit grant.secrets.delivered (names, how, commit)
             ─> spawn with CYLINDER_SECRETS_DIR (when files were written)
  child exits ─> rm -rf <ws>/secrets ─> (end-on-exit: end grant, which removes <ws>)
```

- **Where the keys come from.** The grant's canonical capabilities, parsed with `SecretRef::from_capability`; grouped by project and read through `host.secrets()`. The service already ignores other providers and projects and never runs `op`.
- **Where files go.** `<workspace>/<grant>/secrets`. The workspace root is already `$XDG_RUNTIME_DIR/cylinder` on Linux (`tmpfs`, gone at reboot) and `$TMPDIR/cylinder` on macOS, the directory is `0700`, and the `cylinder.grant-files` compensator already removes the whole workspace when the grant ends, expires or is rolled back.
- **How variables are chosen.** The profile's `secret_env` table, copied into the grant request when the grant is requested, so the delivery shape is fixed with the grant and visible in `cy grant show`.
- **Secrets-only grants.** `issue` asks the `github` service for installations only when the grant names repositories; with none it never touches GitHub, so a box without an App can still issue deploy-job grants.

## Design Decisions

- **Files by default, variables on request.** Alternatives: variables only; files only. Files keep values out of every process's environment (inherited by every grandchild, readable through `/proc/<pid>/environ` and `ps eww` by the same user) and suit keys tools read from a path (`SOPS_AGE_KEY_FILE`); many tools only read a variable (`OPENAI_API_KEY`), so the profile can name one per key.
- **Per-run directory, removed at exit.** Alternatives: create at grant issue and keep until the grant ends. The secret then exists only while a command that needs it runs; a fresh read per run also picks up rotated values on the default branch. The grant's workspace removal is the backstop when the wrapper is killed.
- **Refuse disk on Linux.** Alternatives: warn; fall back to `/dev/shm`. A fallback outside the workspace would need its own cleanup effect and could outlive the grant; refusing keeps one cleanup path and the owner can point the workspace root at a `tmpfs`. macOS has no `tmpfs` for unprivileged users; there the directory is in `$TMPDIR` and the limit is documented with the rest of the macOS limits.
- **Fix the agent tier pattern.** Alternatives: leave `secret:agent/*#read`; teach the rule matcher path segments. `*` matches any run of characters, so `secret:*/*/agent/*#read` matches the real shape `<owner>/<repo>/agent/<key>`; the more specific `secret:*/*/*/agent/*#read` keeps a deeper `…/x/agent/…` file at `word`. No matcher change is needed.
- **Names checked against what cylinder relies on.** A secret variable must not be able to replace `PATH`, the git configuration, the gh shim's environment or the dynamic loader, or a job could be redirected by a value it was only meant to read.

## Risks / Trade-offs

- [Environment variables are visible to same-user processes and inherited by every descendant] → files are the default; variables are opt-in per key and documented.
- [`std::process::Command` copies variable values into memory cylinder cannot zeroize] → the copy lives in the short-lived wrapper; the `secrets::Value` itself is zeroized when dropped.
- [A wrapper killed with SIGKILL leaves the directory until the grant ends] → the next `cy run` wipes it first, `cy run --end-on-exit` grants are reaped by `cy gc`, and every grant has an idle and a maximum lifetime.
- [On macOS the directory is on disk] → same advisory status as the rest of the Mac setup (`separation: none`); on Linux it is `tmpfs` or refused.
