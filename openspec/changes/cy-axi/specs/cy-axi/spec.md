# Spec Delta

## Purpose

Gives agents an axi-style interface to cylinder, `cy axi`: token-efficient TOON output, a live home view, aggregates, definitive empty states, structured errors and next-step hints, plus an opt-in session hook and skill - delivered as a plugin with no change to cylinder's core.

## ADDED Requirements

### Requirement: Delivered as a plugin
`cy axi` SHALL be provided by a protocol plugin installed with `cy plugin add` and SHALL need no change to cylinder's core (the `cy` binary's sources, the core and plugin crates and the SDKs); the plugin MAY be its own workspace member. It SHALL read cylinder's state only through `cy` commands' JSON output.

#### Scenario: Installed plugin adds the command
- **WHEN** the axi plugin is installed with `cy plugin add` and `cy axi` runs
- **THEN** the plugin's home view is printed and `cy plugin list` lists the plugin

#### Scenario: Not installed
- **WHEN** `cy axi` runs without the plugin installed
- **THEN** `cy` reports an unknown command and exits 2

### Requirement: No interpreter to install
The axi plugin SHALL be a native binary built from the workspace, and installing it SHALL need nothing beyond `cy` (no `python3` or other interpreter). Its binary SHALL write an installable plugin directory (the manifest, the binary, the skill and the TOON notice) for `cy plugin add`, and the nix package SHALL ship that directory.

#### Scenario: Bundle installs
- **WHEN** `cy-axi bundle <dir>` runs and `cy plugin add <dir>` installs the result
- **THEN** `cy axi` works with no interpreter pinned for the plugin, and the directory holds exactly the manifest, the `cy-axi` binary, the skill and the TOON notice

### Requirement: TOON output
Every `cy axi` result and error SHALL be printed on stdout in TOON (two-space indentation, comma delimiter, tabular arrays for uniform lists of objects, strings quoted only when TOON requires it), as the reference encoder `@toon-format/toon` 2.3 prints it. Lists SHALL show a small default set of fields per item.

#### Scenario: Reference vectors
- **WHEN** the plugin's encoder encodes the values in its reference vectors
- **THEN** every result equals the text `@toon-format/toon` 2.3.1 produced for that value

#### Scenario: A list is tabular
- **WHEN** `cy axi grants` lists grants
- **THEN** they print as one `grants[N]{id,state,subject,expires_in}:` header and one row per grant

### Requirement: Home view
`cy axi` with no arguments SHALL print live state, not help: first `bin:` (the `cy` executable path with the home directory shown as `~`) and `description:` (one sentence), then the box's state, then `help[]`.

#### Scenario: Fresh box
- **WHEN** `cy axi` runs on a box with no grants
- **THEN** it prints `bin:`, `description:`, grant counts of 0 active and 0 pending, and `help[]` lines, and exits 0

### Requirement: Home view state
Inside a grant's workspace (`CYLINDER_GRANT` set) the home view SHALL show that grant's id, state, capabilities and time to expiry. Outside one it SHALL show the count of active and of pending grants, the soonest-expiring active grants (at most three), the pending grants with what they need, the box's separation and a doctor summary. When the current directory or a parent holds `.cylinder/recipients.toml`, it SHALL add the project's secret file and key counts.

#### Scenario: Grants on the box
- **WHEN** one grant is active and one pending and `cy axi` runs outside a workspace
- **THEN** it prints 1 active and 1 pending, the active grant under the soonest-expiring and the pending one with what it needs

#### Scenario: Inside a workspace
- **WHEN** `cy axi` runs with a grant's workspace environment
- **THEN** it prints that grant's id, state, capabilities and `expires_in`

### Requirement: Aggregates and empty states
List results SHALL include the total count (`count: N of M total` when filtered or truncated), and the home view and `doctor` SHALL carry pre-computed counts. A query with no results SHALL print an explicit zero result, never empty output.

#### Scenario: No grants match
- **WHEN** `cy axi grants --state pending` finds no pending grant
- **THEN** it prints `count: 0 of M total` and an explicit "0 pending grants" line, and exits 0

### Requirement: Field selection and truncation
`cy axi grants` SHALL accept `--fields <a,b,…>` (from `id`, `state`, `subject`, `verdict`, `repos`, `created_at`, `expires_in`), `--state <live|active|pending|approved|ended|denied|expired|failed|all>` (default `live`: active, pending or approved), `--limit <n>` (default 20) and `--full` (every field). `cy axi grant view` SHALL truncate long text (the request summary) with a size hint naming `--full`.

#### Scenario: Unknown field
- **WHEN** `cy axi grants --fields id,secret` runs
- **THEN** it exits 2 with a structured error naming the allowed fields

### Requirement: Grant commands
`cy axi grant <subject> --profile <p> [--repo <r>]… [--harness <h>] [--max-ttl <d>] [--mode <m>]` SHALL request a grant through `cy grant`; when a live grant (active, pending or approved) with the same subject, profile and repositories exists, it SHALL return that grant with `existing: true` instead of requesting another. `cy axi grant view|resume|end <id>` SHALL show, resume and end a grant.

#### Scenario: Idempotent request
- **WHEN** the same `cy axi grant <subject> --profile … --repo …` runs twice
- **THEN** both print the same grant id and the second says `existing: true`

