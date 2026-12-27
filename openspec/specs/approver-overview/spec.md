# approver-overview Specification

## Purpose
What the apps show when nothing waits for the owner, which is nearly always: what is shown first, activity without noise, active grants and ending them, boxes and approver devices.

## Requirements

### Requirement: Requests are shown first
The Mac app SHALL open on the list of waiting requests, on the request the owner had left open when it still waits, or, when exactly one waits and nothing else has to be known first, on that one. The iPhone app SHALL open on the deck of waiting requests, with the first one readable at once. An app opened by `cylinder-approver://request/<id>` SHALL open that request, on the iPhone as the card on top; one that is over SHALL say how it ended.

#### Scenario: Opened from a link
- **WHEN** the app is opened by `cylinder-approver://request/ar_1`
- **THEN** `ar_1` is shown, with approve inactive for the first second

#### Scenario: One request pending
- **WHEN** the app is opened normally and exactly one request is pending
- **THEN** both apps show it whole, with approve inactive for the first second

#### Scenario: One request pending and no connection
- **WHEN** the Mac app is opened, one request is pending and the hub does not answer
- **THEN** the list is shown, with the reason above the request

### Requirement: Everything else is one step from the first view
The iPhone app SHALL have one button over the deck that shows how many grants a person or an orchestrator approved and leads to them. Behind it SHALL also be, each as a row of its own, the automatic grants, the earlier requests, the activity, the machines and devices, and the settings. The Mac app SHALL lead to the same from quiet words below its list, inside the same panel, with one way back; its settings are a window.

#### Scenario: Two agents have access
- **WHEN** two approved grants are active
- **THEN** the button shows "2" and the Mac app's list says "2 with access", and a tap or a click lists both with what they allow and a way to end each

### Requirement: A quiet day says what the agents hold
With nothing pending the first view SHALL say so with the time the owner was last asked and how many grants a person or an orchestrator approved.

#### Scenario: Quiet day
- **WHEN** no request is pending
- **THEN** the view shows "Nothing is waiting", when the owner was last asked and how many have access, and no empty list

#### Scenario: Quiet, and the hub does not answer
- **WHEN** nothing was pending at the last contact and the hub is unreachable
- **THEN** the view says that nothing was waiting, with the age of that content, and does not claim that nothing waits now

### Requirement: Earlier requests are for reading
The apps SHALL keep the last requests that are over, with who decided and the note, and SHALL offer no decision on them. Loading them SHALL NOT delay, change or empty the list of waiting requests.

#### Scenario: The earlier requests cannot be loaded
- **WHEN** the call for the earlier requests fails or takes long
- **THEN** the waiting requests are shown as usual

### Requirement: Activity folds routine events
The activity view SHALL by default show each `attention` and `notable` event on its own line and `routine` events only as the hub's rollups, one line per box and hour, each of which opens to its events. It SHALL offer the filters "Asked you" (`attention`) and "Everything" (`routine`), a box filter, and a header with the counts of the hub's daily statistics.

#### Scenario: Two hundred automatic grants
- **WHEN** a box made 200 automatic grants in one hour and the owner approved one request
- **THEN** the default view shows two lines for that hour: the approval and one rollup

#### Scenario: Open a rollup
- **WHEN** the owner opens a rollup
- **THEN** the events behind it are listed for that box and hour

### Requirement: Lists name the orchestrator where it decided
In the activity and grant views a decision with `decided_by` `orchestrator` SHALL be named as the orchestrator's, and the `detail` of its event SHALL be shown as the orchestrator's reason, marked as an agent's words.

#### Scenario: Approved by an orchestrator
- **WHEN** an orchestrator approved a `word` request
- **THEN** the activity line names the orchestrator with its reason, and the "Asked you" filter does not list that decision

### Requirement: Lists are shown as reports
The activity and grant views SHALL state that their content is reported by the hub and not signed by the boxes, and no decision screen SHALL take content from them.

#### Scenario: Report note
- **WHEN** the activity or grants view is shown
- **THEN** a note names the hub as the source and says the list is not signed

### Requirement: Active grants are grouped by how they were approved
The grants view SHALL list the grants the owner approved, `strong` first, then those an orchestrator approved, each with cylinder's plain words for what it allows, job, box, who approved it and when it ends, and on its own page every capability and the idle and hard expiry; and SHALL fold `auto` grants into one line per profile that opens to the list. A grant whose record names neither the owner nor an orchestrator SHALL NOT be listed as the owner's.

#### Scenario: Approved by an orchestrator
- **WHEN** an orchestrator approved a `word` grant
- **THEN** it is listed under "Your orchestrator approved", and no count adds it to those the owner approved

#### Scenario: Thirty-one read-only grants
- **WHEN** 31 automatic grants of one profile are active
- **THEN** they appear as one line with the count

### Requirement: A grant's page says why the access exists
The explanation SHALL be shown as the agent's words. It SHALL come from the signed request when that is among the earlier requests, was approved, names this grant on this box and verifies; otherwise from the hub's list, and then the page SHALL say once that nobody has checked it.

