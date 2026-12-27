# approver-undo Specification

## Purpose
What the iPhone app and the Mac app send, show and say around an answer and its undo, now that the time to take an answer back runs in the box and not in the app.

## Requirements

### Requirement: Every answer is sent when it is given
Both apps SHALL sign and send a denial and an approval the moment the owner gives it, and SHALL keep no answer back. Leaving, locking or quitting the app after that SHALL send nothing and change nothing.

#### Scenario: Denied and left
- **WHEN** the owner denies a request and leaves the app one second later
- **THEN** the signed denial was at the hub before he left, and the app sends nothing when it goes to the background

#### Scenario: Quit in the six seconds
- **WHEN** the app is quit two seconds after an approval
- **THEN** the approval becomes final at the box without the app

### Requirement: Undo is offered after every answer, for six seconds
After a denial and after an approval, both apps SHALL show Undo with the draining ring where they show it after a denial today: the bar on the iPhone's deck, the last line of the Mac's list, and Command-Z on the Mac. The ring SHALL run for the request's `hold_ms`, counted from the tap, and SHALL NOT be drawn longer than the box holds the answer. After the ring of an approval, `End it` SHALL be offered as it is today.

#### Scenario: After a no
- **WHEN** the owner denies a request whose box holds decisions
- **THEN** the bar reads "Denied" and offers "Say why" and "Undo" with the ring, for six seconds

#### Scenario: After a yes
- **WHEN** the owner approves such a request
- **THEN** the bar reads "Allowed" and offers "Undo" with the ring for six seconds, and "End it" after that

#### Scenario: A partial yes
- **WHEN** the owner approves two capabilities and refuses one
- **THEN** the bar reads "Allowed 2, refused 1" and offers "Undo" with the ring

#### Scenario: The answer is not at the box yet
- **WHEN** the hub answers `submitted` without `resolution.held`
- **THEN** the bar reads "Sent to devbox" and still offers "Undo" with the ring

### Requirement: Undo is offered only where it exists
An app SHALL offer Undo and a note after the denial only for a request whose signed body has `hold_ms` and through a hub that says `features.undo`. Otherwise it SHALL show the answer without Undo and without "Say why", and `End it` after an approval at once.

#### Scenario: An older box
- **WHEN** the owner denies a request without `hold_ms`
- **THEN** the bar reads "Denied" and offers nothing

#### Scenario: An older hub
- **WHEN** the hub's info has no `features.undo` and the owner approves
- **THEN** the bar reads "Allowed" and offers "End it" and no "Undo"

### Requirement: Taken back is said only when the box said so
On Undo an app SHALL send `decision.undo`, signed with the auth key and without asking for Face ID or Touch ID, and SHALL show "Taking back…" until the command has a result. Only on `applied` SHALL the request come back to where it was, as it does after an undo today. The app SHALL never show a request as waiting again, or an answer as taken back, on its own guess.

#### Scenario: Taken back
- **WHEN** the owner taps Undo after an approval and the command becomes `applied`
- **THEN** the card is back on the deck, nothing asked for Face ID, and no access was given

#### Scenario: Too late for a yes
- **WHEN** the command becomes `expired` after an approval
- **THEN** the bar reads "Too late. Already allowed." and offers "End it"

#### Scenario: Too late for a no
- **WHEN** the command becomes `expired` after a denial
- **THEN** the bar reads "Too late. Already denied." and offers nothing

#### Scenario: The box has not answered
- **WHEN** the command stays `queued`
- **THEN** the bar reads "Taking back… waiting for devbox", and the request is listed with the answers that are under way until the box reports

#### Scenario: It could not be sent
- **WHEN** the hub cannot be reached or refuses the command
- **THEN** the bar reads "Could not take it back", and the request shows what the hub says about it

### Requirement: A note after a denial keeps the denial
On "Say why" an app SHALL send `decision.hold` for two minutes, stop the ring, and open the note. Closing the note SHALL send the denial again, with the note when there is one, and start the ring anew. Leaving the app while the note is open SHALL send nothing: the denial stands.

#### Scenario: A note in time
- **WHEN** the owner taps "Say why", writes for twenty seconds and sends
- **THEN** the bar reads "Denied, with a note" with a new ring, and the agent gets the denial with the note

#### Scenario: The note was too late
- **WHEN** the hub answers the second denial with `409 already_decided`
- **THEN** the bar reads "Denied. The note came too late."

#### Scenario: Left while writing
- **WHEN** the owner leaves the app with the note open
- **THEN** nothing is sent, and the box denies the request without a note when its hold ends

### Requirement: VoiceOver keeps its longer time for a denial on the Mac
With VoiceOver on, the Mac app SHALL send `decision.hold` for thirty seconds right after a denial and SHALL run the ring for thirty seconds. An approval SHALL keep the box's own time.

#### Scenario: A denial with VoiceOver
- **WHEN** VoiceOver is on and the owner denies a request on the Mac
- **THEN** Undo is offered for thirty seconds, and the box holds the denial that long

#### Scenario: An approval with VoiceOver
- **WHEN** VoiceOver is on and the owner approves a request on the Mac
- **THEN** Undo is offered for the request's `hold_ms`
