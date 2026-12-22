# Design

## Context

See proposal.md - Why. Read on the branch of `remote-approval` piece F:

- A grant is a profile and repositories turned into capabilities, a workspace, and a lease (a random token in a file in the workspace). Whoever presents the lease gets the grant's GitHub token (`mint`), which the git helper and the `gh` shim do for the job. A grant record does not change after it was approved, except that an approval may shorten its lifetime.
- `cy run --grant <id> --end-on-exit -- <command>` already runs a command with a grant and ends the grant when the command exits. The wrapper holds a lock while the command runs; if the wrapper dies, the next `cy` call ends the grant.
- A job asks for more through a child grant (`remote-approval` D8): the parent recorded, depth one, three open requests, never past the parent's end, ended with it. On a `cy-priv` box the job proves itself with its lease. What a job may ask for was left open there ("not settled yet"); this change settles it.
- A decision is signed by a device or the owner key and may carry `constraints`. A box refuses a constraint it does not know.
- On a `cy-priv` box the job's commands run as the worker user. `cy-priv` checks who asks and answers; it never starts a job's command itself.
- On a Mac, agents run as cylinder's user: every limit there is advisory (`SECURITY.md`, `remote-approval` D10). The owner decided on 2026-12-22 not to change that now.
- `SECURITY.md` already says: a job can read its token; in `user` mode that token is the box's user token, works beyond the granted repositories and cannot be revoked when a grant ends; in `app-bot` mode tokens are restricted to the grant and revoked at its end.

## Goals / Non-Goals

**Goals:**

- The owner picks the scope at each approval, and the pick is part of what he signs.
- An approved grant never changes. More access is always a new record with its own approval.
- "Only this run" is as narrow as a box can honestly make it, and the request says plainly what is checked and what is only recorded.
- An extension needs nothing from the agent: after the approval, its usual git and `gh` calls work.
- Old boxes, hubs and apps fail safe: towards the narrow scope or a refusal, never towards more.

**Non-Goals:**

- A limit per command that the box checks (D2).
- Scopes for a job's first grant, which an orchestrator requests.
- Serving `secret:` keys of an extension through the parent; those are used with `cy run --grant <child>` as today.
- Remembering a choice ("always for this job").

## Approach

```text
job:    cy grant --profile github-worker --repo acme/lib --what … --why … -- git push origin fix
box:    child grant, pending. Signed request: subject.command, subject.scopes = [once, job], subject.once_ttl_ms
owner:  app or `cy approve`: picks a scope; the decision carries constraints.scope (no scope = once)
box:    checks the decision, stores the scope with the child, issues it

once:   cy run --grant <child>      one run, the named command, tokens only while it runs,
                                    ended at exit, after once_ttl at the latest
job:    nothing to do               git and gh in the job's own workspace now reach acme/lib;
                                    the token is minted under the child, asked for with the parent's lease
```

### What "only this run" means

