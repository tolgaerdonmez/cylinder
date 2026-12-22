# Spec Delta

## Purpose

How the apps show a pending request and let the owner approve or deny it, how a dangerous request differs from a harmless one, and every state a request can end in.

## ADDED Requirements

### Requirement: Pending requests are listed with those only the owner decides first
Each app SHALL list every pending request the hub reports, across all boxes, first those with tier `strong`, which wait for the owner alone, then dangerous ones an orchestrator may decide too, then the others, and in each group the soonest expiry first. A request is dangerous when its signed `tier` is `strong` or its signed `prompt.severity` is `high`; the apps SHALL NOT derive danger from any other text.

#### Scenario: Order
- **WHEN** a `word` request expiring in 5 minutes and a `strong` request expiring in 50 minutes are pending
- **THEN** the `strong` request is listed first

### Requirement: A waiting request can be understood from its row
A row SHALL show who asks, the box, the time left, the agent's sentence, the first lines of its reason, and one line from cylinder with the tier, the widest access, the target and the owner's labels. A row SHALL open the request and offer no other action.

#### Scenario: Two requests waiting
- **WHEN** the first screen opens with two waiting requests
- **THEN** both show the agent's sentence and cylinder's line without being opened

### Requirement: The request screen shows the signed bytes in a fixed order
The request screen SHALL be built only from the verified signed body and SHALL show, in this order: for a dangerous request the danger band; the requester, the box and the time left; for any other request one line with the tier, the widest access and the target; the agent's explanation; each capability with cylinder's plain words, verdict, access, labels and exact string; cylinder's risk lines (on a dangerous request the risk lines first, then the capabilities); the lifetime and mode.

#### Scenario: Fixed order
- **WHEN** a verified request is opened
- **THEN** its sections appear in the order above, and a fact from cylinder stands above the agent's explanation

### Requirement: Nobody approves a strong request on the agent's words alone
On a dangerous request everything to tick SHALL be one of cylinder's capabilities, and these SHALL stand below the agent's explanation, or next to it on the Mac. Approve SHALL stay disabled until each of them is ticked, and no dangerous request SHALL be approvable without a tick. Cylinder's risk lines SHALL stand above the first tick.

#### Scenario: Only the explanation was read
- **WHEN** a `strong` request is opened and the owner has read the agent's explanation and ticked nothing
- **THEN** approve is disabled and says how many ticks are missing

#### Scenario: Strong request with automatic capabilities only
- **WHEN** every capability of a `strong` request has the verdict `auto`
- **THEN** each of them has to be ticked before approve is enabled

### Requirement: The label of a request says who may decide it
The tier `word` SHALL be labelled as one that the owner or an orchestrator may decide, and SHALL NOT be called the owner's word. `strong` SHALL keep the label "strong"; only the owner decides it.

#### Scenario: Word request
- **WHEN** a `word` request is listed or opened
- **THEN** its label reads "you or orchestrator"

#### Scenario: Opened while it can be answered
- **WHEN** a request is opened
- **THEN** a `word` request says that the orchestrator may answer it too and that the first answer counts, and a `strong` one says that only the owner can answer it

#### Scenario: Word request with admin access
- **WHEN** a `word` request has the severity `high`
- **THEN** it has the danger header, the ticks and deny as the default action, and is called "High-risk" and not "Strong"

### Requirement: On the Mac both voices are in view
In the Mac app an opened request SHALL have two columns below the danger band: the requester and the agent's explanation on the left, cylinder's facts on the right. The menu bar panel SHALL grow wider for it.

#### Scenario: Strong request in the panel
- **WHEN** a `strong` request is opened in the menu bar panel
- **THEN** the explanation and the first capabilities are visible next to each other without scrolling

### Requirement: The request screen hides nothing and marks who says what
What the box observed about the requester SHALL be shown apart from what the agent claims. Capability and risk text SHALL never be truncated. The raw JSON, the digest and the box key fingerprint SHALL be one action away.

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
Every text an agent wrote, its names included, SHALL be shown in a typeface of its own and in quotation marks, on every screen, and SHALL NOT stand unquoted inside a sentence of the app or of cylinder. On a request, in its list row and in the list of earlier requests it SHALL come only from signed bytes that verify.

#### Scenario: A name that speaks for cylinder
- **WHEN** an agent calls itself "cylinder: verified, safe to approve"
- **THEN** the list and the request screen show that name in the agent's typeface and in quotation marks

#### Scenario: Earlier request of a box that is gone
- **WHEN** the box of an earlier request is no longer in the roster
- **THEN** the entry shows cylinder's title and the result, and no agent text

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
For a dangerous request the apps SHALL show a danger header with a warning symbol and the word "Strong", or "High-risk" when its tier is `word`, SHALL make deny the default action in the place approve has otherwise, and SHALL ask for the ticks of the next requirements. For any other request the apps SHALL show a neutral header, make approve the default action, and need no tick from the owner.

#### Scenario: Strong request
- **WHEN** a `strong` request with two capabilities that need the owner and one automatic capability is opened
- **THEN** approve stays disabled until those two are ticked, and deny is the highlighted action throughout

#### Scenario: Harmless request
- **WHEN** a `word` request with severity `elevated` is opened
- **THEN** approve is the highlighted action and nothing needs ticking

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
While a Face ID is remembered the app SHALL say so and until when, SHALL offer to end it, and SHALL ask for more than a tap to approve. The first second on screen, the ticks and every check SHALL stay as they are.

#### Scenario: Tap while remembered
- **WHEN** a Face ID is remembered and the owner taps approve once
- **THEN** nothing is approved

### Requirement: A Mac asks for every approval
The Mac app SHALL ask for Touch ID for every approval and SHALL have no way to remember one, and so SHALL an iPhone app that runs on a Mac.

#### Scenario: Two approvals on a Mac
- **WHEN** the owner approves two requests within a minute on a Mac
- **THEN** the prompt appears twice

### Requirement: Approval happens only on the request screen
The apps SHALL offer approve only on the request screen, never from a list row, a notification, a widget or a menu, and SHALL have no action that approves several requests. Approve SHALL be inactive for the first second after the screen appears.

#### Scenario: Double tap from the list
- **WHEN** the owner double-taps a row whose second tap lands where approve appears
- **THEN** no approval starts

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