### Requirement: Grant outcomes
A pending or approved grant SHALL be a normal result (exit 0) with `help[]` lines saying what the owner or orchestrator must do: relay the summary and code for `word`, the owner's terminal approval for `strong`, `resume` once approved. A denied or failed grant SHALL be a structured error.

#### Scenario: Pending is a normal result
- **WHEN** a request needs the owner's word
- **THEN** it exits 0, prints `state: pending`, the summary and code, and `help[]` lines naming `cy approve <id> --quote` and `cy axi grant resume <id>`

#### Scenario: Denied
- **WHEN** policy denies the request
- **THEN** it prints `error:`, `code: denied` and exits 1

### Requirement: Structured errors and exit codes
Errors SHALL be printed on stdout as `error:`, `code:` and, when there is a next step, `help[]`; stderr stays free of them. Exit codes SHALL be 0 for results (including pending approvals), 1 for errors and 2 for usage errors: an unknown command or flag and a missing value or argument exit 2 with code `VALIDATION_ERROR`. Errors from `cy` SHALL keep `cy`'s code and hint. Only `setup hooks` at a terminal SHALL prompt.

#### Scenario: Unknown flag
- **WHEN** `cy axi grants --bogus` runs
- **THEN** it prints `error: "unknown flag for cy axi grants: --bogus"`, `code: VALIDATION_ERROR` and a `help[]` line, and exits 2

#### Scenario: Not found
- **WHEN** `cy axi grant view g_missing` runs
- **THEN** it prints the error with code `grant.not_found` on stdout and exits 1

### Requirement: Next steps and help
Every result SHALL end with `help[]` lines suggesting concrete next commands, with runtime values left as placeholders such as `<id>` unless the result names them. `cy axi --help` and `cy axi <command> --help` SHALL print a concise reference of that command's arguments and flags.

#### Scenario: Command help
- **WHEN** `cy axi grants --help` runs
- **THEN** it prints the usage and flags of `grants` and exits 0

### Requirement: Secret names only
`cy axi secrets [--repo-dir <dir>]` SHALL list a project's secret files and key names with counts, never values; no `cy axi` output SHALL contain a secret value or token.

#### Scenario: Planted secret
- **WHEN** a project's secret holds a planted value and `cy axi secrets` and `cy axi` run in its checkout
- **THEN** the key names are listed and the value appears in neither stdout nor stderr

### Requirement: Session hook
`cy axi setup hooks` SHALL install a session-start hook that gives new sessions the home view: a `SessionStart` hook in Claude Code's settings and Codex's hooks file (enabling Codex's hooks feature), and an OpenCode plugin in OpenCode's global plugin directory that adds the `cy axi` output to each session's system context, running it once per session.

#### Scenario: Install keeps other hooks
- **WHEN** `cy axi setup hooks --yes` runs where Claude Code settings already hold other hooks
- **THEN** those hooks remain, one `cy axi` `SessionStart` hook is added, and a second run reports it unchanged

#### Scenario: Managed file
- **WHEN** the Claude Code settings file or the OpenCode plugin file is a symlink
- **THEN** it is left untouched and the result names the hook command to add

#### Scenario: OpenCode session context
- **WHEN** `cy axi setup hooks --agent opencode` has run and OpenCode starts two sessions
- **THEN** each session's model calls carry the `cy axi` output in their system context, and `cy axi` ran once per session

### Requirement: Hook files are kept safe
`cy axi setup hooks` SHALL keep every other setting and hook, update its own entry in place and change nothing when it is current. It SHALL leave untouched a settings file it cannot parse, an OpenCode plugin file it did not write, and any file that is a symlink, reporting the hook command to add by hand.

#### Scenario: Invalid settings
- **WHEN** the Claude Code settings file is not valid JSON
- **THEN** it is left byte for byte as it was and the result reports it skipped

#### Scenario: A plugin of the user's own
- **WHEN** `~/.config/opencode/plugins/cy-axi.js` exists without the `cy axi` marker
- **THEN** it is left untouched and the result says it was not written by cy axi

### Requirement: Choosing agents at setup
Without `--agent`, `cy axi setup hooks` SHALL ask per agent (Claude Code, Codex, OpenCode) whether to install its hook when it runs in the foreground of a terminal, defaulting to yes where the agent's config directory exists. With `--yes` or `--agent`, without a foreground terminal, or with `CYLINDER_NO_TTY` or `CI` set, it SHALL ask nothing and take the named agents, else those whose directory exists.

#### Scenario: Asked at a terminal
- **WHEN** `cy axi setup hooks` runs in the foreground of a terminal where only Claude Code's and OpenCode's directories exist and the owner accepts the defaults
- **THEN** it installs the Claude Code and OpenCode hooks and reports Codex as skipped, and questions left unanswered for 20 s keep their defaults

#### Scenario: Scripts are never asked
- **WHEN** `cy axi setup hooks --yes` runs, or `cy axi setup hooks` runs without a terminal
- **THEN** nothing is asked, agents whose directory exists get the hook and the others are reported skipped with the `--agent` command to install anyway

### Requirement: Skill
`cy axi setup skill [--dir <skills-dir>]` SHALL write a `cy-axi/SKILL.md` skill generated from the same guidance as the home view's next steps (default directory `~/.claude/skills`), and the plugin SHALL ship the same generated skill.

#### Scenario: Shipped skill is current
- **WHEN** `cy axi setup skill --dir <tmp>` runs
- **THEN** the written file equals the plugin's shipped `skills/cy-axi/SKILL.md`
