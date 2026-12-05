# Design

## Context

See proposal.md - Why, and the scout report `data/cylinder-codehash/report.md` (threat model, experiments E1-E6). `cy` has no daemon: every call is a short process, so the program that receives a bound secret must be started by `cy` itself. Measurements this change adds (macOS 27, a throwaway keychain, interaction off unless noted):

| Keychain experiment | Result |
|---|---|
| item created with `SecAccessCreate(trusted = [cy])`, read by that `cy` | read, no prompt; ACL entry `decrypt …` = `cdhash H"<cy>"`; no partition-list entry |
| read by another binary, or the same code re-signed (new cdhash) | `errSecAuthFailed`, no dialog |
| another binary overwrites the data or deletes the item | allowed, even with the `encrypt` entry restricted to `cy` |
| the trusted binary changes the ACL (`SecKeychainItemSetAccess`) | raised a SecurityAgent password dialog despite interaction being off |
| sops with `SOPS_AGE_KEY_FILE=/dev/fd/3` (a pipe) | only the first recipient stanza sees the key: sops re-reads the file per stanza |

So the Keychain keeps the root **secret** but not **intact**, and changing an ACL always costs a prompt.

## Goals / Non-Goals

**Goals:**
- Against any program of the same user (not root): no reading of bound values, of the box identity or of the owner key's authority; no running of a changed or different program with bound values; no injection into `cy` or the bound program.
- No prompt ever appears unless the owner runs an owner command on a terminal.
- Unbound secrets keep working; boxes without a Keychain root behave as before.

**Non-Goals:**
- Root, the kernel, SIP off, a compromised `cy` build, or the owner approving a bad program.
- Protecting what a bound program outputs (a session cookie a login helper prints belongs to whoever ran `cy exec`).
- Integrity of the Keychain item against deletion (denial of service stays possible).
- Option D (Developer ID, data-protection keychain, Secure Enclave) and Linux.

## Approach

```text
owner, once:   cy keychain migrate ─► Keychain item {identity, owner key, pins}  ACL = [cy cdhash]
owner:         cy bind add login --program P --secret f/k ─► manifest [[binding]] (signed) + pin
caller:        cy exec acme/app login
   cy ─ Keychain root (interaction off) ─ default branch manifest (verify with root owner key)
      ─ binding (pin must match) ─ decrypt f/k inside cy (age + sops MAC)
      ─ posix_spawn(P, suspended, env = PATH/HOME/CYLINDER_SECRETS_FD, fds 0,1,2,3)
      ─ SecCodeCopyGuestWithAttributes(pid) + SecCodeCheckValidity + flags + entitlements
          ok ─► audit delivered ─► write JSON to fd 3 ─► SIGCONT ─► wait ─► exit status
          no ─► SIGKILL + reap ─► audit refused ─► exit 4 "program changed: cdhash X, approved Y"
grant path:    secrets service ─► refuses keys bound in the manifest or pinned in the root
```

- `crates/cylinder-sys` holds every FFI call (spawn, code signatures, Keychain items) so the rest of the workspace keeps `unsafe_code = "forbid"`.
- `secrets::root` owns the Keychain item and its marker; `identity::box_identity` consults it first, so every existing reader uses the Keychain transparently.
- `secrets::sopsfile` decrypts sops JSON inside `cy`; the service uses it for every age read, `cy exec` for bound reads.
- `exec` holds the run-time check (a pure function over what the kernel reported) and the suspended spawn; `bind_cli` holds the commands.

## Design Decisions

- **The binding lives in the signed manifest, and the box pins it in the Keychain.** The manifest travels with the project (other boxes, review in git) and only the owner can sign it. But an older signed manifest stays valid forever, so a push of an older one could drop a binding (freeing its keys for the grant path) or bring back an older cdhash. The pin in the Keychain root (written only by `cy` when the owner binds on this box) closes that on the box that bound. Alternative: a monotonic serial in the manifest - needs a writable floor somewhere anyway, which is the same item.
- **Exact cdhash, not a signing requirement.** That is the owner's ask ("if the code changes, refuse") and needs no Apple identity; the price is a passphrase per helper update.
- **One Keychain item for everything.** Since any same-user program can overwrite or delete the item, a forged payload must never be able to keep the real identity next to an attacker's owner key; one item means overwriting it loses the identity, so tampering only denies service.
- **Rewrite instead of changing the ACL after a cy update.** Changing an ACL always prompts (measured), and the new `cy` already needs one prompt to read the old item. `cy keychain trust` reads once (one owner prompt) and then deletes and re-creates the item under its own cdhash, through a staging item so no step can lose the identity.
- **Decrypt inside `cy`, not in sops over a pipe.** sops re-reads its key file for every recipient, so a one-shot pipe fails unless the box is the first recipient (measured), and an unhardened sops holding the key could be attached to when developer tools are enabled. Owner writes still need sops; on a Keychain box they use the owner's identity (already handled that way by owner commands).
- **The check reads the running process, by pid, while it is suspended and unreaped.** The pid cannot be reused, and the kernel answers for the code actually mapped - no file-check-then-exec race.
- **A test probe, not a mock.** The tests sign a real program with the hardened runtime and drive the real kernel check.

## Risks / Trade-offs

- [Same-user program deletes or overwrites the Keychain item] → denial of service only; `cy keychain status`/`cy doctor` report it. A recreated item has another recipient, so secrets stop decrypting rather than going elsewhere; the owner should not `cy box add` a recipient that changed without reason.
- [The owner answers a Keychain prompt for the wrong program] → prompts only come from `cy keychain trust` on a terminal; the runbook says to check the program named in the dialog and the cdhash `cy` printed.
- [A bound program's own bugs or its output] → keep helpers small and fixed (argv in the binding, servers in the code); the output belongs to the caller.
- [`cy exec` itself is callable by any same-user program] → it runs only the approved code with fixed argv; the caller gets the program's output, not the secrets.
- [Bindings on a box that never pinned them follow the latest signed manifest] → rollback protection holds where the owner ran `cy bind add`; documented.
- [The owner signing key file stays readable] → it is sealed with Argon2id; a strong passphrase matters (unchanged by this change).
- [Linux] → not covered: the equivalent is a `cylinder` user starting the program and checking a root-owned path (fs-verity or IMA), with `SO_PEERCRED`/pidfd for sockets - a follow-up.

## Open Questions

- Whether `Always Allow` at the `trust` prompt differs from `Allow` on macOS 27 is not measured (no dialog may be raised in tests); `trust` rewrites the ACL either way.
