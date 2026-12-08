# Design

## Context

See proposal.md - Why.
V1 to V9 give `cy` grants with workspaces, a per-box root store (`state/root/`, `0600` files), a token cache shared by the credential helper and the `gh` shim, the owner's `strong` passphrase factor, per-box age identities with `cy box add/remove` by recipient, an owner signing key for secret manifests, and the `github-app` plugin with the manifest and device flows for the box `cy` runs on.
All of it runs as the user that runs `cy`, and every directory comes from environment variables.
The requirements fix the privileged interface (K-3a): one entry point, no arguments, JSON on stdin, fixed paths, a sudo rule with no wildcards and no `SETENV`.

## Goals / Non-Goals

**Goals:**

- On a NixOS box, a worker subprocess cannot read root material or write the state database, and still re-mints transparently.
- The owner provisions, rotates and removes a headless box from their own machine over SSH; the box's key passes once through SSH stdin and is kept nowhere else.
- Each box grants, renews and ends on its own.

**Non-Goals:**

- Separating the orchestrator from its jobs when both run as the same Unix user (they stay cooperative with each other; both are kept out of root material).
- Routing every `cy` command through `cy-priv` (secrets owner commands, `k8s`, `ssh-keys`, `plugin`, `policy status|check` stay unavailable on a privileged box for now).
- Installation suspension and `cy panic` on the owner's machine (L-8); deleting Apps or keys at GitHub (owner clicks).
- Non-NixOS Linux installs (N-7 documents them out of scope).

## Approach

```
agent user (orchestrator / job)                  cylinder user
  cy grant / git-credential / gh shim / run ──>  sudo -n -u cylinder /run/current-system/sw/bin/cy-priv
     (privileged client: request JSON on stdin)        │ no args; env ignored but SUDO_UID; cwd = state
                                                        │ App over /etc/cylinder + /var/lib/cylinder
                                                        │ role check (orchestrators list / lease / passphrase / owner signature)
                                                        ▼
                                                  existing grant, cache, approve, maintain, secrets code
                                                  workspaces + run locks in /run/cylinder (agents group, read-only to jobs)

owner machine                                     box
  cy box add --ssh / github setup|login|rotate --ssh / box remove
     ──> boxes-ssh: ssh -T -o BatchMode=yes <host> -- sudo -n -u cylinder …/cy-priv
         stdin: {"op":"signed","body":<base64 body>,"signature":<hex>}   (owner signing key)
                                                  ──> verify (owner_key, box, ±10 min, fresh nonce)
                                                      receive: identity, App, user token, passphrase hash
                                                      rotate-key: GET /app with the new key, then store
                                                      panic: end every live grant
```

- **Process-wide privileged mode.** `cy-priv` enters privileged mode once, at start, with the fixed roots. From then on the state, config and workspace lookups return the fixed roots, `Config::identity` never asks git, the sops and git runners get a cleared environment and the fixed `PATH`, and `App::privileged` builds the command context. Nothing in the ordinary `cy` changes unless it detects a privileged box.
- **One request, typed per op.** The request is a tagged enum; after a generic scan rejects path-looking strings anywhere, serde parses it with unknown fields denied, then each field is checked by type (grant id, lease, owner, repository, project, subject, harness, duration, mode).
- **Reuse, not re-implement.** Every op calls the code the CLI already uses (`grant::request/resume/end/list`, `cache::token`, `approve::approve`, `grant::maintain`, the `secrets` service, `commands::policy::accept`) on an `App` over the fixed roots; the response is the same report (`outcome`, `data`, `text`) or structured error the CLI renders, so output and exit codes are identical on both paths.
- **Client mode.** `cy` checks for the privileged config before building its ordinary `App`. If present it maps the command to an op, sends it, and renders the response; it never creates a local state directory.
- **Box side of the SSH transport is `cy-priv` itself.** The remote command is the same sudo rule, so a headless box needs no other entry point; the owner's machine signs what it sends, which is the owner factor for those ops.

## Design Decisions

- **Roles by user list, lease and factor, not one token.** Alternatives: an orchestrator token file. On the devbox the orchestrator and its jobs share a Unix user, so any file the orchestrator can read a job can read too; a token would only look stronger. The user list names who may grant, the lease binds a job to its own grant, and owner operations need a factor the agents do not hold (the passphrase at a terminal, or the owner signing key). With a separate worker user the same list makes the split real.
- **`SUDO_UID` is the only environment read.** sudo sets it itself and, with no `SETENV`, the caller cannot override it; without sudo the real user id is used, and a user running `cy-priv` directly cannot open the `cylinder`-owned state anyway.
- **Signed requests instead of a remote terminal.** Alternatives: `ssh -t` and a passphrase prompt on the box. SSH stdin carries the key, so it cannot also be the terminal; signing with the owner key the owner already uses for manifests proves the owner and binds the request to one box and one moment.
- **The box generates its identity; the key only passes through.** The owner's machine receives the converted App from GitHub in memory, signs it into the request and drops it; it keeps only the App's public description for later login, rotation and removal.
- **Workspaces in `/run/cylinder` with a setgid agents group.** The job's `$XDG_RUNTIME_DIR` belongs to the job, so `cylinder` cannot create files there; a `cylinder`-owned tmpfs directory with a setgid agents group lets jobs read and execute their workspace and lock their run lock (a read-only open is enough for `flock`) without being able to change it.
- **Test hooks only in debug builds.** `CYLINDER_PRIV_TEST_ROOT` prefixes the fixed roots so the tests can run `cy-priv` without root; release builds compile it out, and the nix package runs the tests in a debug build so they still run there.

## Risks / Trade-offs

- [Orchestrator and jobs share one Unix user on the devbox] → a job can call orchestrator ops (cooperative only), but cannot read root material, the database or the token cache; `cy doctor` reports `separation: cylinder-user`; a separate worker user later makes the role split real without code changes.
- [Third-party plugins run as `cylinder` when an op needs them] → they come only from the `cylinder`-owned content-addressed store with pinned interpreters (V9); the plugin host is not changed here.
- [A signed request is valid for ten minutes] → each nonce is accepted once and the request names one box.
- [The VM test cannot run on the owner's Mac (no Linux builder)] → its evaluation is checked here; it runs on the devbox or any Linux builder with `nix build .#checks.x86_64-linux.linux-priv`.
- [Debug test hook in `cy-priv`] → compiled out of release builds; documented.
