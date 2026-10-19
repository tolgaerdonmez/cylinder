# Design

## Context

See proposal.md - Why.
V8 gives the trust model this change builds on: `cy plugin add <path>` validates the manifest, decides `cylinder:plugins/<name>#install` through the kernel, copies the tree into the read-only content-addressed store (`<state>/plugins/store/<hash>`) and pins source, version, tree hash, manifest hash and signature state in the owner config, which plugin-runtime §7.1d names as the lockfile.
The host verifies the stored tree against its pin before plugin code runs.
What V8 lacks: any source but a local directory, a way to rebuild the set elsewhere, a record of which pins this machine approved, and any hold on the interpreter a process plugin's command names.
V6 (`linux-priv-boxes`, not built) will introduce `/etc/cylinder`, the `cylinder` user and privileged state; this change must not depend on it.

## Goals / Non-Goals

**Goals:**

- One fetch path for every source that ends in a plain directory, so V8's candidate check, signature check, store and pin apply unchanged.
- No plugin or package code runs between "fetch" and the owner's approval; the only programs run are `git` and, for `cy plugin add` on a process plugin, the interpreter's `--version`.
- The owner config stays portable (no machine paths in it); what is machine-specific (approval, interpreter) lives in the machine's state.
- Tests never reach the internet.

**Non-Goals:**

- Dependency resolution for npm/PyPI packages: plugins ship their dependencies (bundled npm dependencies, vendored Python modules), as the samples and SDKs already do.
- The Linux `/etc/cylinder` lockfile and privileged approval records (V6 moves the owner config and state database there); `cy plugin outdated` and presets.
- Index signing: an index pins tree hashes; publisher signatures stay on the plugins (V8).

## Approach

```
cy plugin add/upgrade/sync/index/search                     (src/plugins/cli.rs)
   │
   ├─ sources: parse <source> → Source { Path | GitHub | Url | Npm | PyPi | Index }
   │     fetch(Source, Hosts) → Fetched { staging dir, plugin root, resolved }   (src/plugins/sources.rs)
   │       github: release API → asset archive, else `git clone --depth 1` → commit
   │       url / asset / npm tarball / wheel: HTTP get → digest check → archive::unpack
   │       index: index::resolve(name) → entry source + expected hash → fetch → compare
   │
   ├─ trust (V8): candidate(root) → manifest, tree hash, signature  → pin(...) store + owner config
   │     pin gains `resolved`                                          (src/plugins/trust.rs)
   │
   ├─ approvals: record(name, hash, interpreter, verdict) + audit in one tx (src/plugins/approvals.rs)
   │     trust::installed() loads a pin only with a matching record and passes its interpreter pin
   │
   └─ host (generic): Installed.interpreter → spawn the pinned path, check version, harden argv
                                                            (crates/cylinder-plugin-host/src/interpreter.rs)
```

`sync` walks the pins: present-or-fetched tree → verify against the pin → split into "approved here" (record hash and interpreter match) and "needs approval" → decide the latter in one session, check the strictest verdict once → store, record and audit the approved ones → report the rest with the exit code of the worst outcome.

Indexes are fetched into a staging directory on use (they are small text files) and read as `cylinder-index.toml`; nothing about an index is cached between runs.

## Design Decisions

### Fetch into a directory, then reuse V8 unchanged

- **Alternatives**: a fetcher per source that writes straight into the store; a package-manager install (`npm install`, `pip install --target`) into a staging directory.
- **Choice**: every source produces a staging directory and a plugin root; V8's `candidate` and `pin` take it from there.
- **Why**: one trust path (X-7 checks apply to every source), and the tree hash is computed over exactly what gets stored.

### Our own minimal registry clients instead of npm and pip

- **Alternatives**: run `npm install --ignore-scripts` / `pip install --only-binary=:all:`; fetch the single package ourselves.
- **Choice**: fetch the package's tarball or wheel from the registry's JSON API, check the published digest, unpack it; refuse unbundled dependencies and sdists.
- **Why**: X-8 forbids lifecycle scripts and sdist builds; with no package manager in the path nothing can run, no resolver can pick a different tree on another machine (so `sync` reproduces), and no npm or pip is needed on the box.

### Approval records in the state database, not the owner config

- **Alternatives**: trust the owner config's pins (V8); an `approved = true` flag in the owner config; a record in the state database.
- **Choice**: a `plugin_approvals` row per plugin in the cylinder database, written with the audit record.
- **Why**: the owner config travels between machines and an agent may edit it, so a pin there cannot prove approval (X-8 "an agent-added pin is not installed by sync"); the state database is the machine's own and is what V6 puts under the `cylinder` user. The same row holds the interpreter pin, which is machine-specific.

### Interpreter pinned per machine, version checked at start

- **Alternatives**: pin the interpreter's file hash (60 MB for Bun, and misses a shared library change); pin only the path; pin path and `--version` output.
- **Choice**: resolved path for every `PATH` program, plus the first line of `--version` for Python, Bun, Node and Deno; the host runs the recorded path and compares the version before each start.
- **Why**: a `PATH` shim cannot take over (the recorded path runs), an in-place upgrade is caught (version), and the cost is one `--version` per plugin start, off the `cy git-credential get` path (N-1).

### Hardening flags enforced by the host

- **Alternatives**: reject manifests whose command lacks `-I` / `--no-install`; add them at spawn.
- **Choice**: add them at spawn.
- **Why**: X-8 makes them a property of how cylinder runs plugins, not of how authors write manifests; adding is harmless when present.

### Mirrors through owner config, not environment variables

- **Alternatives**: `CYLINDER_*_URL` environment variables; `[sources]` in the owner config.
- **Choice**: `[sources] github, github_api, npm, pypi`.
- **Why**: environment is the agent's to set; the owner config is the owner's file, and a mirror there is visible in review. Tests use it to point at local fixtures.

## Risks / Trade-offs

- [A tag is moved upstream] → `sync` fetches the resolved commit and the tree hash still decides; a moved tag only matters for a new `add`/`upgrade`, which shows the manifest and needs approval.
- [GitHub API rate limit (60 requests per hour unauthenticated)] → one API call per `github:` add, upgrade or sync of an unresolved source; the error names the limit. A token-backed client can come with V2's github plugin.
- [A package needs dependencies] → refused with the names; the author bundles them. Documented in the README.
- [Interpreter upgraded by nix] → the plugin stops starting with a clear error; `cy plugin sync` (or `upgrade`) re-approves it under the install tier.
- [macOS same-UID writes to the state database] → as with the rest of macOS v1 (K-4), approval records are advisory there; V6 makes them privileged on Linux.
- [Existing V8 installs have no approval record] → they stop loading until `cy plugin sync` approves them once; V8 has not shipped, so no migration is written.
