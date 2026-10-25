# Tasks

## 1. Privileged interface

- [ ] 1.1 Add `src/privileged/` (roots, test hook, `[priv]` config, caller lookup, request schema with the path scan, response envelope) and `src/bin/cy-priv.rs`; verify `cy-priv` refuses arguments, unknown fields, unknown ops, paths and oversized input
- [ ] 1.2 Enter privileged mode in `cy-priv`: fixed roots in `state`/`app`, cwd to the state dir, state ownership and symlink checks, hardened child environment for sops and git, no git identity fallback; verify the injection tests pass

## 2. Ops and client mode

- [ ] 2.1 Implement the ops with their roles on an `App` over the fixed roots (grant, resume, list, show, end, run, mint, pushed, decrypt, approve, accept, gc, doctor, identity, status); verify the role tests pass
- [ ] 2.2 Privileged workspace modes and run lock; client detection and routing in `cy`; verify a grant, push, re-mint and end through the client pass and the layout test passes

## 3. Remote boxes

- [ ] 3.1 Add signed requests (`receive`, `rotate-key`, `panic`) with nonce replay protection, the `boxes-ssh` plugin and registry, `cy box add --ssh` and the remote part of `cy box remove`; verify `tests/remote_boxes.rs` passes

## 4. Headless GitHub App

- [ ] 4.1 Add `cy github setup|login --ssh` and `cy github rotate`, with the fake GitHub supporting several Apps and keys; verify `tests/headless_github.rs` passes

## 5. NixOS

- [ ] 5.1 Add `nix/module.nix`, `nix/tests/linux-priv.nix`, the flake's `nixosModules` and `checks`, and `cy-priv` in the package; verify the module and the VM test evaluate and `nix build` passes

## 6. Integration checks

- [ ] 6.1 Update the README; run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `nix build` and `openspec validate linux-priv-boxes --strict`; verify all pass
