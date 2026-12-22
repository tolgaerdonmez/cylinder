# Approval contract 1.9 (proposal)

Status: **proposed, not frozen** (2026-12-22). It is a list of additions to `contract.md` 1.8 in the change `remote-approval`. That file stays as it is until the owner agrees; task 5.2 of this change then applies the text below to it and to `docs/approval-contract.md`.

Nothing in 1.8 is removed or renamed. An app built against 1.8 keeps working: it shows no choice, sends no scope, and the box takes the narrow one.

## Additions by section

### 2. Rules an app must follow

11. **Offer a scope only when the signed request has `subject.scopes`**, and only the values listed there. Preselect `once`. Send the pick as `constraints.scope`. Without `subject.scopes`, send no scope: the box would refuse the decision.
12. `subject.command` comes from the agent. Show it as the agent's text (rule 6), in a monospaced face, whole. Where the box is enforced, say next to it that cylinder limits the grant to one run and does not check which command runs.

### 4.1 Request

`subject` gains three optional fields:

```json
"subject": {
  "grant": "g_91ab", "profile": "github-worker", "repos": ["acme/lib"], "mode": "user",
  "idle_ttl_ms": 86400000, "max_ttl_ms": 18000000,
  "command": ["git", "push", "origin", "fix-empty-input"],
  "scopes": ["once", "job"],
  "once_ttl_ms": 3600000
}
```

- `command`: the program and arguments the job says it needs the access for, or absent. At most 32 arguments and 2000 characters in total; every argument follows the plain text rule of section 3. The box refuses a command that breaks this; it never rewrites one.
- `scopes`: the scopes the box accepts for this request. Present only when `requester.parent_grant` is set. Version 1 knows `once` and `job`; ignore a value you do not know.
- `once_ttl_ms`: the longest life of the grant when it is approved with `once`. Present with `scopes`.
- `subject.max_ttl_ms` of a request from a job is already cut to what is left of the parent, so it is the time "until the job ends" at most.

What the scopes mean, in the words an app may use:

| `scope` | Label | Means |
|---|---|---|
| `once` | Only this run | One `cy run`. Tokens only while it runs. Ends when it exits, after `once_ttl_ms` at the latest. With a `command`, `cy run` starts that command. The box checks "one run" and the end; it records the command and does not check it. |
| `job` | Until the job ends | A grant of its own under the job's grant, ended with it. The job uses it through its own workspace. The job's first grant does not change. |

In `user` mode (`subject.mode`) a token is not revoked when a grant ends and reaches further than the grant's repositories; in `app-bot` mode it is revoked and restricted. An app may say so next to the mode.

### 4.2 Decision

```json
"constraints": { "max_ttl_ms": 3600000, "scope": "once" }
```

- `constraints.scope` (optional, `approve` only): `once` or `job`. The box accepts it only when the request's `subject.scopes` lists it; otherwise the decision is refused (`constraints`) and the request stays pending.
- No `scope` on a request that offers scopes counts as `once`.
- With `once`, the grant's maximum lifetime is the smaller of `once_ttl_ms` and `constraints.max_ttl_ms`.
- The sentence "No other constraint exists in version 1" becomes "Version 1 has two constraints".

### 5.3 Operations

- `GET /v1/info`: `features` gains `"scope": true`. A hub without it refuses a decision with a scope as `invalid`.
- `GET /v1/grants` and the grant detail: each grant gains `"scope"` (`once`, `job` or `null`) and `"command"` (the array or `null`). `children` already lists a grant's extensions and its grants for one run.
- `last_refusal.code` may be `constraints` when a box refused a scope.
- Activity: the `title` of `grant.approved` names the scope ("for one run", "until fix-123 ends"); `detail` does not repeat it.

### 7. Test vectors

New files: `request-grant-job.json` (a job's request with `command`, `scopes`, `once_ttl_ms`), `decision-approve-scope.json` (one decision per scope for that request). `negative.json` gains `scope-not-offered` and `scope-unknown`.

### If the owner picks option 1 for the relayed word (design D6)

- 5.3, `decided_by`: `quote` can only come from a box without a roster.
- 5.3, activity levels: the line about a `word` grant approved by a relayed quote applies to such boxes only.
- Rule 4 stays: `approve` is signed with the decide key for both tiers.

## Change list entry

- 2026-12-22, 1.9 (proposed): the owner picks the scope of what a job asks for. Additions only.
  - Request: `subject.command`, `subject.scopes`, `subject.once_ttl_ms` (4.1).
  - Decision: `constraints.scope`; no scope on a request that offers scopes means `once` (4.2).
  - Rules 11 and 12 (section 2).
  - `features.scope` in `GET /v1/info`; `scope` and `command` on grants (5.3).
  - Vectors `request-grant-job.json` and `decision-approve-scope.json`; two negative cases (section 7).
  - With option 1 of the relayed word: `decided_by: quote` only from boxes without a roster (5.3).
