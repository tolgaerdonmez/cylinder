# approver-connectivity Specification

## Purpose
How the apps reach the hub over the owner's tailnet, what each offline case looks like, what works before push exists, and where push plugs in later.

## Requirements

### Requirement: The phone reaches the hub over HTTPS on the tailnet only
The iOS app SHALL contact only `https://` hub addresses that came from pairing or from an owner-signed roster, SHALL declare no App Transport Security exception, no local network usage and no Bonjour service, and SHALL NOT discover hubs. The Mac app SHALL additionally accept a loopback `http://` address and a local socket path.

#### Scenario: Info.plist
- **WHEN** the built iOS app's Info.plist is read
- **THEN** it has no `NSAppTransportSecurity` exception, no `NSLocalNetworkUsageDescription` and no `NSBonjourServices`

### Requirement: The hub address changes only by an owner-signed roster
The apps SHALL switch to other hub addresses only when a newer roster that verifies under the pinned owner key names them. The Mac app SHALL keep the address it paired with first and use the roster's addresses after it.

#### Scenario: Roster names a new address
- **WHEN** a verified roster with a higher version lists a different URL
- **THEN** the iPhone's next call goes to the new URL and no pairing is needed

#### Scenario: The Mac's own hub
- **WHEN** the Mac app paired over a local socket and a newer roster lists the tailnet URL
- **THEN** it keeps using the socket and tries the tailnet URL only when the socket does not answer

#### Scenario: Unsigned hint
- **WHEN** a hub response suggests another address outside a signed roster
- **THEN** the apps ignore it

### Requirement: Each way of being offline has its own message
The apps SHALL tell these cases apart and say what to do in each: the tailnet is off on this device; the hub's machine does not answer (asleep or offline); the machine answers but the hub does not run; the device clock is wrong; the app is too old for the hub; the hub says that the device was removed. While the hub is unreachable the apps SHALL show the last known content dimmed with its age and SHALL disable approve, deny and end.

#### Scenario: Tailscale off on the phone
- **WHEN** the hub name does not resolve and the device has no tailnet address
- **THEN** the app says that Tailscale is off and offers "Try again"

#### Scenario: Mac asleep
- **WHEN** the hub name resolves and the connection times out
- **THEN** the app says the Mac is asleep, offline or off the tailnet, which it cannot tell apart, that requests wait there and nothing is approved without the owner, and shows the cached content with its time

#### Scenario: Hub not running
- **WHEN** the tailnet proxy answers `502`, or the loopback port refuses the connection on the Mac
- **THEN** the app says the hub is not running and names the command that starts it

#### Scenario: Clock wrong
- **WHEN** a call answers `clock_skew`
- **THEN** the app shows the device time next to the hub time and does not retry with the same signature

#### Scenario: App too old
- **WHEN** a call answers `unsupported_version`
- **THEN** the app says it must be updated and offers no decision

### Requirement: A short break is not reported
The apps SHALL report a connection that broke only after a few seconds, because most breaks are over by then. A decision sent meanwhile that does not arrive SHALL end in "not delivered".

#### Scenario: The hub restarts
- **WHEN** the event stream breaks and is back within two seconds
- **THEN** no offline message appears and no change is missed

### Requirement: Live while open
While an app is in the foreground and paired it SHALL follow the hub's event stream, resume from its last sequence number after an interruption, reload its lists on `reset`, and reconnect with a growing delay.

#### Scenario: Sleep and wake
- **WHEN** the device sleeps for ten minutes and wakes
- **THEN** every change in between is applied once, none twice

### Requirement: Before push the phone refreshes in the background and says so
The iOS app SHALL schedule background refresh, fetch the hub's summary with the auth key, and for each newly pending request it may decide post one local notification and update the badge. Its settings SHALL state that notifications can arrive late until push is set up. It SHALL NOT keep itself running in the background by any other means.

#### Scenario: Refresh finds a new request
- **WHEN** a background refresh sees a pending request it has not notified
- **THEN** one notification is posted and the badge is updated

#### Scenario: Second refresh
- **WHEN** the next refresh sees the same pending request
- **THEN** no second notification is posted

### Requirement: The widget shows a count and its age
The iOS widget SHALL show the number of pending requests, the nearest expiry and the time of its data, SHALL contain no request text, and SHALL open the pending list when tapped.

#### Scenario: Stale widget
- **WHEN** the widget's data is 40 minutes old
- **THEN** it shows the count together with "as of" that time

### Requirement: Nothing is approved in the background
The apps SHALL use the decide key only while the request screen is in the foreground.

#### Scenario: Notification action
- **WHEN** a request notification is tapped
- **THEN** the app opens the request screen and no decision was signed

### Requirement: Push is a seam that is off until the hub offers it
The apps SHALL register a push target only when the hub reports `features.push` and the build carries the push entitlement, and SHALL otherwise make no push call and show no push permission prompt on that account. A notification's text SHALL be replaced with request details only after the request was fetched and verified.

#### Scenario: Hub without push
- **WHEN** `GET /v1/info` reports `push: false`
- **THEN** the app makes no call to the push target

#### Scenario: Extension cannot reach the hub
- **WHEN** a push arrives and the request cannot be fetched or verified
- **THEN** the generic text stays

### Requirement: The hub's address proves nothing
The apps SHALL treat every hub response as unauthenticated carriage: what a decision screen shows comes from box-signed bytes and what a roster says comes from owner-signed bytes, whichever program answers on the hub's address.

#### Scenario: Another program on the loopback port
- **WHEN** a program other than the hub answers on the Mac app's hub address with its own requests
- **THEN** none of them is approvable and the pinned owner key and roster are unchanged
