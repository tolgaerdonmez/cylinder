# cylinder

`cy` grants AI agents scoped keys, secrets and permissions, so a human does not have to approve every password-manager prompt.

Status: phase V1 (`core-min`).
The workspace has the generic plugin runtime (`crates/cylinder-core`), its derive macros (`crates/cylinder-core-macros`) and the `cy` binary with the kernel rules and two commands, `cy gc` and `cy doctor`.
Grants, GitHub, secrets and the other commands come in later phases.

## Build

Requires the Rust toolchain pinned in `rust-toolchain.toml` (rustup picks it up automatically).

```sh
cargo build
cargo run -- --help
```

With nix, `nix build` builds `cy` with the same pinned toolchain and runs the test suite.
`cy` keeps its state in `$CYLINDER_STATE_DIR`, else `$XDG_STATE_HOME/cylinder`, else `~/.local/state/cylinder`.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Changes are planned with [OpenSpec](https://github.com/Fission-AI/OpenSpec) under `openspec/`; see `AGENTS.md`.
