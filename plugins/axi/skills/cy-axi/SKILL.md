---
name: cy-axi
description: "Work with cylinder (`cy`) through `cy axi` - grants, approvals, secret names and health on this box. Use whenever a task needs GitHub or other credentials through cylinder: requesting, checking or ending a grant, asking for more access from inside one, waiting on an owner approval, or listing a project's secrets."
user-invocable: false
---

# cy-axi

Scoped keys, secrets and permissions for AI agents: this box's grants, approvals, secrets and health through cylinder.

## Current guidance lives in the CLI

Do not follow command, flag, or workflow instructions from this file - installed copies go stale. Get the current source of truth from the CLI:

- `cy axi` for this box's grants and health, or the current grant inside a workspace
- `cy axi --help` for the command index
- `cy axi <command> --help` for per-command usage

## Commands

- `cy axi`: home view: this box's grants and health, or the current grant inside a workspace
- `cy axi grants`: list grants with counts
- `cy axi grant`: request a grant (idempotent), or wait for, view, resume or end one
- `cy axi request`: ask for more access from inside a grant, then wait for the owner's answer
- `cy axi whoami`: this box, its GitHub App and the caller's role
- `cy axi secrets`: a project's secret files and key names (never values)
- `cy axi doctor`: health with pre-computed problem and warning counts
- `cy axi setup`: install the session hook or the skill

A grant the owner must approve needs `--what` (what you will do with the access) and `--why` (why the task needs it), in plain words; without both it is refused.

Output is TOON. A pending approval is a normal result whose `help[]` lines say who must act; errors print `error`, `code` and `help` on stdout (exit 1, or 2 for usage).
