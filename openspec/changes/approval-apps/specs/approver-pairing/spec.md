# Spec Delta

## Purpose

How an iPhone or a Mac becomes an approver device: the pairing link, the keys made on the device, the six-word key check, and what happens when a device is removed, replaced or reinstalled.

## ADDED Requirements

### Requirement: Pairing starts from a link or a QR code
Each app SHALL accept a `cylinder-approver://pair` offer scanned as a QR code (iOS), pasted, or opened as a link, and SHALL refuse an offer that is expired, has an unknown version, or names a hub address the platform does not allow (iOS: `https://` only; macOS: `https://`, loopback `http://` or a local socket).

#### Scenario: Valid offer
- **WHEN** the owner scans an offer that is not expired
- **THEN** the app shows the hub address and the owner key fingerprint from the offer and continues to the key check

#### Scenario: Expired offer
- **WHEN** the offer's `exp` is in the past
- **THEN** the app says the offer ended and asks the owner to start pairing again on the Mac, and creates no key

#### Scenario: Plain HTTP on the phone
- **WHEN** an offer on iOS names an `http://` hub
- **THEN** the app refuses it and makes no network call

### Requirement: Keys are made on the device and proven once
On pairing the app SHALL create an auth key, a decide key that needs user presence for every signature, and a kem key, all in the Secure Enclave on a release build, SHALL send only their public halves, and SHALL sign the claim with the auth key and the decide key. A release build SHALL NOT pair with presence `none`.

#### Scenario: Claim
- **WHEN** the app claims an offer
- **THEN** the claim carries three public keys, the MAC and both signatures, and the presence prompt appeared exactly once

#### Scenario: No biometry enrolled
- **WHEN** the device has no Face ID or Touch ID enrolled
- **THEN** the app explains that approvals need it and offers pairing with the device passcode as presence, stated as weaker, and never pairs as `none`

### Requirement: Six words computed on the device
The app SHALL compute the six key-check words from its own public keys, SHALL show them until the hub answers the pairing, and SHALL NOT display words received from the hub. It SHALL say that the Mac asks up to three times, that some of the Mac's words are wrong on purpose, and that only the same words may be confirmed.

#### Scenario: Words match the vector
- **WHEN** the keys of `pairing.json` are used
- **THEN** the app shows the vector's six words

#### Scenario: Owner rejects on the Mac
- **WHEN** the hub answers `rejected`
- **THEN** the app deletes the new keys and returns to the pairing start

### Requirement: The owner key is pinned at pairing
When the hub answers `confirmed`, the app SHALL check that the fingerprint of the returned owner key equals the fingerprint in the offer, SHALL verify the returned roster with it, and SHALL then store that key as the pinned owner key. On a mismatch it SHALL delete the new keys and stay unpaired.

#### Scenario: Fingerprint mismatch
- **WHEN** the returned owner key's fingerprint differs from the offer's
- **THEN** the app reports that the Mac did not match the scanned code, deletes the keys and is not paired

### Requirement: A link never changes a pairing silently
An app that is already paired SHALL NOT act on a pairing link until the owner has unpaired in the app, and an app that is not paired SHALL show a confirmation naming the hub address before it contacts a hub from a link opened by another program.

#### Scenario: Link opened while paired
- **WHEN** another program opens a pairing link in an app that is paired
- **THEN** the app shows that it is already paired and makes no call to the address in the link

### Requirement: Adding an approver device is an explicit act on the Mac
The Mac app SHALL start pairing a phone only from an explicit action in its Devices view, SHALL title the step "Add an approver device", SHALL show the QR code, and SHALL leave the comparison and the confirmation to the prompts of `cy device pair`. It SHALL NOT show the device's six words, also when `cy` reports them, so that the owner can compare only with the device. When `cy` is not available it SHALL show the terminal command instead.

#### Scenario: Pair a phone
- **WHEN** the owner chooses "Pair a phone" and the phone claims the offer
- **THEN** the Mac app shows the phone's name, platform and presence, and says to look at the phone and to confirm in `cy` only the words shown there

#### Scenario: A cy that still reports the words
- **WHEN** the `claimed` line of an older `cy` has six words
- **THEN** pairing goes on and no screen of the Mac app shows them

#### Scenario: cy not found
- **WHEN** the Mac app cannot run `cy device pair --json`
- **THEN** it shows the command to run in a terminal and no QR code

### Requirement: Device changes are announced
When a roster that adds or removes an approver device is accepted, each app SHALL show an attention notice that names the device, so that a pairing the owner did not start is noticed.

#### Scenario: New device
- **WHEN** a newer roster lists a device the app has not seen
- **THEN** the app shows "New approver device: <name>" on its first screen and posts one notification

### Requirement: A removed device forgets its keys when the owner agrees
On `device_revoked` the app SHALL stop following the hub, disable every action, say that the hub reports this device as removed, and ask the owner; it SHALL delete its keys and pairing record only when the owner agrees, and SHALL offer to look again. When a newer roster that verifies under the pinned owner key does not list the device, the app SHALL delete the same data without asking.

#### Scenario: Revoked
- **WHEN** any call answers `device_revoked`
- **THEN** the keys are kept, every action is off, and the app asks whether to forget the pairing

#### Scenario: The owner agrees
- **WHEN** the owner confirms that the device was removed
- **THEN** the keys, the pairing record and the cache are gone and the app shows the pairing start with the reason

#### Scenario: It was not the hub
- **WHEN** another program answered `device_revoked` once and the owner chooses to look again
- **THEN** the app follows the hub as before, without pairing

#### Scenario: Owner-signed removal
- **WHEN** a newer owner-signed roster without this device arrives
- **THEN** the keys are deleted without a question

### Requirement: The owner can unpair a device on itself
"Unpair this device" SHALL call the hub and then delete the keys, the pairing record and the cache, and when the hub cannot be reached SHALL still delete them and say that the Mac lists the device until it is removed there.

#### Scenario: Unpair while offline
- **WHEN** the owner unpairs and the hub is unreachable
- **THEN** the local data is deleted and the app names the command that removes the device on the Mac

### Requirement: Pairing again needs no cleanup
After a reinstall, a restore or a change of signing team the app SHALL start unpaired when it cannot read its keys, and SHALL pair as a new device under the same name. When keys and a pairing record survive an update the app SHALL stay paired.

#### Scenario: Update keeps the pairing
- **WHEN** a newer build with the same signing team and bundle prefix replaces the app
- **THEN** the app opens paired and can sign an API call without pairing

#### Scenario: Biometry changed
- **WHEN** the decide key can no longer sign because the enrolled biometry changed
- **THEN** the app says so, keeps reading with the auth key, and offers to pair again
