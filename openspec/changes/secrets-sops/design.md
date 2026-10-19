# Design

## Context

See proposal.md - Why.
V1 gave the journal, the audit log and the kernel; V4 gave project policy read from a default-branch commit cylinder resolves itself (`project-source`) and per-project scopes.
Grants, workspaces, `cy run`, the redactor and the `strong` passphrase factor are V2 (`github-slice`), built in parallel on V1; this change builds on V4 and does not depend on V2.
Spike §15.1 proved the sops mechanics with sops 3.13.3: per-box age recipients, `--value-stdin`, `updatekeys` + `rotate` for removal, and that `--config` must be explicit.
Constraints: no daemon; agents can write the project repository and, on macOS, anything the owner's user can (K-4); values must never be in argv, temp files, output or audit.

## Goals / Non-Goals

**Goals:**

- One read function the grant path can call with a grant's capabilities and get exactly the allowed values, verified against the owner's signature.
- Owner commands that keep `recipients.toml`, `.sops.yaml`, the secret files and the signed manifest consistent, one passphrase per command.
- No ambient state (inherited `SOPS_*`, `~/.config/sops`, `~/.ssh`, a parent `.sops.yaml`) can change what sops does.

**Non-Goals:**

- Grants, workspaces, `cy run` and how values reach a child process (V2 calls the `secrets` service).
- Default tiers for `secret:` capabilities (P-2 tables, V2) - the kernel decides them like any capability.
- SSH transport for `box add/receive`, the `cylinder` user and its NixOS VM test (V6).
- Rollback protection: a default-branch revert to an older signed manifest with its older ciphertext is accepted (the values were the owner's); noted as a risk.

## Approach

```
owner (checkout)                                         job read (any box)
cy secret init|allow|set, cy box add|remove              secrets service ← grant caps
   │                                                        │
   ├─ recipients.toml ──generate──► .sops.yaml              ├─ project-source.resolve(project) → commit
   ├─ Sops wrapper (env cleared, HOME empty, --config)      ├─ project-source.file(commit, manifest/sig/secret)
   │     encrypt | set --value-stdin | updatekeys | rotate  ├─ verify sig with owner_key (owner config)
   ├─ identity: box (state/root/age.key) or owner (op read) ├─ sha256(ciphertext) == manifest entry
   └─ manifest: carry valid entries + written files         └─ sops decrypt --extract '["key"]' (box identity, stdin → stdout)
        sign with owner key (unsealed by passphrase)            → SecretSet { file/key → value }
```

- **Layout.** `recipients.toml` is the single source for recipients; `.sops.yaml` is regenerated from it before every sops call and written next to it, so a human running sops by hand sees the same rules. Files are JSON so cylinder reads key names and the sops recipient list with `serde_json` without decrypting.
- **Wrapper.** One `Sops` value builds every command: `env_clear`, `PATH`, `HOME` = a fresh empty `0700` temp dir, optional `SOPS_AGE_KEY`; the global `--config <file>` always first. Encryption of a new file pipes `{}` through `sops encrypt /dev/stdin --filename-override <path>` and writes the ciphertext from stdout. Reads pipe the ciphertext from the git blob through `sops decrypt --extract '["<key>"]'` with `--filename-override`.
- **Identities.** The box identity is generated natively (X25519, bech32 `AGE-SECRET-KEY-1…`/`age1…`) and stored like V2's root store files (`0600`, refused when loose). The owner signing key is ed25519, sealed with Argon2id + ChaCha20-Poly1305 - the same primitives V2 uses for its passphrase - so the two can merge into one owner factor later. The owner's age identity is read with `op read` only inside owner commands.
- **Manifest.** Deterministic TOML (`version`, `project`, `[files]` sorted); signature over `"cylinder-secrets-manifest/1\n" || bytes`. On re-sign, the previous manifest counts only if its signature verifies under the configured owner key; entries carry over only when the file's current hash still matches.
- **Service.** `secrets` is a service trait with one method `read(project, capabilities)`; the `secrets-sops` plugin injects `project-source` and gets its settings (state directory, sops program, owner key, identity mode) through owner config plus a host intercept, like `project-git`.

## Design Decisions

- **Sign a manifest of ciphertext hashes over trusting the merge path.** Alternative: trust any file on the resolved default branch (P-5 alone). A worker can get a planted file merged; only a signature the agent cannot produce separates owner-written files from planted ones (AR-11).
- **Owner signing key sealed by passphrase over a key in 1Password.** Alternative: keep the signing key in 1Password next to the owner's age identity. The owner wants fewer 1Password prompts; the passphrase is the `strong` factor already planned (P-9) and costs one prompt per `secret set`, matching the phase table.
- **Pin the verifying key in owner config over committing it.** Alternative: `recipients.toml` names the owner's public key. Anything in the repository is writable by agents; the owner config is owner-controlled on every box (synced by nix).
- **Extract one key per sops call over decrypting the file.** Alternative: decrypt the whole file and filter. Filtering would still put the other keys' values in cylinder's memory; `--extract` keeps them inside sops (about 10 ms per key, spike §15.1).
- **JSON secret files over YAML.** Alternative: `.sops.yaml` files as in report §7. Reading key names and recipients without decrypting needs a parser; `serde_json` is already a dependency and a YAML crate is not.
- **Box identity in the state directory over the SSH host key.** Alternative: `ssh-to-age` of `/etc/ssh/ssh_host_ed25519_key`. The host key is root-only and its exposure would let an attacker impersonate the box (AR-22); the mode exists but is refused unless `cy` is root.
- **The read path takes capabilities, not a grant id.** Alternative: wait for V2's grant store. A capability list is the narrowest contract both V2 and a third-party grant engine can call.

## Risks / Trade-offs

- [macOS: same-user processes can read `age.key` and the sealed signing key file and run sops themselves] → K-4: tiers are advisory on macOS; the passphrase still keeps agents from signing; Linux moves the files to the `cylinder` user (V6).
- [`SOPS_AGE_KEY` is visible in the child's environment to same-user processes] → same K-4 boundary; it never reaches argv or disk.
- [A rotate list cannot prove values were rotated at their source] → the list is the owner's checklist; old ciphertext stays in git history by design (S-4).
- [Rollback to an older signed state] → accepted for v1 (Non-Goals); a signed sequence number checked against the state DB can be added later.
- [Parallel V2 code also adds a secret value type and terminal input] → kept in `src/secrets/` so the merge can swap in V2's `redact::Secret` and approval passphrase.
