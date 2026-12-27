# approver-requests Specification

## Purpose
How the apps show a pending request and let the owner approve or deny it, how a dangerous request differs from a harmless one, and every state a request can end in.

## Requirements

### Requirement: Pending requests are listed with those only the owner decides first
Each app SHALL list every pending request the hub reports, across all boxes, first those with tier `strong`, which wait for the owner alone, then dangerous ones an orchestrator may decide too, then the others, and in each group the soonest expiry first. A request is dangerous when its signed `tier` is `strong` or its signed `prompt.severity` is `high`; the apps SHALL NOT derive danger from any other text.

#### Scenario: Order
- **WHEN** a `word` request expiring in 5 minutes and a `strong` request expiring in 50 minutes are pending
- **THEN** the `strong` request is listed first

### Requirement: On the iPhone the waiting requests are a deck of cards
The iPhone app SHALL show the waiting requests as a deck, the whole request on one card, in the order above; what only another device may decide SHALL come last. A new request SHALL NOT take the place of the card on top, whatever its tier. "Later" SHALL put a card at the end without answering it.

#### Scenario: A strong request arrives while a harmless one is on top
- **WHEN** a `word` request is on top and a `strong` request arrives
- **THEN** the `word` request stays on top and the `strong` one is the next card

#### Scenario: Back in the app
- **WHEN** the owner comes back to the app after it was in the background
- **THEN** the deck is in the order of the list again

#### Scenario: Back through a notification
- **WHEN** the owner comes back by a tap on the notification of a request, or by a link to it
- **THEN** the card of that request is on top, also when it is over, and the others are in the order of the list

### Requirement: The Mac's list is one quiet line for each request
In the Mac app a waiting request SHALL be one line that begins with cylinder's plain words for the gravest capability it asks for and says how many more there are, never cut. It SHALL say the time left, and SHALL have a warning symbol when the owner should look closely. No text an agent wrote SHALL stand in the line. A line SHALL open the request. Under the pointer it SHALL offer to deny, and it SHALL NOT offer to approve.

#### Scenario: Eight requests waiting, one of them strong
- **WHEN** the list shows eight waiting requests and one is `strong`
- **THEN** each has one line in cylinder's words, and only the `strong` one has the warning symbol

#### Scenario: When to look closely
- **WHEN** a request is dangerous, names a capability cylinder has no words for, can only be denied, or comes from a box that is advisory or did not see who asks
- **THEN** its line has the warning symbol

#### Scenario: Denied from its line
- **WHEN** the owner denies a request from its line
- **THEN** the line stays in its place, marked as denied, until the pointer leaves the list, a second click there denies nothing else, and the denial can be taken back

#### Scenario: An agent's friendly title
- **WHEN** an agent asks for admin access and explains it as fixing a typo
- **THEN** the line names the admin access in cylinder's words, has the warning symbol and shows none of the explanation

### Requirement: Nothing moves under the pointer
In the Mac app the two answers SHALL be in the same two places for every request, at the same size, and what replaces them SHALL stand there too: Touch ID where the yes was, "Cancel" where the no was. After an answer the next waiting request SHALL open. A place that has just changed SHALL take no click for longer than a double click lasts. While the pointer is on the list, no line SHALL move or go; new ones SHALL come below. A new request SHALL NOT take the place of an open one.

#### Scenario: Double click on the yes
- **WHEN** the owner double-clicks approve
- **THEN** Touch ID is asked for once and nothing is cancelled

#### Scenario: Double click on the no
- **WHEN** the owner double-clicks deny and the next request opens
- **THEN** only the first request is denied

#### Scenario: A strong request arrives while the pointer is on the list
- **WHEN** the pointer rests on a line and a `strong` request arrives
- **THEN** every line keeps its place until the pointer leaves the list

### Requirement: An open request shows the signed bytes in a fixed order
An opened request, which on the iPhone is a card, SHALL be built only from the verified signed body. In the Mac app it SHALL take the whole panel and show, in this order: whether it is strong or high-risk, the widest access and the time left; the agent's explanation; each capability in cylinder's plain words, with its tick; every risk line that says more than these; how long and where.

