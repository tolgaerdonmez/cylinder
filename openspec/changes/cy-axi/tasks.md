# Tasks

## 1. TOON

- [x] 1.1 Add the TOON encoder and check it against `@toon-format/toon` 2.3.1 vectors; verify the vectors match
- [x] 1.2 Port the encoder to Rust (`plugins/axi/src/toon.rs`, with the original MIT notice) after checking the `toon-format` crate; add vectors for keyed objects, numbers and whitespace; verify all 26 match

## 2. The plugin

- [x] 2.1 Add the manifest, the plugin and the parser, the `cy` runner and the error shapes; verify `cy axi --bogus` exits 2 with a TOON error
- [x] 2.2 Implement the home view, `grants`, `grant` (request, view, resume, end), `whoami`, `secrets` and `doctor` with their help texts
- [x] 2.3 Implement `setup hooks` and `setup skill`; generate `plugins/axi/skills/cy-axi/SKILL.md`
- [x] 2.4 Rewrite the plugin in Rust as the workspace member `cylinder-axi` on the Rust plugin SDK; remove the Python plugin and its vendored SDK; add `cy-axi bundle`
- [x] 2.5 Add the OpenCode plugin to `setup hooks`, the per-agent question at a terminal, `--yes` and `--agent opencode`

## 3. Tests and docs

- [x] 3.1 Add `tests/axi.rs` covering the test plan; verify `cargo test --test axi` passes
- [x] 3.2 Add the `cy axi` section to `README.md`
- [x] 3.3 Build and install the Rust plugin's bundle in `tests/axi.rs`; add the OpenCode and bundle tests; move the TOON and summary checks into the plugin crate
- [x] 3.4 Ship the bundle from `nix/package.nix`; document building and installing it in `README.md`

## 4. Checks

- [x] 4.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` and `openspec validate cy-axi --strict`; confirm `git diff --stat main... -- src crates sdk` is empty
- [x] 4.2 Run the darwin `nix build`
