# Design

## Context

See proposal.md - Why. What the code does today (contract 1.13):

- A device posts a signed decision to the hub. The hub checks it, stores it and marks the request `submitted`. The box fetches it, checks it again and applies it in one transaction with the grant. The first decision counts; there is no way back but `grant.end`.
- A box gets what waits for it in three ways: the hub starts `cy approvals sync` for the box on its own machine as soon as something arrives; a `cy grant wait` holds a sync call open at the hub for up to 25 seconds and gets a decision the moment it is posted; a box where neither runs syncs from a timer once a minute.
- A box has no process that stays. Its state is one SQLite file, and "time passes" means that the next `cy` command looks at the clock (`grant::sweep`).
- On a box with `cy-priv`, a waiting job carries the hub's answers for its own requests to the privileged side. Commands never travel that way.
- The apps keep a denial unsigned for six seconds, stop that time while a note is written, and send the denial when the app is left. An approval is sent at once.

Settled before this design: the time runs in the box and not in the hub, so that nobody, an orchestrator included, can answer in between; taking back never gives access, the request only waits again; an approved agent waits the six seconds, for every approval.

## Goals / Non-Goals

**Goals:**

- An answer counts from the moment the box has it, with or without the app.
- Six seconds to take it back, measured by the box.
- No path, old or new, grants what was not decided, and no screen says "taken back" before the box did it.
- The smallest change to the box's states: a held answer adds to a waiting request, it does not create a new kind of grant.

**Non-Goals:**

- A way back after the six seconds. That stays `End it` (`grant.end`).
- An undo for decisions made at the box: the owner chose that they count at once (card `cylinder-undo-terminal`, 2026-12-23).
- Protecting a take-back against a job that carries the hub's answers and chooses not to (see Risks).

## Approach

```text
device:  signs approve or deny, posts it at once
hub:     checks, stores, request is `submitted`; starts or answers the box's sync
box:     checks as today, then HOLDS: request and grant stay pending,
         the signed decision is stored with taken_at and until = taken_at + hold
           nobody else can decide            (approval.held)
           decision.undo  before `until`     -> held decision dropped, request waits as before
           decision.hold  (a denial only)    -> until = taken_at + up to 120 s
           the same device denies again      -> replaces the held denial, until = now + hold
         at `until`: checked once more, then applied by today's one transaction
hub:     shows `submitted` with resolution.held.left_ms while the box holds;
         final state, or `pending` again, only from the box's report
agent:   sees `pending` until the answer is final
```

### 1. State and wire

**What the box stores.** The request row gets five columns for the held decision: its bytes, signature and key, `held_at` and `held_until`. The request's `state` stays `pending` and the grant stays `pending`. Every rule that exists for a waiting request (withdrawing, approvals off, a changed plugin, the hub's lost folder) keeps working unchanged, and each of them drops the held decision with the request. Nothing about the grant is touched before the end, so taking back has nothing to restore.

**What everyone sees during the hold.**

| Who | Sees |
|---|---|
| The requesting agent (`cy grant wait`, `show`, `cy axi`) | `pending`, exactly as before the answer. Not that an answer exists, and not which one: an agent that is told "approved" and then loses it, or "denied" and then gets it, acts on a wrong word. |
| Whoever tries to decide at the box | `approval.held`, with the seconds left |
| The hub's lists and the apps | `state: "submitted"` (no new state, so an older app shows what it knows) with `resolution.held.left_ms`; `confirmed_by_box` stays `false` |
| The audit log and the activity | `approval.held` (`routine`), later `grant.approved` or `grant.denied` as today, or `approval.undone` (`notable`) |

**The signed take-back.** `decision.undo` is a command (contract 4.3) with `request` and `decision`, the digest of the decision's bytes, in place of `grant`. Naming the digest means an undo can never hit an answer given after it.

