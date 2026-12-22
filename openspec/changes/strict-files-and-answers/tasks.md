# Tasks

## 1. Fixes

- [x] 1.1 Write checkout files with `fsutil::write_atomic`; verify `cargo test --lib secrets::owner` and `cargo test --test secret_files` pass
- [x] 1.2 Call `key_accepted` from `cy-priv`'s rotation; verify `cargo test --test headless_github` passes
- [x] 1.3 Type the `show` answer; verify `cargo test --lib privileged::client` and `cargo test --test priv --test workspace` pass

## 2. Checks

- [x] 2.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `openspec validate strict-files-and-answers --strict`