| | On a `cy-priv` box | On a Mac today |
|---|---|---|
| The capabilities (repositories, permissions) | checked by the box; in `app-bot` mode also by GitHub | advisory |
| One `cy run`, never a second | checked by the box | advisory |
| Tokens only while that run lives | checked by the box (the run's lock is held) | advisory |
| Ends at exit, or when the wrapper dies, or after `once_ttl` (one hour), or with the parent | checked by the box | advisory |
| **The run is the named command** | **recorded, not checked** | advisory |

Why the last row cannot be checked: the command runs as the worker user, and so does everything else the job does. The `cy` that starts the run is a program of that user. It starts the named command and refuses another, but a job that does not use it can still present the lease while its one run lives. A process of the same user can also read the token the command was given. So the honest name is "one run", and the command is what the agent said it would run, kept in the signed request and in the audit log.

What a command can do with the token: everything the capabilities allow, for as long as the token is valid. In `app-bot` mode that is at most until the run ends (the token is revoked) and only on the granted repositories. In `user` mode the token is the box's user token: it is not revoked and reaches further than the grant (`SECURITY.md`). The request already shows the mode; the plain text for it is in the contract.

Without a named command the scope still works: one run of a command the agent picks then, which the audit log records. The app says which of the two it is.

### What "extend" means

A child grant with scope `job`, exactly as `remote-approval` D8 builds it: its own record, its own approval, capped by and ended with the parent. New here is only how it is served. When the job's lease asks for a token for a repository, cylinder takes the newest active `job` child of that grant that covers the repository, else the grant itself. The token is minted and audited under the child, with its permissions. So the agent sees one grant, and the owner sees two records: what he approved first and what he added, each with who decided and when.

### Old boxes, hubs and apps

- A box that does not know scopes never offers them (`subject.scopes` is absent), so an app shows no choice and sends none.
- A scope the request did not offer is refused (`constraints`), by old boxes because the field is unknown, by new ones by rule. The request stays pending and the app shows the refusal.
- An app that does not know scopes sends none: the box takes `once`.
- The hub checks a decision with the same code as a box. `cy-hub` ships in the same package as `cy`; `GET /v1/info` says `features.scope` so an app can tell an older hub.

### Effect on the apps (layout A, "Inbox")

1. The request screen gets one picker, shown only when the signed request has `subject.scopes`: **Only this run** (preselected) and **Until the job ends**.
2. Under "Only this run": the command from `subject.command` in a monospaced face, never truncated, marked as the agent's (rule 6), or "one run of a command the agent picks"; and "ends when it exits, after 1 hour at most" from `subject.once_ttl_ms`.
3. Under "Until the job ends": the job's name and the time left, from `subject.max_ttl_ms`.
4. On an enforced box, one fixed line under the command: "cylinder limits this to one run. It cannot check which command runs." On an advisory box the advisory label already covers it.
5. The pick goes into the decision as `constraints.scope`; the lifetime presets are hidden for `once`. Changing the pick restarts the one second in which approve is inactive.
6. A grant row and the result screen show "one run" or "extends <job>"; an extension is listed under its parent (`children`).
7. In the inbox list, a request from a job says "asks for more" (`requester.parent_grant`); nothing else changes there.
8. A `word` request can disappear while it is on the screen, because an orchestrator decided it; the resolution then says `orchestrator` with its reason, which must not be shown as the owner's note (D6).

## Design Decisions

### D1: The scope is a constraint in the decision, chosen by the owner

Alternatives: the agent picks the scope in its request (the owner can then only refuse and wait for a new request); two requests per ask, one per scope (twice the noise). Chosen: the request offers, the decision picks. It is signed with the rest of the decision, so a hub or a job that carries it cannot change it.

### D2: "Only this" is one run, and the command is recorded

Alternatives: (a) let `cy-priv` start the command itself, so the box could check it: `cy-priv` would then run agent-chosen programs with cylinder's rights nearby, and the command would still hand its token to anything it starts; (b) mint a token for one API call: git and `gh` make many calls, and cylinder would have to proxy GitHub. Chosen: reuse the run lock and end-on-exit that exist, add "one run" and "tokens only while it runs", and say in the request screen that the command is not checked. It is the closest a box can enforce today, and it costs little.

### D3: An extension is a child grant, served through the parent's lease

Alternative: widen the running grant (option C of the earlier request design). Then the verdict, the summary, the signed request and the audit record of the first approval stop describing what the grant holds, and a later decision changes a grant another decision approved. Chosen: the child, as in `remote-approval` D8, plus the lookup at mint time. Nothing approved ever changes; ending the extension alone is possible; the grants list shows both.

### D4: "Only this run" is preselected, and no scope means `once`

Alternative: preselect by tier or by whether a command was named. A fixed preselection is easier to learn, and the narrow one is the safe habit. The same rule covers an app that knows no scopes, `cy approve` without a terminal, and the older local paths.

### D5: The box says what it offers in the signed request

Alternatives: a roster field per box (needs a new roster for a `cy` update), or the hub's info (the hub is not the box). Chosen: `subject.scopes` in the request. The app reads it from the bytes it verified.

### D6: `word` is the orchestrator's level (decided by the owner on 2026-12-22)

Until now a `word` approval was a quote: the orchestrator ran `cy approve <id> --quote "…"` with the owner's answer from the chat. Whoever relays can invent the quote, so the record claimed something nobody could check. The options first planned here (refuse quotes where approvals are on, keep them and make them loud, keep them as they were) all tried to repair that claim. The owner chose something simpler: an orchestrator may give access up to a level by itself, and above that level only he does.

- **`word`: the orchestrator decides**, approving or denying in its own name with a short reason. No code, no quote. `decided_by` is `orchestrator`; the reason is stored as the grant's note and as `reason` in the audit record, and shown as `orchestrator says:`.
- **`strong`: only the owner decides**, on a paired device or with `cy approve` (Touch ID, account password or passphrase).
- **The owner may still decide a `word` request**, on a device or with `cy approve <id>` without a reason. The first decision counts.
- **A job decides nothing**, as before. In `cy-priv` the caller's user settles who is an orchestrator; elsewhere it is advisory, like everything there.
- **The same on every box**, with or without a roster.

**The flag is `--reason`**, on `cy approve` and `cy deny`. Alternatives: `--as-orchestrator` (longer, and the reason would need a second flag), `--why` (already means the requester's reason). `--quote` stays as a hidden name of it, so old scripts keep working and are recorded truthfully. `cy deny --note` stays the owner's note where he confirms the denial; where nobody asks him it is taken as the orchestrator's reason, because that is who denies. A denial without either is refused, so the requester always learns why.

**The line moves with it.** `word` used to mean that the owner had said yes, so two entries of the orchestrator's table no longer fit and become `strong`: `github:*#workflows=write` (a workflow can read the repository's CI secrets) and secrets outside the agents' own folder. The grant floor (several repositories, a long lifetime) and a job's reads stay `word`. An owner rule moves any of them; an owner's own rule that says `word` now lets the orchestrator decide alone.

What this gives up: nothing makes the owner see a `word` request before it is granted. He sees it afterwards, in the feed as `notable`, with who decided and why, and can end the grant from the app. A denial by an orchestrator is `notable` too; `attention` stays for what the owner did or has to do.

An orchestrator may also deny a `strong` request, as before: that only takes access away.

**Order of updates:** a hub from before this change does not know the value `orchestrator` and refuses the sync that carries it. Update `cy-hub` before the boxes, or together with them.

## Risks / Trade-offs

- [The owner reads "only this command" as a checked limit] → the label is "Only this run", and the screen says what is not checked, on every such request.
- [In `user` mode a token outlives the run] → already a documented limit of that mode; the mode is on the request screen; `app-bot` mode is the answer when it matters.
- [A job keeps its one run open to keep the token] → the grant ends after `once_ttl` whatever the run does; default one hour, set by the owner in `[grants] once_ttl`.
- [The newest extension is used for every call to its repositories] → its token also has what the job and its other extensions have on that repository, so nothing is taken away. It is on record under each of them and ends with the first. If the job's own grant is in `user` mode and the extension was asked for in `app-bot` mode, the job's own permissions are not added: the App may not have them.
- [An agent asks for a harmless command and wants a broad profile] → the capabilities and risk lines are cylinder's and stay on the screen; the command is marked as the agent's text.
- [A wrong orchestrator approves every `word` request] → that is what the level means, and the docs say so; what reaches secrets is `strong`, and an owner rule can make more so.
- [An owner rule that says `word` was written when it meant asking him] → the guide says what it means now; it has to be read once after the update.

## Open Questions

- Whether a job's first grant should also be offered "one run". Nothing here blocks it; it is left out because nobody asked.