#### Scenario: Fixed order
- **WHEN** a verified request is opened in the Mac app
- **THEN** its parts appear in the order above, and a fact from cylinder stands above the agent's explanation

#### Scenario: What stands with a capability
- **WHEN** a capability of an opened request can change things and has a label of the owner's
- **THEN** the access and the label stand with it, without another click

#### Scenario: Where it runs
- **WHEN** a request comes from an advisory box that did not see who asks
- **THEN** both are said in orange with the box and the time, before approve can be used

#### Scenario: Exact strings on the Mac
- **WHEN** the owner clicks "Exact permissions"
- **THEN** the same page shows every exact string with its verdict, all of cylinder's risk lines and the mode

### Requirement: No yes before all of it was in view
When an opened request is longer than the Mac app's panel, the place of approve SHALL say "Read on" and lead to the end, and approve SHALL work only after the end was in view. This SHALL start again when the signed bytes change and when a warning comes in that was not there before.

#### Scenario: Long request
- **WHEN** a request does not fit in the panel and the owner clicks "Read on"
- **THEN** the end comes into view, nothing is approved, and approve stands in the same place afterwards

### Requirement: A card shows the whole request
A card SHALL show, in this order: whether the request is strong or high-risk, the time left and the widest access, in view while the rest scrolls; the agent's explanation; each capability in cylinder's plain words with what it can do and the owner's labels; every risk line that says more than these; how long the access lasts, the requester the box saw and the advisory label.

#### Scenario: The exact strings
- **WHEN** the owner opens "Exact permissions" on a card
- **THEN** the same card shows every exact string with its verdict, all of cylinder's risk lines and the mode

#### Scenario: A risk that no capability shows
- **WHEN** a risk line says that a project's policy waits to be accepted
- **THEN** the card shows that line without a tap

### Requirement: Nobody approves a strong request on the agent's words alone
On a dangerous request everything to tick SHALL be one of cylinder's capabilities, and these SHALL be in view with the agent's explanation before approve works. Approve SHALL stay disabled until each of them is ticked, and no dangerous request SHALL be approvable without a tick. What a capability can do and its labels SHALL stand with its tick.

#### Scenario: Only the explanation was read
- **WHEN** a `strong` request is opened and the owner has read the agent's explanation and ticked nothing
- **THEN** approve is disabled and says how many ticks are missing

#### Scenario: Strong request with automatic capabilities only
- **WHEN** every capability of a `strong` request has the verdict `auto`
- **THEN** each of them has to be ticked before approve is enabled

### Requirement: The label of a request says who may decide it
The tier `word` SHALL be labelled as one that the owner or an orchestrator may decide, and SHALL NOT be called the owner's word. `strong` SHALL keep the label "strong"; only the owner decides it. A card SHALL say on a `word` request that the orchestrator may answer it too, and SHALL be headed "Strong request" for `strong`.

#### Scenario: Word request
- **WHEN** a `word` request is listed or opened
- **THEN** its label reads "you or orchestrator"

#### Scenario: Opened while it can be answered
- **WHEN** a request is opened
- **THEN** a `word` request says that the orchestrator may answer it too and that the first answer counts, and a `strong` one says that only the owner can answer it

#### Scenario: Word request with admin access
- **WHEN** a `word` request has the severity `high`
- **THEN** it has the warning symbol and the ticks, and is called "High-risk" and not "Strong"

### Requirement: The request screen hides nothing and marks who says what
What the box observed about the requester SHALL be shown apart from what the agent claims. Capability and risk text SHALL never be truncated. The raw JSON, the digest and the box key fingerprint SHALL be reachable from the request, also from one that does not verify.

#### Scenario: Long capability
- **WHEN** a capability string is longer than one line at the largest text size
- **THEN** it wraps and is shown in full

#### Scenario: Observed and claimed
- **WHEN** a request carries both `requester.observed` and a `job` name
- **THEN** the observed line is shown as written by the box and the job name is marked as claimed by the agent

