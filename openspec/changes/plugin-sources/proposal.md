# Proposal

## Why

The owner wants plugins installed from a link and carried to a new machine: set up a new computer and bring the same plugins along (plugin-runtime §7.1d, requirements v3 X-8).
V8 (`plugin-protocol`) installs only from a local directory, so a plugin cannot come from GitHub, a release archive, npm or PyPI, and nothing rebuilds an owner's plugin set on a fresh box.
Remote installs also widen the trust question: a package manager's lifecycle scripts or an `sdist` build would run code before the owner approved anything, and an interpreter swapped on `PATH` would run a pinned plugin's code under a different program.
This is phase V9 `plugin-sources` of the build order (requirements v3 §17) and covers X-8, with the script plugins of X-6 installable through the same sources.

## What Changes

- `cy plugin add <source>` and `cy plugin upgrade <name> [source]` accept a local path, `github:owner/repo[/subdir][@tag]` (a release asset for this OS and architecture when the release has one, else the repository tree), an `https://` `.tar.gz`/`.tgz`/`.zip` archive, `npm:<package>[@version]`, `pypi:<package>[==version]`, and a plugin name resolved through an index.
- Fetching runs no code from the plugin: npm tarballs are unpacked without running lifecycle scripts, PyPI installs only pure-Python wheels (never an `sdist`), git clones run no hooks, and a package that needs dependencies it does not ship is refused. Archives are unpacked with path, link and size checks.
- The fetched tree goes into V8's read-only content-addressed store; the owner config pin gains the `resolved` form (git commit, asset or package URL) so `sync` fetches exactly what was approved.
- Each install, upgrade or sync writes a machine-local approval record (plugin, tree hash, interpreter, verdict) in the cylinder state database, in the same transaction as its audit record. A pinned plugin loads only when its approval record matches its pin.
- The pin covers the interpreter: a process plugin whose command starts with a program on `PATH` records that program's resolved path and, for known interpreters (Python, Bun, Node, Deno), its version; the host runs the recorded path and refuses to start the plugin when the version changed. The host always runs Python with `-I -B` and Bun with `--no-install`.
- `cy plugin sync` reproduces the owner config's plugin set on this machine: every pin is fetched from its resolved source and verified against its tree and manifest hash (and signature when it was signed). Pins approved earlier on this machine install without asking; the rest need one install decision for the whole sync, and without it they are left out and the command exits 3.
- Plugin indexes: `cy plugin index add|remove|list` record indexes (a path, `github:` repository or archive holding `cylinder-index.toml`) in the owner config; `cy plugin search [term]` lists their plugins; `cy plugin add <name>[@version]` resolves through them and refuses a tree whose hash differs from the index entry.
- Sources with embedded credentials and plain `http://` (except loopback) are refused; source hosts are configurable in the owner config `[sources]` (for mirrors), which the tests point at local fixtures.

## Capabilities

### New Capabilities

- `plugin-sources`: remote plugin sources, script-free installs, the resolved pin, machine-local approval records, interpreter pinning, `cy plugin sync` and plugin indexes (X-8, X-6 through sources).

### Modified Capabilities

None - `openspec/specs/` is still empty (V1's and V8's changes are not archived); this change adds a capability and its requirements extend V8's `plugin-trust` behaviour without restating it.

## Impact

- Code: new `src/plugins/sources.rs` (source parsing and fetching), `src/plugins/archive.rs` (safe unpacking), `src/plugins/approvals.rs` (approval records), `src/plugins/index.rs` (indexes); `src/plugins/trust.rs` and `src/plugins/cli.rs` gain sources, `resolved`, approvals, `sync`, `index` and `search`; `crates/cylinder-plugin-host` gains `interpreter.rs` (resolution, version, hardening) and an interpreter pin on `Installed`.
- Dependencies: `reqwest` (rustls, as V2 uses), `flate2`, `tar`, `zip`, `base64`, `sha2` and `rusqlite` in the root crate; the system `git` for repository sources.
- State on disk: a `plugin_approvals` table in the cylinder database (created if missing); pins gain `resolved`; the owner config gains optional `[sources]` and `[indexes.<name>]`.
- Tests: local fixtures only - a git mirror under a temporary directory and a fake GitHub API, npm registry, PyPI and archive host on 127.0.0.1. Nothing is published or fetched from the internet. The nix check inputs add `git` and `cacert`, and the sandbox allows loopback networking.
- Out of scope: `/etc/cylinder` as the Linux lockfile location and approval records in privileged state (V6 `linux-priv-boxes` introduces that layout and the `cylinder` user; V9 keeps both where V6 will move them); `cy plugin outdated` and presets (`cy init --preset`); dependency resolution for npm/PyPI packages.