**Which key, and why no Face ID.** The auth key or the decide key, like `grant.end` and `deny`. Taking back restores the state of a few seconds ago, which the box itself had made: the request waits, with the same bytes and the same deadline. It gives nothing. What it can undo is a denial, and then the request is open again to whoever could decide it before: the owner with Face ID, and for `word` an orchestrator. That is the one thing someone with the unlocked phone but without the owner's face gains: for six seconds he can put a `word` request the owner just denied back to where an orchestrator may approve it. It is the same reach the auth key has today, where the app holds the denial and its undo needs nothing at all. A presence prompt for Undo would make the undo of a denial slower than the six seconds allow, and would protect nothing the tier does not protect already: `strong` still needs the owner.

**Who may take back.** Any device on the roster whose tiers include the request's tier: whoever could have given the answer. Not an orchestrator, not a job, and not the owner key: there is no `cy` command for it. An orchestrator that could undo the owner's denial of a `word` request could then approve it, which is exactly what the hold is there to prevent.

**Replay and races.**

- A command is applied once by its id, as today. The same command again reports its first result.
- Undo against the end of the hold: both run under the box's one approval lock. Whoever takes the lock first wins. If the hold is over, the decision is applied first and the undo's result is `expired`.
- Undo against another answer: it names a digest. If that decision is not the one held, the result is `refused`.
- Two devices tap Undo: the first is `applied`, the second finds nothing held and is `refused`; both see the request waiting again.
- A second decision during the hold is refused with `decided`, whoever signs it, except the same device's second denial (point 5).

**A crash or restart.** Nothing is kept in memory. A held decision is a row with an end time; the next `cy` command applies it if the time is over, or leaves it. Applying is the same single transaction as today, so a crash in it leaves the row held and the next look tries again.

**Two devices.** One answers, the other sees `submitted` with who answered, as today. The protocol lets the other device take the answer back; the apps offer Undo only where the answer was given (left out).

**Clocks.** Only the box's clock decides: `held_until` is written and read by the same machine. A device's and the hub's clocks play no part in whether an undo is in time. The hub turns the box's end time into `left_ms` with the box's own "now" from the same sync body, so no clock is compared with another. If the box's clock is set back to before `held_at`, the decision counts as final: a wrong clock can end the undo early, it cannot keep an answer waiting or make it count before it was given.

### 2. Remote boxes, honestly

The six seconds count from the moment the box takes the answer, not from the tap. The ring in the app counts from the tap, so the box's time always ends a little later than the ring: that difference is the margin for the way there.

| Box | The answer reaches it | A take-back within the ring |
|---|---|---|
| The Mac's own | in well under a second: the hub starts its sync | arrives the same way; the sync that took the answer is still there, waiting at the hub for exactly this |
| Remote, an agent waits in `cy grant wait` | in about a second: its call is open at the hub | arrives in about a second: the open call returns for a command too |
| Remote, nobody waits, timer once a minute | at the next timer run, up to a minute after the tap. Until then the request is `submitted` and the app says "Sent to devbox" | lies in the hub next to the answer and comes in the same call: the box holds the answer and takes it back in one go. It cannot be late |

The one case that would be late: the timer run takes the answer and ends, and the undo arrives a moment after. It is closed by a rule for every sync: **a run that takes an answer into hold stays, waits at the hub for that request, and applies the answer when the six seconds are over** (for holds that end within ten seconds). So whichever way an answer reached a box, a process is listening for its take-back until it is final, and the box reports "final" right after and not a minute later.

While it listens it is also the one run that would fetch the next answer: the hub starts one sync at a time on its own machine. So the hub answers it for anything else that waits for the box too. Without that, the second of two cards swiped in a row would reach the box only when the first is final.

What the owner is told is never ahead of the box: the app says "Taking back…" until the command's result comes from the box, "Too late. Already allowed." with `End it` when the box was faster, and it never moves a request back on its own.

Left out: Undo after the ring for an answer that still lies in the hub. It would always work, but it needs a second kind of undo on the screen for one slow case.

### 3. The terminal and orchestrators

- **An orchestrator's decision with a reason counts at once.** The hold is for a finger that slipped; a program does not slip, and every `word` grant in an automated run would take six seconds longer.
- **The owner's `cy approve` and `cy deny` count at once** (his answer on the card `cylinder-undo-terminal`, 2026-12-23). He typed the grant's id and confirmed a prompt that names it; cancelling that prompt is the undo there. A hold would need a take-back command at the terminal, and on a box with `cy-priv` that command would need the passphrase, which nobody types in six seconds.
- **Automatic grants** have no request and no decision. Nothing on their path changes.

