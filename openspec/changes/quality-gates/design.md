# Design

## Context

See proposal.md - Why.
Every candidate was run over the whole tree before it was chosen; a rule is on when its hits were mostly worth fixing, or when there were none and a first one would matter.

## Goals / Non-Goals

**Goals:**

- An agent learns within a minute, before it commits, what a reviewer would say about a rule.
- A rule says what to do instead, not only what is wrong.
- Silencing a rule leaves a written reason in the diff, and the check lists every such line for the reviewer.

**Non-Goals:**

- A style guide. Lints whose hits were mostly fine code stay off (`expect_used`, `map_err_ignore`, `shadow_unrelated`, `missing_const_for_fn` and others).
- Rewriting old code to reach zero.

## Approach

```
cargo xtask check
  ├─ rules     crates/xtask: parses src, crates, plugins, tests (about a second)
  │              counts per rule and file, compared with quality/baseline.toml;
  │              totals compared with the baseline on origin/main
  ├─ clippy    -D warnings, all targets
  └─ side by side: fmt, cargo-deny, cargo-machete, gitleaks, shellcheck, actionlint, SwiftLint (macOS)
```

There are three ways around a rule, and each shows in review: `#[expect(…, reason = "…")]` for clippy, `// allow(<rule>): <reason>` for one place of a project rule, an `[[allow]]` entry with a reason in `quality/rules.toml` for a file.
An exception without a reason, or one that silences nothing, fails the check.

## Design Decisions

- **An own checker instead of more clippy.** Clippy cannot say "through `output::out`", and `disallowed-methods` has one list for all code, tests included, without a ratchet. The rules read tokens, not types: an alias escapes them, which is fine for catching mistakes.
- **Counts per file instead of line numbers.** Line numbers change with every edit; a count changes only when a place is added or removed.
- **Totals against `main`.** The baseline is a file an agent can edit, so CI compares its totals with those of the commit the branch started from. Moving code between files stays possible.
- **Layers with five old exceptions instead of a big move.** 24 of the 34 modules of the main crate form one import cycle. With `privileged/mod.rs` as a base module and its parts further up, five files point upward; the rule keeps it at that.
- **No-panic lints in the crate roots.** In `Cargo.toml` they would also hit the helpers of integration tests, which clippy's `allow-…-in-tests` does not cover.

## Risks / Trade-offs

- [A branch that is open now breaks a rule when it is merged] → tried with the open branches; the check names the places.
- [A new advisory stops unrelated work] → advisories run only when `Cargo.lock` changes, and weekly.
- [Rules nobody believes in are silenced by habit] → `cargo xtask list` gives each rule one sentence; a rule whose exceptions pile up should go.
