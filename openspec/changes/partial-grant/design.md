# Design

## Context

See proposal.md - Why. What a grant's capabilities do today:

- A grant stores its canonical capabilities and its repositories in one record, `request`. Tokens, the `gh` shim, the git helper, secrets and `cy-priv` all read that record when they are used.
- In `app-bot` mode a token is minted per account with the grant's repositories and one set of permissions for all of them. In `user` mode it is the box's user token, which GitHub cannot narrow (`SECURITY.md`).
- Secrets are read key by key from `secret:` capabilities. `secret_env` names variables for some of them.
- Nothing else is issued from a grant: `k8s:`, `ssh-keys:`, `deploy:` and similar capabilities in a grant are only recorded. Kubernetes role tokens and SSH keys have commands and approvals of their own.
- A decision may carry `constraints`. Boxes and hubs refuse a constraint they do not know.

## Goals / Non-Goals

**Goals:**

- The approver picks per capability; the pick is part of what he signs.
- What he left out is unreachable, not only hidden, wherever the box can enforce anything at all.
- Everything that does not know partial approvals refuses, and never grants all.
- The agent knows what it lacks and why, so it does not run into a wall.

**Non-Goals:**

- Weakening one capability (write to read).
- Changing a grant that was already approved.

## Approach

```text
box:    request with subject.partial = { "required": ["github:acme/app#metadata=read"] }
owner:  app switches or `cy approve --only …`; the decision carries constraints.capabilities
box:    check_decision compares the list with the request it signed itself
        one transaction: request.capabilities := allowed, repos and secret_env narrowed,
                         refused := the rest, mode := app-bot if GitHub access was left out
issue:  reads the narrowed record; no code path knows the old one
```

### What a grant cannot work without

`subject.partial.required` lists capabilities that come along with others and cannot be picked alone.

| Capability | Required when | Why |
|---|---|---|
| `github:<repo or organization>#metadata=read` | any other capability of the same repository or organization is allowed | GitHub adds it to every token by itself, so refusing it would claim something untrue |

Nothing else is on the list:

- `contents`, `pull-requests`, `issues`: each works without the others (reading, commenting, reviewing).
- `workflows=write` without `contents=write` changes nothing useful, but it does no harm and the box does not judge usefulness.
- `secret:` keys: each is its own file or variable. A variable of a refused key is not set.
- Everything else is only recorded.

The rule for all of them: **a required capability is allowed exactly when another capability with the same `provider:resource` is.** So leaving out a whole repository leaves out its `metadata=read` too.

## Design Decisions

### D1: The list names what is allowed

Alternative: name what is refused. Then a list that misses something grants it. Chosen: allowed ones, so that a mistake gives less.

### D2: The box offers it in the signed request

`subject.partial` is there when the request has at least two capabilities that can be picked apart and the box could issue a part (D8). Alternatives: a roster field or the hub's word. As for `subject.scopes`, the app reads it from the bytes it verified.

- **Old box:** offers nothing. A list is refused by the hub (`constraints`) and by the box (unknown constraint).
- **Old hub:** refuses the decision as `invalid`. `features.partial` lets an app see that before.
- **Old app:** sends no list and approves everything, which is what it showed.

### D3: The record is narrowed, and the refused part is kept beside it

Alternative: keep the request as asked and filter where it is used. One forgotten place then grants too much. Chosen: `request` holds only what is allowed, from the approval on, in the same transaction. The refused ones go into a new column `refused`. An older `cy` ignores the column and still sees the narrow record.

- **Repositories:** one whose capabilities were all refused is no longer the grant's.
- **`secret_env`:** variables of refused keys are dropped.
- **The verdict stays.** The approver decided at the level the whole request needed. An orchestrator therefore cannot approve the harmless part of a `strong` request; the agent can ask for that part alone.

### D4: Left-out GitHub access means `app-bot` mode

In `user` mode the job holds the box's user token. If the owner allows `contents=read` and refuses `contents=write`, that token still pushes. Alternatives: refuse partial approvals in `user` mode (the default mode, so the feature would hardly exist), or issue the user token and call the refusal advisory (the opposite of what he asked for). Chosen: such a grant is issued in `app-bot` mode, with a token GitHub limits to what was allowed. The price: pushes and pull requests of that job come from the box's App and not from the developer. Leaving out only `secret:` or other keys does not change the mode.

### D5: Uneven permissions get a token per repository

GitHub gives one set of permissions to all repositories of a token. If the owner allows writing to `acme/app` and only reading `acme/lib`, one token for both would write to both. For a grant with refused capabilities, a call for a named repository gets a token for that repository alone with its permissions. A call that names only the account gets what all repositories have in common, or the organization's own permissions without any repository's.

### D6: Refused means refused for the job too

A job may have a rule that gives it something without asking. What was refused to it, in its own grant or in a request it made, is never given to it at once: such a request needs at least the level at which it was refused. It covers the same access or more on the same resource. It is still decided anew, so the owner can change his mind.

An orchestrator's new grant is not held back: what a rule gives it for the asking was never the approver's to refuse. The guide says to change the rule instead.

### D7: What the agent sees

The result names `capabilities` (allowed), `refused`, the note and `help` with the call that asks for the same profile again. `cy axi` shows the same. The summary of the grant is rewritten to what was allowed.

### D8: Offered only when the App can give it

A part of the GitHub access is issued with the App's own tokens (D4), so the App has to be installed on the repositories and to have the permissions. In `user` mode nobody notices before that it is not. Alternatives: offer it always and fail at issue (after the owner decided); offer only the other kinds of capabilities (a second rule for apps). Chosen: when a request is made that would offer a choice, the box asks GitHub about each repository and account. If the App cannot mint for all of the request, or GitHub does not answer in eight seconds, the request offers no choice and is approved or denied as a whole. The audit record of the request has the reason (`not_partial`).

What changes between the request and the issue is caught at the issue: the grant is `failed` with `grant.partial.app`, which says why to the agent and in the activity. The user token never stands in.

### D9: An extension carries what the job has there anyway

A child grant with the scope `job` serves its repositories instead of the job's first grant. If the owner refused `contents=write` there and the job could read the code before, a token with only the rest would take that away. So the token of such a child also has what the job's first grant allows on the repository. The record and the texts still show only what was approved.

## Risks / Trade-offs

- [The work appears under the App's name after a partial approval] → D4; the contract tells apps to say so next to the switches; the result of the grant has the mode.
- [A request that names several repositories waits for a few GitHub calls before it is stored] → at most eight seconds, and only when there is something to pick and someone has to decide.
- [An agent cannot finish with what it got] → it is told at once, with the way to ask again.
- [On a Mac all of this is advisory for programs of the same user] → as everything there (`SECURITY.md`).
- [Organization capabilities of a token are not limited to repositories] → documented limit; with a partial grant a repository's token does not carry them (D5).

## Open Questions

None.
