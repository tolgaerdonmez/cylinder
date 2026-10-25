# Proposal

## Why

Agents are `cy`'s main users, but `cy` speaks to them only through human text or one JSON object per command: no live home view, no counts, no next-step hints, no ambient context at session start (report §11, requirements v3 C-4).
The axi conventions (https://axi.md, as `gh-axi`, `tasks-axi` and `axi-sdk-js` implement them) make a CLI cheap and reliable for agents: TOON output, a content-first home view, aggregates, definitive empty states, structured errors on stdout, unknown flags exit 2, `help[]` next steps, and an opt-in session hook plus a skill.
This is phase V10 `cy-axi` of the build order (requirements v3 §17) and must prove the plugin system: `cy axi` is a plugin, and the change touches no core file (plugin-runtime §6.4).

## What Changes

- A new protocol plugin `plugins/axi` (Python, standard library only, the vendored Python SDK) that adds the command `cy axi`.
  It reads cylinder's state by running `cy … --json` (as `gh-axi` wraps `gh`) and prints TOON.
- `cy axi` with no arguments is the home view: `bin:` (the `cy` executable, home directory as `~`), a one-line `description:`, then live state - inside a grant's workspace that grant (id, state, capabilities, `expires_in`); outside, counts of active and pending grants, the soonest-expiring and the pending ones, this box's separation and doctor summary, and the current project's secret names when the directory has a `.cylinder/`; then `help[]`.
- Commands: `grants` (counts, default fields, `--state`, `--fields`, `--limit`, `--full`), `grant <subject> --profile …` (idempotent: a matching live grant is returned instead of a new one), `grant view|resume|end <id>`, `whoami`, `secrets` (names only), `doctor` (aggregates), `setup hooks`, `setup skill`.
- A pending approval is a normal result (exit 0) with `help[]` lines telling the agent what the owner or orchestrator must do; usage errors exit 2, other errors exit 1, and every error is structured TOON on stdout (`error`, `code`, `help`).
  Unknown commands and flags exit 2. Nothing prompts.
- `cy axi setup hooks` installs or repairs a `SessionStart` hook for Claude Code (`~/.claude/settings.json`) and Codex (`~/.codex/hooks.json`, plus `[features] hooks = true`) that prints the home view; unrelated hooks are kept.
  `cy axi setup skill` writes a `cy-axi` skill generated from the same guidance as the home view; the generated skill also ships in the plugin.
- No core change: nothing under `src/`, `crates/`, `sdk/`, `Cargo.toml` or `Cargo.lock` changes.

## Capabilities

### New Capabilities

- `cy-axi`: the agent interface `cy axi` - output format, home view, commands, errors and exit codes, ambient context (C-4).

### Modified Capabilities

None - `openspec/specs/` is still empty (earlier changes are not archived); `cy axi` adds behaviour only through the plugin interface V8 and V9 define.

## Impact

- Code: new `plugins/axi/` (manifest, plugin, TOON encoder, vendored Python SDK, generated skill); new `tests/axi.rs`; `README.md` gains a section.
- Installed like any third-party plugin: `cy plugin add <path>/plugins/axi` (or a `github:` source with the `plugins/axi` subdirectory) under the install tier (`strong` by default).
- Runtime: `python3` (pinned at install, as for every Python plugin); each `cy axi` call runs a few `cy --json` subprocesses (about 10 ms each).
- Files outside cylinder: only `cy axi setup hooks` and `cy axi setup skill` write, and only the agent config files named above (never through a symlink).
- Out of scope: `cy axi request` and `cy axi audit` (the core has no escalation or audit query command, and adding one is a core change); OpenCode integration; approving grants through `cy axi` (`cy approve` stays the owner's and orchestrator's command); other phases.
