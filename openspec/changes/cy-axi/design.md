# Design

## Context

V8 and V9 give third-party plugins everything `cy axi` needs from the outside: a manifest-declared command (`[commands.axi]`) that `cy axi …` dispatches to through `command/run`, the plugin's stdout passed through `render/output` and printed, its exit status kept, and installs pinned by hash under the install tier.
A protocol plugin can call only the host services its manifest injects (`state`, `journal`, bridged services); there is no host service for grants, doctor or secrets.
Every core command, however, already returns typed JSON with stable error codes (`cy --json …`, C-1), and the plugin process inherits `cy`'s environment (`HOME`, `PATH`, `CYLINDER_STATE_DIR`, `CYLINDER_CONFIG_DIR`, `CYLINDER_GRANT`).
The axi conventions are taken from https://axi.md and the reference implementations `gh-axi`, `tasks-axi` and `axi-sdk-js` (TOON through `@toon-format/toon` 2.3, `error`/`code`/`help` errors, `VALIDATION_ERROR` exit 2, `setup hooks`).

## Goals / Non-Goals

**Goals:**

- The axi checklist (C-4): TOON, content-first home view with `bin:` and description, counts, definitive empty states, `help[]`, structured errors on stdout, unknown flags exit 2, no prompts, session hook and skill.
- No core file in the diff.
- Never print a secret value; never prompt.

**Non-Goals:**

- New core commands (`request`, `audit` queries) or host services; `cy axi` covers what `cy` already exposes.
- OpenCode's ambient plugin; self-update (`axi-sdk-js`'s `update` is npm-specific, and the plugin updates through `cy plugin upgrade`).
- Changing `cy`'s own text or JSON output.

## Approach

```
cy axi <args>                         (the core: unknown subcommand → installed plugin command)
  └─ host: command/run {command: "axi", args} → plugins/axi (python3 -I -B -u plugin.py)
        axi.py  parse args (strict; unknown → VALIDATION_ERROR, exit 2)
          │     run `cy --json …` (stdin closed, same environment) → JSON or {error}
          │     shape the result: counts, default fields, expires_in, help[] lines
          └─ toon.py encode → {exit, output}
  └─ host: render/output (redaction) → stdout; exit status passed through
```

- `plugin.py` registers the one command with the SDK and hands `args` to `axi.run`, which returns `(exit, text)`.
- `axi.py` holds the command table, argument parsing, the calls to `cy`, the result shapes, the help texts and the skill text.
- `toon.py` is a port of the TOON 2.3 encoder for JSON values (objects, primitive arrays, tabular arrays, list arrays, quoting and escaping), without key folding.
- The `cy` executable is the plugin config's `cy` when set, else `cy` on `PATH`; its path (with `~`) is the home view's `bin:`.
- The current directory comes from `PWD` (the plugin process runs in its store directory); it scopes the home view's project lookup and is the default for `secrets --repo-dir`.

## Design Decisions

### Wrap `cy --json` instead of new host services

- **Alternatives**: add `grants`, `doctor` and `secrets` host services to the bridge (a core change); read the SQLite state directly (couples the plugin to the schema and bypasses `cy`'s maintenance and redaction); run `cy --json`.
- **Choice**: run `cy --json` subcommands.
- **Why**: C-4 and §6.4 require no core change; the JSON outputs and error codes are `cy`'s stable contract (C-1), so the plugin depends only on what any user can call; this is the axi pattern itself (`gh-axi` wraps `gh`).

### Python with a vendored TOON encoder

- **Alternatives**: TypeScript under Bun with `@toon-format/toon` bundled; a Rust binary plugin (a new workspace member, so `Cargo.toml` changes); Python with its own encoder.
- **Choice**: Python 3, standard library only, with the vendored Python SDK and a TOON encoder ported from the reference.
- **Why**: no build step and no bundled dependency tree, the same interpreter rules as the V8/V9 Python sample, and no cargo manifest change; the encoder is about 150 lines and its output is checked against vectors from the reference encoder.

### Exit codes follow axi, not `cy`

- **Alternatives**: pass `cy`'s 3 (pending) and 4 (denied) through; map to axi's 0/1/2.
- **Choice**: 0 for every result including pending and approved, 1 for errors including denied and failed, 2 for usage errors (`cy`'s own usage exits stay 2).
- **Why**: axi principle 6 and report §11 ("a pending approval is a normal result with a `help[]` line"); the state is in the output, so nothing is lost.

### Idempotent grant requests in the plugin

- **Alternatives**: rely on `cy grant` (each call creates a new grant); match in the plugin.
- **Choice**: before requesting, the plugin lists grants and returns a live one with the same subject, profile and sorted repositories.
- **Why**: axi requires idempotent mutations and report §11 names the key; the core stays unchanged. A different harness, mode or lifetime with the same key returns the existing grant; `existing: true` makes that visible.

### Hooks written like `axi-sdk-js`, never through a symlink

- **Alternatives**: print the snippet only; write like `axi-sdk-js` (`SessionStart` group with `matcher: ""`, `type: "command"`, `timeout: 10`, own entry found by its command); write through any path.
- **Choice**: write like `axi-sdk-js`; the managed entry is the one whose command runs a `cy` executable with the single argument `axi`; the command is `cy axi` when `cy` on `PATH` is the same executable, else the absolute path; a symlinked target (such as a home-manager link into the nix store) is skipped and the command reported.
- **Why**: the same shape agents already get from other axi tools, repairable in place; nix-managed homes must be changed in their own configuration (K-4's rule for harness snippets).

## Risks / Trade-offs

- [Each call costs subprocesses] → one `cy grant list` plus one `cy grant show` per active grant shown (≈10 ms each); the home view adds one offline doctor (≈70 ms); within the 10 s hook timeout.
- [`PWD` missing or stale] → only the project section of the home view and `secrets`' default directory depend on it; `secrets` then asks for `--repo-dir`.
- [`cy`'s JSON shape changes] → the tests run the plugin against the real binary, so a change breaks them in the same change.
- [Plugin output passes `render/output`] → redaction can only remove text; the plugin never handles secret values anyway.
- [macOS separation] → the home view prints `separation: none` and the warning count, as every Mac grant result does (K-4).
