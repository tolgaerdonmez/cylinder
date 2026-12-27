# push-notifications Specification

## Purpose
Lets a request reach an approver device within seconds while its app is closed, through Apple's push service, without telling Apple what the request is about and without the approvals depending on it.

## Requirements

### Requirement: Push is offered only with a usable key
The hub SHALL report `features.push: true` only while it holds a push key that Apple did not refuse at the last use. Without a key it SHALL answer the registration calls with `501 push_unavailable`, and everything else SHALL work as with one. A key file that is missing, unreadable, readable by others or not a key SHALL be named in the log without its content and SHALL NOT keep the hub from starting.

#### Scenario: No key
- **WHEN** the hub was started without a key and a device registers a push target
- **THEN** it answers `501 push_unavailable` and its info says `push: false`

#### Scenario: Others can read the key
- **WHEN** the key file has mode 0644
- **THEN** the hub runs, says `push: false`, and hands out requests as before

#### Scenario: Apple refuses the key
- **WHEN** Apple answers a push with 403
- **THEN** the info says `push: false` until a later push is taken

### Requirement: A target is kept per device and environment
The hub SHALL keep one push target per device, send it only with the key of the target's environment, and refuse with `501 push_unavailable` a target it has no key for. It SHALL drop the target when Apple says that the token is gone, and when the device leaves or is no longer on the roster. The same registration that Apple refused SHALL be refused by the hub too.

#### Scenario: The wrong environment
- **WHEN** the hub has a key for `sandbox` only and a device registers for `production`
- **THEN** it answers `501 push_unavailable` and names the environment

#### Scenario: The app was deleted
- **WHEN** Apple answers with 410 and a time after the registration
- **THEN** no further push is sent to that token

#### Scenario: A removed device
- **WHEN** the owner removes a device from the roster and a new request arrives
- **THEN** no push is sent to it

### Requirement: One alert for each request a device may decide
When a request becomes pending, the hub SHALL send one alert to each registered device whose tiers include the request's, and no second one when the request is handed in again or becomes pending again. When a request ends that a device was alerted to, the hub SHALL send that device one silent push, unless the device decided it itself. A request that ended before its alert was sent SHALL get none.

#### Scenario: A strong request
- **WHEN** a strong request arrives and one device may decide only `word`
- **THEN** only the other device gets an alert

#### Scenario: Decided elsewhere
- **WHEN** another device denies the request
- **THEN** a silent push with the request's id and its state goes to the alerted device

#### Scenario: The box refuses a decision
- **WHEN** a decision is refused and the request is pending again
- **THEN** no second alert is sent

### Requirement: A push says nothing about the request
A push SHALL carry the fixed text, the request's id, its number and for a silent push its state, and nothing else about the request. The hub's log SHALL contain neither a device token nor anything about a request.

#### Scenario: What Apple sees
- **WHEN** a request with a job name, a title and an explanation arrives
- **THEN** none of them is in the push

#### Scenario: Apple cannot be reached
- **WHEN** the connection to Apple fails
- **THEN** the log says so without the device token and without the request's id

### Requirement: Push never holds up an approval
Taking in a request and passing on a decision SHALL NOT wait for a push or fail because of one. A push that failed SHALL be tried again a limited number of times, also after a restart of the hub.

#### Scenario: Apple is silent
- **WHEN** Apple does not answer and a device decides the request
- **THEN** the decision is taken as fast as without push

#### Scenario: The hub restarts
- **WHEN** the hub stops before an alert was taken
- **THEN** it is sent after the start, if the request still waits

### Requirement: The text is replaced only with what was checked
The extension SHALL replace the generic text only after it fetched the request and verified the owner's roster and the box's signature. The new text SHALL name the tier and the box, cylinder's title only when the owner turned details on, and never the agent's words. Otherwise the generic text SHALL stay. A request the owner was told of before, or that is over, SHALL make no sound.

#### Scenario: The phone is off the tailnet
- **WHEN** an alert arrives and the hub cannot be reached
- **THEN** "A request is waiting" stays

#### Scenario: The phone was away
- **WHEN** an alert arrives for a request that was answered meanwhile
- **THEN** it says that a request is over, without a sound

### Requirement: Only new verified strong requests may be Time Sensitive
The iPhone notification extension SHALL mark only newly seen, verified, pending strong requests Time Sensitive, subject to iOS and Focus preferences. The APNs payload SHALL NOT disclose the tier.

#### Scenario: An alert arrives for a new verified strong request
- **WHEN** the iPhone verifies a strong request that is still pending and has not already been shown
- **THEN** the extension marks the alert Time Sensitive on-device

#### Scenario: The alert does not qualify
- **WHEN** the request cannot be verified, is not strong, is no longer pending, or has already been shown
- **THEN** the extension does not elevate it

### Requirement: A tap opens the request and decides nothing
A tap on a push SHALL open the app with the card of that request on top, also when the text is still the generic one.

#### Scenario: Generic text
- **WHEN** the owner taps a push whose text could not be replaced
- **THEN** the app opens that request

#### Scenario: The app was not running
- **WHEN** the app was force-quit and the owner taps a push whose request it has not loaded yet
- **THEN** the app opens that request, and its whole card is drawn once loaded, never only its header

### Requirement: The app says which of the two applies
The iPhone app SHALL ask iOS for a push token only when it was built with push and the hub offers it, and SHALL register the token at every connection. Its settings SHALL say that a request arrives within seconds only while the hub holds the app's registration, else that it can arrive late and why, and SHALL say when notifications are turned off for the app.

#### Scenario: Push works
- **WHEN** the hub took the registration at the last connection
- **THEN** the settings say that a new request arrives within seconds

#### Scenario: Apple stopped taking the key
- **WHEN** the hub reports `push: false` at the next connection
- **THEN** the settings say that a request can arrive late because the hub cannot push

#### Scenario: Notifications are off
- **WHEN** the owner turned notifications off for the app in the iPhone's settings
- **THEN** the app's settings say so and lead there