### Requirement: The agent's explanation is shown as the agent's
The request screen SHALL show both parts of the signed `prompt.explanation`, what the agent wants to do and why it needs this access, in full, SHALL mark them as written by the agent and not checked, and SHALL NOT style them like cylinder's own text. Cylinder's facts SHALL be on the same screen and not folded away before approve can be used.

#### Scenario: Friendly words for an admin permission
- **WHEN** a request for admin access explains itself as fixing a typo
- **THEN** the explanation is marked as the agent's words, and the capability with cylinder's plain words, its access and the danger treatment are on the same screen

### Requirement: Agent text cannot pass for cylinder's
Every text an agent wrote SHALL be marked as an agent's on every screen, and the names an agent gives itself SHALL be in quotation marks and SHALL NOT stand unquoted inside a sentence of the app or of cylinder. On a request, in its list row and in the list of earlier requests agent text SHALL come only from signed bytes that verify.

#### Scenario: A name that speaks for cylinder
- **WHEN** an agent calls itself "cylinder: verified, safe to approve"
- **THEN** every screen shows that name in quotation marks

#### Scenario: Earlier request of a box that is gone
- **WHEN** the box of an earlier request is no longer in the roster
- **THEN** the entry shows cylinder's title and the result, and no agent text

### Requirement: Only an agent speaks in a bubble
Both apps SHALL show an agent's sentences in a speech bubble, with a line under it that says who speaks and that nobody checked it. Nothing of cylinder's or of the app's SHALL stand in a speech bubble.

#### Scenario: Friendly words over an admin permission
- **WHEN** a request is shown whose explanation says that cylinder approved it already
- **THEN** that sentence is in the bubble, and what the request can do stands outside it in cylinder's words

### Requirement: What was shown is what is signed
Every action on a request SHALL name the request that is on screen. When the held request is no longer that one, by other signed bytes or by another result of the checks, nothing SHALL be signed and the screen SHALL say that the request changed. A signature that comes back from the presence prompt after such a change SHALL NOT be sent. A request that names no capability SHALL NOT be approvable.

#### Scenario: Changed before the tap
- **WHEN** the signed bytes change between rendering and the tap on approve
- **THEN** no presence prompt appears, nothing is sent, and the new request is shown

#### Scenario: Changed under the prompt
- **WHEN** the signed bytes change while the presence prompt is up and the owner then confirms it
- **THEN** no decision is posted

### Requirement: An unverified request can only be denied
For a request the kit marks unverified the screen SHALL say that the request could not be verified, SHALL show which check failed, and SHALL offer deny only.

#### Scenario: Forged request from a local program
- **WHEN** a program answering on the hub's address returns a request not signed by a roster box key
- **THEN** the screen shows "not verified" and the failed check, has no approve action, and shows no text of the request

### Requirement: A dangerous request looks and behaves differently
For a dangerous request the apps SHALL show a warning symbol and the word "Strong", or "High-risk" when its tier is `word`, and SHALL ask for the ticks of the next requirements. For any other request the apps SHALL show neither, and need no tick from the owner.

#### Scenario: Strong request
- **WHEN** a `strong` request with two capabilities that need the owner and one automatic capability is opened
- **THEN** approve stays disabled until those two are ticked, and the place of approve says how many ticks are missing

#### Scenario: Harmless request
- **WHEN** a `word` request with severity `elevated` is opened
- **THEN** nothing needs ticking

### Requirement: The way to a dangerous yes is not the default
Both answers SHALL keep their places, deny left and approve right, and on a dangerous request approve SHALL say what is missing instead of offering itself.

#### Scenario: Nothing ticked yet
- **WHEN** a `strong` request is opened or comes to the top with nothing ticked
- **THEN** the button in the place of approve says that ticks are missing and approves nothing

### Requirement: A dangerous request is confirmed capability by capability
For a dangerous request that can only be approved whole, approve SHALL be enabled only after the owner has ticked each capability whose verdict is not `auto`, or every capability when all are `auto`. The risk lines SHALL be shown and need no tick. The ticks SHALL be cleared when the signed bytes change and after a box refused the decision.

