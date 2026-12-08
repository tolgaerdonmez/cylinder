# Design

## Context

V8 and V9 give third-party plugins everything `cy axi` needs from the outside: a manifest-declared command (`[commands.axi]`) that `cy axi …` dispatches to through `command/run`, the plugin's stdout passed through `render/output` and printed, its exit status kept, and installs pinned by hash under the install tier.
A protocol plugin can call only the host services its manifest injects (`state`, `journal`, bridged services); there is no host service for grants, doctor or secrets.
Every core command, however, already returns typed JSON with stable error codes (`cy --json …`, C-1), and the plugin process inherits `cy`'s environment (`HOME`, `PATH`, `CYLINDER_STATE_DIR`, `CYLINDER_CONFIG_DIR`, `CYLINDER_GRANT`).
The axi conventions are taken from https://axi.md and the reference implementations `gh-axi`, `tasks-axi` and `axi-sdk-js` (TOON through `@toon-format/toon` 2.3, `error`/`code`/`help` errors, `VALIDATION_ERROR` exit 2, `setup hooks`).

## Goals / Non-Goals

**Goals:**

- The axi checklist (C-4): TOON, content-first home view with `bin:` and description, counts, definitive empty states, `help[]`, structured errors on stdout, unknown flags exit 2, no prompts for agents, session hook and skill.
- No core file in the diff (a workspace member for the plugin is not core).
- No interpreter to install: the plugin is a binary like `cy`.
- Never print a secret value; never prompt an agent or a script.

**Non-Goals:**

