# Design

## Context

See proposal.md - Why.
The manifest (`.cylinder/secrets.manifest`) is signed with the owner's ed25519 key; boxes verify it with the owner key pinned in their config or Keychain root and read only from the project's default branch, resolved through `project-source` (`project-git`), which falls back to the last fetched commit and marks it `stale` when the origin cannot be reached.
Three paths read secrets on a box: the `secrets` service (`cy run`, and `cy-priv`'s decrypt op on Linux privileged boxes), `cy exec` (bound secrets, macOS, Keychain root required) and `cy secret verify` (read-only check).
The Keychain root (codehash-exec) already pins approved bindings so an older manifest cannot bring back another program; this change generalises that to the whole manifest.

## Goals / Non-Goals

**Goals:**

- An older, genuinely signed manifest is refused by any box that has seen a newer one.
- No extra step for the owner: every signing command moves the serial forward.
- Existing projects keep working, with one explicit command to opt in.
- A possibly stale default branch is visible on `cy run` and blocks `cy exec`.

**Non-Goals:**

- Protecting a box that has never read the project (first use is trusted).
- Freshness against a withheld update (an attacker who blocks the fetch, or never pushes the newer manifest, keeps the box on the newest manifest it saw); the stale rules make the blocked-fetch case visible, nothing more.
- Protecting the record from a same-user program (macOS) or root (Linux): deleting the Keychain item or the state file resets the box to first use (issue #20 covers Keychain item replacement).
- A signed timestamp or expiry on manifests.

## Approach

```
owner checkout                         default branch                    box
cy secret set …                                                          
  previous = verify(checkout manifest)                                   
  seen = box record(project)                                             
  previous.serial < seen ? refuse (pull first)                           
  sign {serial = max(previous, seen) + 1}  ──push──►  manifest v3        
                                                       serial = N  ──►   read (cy run / cy exec)
                                                                           verify signature, project
                                                                           N < record ? refuse (secret.rollback)
                                                                           N > record ? record N
                                                                           stale ? cy exec refuses / cy run warns + audits
```

- `manifest`: parses versions 1-3; `serial` is part of the signed text.
- `serials` (new): `highest(state, project)` and `admit(state, project, serial)` under a file lock; reads both the Keychain root and the state file and takes the higher value, writes to the Keychain root when the box has one, else the file.
- `service` and `bind_cli` call `admit` right after the signature and project checks, before anything is decrypted.
- `owner` computes the next serial and refuses an out-of-date checkout; `cy secret sign` re-signs.

## Design Decisions

- **Serial counter, not a hash chain.** A chain (each manifest names its parent's hash) also catches forks, but needs the box to keep the chain and breaks on legitimate branch merges; a counter is one integer per project and matches the issue's proposal.
- **Equal serial accepted.** The same manifest is read many times; refusing equal serials with different content would need a content hash in the record and would break an owner who signs twice from a stale checkout before pushing. The owner-side check (refuse a checkout older than the record) makes that case rare.
- **Record on read, not on sign.** On a single Mac the owner's box is also a box; recording at signing time would make it refuse its own default branch whenever the owner signs locally and then discards the change. The signing box still reads the record to pick the next serial.
- **Keychain root when present.** Only the trusted `cy` can write the root item, so a same-user program cannot lower the record without destroying the root; the state file is the fallback for file-identity boxes and Linux (where the state directory belongs to the `cylinder` user on privileged boxes).
- **Stale: refuse `cy exec`, warn `cy run`.** The owner's rule: `cy` reads the default branch on purpose, so a stale view is a fact to show; `cy exec` guards the most sensitive keys (bound to one program) and refuses, `cy run` keeps working offline but says so and leaves an audit trail.

## Risks / Trade-offs

- [The record is a trust anchor that can be deleted] → documented in README limits; on macOS it lives in the Keychain root, which only `cy` writes.
- [Concurrent reads raising the record] → updates take a file lock; the Keychain write happens only when the serial rises.
- [Older `cy` builds refuse version 3 manifests] → intended (they would ignore the serial); the README says so, and boxes must update `cy` before the owner signs with the new one.
- [A Keychain write on the read path can fail] → the read fails (fail closed) with the Keychain error; it only happens when the serial rises.
