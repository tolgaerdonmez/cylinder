---
name: cy-axi
description: "Work with cylinder (`cy`) through `cy axi` - grants, approvals, secret names and health on this box. Use whenever a task needs GitHub or other credentials through cylinder: requesting, checking or ending a grant, asking for more access from inside one, waiting on an approval, or listing a project's secrets."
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
- `cy axi request`: ask for more access from inside a grant, then wait for the answer
- `cy axi whoami`: this box, its GitHub App and the caller's role
- `cy axi secrets`: a project's secret files and key names (never values)
- `cy axi doctor`: health with pre-computed problem and warning counts
- `cy axi setup`: install the session hook or the skill

A grant that needs an approval needs `--what` (what you will do with the access) and `--why` (why the task needs it), in plain words; without both it is refused.

## Who approves

- `word`: the orchestrator decides, in its own name: `cy approve <id> --reason "<why>"` or `cy deny <id> --reason "<why>"`. The reason is stored and shown as the orchestrator's. Give your own reason, and never present it as the owner's yes.
- `strong`: only the owner decides, on a paired device or with `cy approve <id>` at the box. No reason approves it; do not run `cy approve` for the owner.
- A job approves and denies nothing.
- An approval can be for a part: `cy approve <id> --only <capability>` (repeatable) allows what it names and refuses the rest.

## When only a part was approved

- `capabilities` of the grant is what you got, `refused` what you did not get, `note` why. Plan with what you got; what was refused does not work, whatever you try.
- Go on without it if you can. If the task cannot be done without it, ask again with the call in `help[]` and say in `--why` what it is needed for. Do not repeat the same reason.
- When GitHub access was refused, `mode` is `app-bot`: pushes and pull requests come from the box's App.

## More access from inside a grant

- Name the command (`cy axi request ... -- <command>`) when one command needs the access, such as a push. Leave it out when you need the access again and again.
- Whoever approves picks how far it goes. `once`, the default: one `cy run --grant <id>`, which starts the command you named; tokens only while it runs, for an hour at most. `job`: until your job ends, through the workspace you already have.
- `scope` and `help[]` of the approved grant say which one you got and what to run.
- `plugins` of a grant lists access to other systems that an installed plugin gives, and how to use it. It is only there inside `cy run --grant <id> -- <command>`: read the variable it names in that command, and never print it or keep it.

Output is TOON. A pending approval is a normal result whose `help[]` lines say who must act; errors print `error`, `code` and `help` on stdout (exit 1, or 2 for usage).
