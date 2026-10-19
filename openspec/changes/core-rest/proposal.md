# Proposal

## Why

The owner wants the auto/word/strong mapping configurable in each project, but a project's policy lives where agents write: a worker can commit a looser rule, move a local `origin/main` ref, delete a stricter rule or strip an `env=prod` label.
V1 (`core-min`) gave the kernel a project rule layer with a bare `accepted` flag and nothing that reads, resolves or accepts project files.
This is phase V4 `core-rest` of the build order (requirements v3 §17) and covers P-3, P-4, P-5, P-6 and P-10, plus the runtime pieces the phase row names: the derive macros crate, scopes and diagnostics.

## What Changes

- Project policy: `cy` reads a project's `.cylinder/policy.toml` (rules) and `.cylinder/cylinder.toml` (labels and the project's own resources) and layers them over the built-in and owner layers (P-3).
- Labels: rules can require labels such as `env=prod`; labels come from the owner's and the project's `cylinder.toml`. The built-in layer gains one locked rule: anything labelled `env=prod` is `strong`.
- Acceptance: the owner accepts the exact content of a project's two files (`cy policy accept <project>`, a `strong` action). Until the current content is accepted, the verdict for each capability is the stricter of the verdict under the current files (which may only tighten) and the verdict under the last accepted files, so removing a rule or a label counts as loosening; locked rules are never loosened (P-4). Malformed project files deny every capability decided for that project, with file and line.
- Resolved inputs: project files are read only from the default-branch commit that `cy` resolves itself by fetching the project's canonical URL into a cylinder-private ref store; worktree refs, the worker's branch, the current directory and inherited `GIT_*` variables are never used. The source is a replaceable `project-source` service so a GitHub-API source can replace it later (P-5).
- Open capability names: any `provider:resource#access` string, including plugin-defined providers, is tiered per project by the same rules (P-6).
- Approval prompts: a renderer shows the canonical capability set and a cylinder-computed risk summary first and the requester's reason last, on one line, labelled `requester says:` (P-10; the strict grammar itself shipped in V1).
- Runtime scopes: `cylinder-core` gains named child scopes that own a fiber (disposing the scope tears down everything loaded in it) and `intercept` (per-scope config overrides for a plugin). `cylinder` uses them for per-project scopes that isolate the `policy` and `project` services.
- Diagnostics: runtime diagnostics name each fiber's scope, each missing service's known providers and every provided service with its provider, and serialize to JSON. `cy doctor` reports loaded plugins and each known project's policy status.
- Derive macros: `#[derive(Inject)]` accepts the explicit `#[inject(optional)]` marker and rejects it on non-`Option` fields; a `service!` macro declares a service's name and a `ctx.<name>()` accessor.
- CLI: new `cy policy status`, `cy policy check` and `cy policy accept`; owner configuration in `~/.config/cylinder/cylinder.toml` (`[kernel]`, `[plugins.*]`, `[projects."owner/repo"]`, `[[label]]`) and `~/.config/cylinder/policy.toml`.

## Capabilities

### New Capabilities

- `project-policy`: the three policy layers, labels, project scope of resources, acceptance and the stricter-of rule (P-3, P-4, P-6).
- `resolved-project-inputs`: reading project files only from a default-branch commit cylinder resolves itself (P-5).
- `approval-prompts`: the order and labelling of approval prompts (P-10).
- `runtime-scopes`: owned child scopes, `intercept` and per-project scopes.
- `runtime-diagnostics`: registry diagnostics and the `cy doctor` plugin and project sections.
- `service-macros`: the `Inject` derive's optional marker and the `service!` macro.

### Modified Capabilities

None - `openspec/specs/` is still empty because V1 (`core-min`) is not archived yet; requirements that refine V1's kernel behaviour are stated as new capabilities here.

## Impact

- Code: new `src/project/` (identity, inputs, git source, manifest, acceptance), `src/policy.rs` (owner config and layer loading), `src/kernel/project.rs`, `src/kernel/prompt.rs`, `src/kernel/builtin.rs`, `src/scope.rs`, `src/diff.rs`; changes to `src/kernel/{mod,rules}.rs`, `src/main.rs`, `src/state.rs`; in `cylinder-core` changes to `runtime.rs`, `config.rs`, `error.rs`, `plugin.rs` and the macros crate.
- Behaviour change for V1 types: `RuleSet` loses its `accepted` flag and gains labels; `Layers.project` becomes a `ProjectLayer` (candidate + accepted).
- State: one new table, `policy_acceptance`, created idempotently in the state database; no change to the core schema version.
- External tools: `git` (already required by every worker) for the private ref store.
- Out of scope: the P-2 default tables, requester roles, the `strong` passphrase factor (V2: until it lands `cy policy accept` returns pending), secret files and recipients (V5), the GitHub-API source and Linux privilege separation (V6).
