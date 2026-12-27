# Implementation Plan

## Technical Decisions

### D1: Where labels and resources live

- **Options considered**:
  - Labels in `policy.toml` next to the rules - one file, but P-4's check names `cylinder.toml` and report §7 puts environment labels in the project manifest.
  - Labels and `[project] resources` in `cylinder.toml`, rules in `policy.toml`, at both the owner and the project layer.
- **Choice**: `[[label]] capability = "<pattern>"`, `labels = ["key=value", ...]` in `cylinder.toml`; `[project] resources = ["<pattern>", ...]` only in the project's `cylinder.toml`; `[[rule]]` gains an optional `labels = [...]`.
- **Rationale**: matches requirements P-4/P-5 wording; both files are covered by the content hash, so acceptance covers labels (AR-4).

### D2: Rule ranking inside a layer

- **Options considered**:
  - Literal characters only (V1) - an unlabelled specific rule would beat "anything labelled `env=prod`".
  - Key `(number of labels, literal characters, verdict)`.
- **Choice**: the second.
- **Rationale**: a label is an explicit classification of the resource; the built-in production lock must win over specific unlabelled rules in the same layer.
- **Across layers**: a locked built-in rule that is stricter than the owner's best rule wins unless the owner rule requires all of its labels (report §18.1: "the owner can unlock them in layer 2"), so a broad owner `auto` rule never unlocks production by accident.

### D3: Kernel types for the project layer

- **Options considered**:
  - Keep `RuleSet { rules, accepted }` and compute acceptance outside the kernel - the stricter-of rule would then live in every caller.
  - `ProjectLayer { name, candidate: Result<ProjectRules, String>, accepted: Option<ProjectRules> }` with `ProjectRules { rules: RuleSet, resources: Vec<String>, hash: String }`, evaluated inside `Layers::floor`.
- **Choice**: the second; `RuleSet` becomes `{ rules, labels }`; `Layers::floor` returns `Floor { verdict, labels, reason }`.
- **Rationale**: design.md - one function decides; the kernel stays git-free (it receives parsed rules and a hash).

### D4: Content hash

- **Options considered**:
  - Hash of the commit id - changes on every unrelated commit, forcing needless re-acceptance.
  - SHA-256 over a versioned, length-prefixed encoding of both files (absent files encoded distinctly).
- **Choice**: `sha256("cylinder-project-inputs/1\n" + for each of policy.toml, cylinder.toml: "<name>\n" + ("-\n" | "<len>\n<text>"))`, lowercase hex.
- **Rationale**: P-4 "accepts that exact content"; unrelated commits keep the acceptance.

### D5: Project source

- **Options considered**:
  - `git2`/`gix` library - large dependency, credential handling re-implemented.
  - The `git` program with a sanitized environment against a private bare repository.
- **Choice**: provided by the first-party `project-git` plugin, whose config (`root`, `urls`) the host fills through `intercept`; `git` via `std::process::Command`: every inherited `GIT_*` variable removed, `GIT_TERMINAL_PROMPT=0`, `GIT_DIR` = `<state>/projects/<owner>/<repo>.git`, current directory = that store; `ls-remote --symref -- <url> HEAD` for the branch, `fetch --no-tags --no-write-fetch-head --force -- <url> +refs/heads/<b>:refs/cylinder/default`, `rev-parse --verify refs/cylinder/default^{commit}`, `ls-tree -z <commit> -- .cylinder/<file>` (must be mode `100644`/`100755`, type blob), `cat-file blob <oid>`. Offline fallback reads the last `refs/cylinder/default`. The trait is `ProjectSource { resolve(&ProjectId, offline: bool) -> BoxFuture<Result<ProjectInputs, String>> }`, service name `project-source`.
- **Rationale**: P-5; `git` is present wherever workers run; no new crate.

### D6: Acceptance storage

- **Options considered**:
  - A new table in the core schema with a schema-version bump - couples a cylinder concept into the generic core.
  - A host table created with `CREATE TABLE IF NOT EXISTS` through the store's write transaction.
- **Choice**: host table `policy_acceptance`, created on first write; reads treat a missing table as "nothing accepted".
- **Rationale**: the core stays generic (D13); the audit append still shares the transaction (A-1).

### D7: Owner configuration

- **Options considered**:
  - Separate files per concern - more files for the owner to sync.
  - `cylinder.toml` with `[kernel]`, `[plugins.*]`, `[projects."o/r"] url`, `[[label]]`, layered over a built-in `cylinder.toml` that enables `policy-layers`; rules in `policy.toml`.
- **Choice**: the second, parsed through `ConfigSet` (file:line errors), top level `deny_unknown_fields`.
- **Rationale**: plugin-runtime §2.5 (one `cylinder.toml` per layer); N-7 fail closed with file and line.

