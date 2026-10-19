# Implementation Plan

## Technical Decisions

### D1: HTTP client

- **Options considered**:
  - The system `curl` - no new crates, but error handling through exit codes and one more program to find on `PATH`.
  - `reqwest` 0.13 with rustls, as V2 already uses (`default-features = false`, `rustls`, `json`, `http2`).
- **Choice**: `reqwest`, async, on the CLI's current-thread runtime.
- **Rationale**: the same crate and features as V2, so the merge shares one TLS stack (N-6 proved it builds in nix); structured errors for the messages the spec asks for.

### D2: Archive formats

- **Options considered**:
  - The system `tar`/`unzip` - BSD and GNU tar differ, and their path checks are not ours.
  - `flate2` + `tar` and `zip` (deflate only) crates, unpacking entry by entry.
- **Choice**: the crates; only regular files and directories are written, every entry path is checked (no absolute path, no `..`, no prefix escape), links, devices and other entry types refuse the archive, and the total unpacked size is capped at 256 MiB. The executable bit comes from the tar header mode or the zip entry's Unix mode.
- **Rationale**: the spec's "Safe fetching" checks must hold identically on macOS and Linux; npm tarballs are `.tgz` and wheels are zip.

### D3: Repository sources

- **Options considered**:
  - GitHub's tarball endpoint (`/repos/o/r/tarball/<ref>`) - no git needed, but a test mirror must imitate the API's redirects and naming.
  - `git clone --depth 1 [--branch <tag>]` with the system `git`, then `git rev-parse HEAD`, then drop `.git`.
- **Choice**: `git`, run with `GIT_TERMINAL_PROMPT=0`, `-c core.hooksPath=/dev/null`, no submodules; the clone URL is `<sources.github>/<owner>/<repo>.git` (default `https://github.com`). `sync` of a resolved `git+<url>#<commit>` clones the pin's tag when the source has one and checks the commit, else fetches the commit with `git fetch --depth 1 origin <commit>`.
- **Rationale**: works for any git host and for a `file://` test mirror; the commit is the reproducible `resolved` form.

### D4: Release assets

- **Options considered**:
  - Always install the repository tree - prebuilt binary plugins could not be installed from GitHub.
  - Ask the releases API first (`<sources.github_api>/repos/<o>/<r>/releases/tags/<tag>`, or `/releases/latest`); a 404 means "no release".
- **Choice**: the API first; an asset matches when its lowercased name contains an OS token (`macos`/`darwin`/`apple` on macOS, `linux` on Linux) and an architecture token (`aarch64`/`arm64` or `x86_64`/`amd64`) and ends in `.tar.gz`, `.tgz` or `.zip`; the first match in API order wins; no match or 404 falls back to the tree. Other HTTP errors fail the install.
- **Rationale**: plugin-runtime §7.1d ("a release asset for the current OS/arch if the repo publishes one, otherwise the repo tree"); refusing on API errors avoids silently installing a different artifact than the publisher intended.

### D5: npm and PyPI clients

- **Options considered**:
  - Run `npm`/`pip` with scripts and builds disabled - still a resolver whose result varies by machine and time, and both tools must be installed.
  - Read the registry JSON (`<npm>/<name>`, `<pypi>/pypi/<name>[/<version>]/json`) and fetch one artifact.
- **Choice**: the registry JSON. npm: version = the requested one or `dist-tags.latest`; check `dist.integrity` (`sha512-<base64>`); unpack the tarball's `package/`; refuse when `dependencies` has names not in `bundleDependencies`/`bundledDependencies`. PyPI: the release's `urls` wheel whose filename ends in `-py3-none-any.whl` or `-py2.py3-none-any.whl`; check `digests.sha256`; refuse when only sdists or platform wheels exist; refuse when `info.requires_dist` has entries without an `extra ==` marker.
- **Rationale**: see design.md - "Our own minimal registry clients"; nothing runs and the artifact is fixed by its digest.

### D6: Plugin root inside a fetched tree

- **Options considered**:
  - Require the manifest at the root - wheels put files under a package directory, multi-plugin repositories hold several.
  - Root, else the requested subdirectory, else the single top-level directory with a manifest.
- **Choice**: that order; several candidates without a subdirectory is an error listing them.
- **Rationale**: plugin-runtime §7.1d ("at its root, or one per subdirectory for a multi-plugin repo"); a wheel's plugin lives in its package directory.

### D7: Source syntax and refusals

- **Options considered**:
  - A URL scheme for everything (`git+https://`, `npm://`) - unfamiliar.
  - The design's prefixes: an existing path; `github:`; `https://`; `npm:`; `pypi:`; otherwise `[<index>/]<name>[@<version>]` when it matches the plugin-name grammar.
- **Choice**: the prefixes; `http://` only for `127.0.0.1`, `localhost` and `[::1]`; any URL (source or `[sources]` host) with userinfo is refused with a message that names only the scheme and host.
- **Rationale**: spec "Safe fetching"; the planted-secret check covers the refusal message.

### D8: Approval records

