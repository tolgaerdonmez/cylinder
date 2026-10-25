# Tasks

## 1. TOON

- [ ] 1.1 Add `plugins/axi/toon.py` (encoder) and check it against `@toon-format/toon` 2.3.1 vectors; verify the vectors match

## 2. The plugin

- [ ] 2.1 Add the manifest, `plugin.py`, the vendored SDK and `axi.py` with the parser, the `cy` runner and the error shapes; verify `cy axi --bogus` exits 2 with a TOON error
- [ ] 2.2 Implement the home view, `grants`, `grant` (request, view, resume, end), `whoami`, `secrets` and `doctor` with their help texts
- [ ] 2.3 Implement `setup hooks` and `setup skill`; generate `plugins/axi/skills/cy-axi/SKILL.md`

## 3. Tests and docs

- [ ] 3.1 Add `tests/axi.rs` covering the test plan; verify `cargo test --test axi` passes
- [ ] 3.2 Add the `cy axi` section to `README.md`

## 4. Checks

- [ ] 4.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` and `openspec validate cy-axi --strict`; confirm `git diff --stat main... -- src crates sdk Cargo.toml Cargo.lock` is empty