### D8: Scope and intercept representation in the core

- **Options considered**:
  - Separate scope objects outside the fiber tree - a second teardown mechanism.
  - `ScopeData` gains `label` and `intercepts: BTreeMap<String, toml::Table>`; `Ctx::scope` pushes a spec-less `Active` fiber owning the scope and registers its disposal as an effect of the caller; `Catalog::load` builds an extra `intercept <scope>` config layer from the merged intercepts.
- **Choice**: the second.
- **Rationale**: design.md - "Scopes own a fiber"; intercept errors are located like any layer.

### D9: Diagnostics shape

- **Options considered**:
  - Change `FiberReport.waiting_for` to structured entries - breaks V1 callers.
  - Keep `waiting_for: Vec<String>`, add `missing: Vec<MissingService>`, `scope: String` (labels joined by `/`) and `Diagnostics.scopes: Vec<ScopeReport>`; derive `Serialize` on all of them and `FiberState`.
- **Choice**: the second.
- **Rationale**: additive; `cy doctor --json` prints it directly.

### D10: Prompt rendering

- **Options considered**:
  - Free-form text built by each command - easy to drift from P-10.
  - One `Prompt` value (verdict, capabilities with verdict and labels, risk lines, optional reason) with `text()` and `json()`.
- **Choice**: the second; risk lines are computed from labels, the access (`admin` → admin; `write`, `run`, `delete` or `=write` → write) and the project state; the reason is sanitized (control characters → space, 200-character cap, quoted).
- **Rationale**: P-10.

### D11: Line diff for acceptance

- **Options considered**:
  - The `similar` crate - one more dependency for a small feature.
  - A small LCS line diff (files are tiny).
- **Choice**: in-crate LCS diff printing `-`/`+`/` ` lines.
- **Rationale**: P-4 shows the diff; policy files are a few dozen lines.

### D12: `service!` macro

- **Options considered**:
  - A function-like proc macro in `cylinder-core-macros`.
  - `macro_rules!` exported from `cylinder-core`.
- **Choice**: `macro_rules! service { ($vis:vis $ty:ty => $name:literal, $ext:ident :: $method:ident) }` generating `impl Service for $ty` and `$vis trait $ext` implemented for `Ctx`.
- **Rationale**: nothing needs token inspection; the derive crate keeps only the derive.

### D13: Pending accept exit code

- **Options considered**:
  - Fail with exit 1 when no factor exists - indistinguishable from an error.
  - Exit 3 (pending approval, C-1) with a structured message.
- **Choice**: exit 3.
- **Rationale**: C-1's exit-code table; V2 adds the factor and then `accept` completes.

## File / Module Layout

```
crates/cylinder-core-macros/src/lib.rs        modified  #[inject(optional)] marker and checks
crates/cylinder-core/src/plugin.rs            modified  service! macro
crates/cylinder-core/src/runtime.rs           modified  Ctx::scope, ScopeHandle, Ctx::intercept/intercepted, diagnostics
crates/cylinder-core/src/config.rs            modified  intercept layer in Catalog::load, Catalog::names
crates/cylinder-core/src/error.rs             modified  Serialize for MissingService
crates/cylinder-core/src/lib.rs               modified  re-exports
crates/cylinder-core/tests/scopes.rs          new       scope and intercept tests
crates/cylinder-core/tests/diagnostics.rs     new       registry diagnostics tests
crates/cylinder-core/tests/macros.rs          new       optional marker and service! tests
crates/cylinder-core/tests/ui/inject_optional_required.rs(.stderr)  new  compile-fail
crates/cylinder-core/tests/ui/inject_unknown_arg.rs(.stderr)        new  compile-fail
src/kernel/rules.rs                           modified  labels on rules, LabelRule, RuleSet { rules, labels }
src/kernel/project.rs                         new       ProjectRules, ProjectLayer, eval
src/kernel/builtin.rs                         new       built-in rules (env=prod lock)
src/kernel/prompt.rs                          new       approval prompt
src/kernel/mod.rs                             modified  Layers/Floor/Decision with labels and project layer
src/project/mod.rs                            new       ProjectId, ProjectInputs, hash, ProjectSource, parsing
src/project/git.rs                            new       GitSource
src/project/acceptance.rs                     new       policy_acceptance table, accept, load
src/policy.rs                                 new       owner config, kernel construction, project decisions
src/scope.rs                                  new       project scopes and the `project` service
src/plugins.rs                                new       first-party plugins (`policy-layers`, `project-git`), catalog, Host::boot
src/diff.rs                                   new       line diff
src/main.rs                                   modified  cy policy status|check|accept; doctor plugins and projects
src/lib.rs                                    modified  modules
tests/kernel.rs                               modified  helpers for the new types
tests/project_policy.rs                       new       P-3, P-4, P-6
tests/project_inputs.rs                       new       P-5
tests/prompt.rs                               new       P-10
tests/fixture/mod.rs                          new       origin + worker clone fixture for the git and CLI tests
nix/package.nix                               modified  `git` in nativeCheckInputs for the sandboxed test run
tests/policy_cli.rs                           new       CLI and doctor
README.md                                     modified  status
```