#### Scenario: The signed request is at hand
- **WHEN** the page of a grant is opened and its approved request is among the earlier ones and verifies
- **THEN** the explanation comes from the signed bytes, without the note that nobody has checked it

#### Scenario: Only the hub's report
- **WHEN** no such request is at hand
- **THEN** the explanation from the hub's list is shown as the agent's words, with the note that nobody has checked it

### Requirement: A grant's times are named for what they are
The apps SHALL show as the time of an approval only the time of the request's resolution, and only where that request is among the earlier ones and verifies. Otherwise they SHALL say since when the grant is in use (`issued_at`), and SHALL NOT show `created_at`, when it was asked for, as the approval.

#### Scenario: Approved ten minutes after it was asked for
- **WHEN** a grant was asked for at 22:11 and approved at 22:21
- **THEN** no text says that it was approved at 22:11

### Requirement: A grant shows when it was approved and what was refused
A grant's page SHALL show the time of `decided_at`, and SHALL list the capabilities a partial approval left out as refused. When the box sends no `decided_at`, the time SHALL come from the approved request where that is known, and otherwise SHALL be left out.

#### Scenario: Older box
- **WHEN** the box of a grant sends neither field and its request is not among the earlier ones
- **THEN** the page names no time of approval and nothing as refused

### Requirement: A grant shows why an orchestrator approved it
Where the approved request of a grant is among the earlier ones and verifies, and an orchestrator decided it, the grant's row and page SHALL show the orchestrator's reason as an agent's words.

#### Scenario: Reason at hand
- **WHEN** an orchestrator approved a grant whose request is among the earlier ones
- **THEN** its reason is shown in quotation marks and in the agent's typeface

### Requirement: A grant says what it was approved for
A grant with a `scope` SHALL be shown as "one run" or as extending its parent's job, together with its parent, and its `command` SHALL be shown like on the request screen, as the agent's words.

#### Scenario: Extension of a job
- **WHEN** a job's request was approved until the job ends
- **THEN** the new grant is listed with the job's grant and named as its extension

### Requirement: The owner can end a grant
Ending a grant SHALL ask for confirmation naming the grant and the number of grants made from it; on the iPhone that is a second tap on the same place, which counts only after a moment, so that a double tap ends nothing. It SHALL sign a `grant.end` command with the auth key, and SHALL show the command's state: ended, already ended, waiting for the box with the time it last checked in, refused with the reason, or expired.

#### Scenario: Remote box not yet reached
- **WHEN** the hub answers `queued`
- **THEN** the grant shows "ending when <box> checks in" until a command event reports the result

#### Scenario: Refused
- **WHEN** the command's state is `refused`
- **THEN** the grant stays listed as active and the reason is shown

### Requirement: Boxes and approver devices are visible
The apps SHALL list each box with its kind, whether it is enforced or advisory, its key fingerprint, when it was last seen, whether it is fresh, and its pending and active counts; and each approver device with its platform, presence, tiers, when it was added and its last decision, marking the device itself. Removing another device SHALL be offered only in the Mac app, which runs `cy device remove`; the iPhone app SHALL say where it is done.

#### Scenario: Stale box
- **WHEN** a box has not talked to the hub for three days
- **THEN** it is listed as not fresh with its last-seen time

#### Scenario: Remove a device from the phone
- **WHEN** the owner opens another device on the iPhone
- **THEN** the screen has no remove action and names the Mac app's "Machines"

### Requirement: The menu bar item shows only what needs the owner
The Mac app's menu bar item SHALL show its symbol alone when nothing is pending, the pending count when something is, and a distinct mark when a dangerous request is pending. Nothing else SHALL change it.

#### Scenario: Automatic grants
- **WHEN** 50 automatic grants happen and nothing is pending
- **THEN** the menu bar item does not change

### Requirement: Notifications and the badge are only for what needs the owner
The apps SHALL post a notification once for each new pending request this device may decide and once for each approver-device change, and for nothing else. Notification text SHALL contain no capability, repository or requester text unless the owner turned details on. Requests that fail a check SHALL share one notification without any of their text.

#### Scenario: New request, details off
- **WHEN** a `strong` request becomes pending
- **THEN** one notification says that a strong request is waiting and names the box only

#### Scenario: A flood of forged requests
- **WHEN** fifty requests that no roster box signed are pending
- **THEN** one notification says that a request could not be verified

#### Scenario: Request decided elsewhere
- **WHEN** a notified request is decided on another device
- **THEN** its notification is removed and the badge drops

### Requirement: Counts come from the hub's summary
The badge SHALL equal the number of pending requests this device may decide, and the menu bar count the number of all pending requests. Both SHALL be taken from the hub's summary and not from counting list rows, because the hub's list of pending requests also holds those that were decided and wait for their box.

#### Scenario: Decided, and the box has not answered
- **WHEN** the only pending request is approved and its box has not confirmed yet
- **THEN** the badge and the menu bar count are gone