So the hold applies to exactly one kind of signer: a device. In the code that is one branch where an accepted decision is applied.

### 4. Expiry, one run, a part, End it

- **Expiry:** the deadline is judged when the box takes the answer. A held request does not expire, in the box or in the hub's own sweep. A request can therefore become final up to six seconds after `expires_at` (two minutes for a denial with a note under way). Taken back after `expires_at`, it waits again and expires at the next look.
- **"Only this run" and a partial approval:** scope, lifetime and the list of capabilities are fields of the held decision. They are applied at the end by the code that applies them today; `once_ttl` and `approved_ttl` count from there. Before that nothing is narrowed, so a take-back leaves the request offering everything.
- **`End it`:** after the end, as today. During the hold there is no grant to end; the apps show Undo in its place. A `grant.end` that arrives anyway withdraws the request, as it does for any waiting grant.

### 5. A note after a denial

Today "Say why" stops the app's own clock. The box's clock cannot be stopped from outside, and the note belongs to the signed decision. Two small rules give the same behaviour:

- `decision.hold` moves the end of a held **denial** to at most two minutes after the box took it. The app sends it when the note opens. An agent waiting longer for a no loses nothing.
- **The same device may deny again while its denial is held.** The second denial, with the note, takes the place of the first and is held for six seconds from then, so the note can still be undone.

If the app goes away while the note is open, the denial stands and becomes final without the note. If the second denial comes too late, it is refused with `decided` and the app says so. An approval can neither be held longer nor replaced: yes to no, or no to yes, is Undo and a new answer.

### 6. Old and new together

`hold_ms` in the signed request tells a device that the box holds decisions; `features.undo` tells it that the hub passes take-backs on. An app offers Undo only with both.

| Box | Hub | App | What happens |
|---|---|---|---|
| old | any | any | No `hold_ms`: the decision counts at once. A new app shows no Undo. A new hub refuses `decision.undo` for the request; if one reaches the box anyway, the box refuses the unknown command. |
| new | old | new | The box holds for six seconds; the agent waits. No `features.undo`: no Undo on the screen. The old hub ignores the box's "held" report and shows `submitted`, then the final state. |
| new | old | old | As the row above. |
| new | new | old | The old app posts as before; the box holds; the app shows `submitted`, then the final state. Its own six seconds for a denial come first, so that denial is final twelve seconds after the swipe. No undo of an approval, as before. |
| new | new | new | This change. |

In every row the decision is applied by the same check and the same transaction as today, and only after the box's own time. Nothing in a hub or an app can shorten that time.

### 7. Both apps

The design the owner chose stays: the bar on the iPhone's deck and the last line of the Mac's list, with the draining ring and six seconds.

| Moment | Text | Offered |
|---|---|---|
| After a no | "Denied" | "Say why", ring and "Undo" |
| After a yes | "Allowed", or "Allowed 2, refused 1" | ring and "Undo"; after the ring "End it" |
| The answer is not at the box yet | "Sent to devbox" | ring and "Undo" |
| Undo tapped | "Taking back…" | nothing |
| Undo tapped, box not reached yet | "Taking back… waiting for devbox" | nothing; listed with the answers under way |
| Box took it back | the card is back where it was | as before the answer |
| Box was faster, after a yes | "Too late. Already allowed." | "End it" |
| Box was faster, after a no | "Too late. Already denied." | nothing |
| Undo could not be sent or was refused | "Could not take it back" | "Show" |
| Note sent in time | "Denied, with a note" | ring and "Undo", six seconds anew |
| Note too late | "Denied. The note came too late." | nothing |
| Older box or older hub | "Denied" or "Allowed" | no "Undo", no "Say why"; "End it" after a yes |

What changes underneath: a denial is signed and sent on the swipe (the hint under the card, "Let go. You can undo it.", stays true); leaving the app sends nothing; Undo sends a command and waits for the box; nothing here asks for Face ID. With VoiceOver the Mac asks the box for thirty seconds after a denial, as it gives today.

