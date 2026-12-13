# Proposal

## Why

The Keychain root and `cy exec` on macOS rely on `cy` running with the hardened runtime: the Keychain item's ACL trusts `cy` by cdhash, which says what code `cy` is, not what else runs inside the process. Only the nix build produces that signature (`nix/package.nix`, `rcodesign … runtime`). A `cy` built with plain `cargo` is not hardened, so any program of the same user can start it with `DYLD_INSERT_LIBRARIES` and read the root from inside it; today `cy doctor` only notes `keychain-bound (secrets only; cy is not hardened)` and `cy keychain migrate` and `cy bind add` still proceed (roadmap issue #15).

## What Changes

- **A signing script.** `scripts/sign-macos.sh` builds `cy` with `cargo build --release` (or takes the path of a built `cy`), re-points a non-system libiconv to the system one and refuses any other non-system library, signs `cy` ad hoc with the hardened runtime (`codesign --force --sign - --options runtime`), and checks the result the way the nix build does: a valid ad-hoc signature with the `runtime` flag, no entitlement that undoes it, `cy --version` starts, and the signed `cy` sees itself hardened in `cy doctor`.
- **The refusal.** On macOS, `cy keychain init`, `cy keychain migrate`, `cy keychain trust`, `cy bind add`, `cy bind remove` and `cy exec` check `cy`'s own running code (the same checks `cy exec` makes of a bound program, without the cdhash) and refuse, before touching anything, when it is not hardened. The message names the reason, the path of the running `cy` and the script. There is no user-facing escape hatch; debug builds honor `CYLINDER_TEST_ALLOW_UNHARDENED` so the test suite can run the `cy` cargo links.
- **Doctor.** `cy doctor` gets a `cy` field (`path`, `cdhash`, `hardened`, `problem`) and a `cy: hardened (cdhash …)` / `cy: not hardened (…)` line; an unhardened `cy` adds a warning on every Mac and makes the report unhealthy once the box has a Keychain root.
- **The nix build** additionally checks that the built `cy` passes its own hardening check.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `hardened-cy` (added by the unarchived `codehash-exec` change): a hardened `cy` without nix, the refusal on an unhardened `cy`, and doctor's report. `openspec/specs/` is still empty, so the delta adds requirements; archive `codehash-exec` first.

## Impact

- Code: new `src/hardening.rs` (self check, refusal), `src/exec.rs` (`check_hardened` split out of `check_guest`), `src/bind_cli.rs` (the five refusals), `src/cli.rs` (doctor), `src/lib.rs`.
- Script: new `scripts/sign-macos.sh`.
- Nix: `nix/package.nix` install check.
- Tests: `tests/codehash.rs`, `tests/secret_fixture/mod.rs` (the test override), unit tests in `src/hardening.rs` and `src/exec.rs`.
- Docs: README "Build" and "Programs bound to secrets".
- Out of scope: signed release binaries, a Homebrew formula and a release workflow (after CI, #25); Developer ID signing and notarization (#20); Linux (no equivalent).