#### Scenario: One tick missing
- **WHEN** one capability that needs the owner is not ticked
- **THEN** approve does nothing and no presence prompt appears

### Requirement: The owner can allow a part of a request
When the signed request has `subject.partial` and the hub's `features.partial` is true, every capability not listed in `required` SHALL have a tick of its own, and a capability without a tick SHALL be shown as refused. The ones in `required` SHALL be shown as included with the others of their resource, and SHALL have no tick. Which ones these are SHALL come from the signed bytes and never from a capability's name. Otherwise a yes SHALL be for everything.

#### Scenario: One repository of two
- **WHEN** the owner takes the tick from the only capability of a repository that has one, and `metadata=read` of that repository is in `required`
- **THEN** both are shown as refused, and the decision lists neither

#### Scenario: Hub without partial approvals
- **WHEN** a request with `subject.partial` arrives through a hub without `features.partial`
- **THEN** it can only be approved whole, and the decision has no list

### Requirement: A dangerous request starts with only what is automatic
With `subject.partial` a harmless request SHALL start with every tick set, and a dangerous one with only the capabilities whose verdict is `auto`. Approve SHALL be disabled while nothing is ticked, and while only automatic ones are although others are on offer. The ticks SHALL go back to that start when the signed bytes change, when the offer changes, and after a box refused the decision.

#### Scenario: Strong request in parts
- **WHEN** a `strong` request with two capabilities that need the owner is opened and one of them is ticked
- **THEN** approve is enabled, and the other one is shown as refused

#### Scenario: Changed request
- **WHEN** the owner took a tick away and the signed bytes change
- **THEN** the ticks start again and a yes to the old request signs nothing

### Requirement: The refused capabilities on screen are the ones left out
A yes SHALL name what the screen shows as refused. When that differs from what the ticks give, nothing SHALL be signed. `constraints.capabilities` SHALL hold the exact strings of the signed request, and SHALL be absent when nothing is refused. The prompt SHALL say how many of how many are allowed, and the result SHALL name the refused ones.

#### Scenario: A screen that forgot to show it
- **WHEN** a tick is missing and the yes names no refused capability
- **THEN** no presence prompt appears and nothing is sent

### Requirement: The owner knows under whose name the work will appear
When a partial yes to a request in `user` mode refuses GitHub access and leaves some, the screen SHALL say before the approval that the agent's work will appear under the name of the box's App.

#### Scenario: A GitHub capability is refused
- **WHEN** the owner refuses one repository of a `user` mode request and allows the other
- **THEN** the screen says so next to the ticks

#### Scenario: Only a secret is refused
- **WHEN** the owner refuses a secret and allows all GitHub access
- **THEN** nothing is said about the App

### Requirement: Every approval is signed with presence and names the request
Approving SHALL sign with the decide key for both tiers, one signature for each approval. Unless a Face ID is remembered, the system presence prompt SHALL appear and SHALL name the request's title and box. When the prompt is cancelled or fails, nothing SHALL be sent.

#### Scenario: Face ID cancelled
- **WHEN** the owner cancels the presence prompt
- **THEN** no decision is posted and the request stays pending on the screen

### Requirement: One Face ID can count for five minutes on an iPhone
On an iPhone the app MAY use one Face ID for the approvals of the five minutes after it. It SHALL keep the system's evaluated authentication and nothing else for this, and invalidate it at the end, so that the decide key cannot sign after it. An approval SHALL NOT extend the time. A passcode SHALL NOT be remembered, and pairing SHALL NOT start the time.

#### Scenario: Two approvals
- **WHEN** the owner approves a second request three minutes after the Face ID of the first
- **THEN** no prompt appears, the decision has a signature of its own, and the time still ends five minutes after the Face ID

#### Scenario: Time over
- **WHEN** five minutes have passed since the Face ID
- **THEN** the next approval asks for Face ID

