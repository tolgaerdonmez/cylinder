# Design

## Context

See proposal.md - Why.
`codehash-exec` put the box identity and owner key in a Keychain item whose ACL trusts one `cy` by cdhash, and made `cy exec` check a bound program's running code (`exec::check_guest`: valid, approved cdhash, hardened runtime with `CS_HARD`/`CS_KILL`, no `get-task-allow`, not debugged, no injection entitlement). `cy` itself is only hardened when the nix build signs it; `cy keychain status` and doctor already read `cy`'s own static runtime flag for the `separation` line.

## Goals / Non-Goals

**Goals:**

- Someone building from source without nix can produce a `cy` signed the way the nix build signs it, with the same checks.
- An unhardened `cy` cannot be made the trusted program of a Keychain root, and does not hand out bound secrets, without the owner noticing.
- `cy doctor` shows whether `cy` is hardened, as a problem when the box relies on it.

**Non-Goals:**

- Release binaries, a release workflow and a Homebrew formula (after CI, #25).
- Developer ID signing and notarization (#20); the signature stays ad hoc and every build has a new cdhash, so `cy keychain trust` still asks once after each update.
- A user-facing `--allow-unhardened` switch (the issue's open question: no).
- Refusing the grant path's reads of the Keychain root (`secret:` grants, `cy secret`): an unhardened `cy` can only read the root if it is already trusted, which the gated `migrate` and `trust` now prevent.

## Approach

```
scripts/sign-macos.sh ── cargo build --release ── otool -L (system libs only; libiconv re-pointed)
                      └─ codesign --force --sign - --options runtime ── verify: adhoc, runtime,
                         no entitlements, cy --version, cy doctor says "cy: hardened"

cy keychain init|migrate|trust, cy bind add|remove, cy exec
  └─ hardening::require(<command>) ── codesign::of_self ── exec::check_hardened(seen, "this cy")
       ├─ hardened ─────────────► the command, unchanged
       └─ not hardened ─────────► exit 1: refusing `<command>`: this cy (<path>) is not hardened: <why> … scripts/sign-macos.sh
                                  (debug builds only: CYLINDER_TEST_ALLOW_UNHARDENED lifts it)

cy doctor ── hardening::check ── "cy" field, "cy:" line, warning; unhealthy when a Keychain root exists
```

- **`src/hardening.rs`** owns the self check and the refusal text; it knows nothing about the commands beyond their names.
- **`exec::check_hardened`** is the part of `check_guest` that does not depend on the cdhash, so `cy` holds itself to exactly the bar it holds bound programs to.
- **`bind_cli`** calls `hardening::require` first in each gated command, before any Keychain, manifest or secret access.

## Design Decisions

- **Check the running process, not the file.** `SecCodeCopySelf` gives the dynamic status the kernel enforces (`CS_RUNTIME`, `CS_HARD`, `CS_KILL`, `CS_DEBUGGED`); a static check of the file at `current_exe` could differ from what runs.
- **Refuse at the command, not inside `secrets::root`.** The library functions stay usable from tests in-process (the test binary is never hardened) and the refusal names the command the owner typed. Every command that creates a root item (`migrate`, `trust`, and `bind add|remove` through `Root::save`) or delivers bound secrets (`exec`) is gated.
- **The refusal is a guard against a weak setup, not against an attacker.** Injected code runs before `cy` checks anything; what stops injection is the signature. The refusal keeps the owner from making an injectable `cy` the trusted program and from relying on one, which is the failure the issue describes ("quietly defeated").
- **Test override in debug builds only.** Same pattern as `CYLINDER_PRIV_TEST_ROOT`: compiled out of release builds, so neither the nix build nor the script's `cy` can be talked out of the refusal by the environment.
- **Doctor: warning always, unhealthy only with a Keychain root.** A box with the plain-file root does not rely on hardening yet, and fresh boxes on a developer's cargo build should not fail doctor; once a root exists an unhardened `cy` is a real exposure.
- **A shell script, not `cargo xtask`.** It drives Apple tools (`codesign`, `otool`, `install_name_tool`) and mirrors the nix `postFixup` line by line; an xtask would add a workspace crate for a dozen shell commands.

## Risks / Trade-offs

- [A developer's `cy` (cargo build) now refuses the Keychain, bind and exec commands] → intended; the message names the script, and `cargo test` sets the debug-only override.
- [A toolchain that links non-system libraries (Homebrew or nix clang)] → the script re-points libiconv and otherwise fails with the library's name before signing.
- [`codesign` behavior differs from `rcodesign`] → both produce ad hoc + `runtime`; the script checks the result, and `a_hardened_cy_passes_its_own_check` signs the test `cy` with `codesign -o runtime` and runs it.
