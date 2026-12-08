# Design

## Context

See proposal.md - Why, and the scout report `data/cylinder-codehash/report.md` (threat model, experiments E1-E6). `cy` has no daemon: every call is a short process, so the program that receives a bound secret must be started by `cy` itself. Measurements this change adds (macOS 27, a throwaway keychain, interaction off unless noted):

| Keychain experiment | Result |
|---|---|
| item created with `SecAccessCreate(trusted = [cy])`, read by that `cy` | read, no prompt; ACL entry `decrypt …` = `cdhash H"<cy>"`; no partition-list entry |
| read by another binary, or the same code re-signed (new cdhash) | `errSecAuthFailed`, no dialog |
| another binary overwrites the data or deletes the item | allowed, even with the `encrypt` entry restricted to `cy` |
| the trusted binary changes the ACL (`SecKeychainItemSetAccess`) | raised a SecurityAgent password dialog despite interaction being off |
| `cy` saves the root after another program swapped the item for one any program may read | with an in-place data write the root would land in the swapped item; `cy` now only creates items, so it deletes the swapped one and creates its own (test `a_swapped_item_never_receives_the_root`) |
| another program plants an item under the root's name before the first `migrate` | refused unless `root/age.key` holds the same identity; a matching item is rewritten with `cy`'s ACL (test `migrate_never_adopts_a_planted_item`) |
| sops with `SOPS_AGE_KEY_FILE=/dev/fd/3` (a pipe) | only the first recipient stanza sees the key: sops re-reads the file per stanza |

So the Keychain keeps the root **secret** but not **intact**, and changing an ACL always costs a prompt. Debugger attach was not measured: an attach attempt can raise a Developer Tools authorization dialog, and no dialog may appear in tests. The box these numbers come from runs with SIP enabled and Developer Mode off.

## Goals / Non-Goals

**Goals:**
- Against any program of the same user (not root): no reading of bound values or of the box identity; no running of a changed or different program with bound values; no code injection through the dynamic loader (`DYLD_*`) into `cy` or the bound program. Such a program can still delete or replace the Keychain root; that only denies service (see Risks).
- No prompt ever appears unless the owner runs an owner command on a terminal.
- Unbound secrets keep working; boxes without a Keychain root behave as before.

**Non-Goals:**
- Root, the kernel, SIP off, a compromised `cy` build, or the owner approving a bad program.
- Protecting what a bound program outputs (a session cookie a login helper prints belongs to whoever ran `cy exec`).
- Integrity of the Keychain item against deletion or replacement by a same-user program (denial of service stays possible). Telling a replaced item from `cy`'s own needs an anchor outside that user's reach: a separate user, or Option D's data-protection keychain.
- Debugger attach beyond what macOS enforces for hardened processes without `get-task-allow`. `cy exec` refuses a process with `get-task-allow` or `CS_DEBUGGED`, and `cy bind add` refuses a `get-task-allow` program (both tested), but no attach was attempted; with SIP off or Developer Mode on nothing is claimed.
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
- **One Keychain item for everything.** Since any same-user program can overwrite or delete the item, a forged payload must never be able to keep the real identity next to an attacker's owner key; one item means overwriting it loses the identity, so a replacement decrypts none of the box's files. `cy` still cannot tell a replaced item from its own.
- **The root is only written by creating an item.** A write into the item found under the root's name (an in-place data update) would go into whatever item is there; a same-user program can swap in one anyone may read between `cy` loading the root and saving pins, and would then receive the identity. Every write (pins, `trust`, a `migrate` re-run) creates a staging item and then the main item, each with `cy`'s own ACL and read back; the crate has no call that writes into an existing item. For the same reason `migrate` adopts an existing item only when `root/age.key` holds the same identity or the marker shows this box migrated before, and rewrites it with `cy`'s ACL.
- **Rewrite instead of changing the ACL after a cy update.** Changing an ACL always prompts (measured), and the new `cy` already needs one prompt to read the old item. `cy keychain trust` reads once (one owner prompt) and then deletes and re-creates the item under its own cdhash, through a staging item so no step can lose the identity.
- **Decrypt inside `cy`, not in sops over a pipe.** sops re-reads its key file for every recipient, so a one-shot pipe fails unless the box is the first recipient (measured), and an unhardened sops holding the key could be attached to when developer tools are enabled. Owner writes still need sops; on a Keychain box they use the owner's identity (already handled that way by owner commands).
- **The check reads the running process, by pid, while it is suspended and unreaped.** The pid cannot be reused, and the kernel answers for the code actually mapped - no file-check-then-exec race.
- **A test probe, not a mock.** The tests sign a real program with the hardened runtime and drive the real kernel check.

## Risks / Trade-offs

- [Same-user program deletes the Keychain item] → denial of service; `cy keychain status`/`cy doctor` report `missing`.
- [Same-user program replaces the Keychain item with its own identity and owner key] → `cy` cannot tell and uses it, but that identity decrypts none of the box's files and the program never learns the real one (it cannot read the old item, and `cy` never writes into an item it did not create). Manifests the owner signed fail if the owner key was swapped; bindings and pins under a swapped key can only cover files encrypted to the attacker's own recipient. So existing secrets stay closed and the box stops working. The one way it turns into disclosure is the owner encrypting new secrets to the box's new recipient: `cy box add` already refuses to change a registered box's recipient without `cy box remove` first, and the runbook says not to re-register a recipient that changed without a known reason.
- [Debugger attach] → not measured (see Non-Goals); `cy` and bound programs are hardened without `get-task-allow`, and `cy exec` refuses a process flagged as debugged.
- [The owner answers a Keychain prompt for the wrong program] → prompts only come from `cy keychain trust` on a terminal; the runbook says to check the program named in the dialog and the cdhash `cy` printed.
- [A bound program's own bugs or its output] → keep helpers small and fixed (argv in the binding, servers in the code); the output belongs to the caller.
- [`cy exec` itself is callable by any same-user program] → it runs only the approved code with fixed argv; the caller gets the program's output, not the secrets.
- [Bindings on a box that never pinned them follow the latest signed manifest] → rollback protection holds where the owner ran `cy bind add`; documented.
- [The owner signing key file stays readable] → it is sealed with Argon2id; a strong passphrase matters (unchanged by this change).
- [Linux] → not covered: the equivalent is a `cylinder` user starting the program and checking a root-owned path (fs-verity or IMA), with `SO_PEERCRED`/pidfd for sockets - a follow-up.

## Open Questions

- Whether `Always Allow` at the `trust` prompt differs from `Allow` on macOS 27 is not measured (no dialog may be raised in tests); the runbook says `Allow`, and `trust` rewrites the item either way. The prompt itself is proven by the owner's rehearsal in `runbook.md` (section 3a).