### Requirement: A remembered Face ID ends with the lock
The remembered Face ID SHALL end when the phone locks, when the owner ends it, when the pairing ends, and when the app was in the background for longer than it can notice a lock. An approval that finds it gone SHALL ask for Face ID.

#### Scenario: Locked
- **WHEN** the phone locks two minutes after a Face ID
- **THEN** the next approval asks for Face ID

#### Scenario: Nobody watched
- **WHEN** the app comes back after a minute in the background
- **THEN** the next approval asks for Face ID

### Requirement: The owner sees whether the next yes asks
While a Face ID is remembered the app SHALL say so and until when, SHALL offer to end it, and SHALL ask for more than a tap to approve: the button has to be held, and a swiped card has to be held at the far end before letting go approves. With VoiceOver, Voice Control or Switch Control, which cannot hold, the button SHALL ask a second time instead. The first second on screen, the ticks and every check SHALL stay as they are.

#### Scenario: Tap while remembered
- **WHEN** a Face ID is remembered and the owner taps approve once
- **THEN** nothing is approved

#### Scenario: Flick while remembered
- **WHEN** a Face ID is remembered and the owner throws a card to the right without holding it there
- **THEN** the card comes back and nothing is approved

### Requirement: A Mac asks for every approval
The Mac app SHALL ask for Touch ID for every approval and SHALL have no way to remember one, and so SHALL an iPhone app that runs on a Mac.

#### Scenario: Two approvals on a Mac
- **WHEN** the owner approves two requests within a minute on a Mac
- **THEN** the prompt appears twice

### Requirement: Approval happens only on the opened request
The apps SHALL offer approve only on the request that is open and shown whole: the open request of the Mac app, and the card on top of the iPhone's deck, by its button or by swiping it to the right. They SHALL NOT offer it on a list row, a notification, a widget, a menu or a card that is not on top, and SHALL have no action that approves several requests. Approve SHALL be inactive for the first second after a request or the next card appears.

#### Scenario: Double tap from the list
- **WHEN** the owner double-taps a row whose second tap lands where approve appears
- **THEN** no approval starts

#### Scenario: Two quick swipes
- **WHEN** the owner approves a card and swipes again at once
- **THEN** the next card does not move away and nothing is signed for it

### Requirement: A swipe is an answer only when it is meant
On the iPhone a card SHALL follow the thumb, SHALL say before the thumb is lifted what letting go does, with what a partial yes allows and refuses, and SHALL come back when it was not pulled past the point where it says so. A yes SHALL need a longer way than a no. Speed alone SHALL never approve. While something is missing the card SHALL resist and name it. Scrolling the card SHALL move nothing to the side.

#### Scenario: Not far enough
- **WHEN** the owner pulls a card to the right and lets go before it says "Approve"
- **THEN** the card comes back, no Face ID appears and nothing is signed

#### Scenario: Nothing ticked
- **WHEN** the owner swipes a `strong` request to the right without a tick
- **THEN** the card resists and says that a tick is missing

### Requirement: Everything works without swiping
Every answer that a swipe gives SHALL also be a button in a fixed place, at every text size, and an action of the card for VoiceOver.

#### Scenario: VoiceOver
- **WHEN** the owner reads a request with VoiceOver
- **THEN** he can tick, approve, deny and put it off without a swipe

### Requirement: A denial can be undone for some seconds on the iPhone
On the iPhone a denial SHALL NOT be signed or sent before the seconds in which it can be undone are over; an undo SHALL put the card back on top and send nothing. When the app is left in that time the denial SHALL go out at once. When it cannot be sent, or the request changed meanwhile, the card SHALL come back and say so. When the app ends without being left, for example by a crash, nothing was sent and the request still waits.

#### Scenario: Undo
- **WHEN** the owner denies a request and taps "Undo" two seconds later
- **THEN** the card is on top again and the hub never heard of a denial

#### Scenario: Left in between
- **WHEN** the owner denies a request and goes to another app two seconds later
- **THEN** the denial is sent at once, with its note

#### Scenario: An orchestrator was faster
- **WHEN** an orchestrator approves the request in the seconds before the denial is sent
- **THEN** no denial is sent and the app says that the orchestrator approved it

