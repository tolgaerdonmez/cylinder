# Tasks

## 1. Rules

- [x] 1.1 Measure the candidate lints and tools on the whole tree and choose
- [x] 1.2 Give every existing exception a reason, switch on the chosen clippy lints; verify `cargo clippy --workspace --all-targets -- -D warnings` passes
- [x] 1.3 Write `crates/xtask` with rules, ratchet and unit tests; verify each test breaks its rule once
- [x] 1.4 Add the settings of cargo-deny, gitleaks and SwiftLint; verify each passes and reports a planted mistake

## 2. Where they run

- [ ] 2.1 Add the CI job and the weekly workflow; verify both on GitHub after the pull request is open
- [x] 2.2 Write the check into AGENTS.md

## 3. Proof

- [x] 3.1 Break every rule once in the real tree, note the message, take it back
- [x] 3.2 Run `cargo test --workspace` and time `cargo xtask check` with a warm build
