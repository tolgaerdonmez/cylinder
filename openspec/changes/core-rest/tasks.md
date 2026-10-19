# Tasks

## 1. Macros

- [ ] 1.1 Accept `#[inject(optional)]` on `Option<Arc<T>>` fields and reject it elsewhere and unknown arguments; verify `tests/macros.rs` (optional marker) and the new trybuild cases in `compile_fail.rs` pass
- [ ] 1.2 Add the `service!` macro; verify the generated-accessor test in `tests/macros.rs` passes

## 2. Scopes and intercept

- [ ] 2.1 Implement `Ctx::scope` and `ScopeHandle` (owned fiber, isolated names, disposal); verify the scope cases in `tests/scopes.rs` pass and V1 suites still pass
- [ ] 2.2 Implement `Ctx::intercept`/`intercepted` and the intercept layer in `Catalog::load`; verify the intercept cases in `tests/scopes.rs` pass

## 3. Diagnostics

- [ ] 3.1 Add scope paths, per-scope providers, missing-service candidates and `Serialize` to diagnostics; verify `tests/diagnostics.rs` passes

## 4. Kernel layers

- [ ] 4.1 Add labels to rules, `LabelRule`, ranking and `RuleSet { rules, labels }`; update `tests/kernel.rs`; verify it passes
- [ ] 4.2 Add `ProjectRules`, `ProjectLayer`, the stricter-of evaluation, malformed deny and the built-in `env=prod` lock; verify the kernel-level cases in `tests/project_policy.rs` pass

## 5. Approval prompt

- [ ] 5.1 Implement `kernel::prompt` (order, risk lines, sanitized reason, JSON); verify `tests/prompt.rs` passes

## 6. Project inputs

- [ ] 6.1 Implement `ProjectId`, `ProjectInputs`, the content hash and parsing into `ProjectRules` with located errors; verify the parsing cases in `tests/project_policy.rs` pass
- [ ] 6.2 Implement `GitSource` (private store, sanitized git, offline fallback); verify `tests/project_inputs.rs` passes

## 7. Acceptance, owner config and project scopes

- [ ] 7.1 Implement the `policy_acceptance` table, `accept` (strong factor, audit in the same transaction) and loading; verify the acceptance cases in `tests/project_policy.rs` pass
- [ ] 7.2 Implement owner config loading, project decisions through `project-source` and project scopes with the `project` service; verify the remaining `tests/project_policy.rs` cases pass

## 8. CLI

- [ ] 8.1 Add `cy policy status|check|accept` and the doctor plugin and project sections; verify `tests/policy_cli.rs` passes, including the planted fake secret check

## 9. Integration checks

- [ ] 9.1 Update README status; run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `openspec validate core-rest --strict` and the G-1 grep; verify all pass