- **Options considered**:
  - Derive approval from audit records (`plugin.install` with the hash) - scans the whole chain on every load.
  - A table `plugin_approvals(name TEXT PRIMARY KEY, hash TEXT NOT NULL, interpreter TEXT, verdict TEXT NOT NULL, approved_at INTEGER NOT NULL)` in the cylinder database, created if missing, written in the audit record's transaction.
- **Choice**: the table, through `rusqlite` on the store's transaction (`Tx::conn`).
- **Rationale**: A-1 (audit in the operation's transaction); one indexed read per load; V6 moves the database under the `cylinder` user.

### D9: Interpreter pin

- **Options considered**: see design.md - "Interpreter pinned per machine".
- **Choice**: `cylinder_plugin_host::interpreter::{Interpreter, resolve, version, harden}`. `resolve(command0, PATH)` finds the program (an absolute path as is), canonicalizes it, and reads `--version` (first non-empty line of stdout, else stderr, 5 s timeout) when its file name is `python`, `python3`, `python3.<n>`, `bun`, `node` or `deno`. Stored as JSON in the approval record; `Installed` gains `interpreter: Option<Interpreter>`. At start the host runs `interpreter.path` instead of the `PATH` lookup and compares the version; a mismatch or missing path is `HostError::InterpreterChanged`. `harden` inserts `-I` and `-B` after a Python program and `--no-install` after `bun` when absent.
- **Rationale**: spec "Interpreter pin and hardening".

### D10: Index format

- **Options considered**:
  - A JSON index with one file per plugin (krew) - more files to fetch.
  - One `cylinder-index.toml`: `[plugins.<name>] description, publisher?` and `[[plugins.<name>.versions]] version, source, hash`.
- **Choice**: the TOML file; versions compared by dot-separated numeric parts (a non-numeric part compares as text); the newest wins.
- **Rationale**: Homebrew-tap shape from plugin-runtime §7.1d, plain text the owner can review.

### D11: Sync decisions

- **Options considered**:
  - Decide and approve each unapproved pin separately - with V2's passphrase factor that is one prompt per plugin.
  - Decide all unapproved pins in one session, then check the approval of the strictest non-`deny` verdict once; `deny` pins are refused individually.
- **Choice**: the latter.
- **Rationale**: plugin-runtime §7.1d "one approval covers the whole sync".

### D12: Test fixtures

- **Options considered**:
  - A mock HTTP crate (`wiremock`, `httpmock`) - extra dependency trees.
  - A small `std::net` server thread in the test support module that serves a route table (status, content type, body), plus bare git repositories built with the system `git` under the test's temporary directory.
- **Choice**: the small server and real git repositories; test git runs with `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1` and a fixed identity.
- **Rationale**: no network, no publishing, no new test dependencies beyond the archive crates the code already uses.

## File / Module Layout

- `Cargo.toml` (modified): root dependencies `reqwest`, `flate2`, `tar`, `zip`, `base64`, `sha2`, `rusqlite`.
- `crates/cylinder-plugin-host/src/interpreter.rs` (new): resolution, version, hardening; unit tests for `harden` and resolution.
- `crates/cylinder-plugin-host/src/host.rs` (modified): `Installed.interpreter`, start through the pinned path with the version check and hardened arguments.
- `crates/cylinder-plugin-host/src/error.rs`, `lib.rs` (modified): `InterpreterChanged`, export.
- `src/plugins/archive.rs` (new): safe tar.gz / zip unpacking with unit tests (traversal, link, size cap, executable bit).
- `src/plugins/sources.rs` (new): `Source` parsing, `Hosts` from `[sources]`, `fetch` for every source kind, plugin-root discovery, `resolved` strings.
- `src/plugins/index.rs` (new): index file parsing, fetching, search and name resolution.
- `src/plugins/approvals.rs` (new): the `plugin_approvals` table: record (with audit), get, delete.
- `src/plugins/trust.rs` (modified): `Pin.resolved`, `[sources]`/`[indexes]` accessors, `installed()` gated by approvals with the interpreter pin, `pin()` writing the approval record.
- `src/plugins/cli.rs` (modified): `add <source>`, `upgrade <name> [source]`, `sync`, `index add|remove|list`, `search`, doctor reporting approvals and interpreters, remove deleting the record.
- `src/plugins/mod.rs` (modified): module list.
- `tests/support/fixtures.rs` (new) and `tests/support/mod.rs` (modified): the fixture HTTP server, git mirror and archive builders.
- `tests/plugin_sources.rs` (new): sources, refusals, interpreter, sync and index tests through the `cy` binary.
- `nix/package.nix` (modified): check inputs `git`, `cacert`; `SSL_CERT_FILE`; loopback networking on darwin.
- `README.md` (modified): status, sources, sync, indexes.

## Data & Migrations

- New table `plugin_approvals` (D8), `CREATE TABLE IF NOT EXISTS` when the plugin commands or a plugin session open the database; `SCHEMA_VERSION` unchanged (additive; older binaries ignore it).
- Pins gain an optional `resolved` key; absent means "fetch `source`".
- Owner config gains optional `[sources]` and `[indexes.<name>] source = "..."`.
- Existing V8 pins have no approval record and do not load until `cy plugin sync` approves them; V8 has not shipped, so no backfill.
- Rollback: drop the table and the `resolved`, `[sources]` and `[indexes]` keys; V8 binaries ignore them.

## Build Steps

1. Host interpreter: `interpreter.rs`, `Installed.interpreter`, spawn and version check, `InterpreterChanged` - host and conformance tests green.
2. Archive and sources: `archive.rs` with unit tests; `sources.rs` parsing and fetching for path, GitHub (asset and tree), URL, npm and PyPI; dependencies added - unit tests green.
3. Approvals and trust: `approvals.rs`; `trust.rs` resolved pins, approval-gated `installed()`, interpreter pin at install - existing `plugin_cli.rs` green.
4. CLI: `add <source>`, `upgrade [source]`, `sync`, doctor and remove changes; fixture server and git mirror in `tests/support`; source, refusal, interpreter and sync tests in `tests/plugin_sources.rs` green.
5. Indexes: `index.rs`, `index add|remove|list`, `search`, name resolution in add/upgrade; index tests green.
6. Nix package and README; fmt, clippy, full tests, `openspec validate plugin-sources --strict`, `nix build`.

## Test Plan

- `crates/cylinder-plugin-host/src/interpreter.rs` (unit): `harden` adds `-I -B` to Python and `--no-install` to Bun and leaves present flags and other programs alone; `resolve` finds a program on a given `PATH` and reads its version - "Python runs isolated" (argument half).
- `src/plugins/archive.rs` (unit): `../escape`, absolute path, symlink entry and size cap refused; executable bit kept - "Path traversal refused".
- `src/plugins/sources.rs` (unit): source parsing (every prefix, index names, `http://` loopback rule, userinfo refused, `github:` subdir and tag) - "Credentials refused and never printed" (parse half).
- `tests/plugin_sources.rs` (integration, `cy` binary, local fixtures):
  - GitHub tree from a `file://` mirror with the API answering 404: installed, `resolved` has the commit - "Install from a GitHub repository tree", "Resolved commit recorded".
  - GitHub release with assets for two platforms: this platform's asset installed - "Install a GitHub release asset".
  - URL `.tar.gz` of a script plugin with a command: installed, command runs (executable bit kept) - "Install from an archive URL".
  - npm package with `preinstall`/`postinstall` writing marker files: installed, markers absent, command runs - "postinstall does not run"; digest mismatch refused, store empty - "Digest mismatch refused"; unbundled dependency refused - "Unbundled dependencies refused".
  - PyPI wheel of the Python sample: installed, command runs; sdist-only package refused - "sdist refused".
  - Archive with `../escape` through `cy plugin add` refused, nothing outside staging - "Path traversal refused".
  - `http://u:<planted>@127.0.0.1/...` refused, planted value absent from output - "Credentials refused and never printed".
  - Hand-added pin with its tree copied into the store: its command is unknown, doctor reports not approved - "Pin added by hand does not load".
  - Interpreter: a wrapper `python3` on `PATH` at install; a second `python3` placed earlier later is not run; the wrapper's version changed makes the command fail with the interpreter error - "Changed interpreter refused", "PATH shim ignored"; a Python plugin without `-I` in its manifest reports isolated mode and no bytecode - "Python runs isolated".
  - Two boxes: box A installs from path, `github:`, URL, npm and PyPI; box B gets A's owner config and policy with an empty state and runs `cy plugin sync`: all stored with the pinned hashes, doctor healthy, commands run - "Fresh machine reproduces the set".
  - Box with one approved plugin and a hand-added pin, default policy: `sync` exits 3, hand-added not stored, approved one still runs - "Hand-added pin not installed by sync".
  - Source serving a changed tree: `sync` on a fresh box exits 1 naming both hashes - "Mismatching tree refused".
  - Untagged `github:` pin whose default branch moved on after the install: `sync` on a fresh box fetches the pinned commit - "Fresh machine reproduces the set" (resolved half), "Resolved commit recorded".
  - Index in a local directory: `index add`, `index list` names it, `search conf` lists it, `add conformance-py` installs with the entry's hash; a wrong entry hash refused; a newer index version picked up by `upgrade <name>` without a source; `index remove` - "Index listed", "Install through an index", "Index hash mismatch refused", "Search", "Upgrade without a source".
- Existing suites (`tests/plugin_cli.rs`, `plugin_script.rs`, `plugin_replace.rs`, conformance, host) stay green; their `Box::run` planted-secret check covers the new commands' output.

## Verification

- `cargo fmt --check` - no diff.
- `cargo clippy --all-targets -- -D warnings` (workspace) - no warnings.
- `cargo test --workspace` - all pass (needs `bun`, `python3`, `ssh-keygen` and `git` on `PATH`; no internet).
- `npx -y @fission-ai/openspec@1.14.3 validate plugin-sources --strict` - valid.
- `nix build` - succeeds on aarch64-darwin (runs the test suite in the sandbox with loopback networking).