## Data & Migrations

- New host table, created by the first acceptance: `policy_acceptance(project TEXT PRIMARY KEY, hash TEXT NOT NULL, commit_id TEXT NOT NULL, policy TEXT, manifest TEXT, factor TEXT NOT NULL, accepted_at INTEGER NOT NULL)`.
- New on-disk store: `<state>/projects/<owner>/<repo>.git` bare repositories (created 0700 on first resolution).
- No core schema change (`SCHEMA_VERSION` stays 1). Rollback: drop the table and delete `<state>/projects`; nothing else references them.

## Build Steps

1. **Macros** (`cylinder-core-macros`, `plugin.rs`): optional marker and checks; `service!`. Done: `tests/macros.rs` and the new compile-fail cases pass.
2. **Scopes and intercept** (`runtime.rs`, `config.rs`): `Ctx::scope`, `ScopeHandle`, `Ctx::intercept`, intercept layer in `Catalog::load`. Done: `tests/scopes.rs` passes; V1 tests unchanged.
3. **Diagnostics** (`runtime.rs`, `error.rs`): scope paths, providers, candidates, `Serialize`. Done: `tests/diagnostics.rs` passes.
4. **Kernel layers** (`kernel/{rules,project,builtin,mod}.rs`): labels, ranking, `ProjectLayer`, stricter-of, malformed deny, built-in lock. Done: `tests/kernel.rs` (updated) and kernel-level cases of `tests/project_policy.rs` pass.
5. **Prompt** (`kernel/prompt.rs`). Done: `tests/prompt.rs` passes.
6. **Project inputs** (`project/{mod,git}.rs`): identity, hashing, parsing to `ProjectRules` with located errors, `GitSource`. Done: `tests/project_inputs.rs` passes.
7. **Acceptance and owner config** (`project/acceptance.rs`, `policy.rs`, `scope.rs`, `diff.rs`). Done: remaining `tests/project_policy.rs` cases pass.
8. **CLI** (`main.rs`): `cy policy status|check|accept`, doctor sections. Done: `tests/policy_cli.rs` passes, including the planted-secret check.
9. **Docs and checks**: README status; fmt, clippy, tests, `openspec validate core-rest --strict`.

## Test Plan

| Test file | Covers (spec → scenario) |
|---|---|
| `crates/cylinder-core/tests/macros.rs` | service-macros: Optional marker; Generated accessor |
| `crates/cylinder-core/tests/compile_fail.rs` (+ ui cases) | service-macros: Marker on a required field (and unknown argument) |
| `crates/cylinder-core/tests/scopes.rs` | runtime-scopes: Disposing a scope; Sibling scopes are isolated; Scoped config override; Invalid override |
| `crates/cylinder-core/tests/diagnostics.rs` | runtime-diagnostics: Missing service names its providers; Provided services by scope |
| `tests/kernel.rs` | V1 kernel behaviour under the new types |
| `tests/project_policy.rs` | project-policy: every scenario (Owner rule replaces built-in, Label rule outranks a specific rule, Labels from both files, Production label is strong, Owner unlocks explicitly, Other repository ignores the project layer, Looser rule ignored, Stricter rule applies, Accepted rule loosens, Locked rule wins, Deleting a stricter rule, Stripping the production label, Syntax error denies, Accepted content takes effect, Plugin capability tiered per project); runtime-scopes: Two projects; resolved-project-inputs: Custom source |
| `tests/project_inputs.rs` | resolved-project-inputs: Worker branch has no effect; Moving the local origin ref; Hostile git environment ignored; Symlinked policy file; Unreachable remote with/without a cached commit |
| `tests/prompt.rs` | approval-prompts: Reason comes last; Newline in the reason |
| `tests/policy_cli.rs` | project-policy: Malformed owner policy; Acceptance needs a factor; Change awaiting acceptance; approval-prompts: Hostile resource in a check; runtime-diagnostics: Plugins listed; Unknown plugin in owner config; Project awaiting acceptance; Project never fetched; plus the planted fake secret never printed (N-4) |

## Verification

- `cargo fmt --check` - no diff.
- `cargo clippy --all-targets -- -D warnings` - no warnings.
- `cargo test` - all suites pass, including trybuild.
- `npx -y @fission-ai/openspec@1.14.3 validate core-rest --strict` - valid.
- The owner-specific names guard (`tests/source.rs`, with the owner's local word list) finds nothing in `src/` and `crates/` (G-1).