## Design Decisions

### D1: A held answer belongs to a waiting request

Alternative: apply the decision at once and mark the grant "not yet usable", then reverse it on undo. Reversing an approval means restoring the capabilities, repositories, mode and summary a partial approval narrowed; one forgotten field leaves a grant that is narrower or wider than what was asked. Chosen: nothing changes before the end, and the undo deletes one row's worth of columns.

### D2: Final by the clock, applied by whoever looks next

Alternative: final when some process applies it. Then the undo works for an unknown time on a quiet box, and the six seconds mean nothing. Chosen: after `held_until` no take-back is accepted, whoever arrives first; the sync that took the answer stays to apply it, so the report is not late either.

### D3: The take-back is a command

Alternatives: a second kind of decision (`undo`), or a new signed object. A command already has an id that is applied once, an expiry, a queue in the hub, a result and an event. Chosen: two new command names. An older box refuses a command it does not know by name, which is the right answer there.

### D4: The request says that its box holds

Alternatives: a roster field (changes only when the owner signs a roster) or the hub's word (the hub cannot know what a box does). As for `subject.scopes` and `subject.partial`, the app reads it from the bytes it verified.

### D5: No new request state on the wire

Alternative: `state: "held"`. An app or tool that matches states would treat it as unknown. `submitted` already means "a device decided and it is not final"; `resolution.held` says the rest to those who know it.

### D6: The box reports "held" in a form an older hub ignores

A new value in a field an older hub reads strictly would make it refuse the whole sync body. Chosen: `state: "pending"` with a new optional field `held`, and `undone` after a take-back. An older hub skips such a report.

### D7: No fallback to the app's own six seconds

Alternative: keep today's unsigned waiting for boxes without `hold_ms`. Two undo machines in the apps, one of which sends on leaving and one of which does not, is what this change removes. Against an older box the apps answer at once and offer no Undo.

### D8: The time is a setting of the box

`[grants] hold`, default `6s`, at most `30s`, `0` for off. The owner chose six seconds; the setting exists so that tests of the apps and the VM test need not wait six real seconds, and so that the feature can be switched off on one box without another release.

## Risks / Trade-offs

- [Every approval from a device takes six seconds longer for the agent] → the owner chose it. `cy approve` at the box and orchestrators are not slower.
- [On a box with `cy-priv`, a job that carries the hub's answers can leave a take-back out and wait six seconds] → the box then makes the approval final; the app says "Too late. Already allowed." and offers `End it`, which travels through the box's own sync within a minute. The job cannot forge the box's report, so the owner is never told "taken back". Named in `SECURITY.md`. The stronger fix, the box's own syncer asking the hub once more at the end of the six seconds, is left out: it needs the privileged side to start a network call.
- [Someone with the unlocked phone can reopen a `word` request the owner just denied, for six seconds] → as today in the app's own undo; `strong` is unaffected (point 1).
- [The auth key can keep a denial held for two minutes] → the agent waits longer for a no; nothing is granted.
- [A request becomes final up to six seconds after its deadline] → only when it was answered before the deadline.
- [On a Mac all of this is advisory for programs of the same user] → as everything there (`SECURITY.md`).
- [An old app's denial takes twelve seconds] → until the app is updated; nothing is granted meanwhile.

- [A sync stays for twenty seconds at most, and an answer may come late in it] → when no agent waits, that answer counts at the next run, up to a minute later. Its take-back still reaches the box at once on the Mac, and with it on a box with the timer.
- [A held request whose box goes silent stays `submitted` at the hub] → only its box can say how it ended. When the box leaves the roster, the hub lets the request run out.

## Open Questions

None. The owner answered both cards on 2026-12-23. `cylinder-undo-terminal`: `cy approve` and `cy deny` at his terminal count at once. `cylinder-undo-small`: Undo asks for no Face ID; after a yes the ring and Undo come first and `End it` after them; the texts of point 7 as written; a denial waits up to two minutes for its note and counts without it when he leaves; no Undo and no "Say why" against a box older than this change.