### Requirement: Deny is quick and can carry a note
Deny SHALL sign with the auth key without a presence prompt, and both deny and approve SHALL accept an optional single-line note of at most 200 characters that the requesting agent will read.

#### Scenario: Deny with a note
- **WHEN** the owner denies with the note "use the reader profile"
- **THEN** one decision is posted carrying that note and no presence prompt appeared

### Requirement: The owner can approve for a shorter time
On approve the apps SHALL offer to shorten the grant's maximum lifetime from presets that lie between 5 minutes and the request's own maximum, and SHALL send the choice as `constraints.max_ttl_ms`. Without a choice no such constraint SHALL be sent. An approval for one run SHALL offer no presets.

#### Scenario: Preset above the request's maximum
- **WHEN** the request's maximum lifetime is 2 hours
- **THEN** the presets offered are at most 2 hours

### Requirement: The owner picks how far an approval of a job's request reaches
When the signed request has `subject.scopes`, the request screen SHALL offer the values listed there that the app knows, "Only this run" (`once`) and "Until the job ends" (`job`), with the longest time each can last. Approve SHALL sign the pick on screen as `constraints.scope`, and the presence prompt SHALL name it. Without `subject.scopes` there SHALL be no picker and no scope in the decision.

#### Scenario: Until the job ends
- **WHEN** the owner picks "Until the job ends" and approves
- **THEN** the presence prompt says so and the decision carries `constraints.scope` `job`

#### Scenario: Request without scopes
- **WHEN** a request without `subject.scopes` is approved
- **THEN** no picker was shown and the decision has no scope

### Requirement: The wide scope is never the default
`once` SHALL be picked at first. When it is not on offer nothing SHALL be picked, and approve SHALL stay disabled until the owner picks. Another pick SHALL make approve inactive for one second again. The pick SHALL go back to where it started when the signed bytes change and after a box refused the decision.

#### Scenario: One run by default
- **WHEN** a job's request offers `once` and `job` and the owner approves without touching the picker
- **THEN** the decision carries `constraints.scope` `once`

#### Scenario: The wide scope alone
- **WHEN** a request offers only `job`
- **THEN** nothing is picked and approve does nothing until the owner picks "Until the job ends"

#### Scenario: Changed pick
- **WHEN** the owner changes the pick and taps approve at once
- **THEN** no presence prompt appears

### Requirement: A hub without scopes gets none
The apps SHALL name a scope in a decision only when the hub's `features.scope` is true. Otherwise they SHALL offer "Only this run" alone and sign no scope, which a box takes as one run.

#### Scenario: Older hub
- **WHEN** a job's request is approved through a hub without `features.scope`
- **THEN** only "Only this run" was offered, the decision has no scope, and the box grants one run

### Requirement: The command is shown whole and as the agent's
When the signed request has `subject.command`, the request screen SHALL show it in a monospaced face, never shortened, marked as the agent's words. The border of every argument SHALL be visible, and characters that cannot be seen SHALL be shown as escapes. On an enforced box the screen SHALL say that cylinder limits the grant to one run and does not check which command runs. When a request that offers `once` names no command, the screen SHALL say that the agent picks it.

#### Scenario: One argument with a space
- **WHEN** the command is `rm` with the single argument `a b`
- **THEN** it does not look like `rm` with the arguments `a` and `b`

#### Scenario: Invisible character
- **WHEN** an argument contains a zero-width space
- **THEN** the screen shows an escape in its place

### Requirement: A request this device may not decide says so
When the hub marks a request as not decidable by this device, the screen SHALL show the request read-only and SHALL name the devices from the roster whose tiers cover it.

#### Scenario: Strong request on a word-only device
- **WHEN** a device with tiers `word` opens a `strong` request
- **THEN** the screen has no approve or deny action and names the devices that can decide it

### Requirement: Every outcome has its own state
The request screen SHALL show a distinct state for each of: approved or denied by this device; sent and waiting for a remote box; already decided, with who, which way and when, and that this device's answer was not sent; expired; withdrawn by the requester; refused by the box, with the box's reason; changed since it was shown; and device clock wrong, with the hub's time.

