# cylinder

`cy` grants AI agents scoped keys, secrets and permissions, so a human does not have to approve every password-manager prompt.

Status: early skeleton.
The command-line interface only prints help and version; the structure is being designed.

## Build

Requires the Rust toolchain pinned in `rust-toolchain.toml` (rustup picks it up automatically).

```sh
cargo build
cargo run -- --help
```

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Changes are planned with [OpenSpec](https://github.com/Fission-AI/OpenSpec) under `openspec/`; see `AGENTS.md`.