- New core commands (`request`, `audit` queries) or host services; `cy axi` covers what `cy` already exposes.
- Self-update (`axi-sdk-js`'s `update` is npm-specific, and the plugin updates through `cy plugin upgrade`).
- Changing `cy`'s own text or JSON output.

## Approach

```
cy axi <args>                         (the core: unknown subcommand → installed plugin command)
  └─ host: command/run {command: "axi", args} → ./cy-axi (the plugin's binary, Rust SDK)
        cli.rs       parse args (strict; unknown → VALIDATION_ERROR, exit 2), dispatch
          │ cy.rs    run `cy --json …` (stdin closed, same environment) → JSON or {error}
          │ commands.rs / setup.rs  shape the result: counts, default fields, expires_in, help[]
          └─ toon.rs encode (node.rs: JSON values that keep key order) → {exit, output}
  └─ host: render/output (redaction) → stdout; exit status passed through
```

- `main.rs` registers the one command with the Rust SDK (`Plugin::new().command("axi", …).serve()`); `cy-axi bundle <dir>` writes the installable directory.
- `cli.rs` holds the command table, argument parsing and errors; `commands.rs` the grant, home, whoami, doctor and secrets results; `setup.rs` the hooks and the skill; `text.rs` the help texts and the skill text.
- `toon.rs` is a port of the TOON 2.3 encoder for JSON values (objects, primitive arrays, tabular arrays, list arrays, quoting and escaping, JavaScript number text), without key folding, carrying the original MIT notice.
- `node.rs` is a JSON value whose objects keep their key order, for the output and for rewriting agent settings files in the owner's order.
- The `cy` executable is the plugin config's `cy` when set, else `cy` on `PATH`; its path (with `~`) is the home view's `bin:`.
- The current directory comes from `PWD` (the plugin process runs in its store directory); it scopes the home view's project lookup and is the default for `secrets --repo-dir`.

## Design Decisions

### Wrap `cy --json` instead of new host services

- **Alternatives**: add `grants`, `doctor` and `secrets` host services to the bridge (a core change); read the SQLite state directly (couples the plugin to the schema and bypasses `cy`'s maintenance and redaction); run `cy --json`.
- **Choice**: run `cy --json` subcommands.
- **Why**: C-4 and §6.4 require no core change; the JSON outputs and error codes are `cy`'s stable contract (C-1), so the plugin depends only on what any user can call; this is the axi pattern itself (`gh-axi` wraps `gh`).

### A Rust binary plugin, a workspace member of its own

- **Alternatives**: TypeScript under Bun with `@toon-format/toon` bundled; Python 3 with the vendored Python SDK (the first version of this change); a Rust binary on the Rust plugin SDK.
- **Choice**: Rust, as the workspace member `cylinder-axi` in `plugins/axi`, on `crates/cylinder-plugin-sdk`.
- **Why**: `cy` is Rust, so a Rust plugin needs nothing installed beside it; a Python plugin made every user install and pin `python3` only for `cy axi`. The first version rejected Rust only because a workspace member changes the root `Cargo.toml`; that change is one entry in the member list and touches none of `cy`'s code or dependencies, so the plugin still proves the plugin interface. Being a member gives it the pinned toolchain, the workspace lints and the same `cargo test`.
- **Packaging**: the manifest runs `./cy-axi`, so the installable directory is the manifest plus the built binary: `cy-axi bundle <dir>` writes it (with the skill and the TOON notice), and `nix/package.nix` builds both packages and ships the bundle in `share/cylinder/plugins/axi`. `tests/axi.rs` builds the plugin with a nested `cargo build` into a target directory of its own (as trybuild does) and installs its bundle.

### A TOON port, not the `toon-format` crate

- **Alternatives**: the crates.io `toon-format` crate (MIT, the `toon-format` organisation's Rust implementation, 0.7.0 of 2026-10-12, maintained); a port of the reference encoder.
- **Choice**: a port of `@toon-format/toon` 2.3 (about 300 lines) carrying the original MIT notice.
- **Why**: `toon-format` 0.7 passes the 15 original reference vectors but implements the newer TOON 4.1 spec: a root object whose values are uniform objects prints as a keyed table (`[2:]{x,y}:`), which the 2.3 reference (and `axi-sdk-js`) prints as nested objects; vectors for that shape were added and it fails them. It also turns on `serde_json`'s `preserve_order`, and cargo unifies features across the workspace, so building it next to `cy` would change the key order of `cy`'s own JSON output. The port has no dependency and passes all 26 vectors.

### Exit codes follow axi, not `cy`

- **Alternatives**: pass `cy`'s 3 (pending) and 4 (denied) through; map to axi's 0/1/2.
- **Choice**: 0 for every result including pending and approved, 1 for errors including denied and failed, 2 for usage errors (`cy`'s own usage exits stay 2).
- **Why**: axi principle 6 and report §11 ("a pending approval is a normal result with a `help[]` line"); the state is in the output, so nothing is lost.

### Idempotent grant requests in the plugin

- **Alternatives**: rely on `cy grant` (each call creates a new grant); match in the plugin.
- **Choice**: before requesting, the plugin lists grants and returns a live one with the same subject, profile and sorted repositories.
- **Why**: axi requires idempotent mutations and report §11 names the key; the core stays unchanged. A different harness, mode or lifetime with the same key returns the existing grant; `existing: true` makes that visible.

### Asking at a terminal, never an agent

- **Alternatives**: never prompt (the first version: every agent whose config directory exists); always prompt; prompt only in the foreground of a terminal.
- **Choice**: `setup hooks` without `--agent` asks per agent (yes by default when its config directory exists) when `/dev/tty` opens and `cy axi` is in that terminal's foreground process group, and `CYLINDER_NO_TTY` and `CI` are unset; otherwise, and with `--yes`, it takes the defaults; `--agent` names the agents and asks nothing.
- **Why**: the owner chose to be asked at setup. The plugin's stdin is the protocol stream, so the question goes to `/dev/tty`; agents' and scripts' commands run without a controlling terminal (or in the background), so axi's "never prompt an agent" holds. Answers have 20 s in all, inside the host's 30 s command timeout; unanswered questions keep their defaults.

### OpenCode through a plugin file

- **Alternatives**: none in OpenCode's settings (it has no command hooks like Claude Code's `SessionStart`); a plugin file in OpenCode's global plugin directory.
- **Choice**: `~/.config/opencode/plugins/cy-axi.js` (under `$XDG_CONFIG_HOME` when set), plain JavaScript with no imports beyond `node:child_process`. Its default export has `id` and `setup(ctx)` (plugin API v2), which registers `ctx.session.hook("context", …)` and pushes the `cy axi` output onto `event.system`, and `server()` (the v1 object entrypoint) with `experimental.chat.system.transform`, which pushes onto `output.system`; the documented way for one module to serve both APIs. `cy axi` runs once per session (cached by session id, 10 s timeout); a failure adds nothing.
- **Why**: OpenCode's documented equivalent of session context is the `context` hook, which edits the outgoing model call; caching per session makes it a session-start view as for the other agents. The file carries a marker line: `setup hooks` rewrites only a file it wrote, leaves any other file of that name alone, and never writes through a symlink. A test loads the generated file under Bun (OpenCode's runtime) against a fake `cy` and drives both entrypoints.

### Hooks written like `axi-sdk-js`, never through a symlink

- **Alternatives**: print the snippet only; write like `axi-sdk-js` (`SessionStart` group with `matcher: ""`, `type: "command"`, `timeout: 10`, own entry found by its command); write through any path.
- **Choice**: write like `axi-sdk-js`; the managed entry is the one whose command runs a `cy` executable with the single argument `axi`; the command is `cy axi` when `cy` on `PATH` is the same executable, else the absolute path; a symlinked target (such as a home-manager link into the nix store) is skipped and the command reported.
- **Why**: the same shape agents already get from other axi tools, repairable in place; nix-managed homes must be changed in their own configuration (K-4's rule for harness snippets).

## Risks / Trade-offs

- [OpenCode's plugin API moves] → the file serves both documented APIs and is regenerated by `cy axi setup hooks`; a change there needs no change to `cy`.
- [A user who is asked but away] → the questions time out after 20 s and keep the defaults, inside the host's command timeout.
- [Each call costs subprocesses] → one `cy grant list` plus one `cy grant show` per active grant shown (≈10 ms each); the home view adds one offline doctor (≈70 ms); within the 10 s hook timeout.
- [`PWD` missing or stale] → only the project section of the home view and `secrets`' default directory depend on it; `secrets` then asks for `--repo-dir`.
- [`cy`'s JSON shape changes] → the tests run the plugin against the real binary, so a change breaks them in the same change.
- [Plugin output passes `render/output`] → redaction can only remove text; the plugin never handles secret values anyway.
- [macOS separation] → the home view prints `separation: none` and the warning count, as every Mac grant result does (K-4).
