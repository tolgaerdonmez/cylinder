# Proposal

## Why

Agents need static secrets (API keys without a minting API) without the owner's password manager on their path, and those secrets live in the project repository where agents can write.
sops and age give confidentiality per box, but not authenticity: anyone can encrypt a brand-new file to a published box recipient (AR-11), so cylinder must decide which files it trusts and which keys each job may see.
This is phase V5 `secrets-sops` of the build order (requirements v3 §17) and covers S-1 to S-7.

## What Changes

- Repository layout: a project keeps `.cylinder/recipients.toml` (the project name, the owner's age recipient, named box recipients, and which boxes each secret file is encrypted to), a generated `.cylinder/.sops.yaml`, sops-encrypted JSON files under `.cylinder/secrets/`, and an owner-signed `.cylinder/secrets.manifest` with its signature `.cylinder/secrets.manifest.sig`.
- Per-box recipients (S-1): every file is encrypted to the owner plus the boxes `recipients.toml` lists for it; files under `prod/` may list no box, so they stay owner-only.
- Thin sops wrapper (S-3): cylinder runs the `sops` program with a cleared environment and an empty private `HOME`, passes the generated `.sops.yaml` with `--config` on every call, passes values on stdin (`--value-stdin`) and reads decrypted values from the child's stdout into memory; no secret value is ever in argv or a file written by cylinder.
- Box identity (S-5): `cy box identity` generates this box's age identity natively for the user running `cy` and stores it in a `0600` file under the state directory; it prints only the public recipient. Using the SSH host key as the identity is refused unless `cy` runs as root.
- Owner signing key and manifest (S-7): `cy secret owner-key init` creates an ed25519 owner signing key sealed with the owner's passphrase; its public half is pinned in each box's owner config. Every owner write (`cy secret set`, `cy secret allow`, `cy box add`, `cy box remove`) re-signs the manifest (file → SHA-256 of its ciphertext), which costs one passphrase per command. Only files already covered by a valid signed manifest, or written by the command itself, are signed.
- Reading for jobs (S-2, S-7): a replaceable `secrets` service (first-party plugin `secrets-sops`) returns exactly the keys a job's granted `secret:<owner>/<repo>/<file>/<key>#read` capabilities name. It reads the manifest, its signature and the secret files only from the cylinder-resolved default-branch commit, refuses any file the owner-signed manifest does not cover with a matching hash, and extracts each granted key alone, so other keys of the same file never reach the job.
- 1Password only for the owner (S-6): `cy box add` and `cy box remove` read the owner's age identity once per command through the `op` program (`op read <reference>` from the owner config); `cy secret set`/`allow` use this box's own identity when it can decrypt the file and fall back to the owner identity otherwise; the job read path never runs `op`.
- Removing a box (S-4): `cy box remove <name>` drops the box from every file, runs `sops updatekeys` and `sops rotate` on each file it could read, re-signs the manifest and prints the list of values (file and key) the owner must rotate at their source, because git history keeps the old ciphertext.
- CLI: `cy box identity|add|remove`, `cy secret init|owner-key init|set|allow|list|verify`. Owner commands work on a checkout (`--repo-dir`, default the current directory) and never commit; the owner commits and pushes `.cylinder/`. No command prints a secret value.
- `cy doctor` gains a secrets section: the `sops` program and its version, the pinned owner key and this box's identity.

## Capabilities

### New Capabilities

- `secret-files`: repository layout, per-box recipients, owner-only production files, owner commands and box removal (S-1, S-4).
- `sops-wrapper`: how cylinder invokes sops and how secret values move (S-3).
- `secret-identities`: the box identity, the owner signing key and the owner's 1Password identity (S-5, S-6).
- `signed-secret-manifest`: what the owner signs and which files cylinder trusts (S-7).
- `job-secret-access`: per-job key separation through the `secrets` service (S-2).

### Modified Capabilities

None - `openspec/specs/` is still empty because the earlier changes are not archived yet.
The `project-source` service (V4 `resolved-project-inputs`) gains a file read at a resolved commit; that is an additive interface change stated in `signed-secret-manifest`.

## Impact

- Code: new `src/secrets/` (recipients, sops wrapper, identities, manifest, owner operations, the `secrets` service and value type); changes to `src/project/{mod,git}.rs` (file read at a commit), `src/plugins.rs` (the `secrets-sops` plugin), `src/policy.rs` (built-in config enables it), `src/main.rs` (commands, doctor) and `src/lib.rs`.
- Dependencies: `x25519-dalek`, `bech32` (age identities), `ed25519-dalek` (manifest signatures), `argon2`, `chacha20poly1305`, `getrandom`, `zeroize`, `rustix` (terminal and effective uid), `tempfile` (the empty sops `HOME`).
- External tools: `sops` (≥ 3.10, for `--value-stdin`) on every box that reads secrets; `op` only where the owner adds or removes boxes; `nix/package.nix` adds `sops` to the test inputs.
- State: `<state>/root/age.key` and `<state>/root/owner-signing.json` (both `0600`); audit records `secret.*` and `box.*` in the existing log; no schema change.
- Out of scope: grants, workspaces and `cy run` (V2: they call the `secrets` service with a grant's capabilities), the P-2 default tiers for `secret:` capabilities (V2), SSH-driven `box add/receive`, the `cylinder` user and the NixOS VM test of S-5 (V6, which owns that user), and the GitHub-API project source.
