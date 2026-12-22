# Proposal

## Why

When a running job asks for more access, the owner can only say yes or no to a child grant that lives as long as the job (`remote-approval`, design D8).
He wants to choose at each approval: "only for this command or use case" or "extend the agent's grant".
He also does not want the relayed word any more, a quote that an orchestrator passes on from the chat: an orchestrator may give access up to a certain level directly, and above that level only he does.

This change builds on `remote-approval` (child grants, signed decisions, `cy-priv` operations for jobs). It is small: one constraint in the decision, two fields in the request, three columns, and one rule about quotes.

## What Changes

- **A job may name the command it needs the access for:** `cy grant … -- <command>` from inside a grant. The box puts it into the signed request, so the owner sees it and it cannot change afterwards.
- **A request from a job offers two scopes**, and the approval picks one:
  - `once`, "only this run": the child grant serves one `cy run`, gives out tokens only while that run lives, and ends when it exits, after one hour at most. With a named command, `cy run` starts that command and no other.
  - `job`, "until the job ends": a child grant that lives as long as its parent. The job keeps using its own workspace and lease; cylinder serves the extra access through them. The parent's record never changes.
- **The choice is signed:** `constraints.scope` in the decision. An approval without a scope means `once`. A box refuses a scope it did not offer.
- **`cy approve <id> --scope once|job`** at a terminal; without the flag it asks, and without a terminal it takes `once`.
- **Two levels (design D6):** an orchestrator decides `word` requests in its own name, with a reason (`--reason`; `--quote` stays as an old name of it), recorded as `decided_by: orchestrator`. Only the owner approves `strong`. **BREAKING:** `workflows=write` and secrets outside `agent/` move from `word` to `strong`, and an owner rule that says `word` no longer asks the owner.
- **Contract 1.9** (`contract-1.9.md` in this folder) lists the additions for the apps. It is applied to `contract.md` of `remote-approval` and to `docs/approval-contract.md`.
- Not in this change: widening a grant that is already approved, scopes for a job's first grant, a limit per command that a box checks (design D2 says why it cannot), the app screens (change `approval-apps`).

## Capabilities

### New Capabilities

- `grant-scope`: the command a job names, the two scopes a request offers, how an approval chooses one, what a grant for one run may do and when it ends, and how an extension is served to the job.
- `owner-word`: what an orchestrator approves in its own name, what only the owner approves, and how each is recorded.

### Modified Capabilities

None. `openspec/specs/` is empty; the rules this change builds on are in the unarchived change `remote-approval`, so the new rules are added requirements. Two of its scenarios are amended when this change is applied (tasks 2.6 and 6.3): "A child never outlives its parent" gains the shorter end of a grant for one run, and "The quote path still works" becomes the orchestrator's own approval. The requirements about quotes and codes in `github-slice`, `cy-axi` and `linux-priv-boxes` are updated with them.

## Impact

- **`crates/cylinder-approval`:** `constraints.scope`, `subject.command`, `subject.scopes`, `subject.once_ttl_ms`, one more check in `check_decision`, new vectors.
- **Core:** `src/grant/` (scope, command, the rules of a grant for one run, serving an extension), `src/approval/` (request fields, applying the scope), `src/commands/run.rs`, `src/commands/credential.rs`, `src/commands/gh.rs`, `src/cli.rs`, `src/config.rs` (`[grants] once_ttl`), `src/state.rs` (three columns).
- **`cy-priv`:** `request` carries the command, `approve` carries the scope, `run` and `mint` apply the rules.
- **`cy-hub`:** grants report `scope` and `command`; the development box and device can ask and decide with them.
- **Plugin `axi`:** `cy axi request … -- <command>` and the skill text.
- **Docs:** `docs/guide.md`, `SECURITY.md`, the contract.
- **Apps:** one picker on the request screen and one label on a grant (design, "Effect on the apps").