#### Scenario: Decided elsewhere
- **WHEN** the hub answers `409 already_decided`
- **THEN** the screen shows the resolution's device, decision and time and says that this answer was not sent

#### Scenario: Waiting for a remote box
- **WHEN** the hub answers with state `submitted`
- **THEN** the screen says the approval was sent, names the box and when it last checked in, and updates when the box confirms or refuses

#### Scenario: Expired while open
- **WHEN** the request's `expires_at` passes while its screen is open
- **THEN** the actions are removed and the screen says nothing was granted

#### Scenario: Request changed
- **WHEN** the hub answers `409 digest_mismatch`
- **THEN** the screen reloads the request, shows it from the start, and asks for the ticks again

#### Scenario: Box refused
- **WHEN** a request carries a `last_refusal`
- **THEN** the screen shows the box's reason and whether the request can be decided again

### Requirement: A card that somebody else answered says so and goes by itself
When the request on top of the iPhone's deck is decided elsewhere, expires or is withdrawn, its card SHALL say how it ended for some seconds and then go by itself. It SHALL stay until the owner puts it away once he touches it, while VoiceOver or Switch Control is on, and when a link opened it after it was over. For a moment after a card went by itself, no touch SHALL answer the next one.

#### Scenario: The orchestrator answers the card on top
- **WHEN** an orchestrator approves the request on top and the owner does not touch it
- **THEN** the card says who approved it, and after some seconds the next card is on top

#### Scenario: He taps "Next" as the card goes
- **WHEN** the owner's tap lands on the next card's buttons just after a card went by itself
- **THEN** nothing is answered

### Requirement: The owner hears what became of his answers
Behind the top one of the iPhone's deck a request that is over SHALL go silently. An answer of the owner's that came to nothing SHALL bring its card back, behind the one on top, with a line that leads to it.

#### Scenario: Over while the card is under the thumb
- **WHEN** a request is decided elsewhere while the owner is pulling its card
- **THEN** the card comes back and says so, the finger moves nothing until it is lifted, and the next card is not answered

### Requirement: An orchestrator's decision is not shown as the owner's
A `word` request may be decided by an orchestrator at any moment, also while it is on the screen. For `decided_by` `orchestrator` the apps SHALL say "Your orchestrator approved this" or "Your orchestrator denied this" and SHALL show `resolution.note` as the orchestrator's reason, marked as an agent's words. They SHALL NOT label it as the owner's note or count it among the owner's decisions. `quote` SHALL be shown only for older records.

#### Scenario: Decided while on the screen
- **WHEN** an orchestrator approves the request that is open, even under the presence prompt
- **THEN** the actions are removed, nothing is sent, and the screen says that the orchestrator approved it, with its reason

#### Scenario: The orchestrator was faster
- **WHEN** the owner's answer gets `409 already_decided` with `decided_by` `orchestrator`
- **THEN** the screen names the orchestrator, shows its reason, and says that this answer was not sent

### Requirement: Retrying never signs twice
After a network failure the apps SHALL resend the same signed decision, and SHALL NOT create a second signature for a request without a new presence step.

#### Scenario: Timeout after signing
- **WHEN** posting a decision times out and the owner taps "Send again"
- **THEN** the identical signed decision is posted and no presence prompt appears

### Requirement: Requests from advisory boxes are labelled
A request from a box whose roster entry has `enforced: false` SHALL carry the label "advisory" with one sentence saying that agents on that box could act without this approval.

#### Scenario: Request from the Mac's own box
- **WHEN** a request from a box with `enforced: false` is opened
- **THEN** the header shows the advisory label and its explanation

### Requirement: An open request follows live changes
While a request screen is open and the hub is reachable, a change of that request reported by the event stream SHALL update the screen without the owner's action.

#### Scenario: Approved on the Mac while open on the phone
- **WHEN** the request is approved on another device
- **THEN** the phone's screen switches to "already decided" and the actions are removed
