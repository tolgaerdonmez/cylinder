# approver-devices Specification

## Purpose
Covers how a Mac or iPhone becomes an approver device, the owner-signed roster that names devices, boxes and the hub address, what a device may decide, and how devices and remote boxes are added, replaced and removed.

## Requirements

### Requirement: Approvals start with an owner-signed roster
`cy approvals init --hub-url <url>` SHALL create this box's approval key if it has none and write roster version 1 (this box, no devices, the hub URL), signed with the owner key after the owner confirmed in person. It SHALL fail on a machine that does not hold the owner key. A box without a roster SHALL behave as before this change.

#### Scenario: Init on the owner's Mac
- **WHEN** the owner runs `cy approvals init --hub-url https://mac.example.ts.net:8443` and confirms the prompt
- **THEN** a box key exists, roster version 1 is stored and verifies under the owner key, and `cy approvals status` shows it

#### Scenario: Init without the owner key
- **WHEN** `cy approvals init` runs on a box that does not hold the owner key
- **THEN** it fails and nothing is written

### Requirement: Approvals can be turned off
`cy approvals off` SHALL, after the owner confirmed in person, remove this box's roster and approval key and record `approval.off` in the audit log. A job SHALL NOT be able to do it. Pending grants SHALL stay pending and be decidable at the box, and the audit log SHALL be kept.

#### Scenario: A grant still waits
- **WHEN** approvals are turned off while a request is open
- **THEN** the hub hears that the request was withdrawn, the grant stays `pending`, and `cy approve` and `cy deny` work at the box

### Requirement: Turning approvals off takes access from devices first
While devices are paired, `cy approvals off` SHALL refuse and name them unless it is told that they lose access. It SHALL then sign a last roster without devices and hand it to the hub. When other boxes are on the roster and the hub cannot be told, approvals SHALL stay on unless the owner says otherwise.

#### Scenario: Devices are still paired
- **WHEN** the owner runs `cy approvals off` with a paired device
- **THEN** it is refused with `approval.devices_paired`, names the device and changes nothing

#### Scenario: The hub is away and another box is on the roster
- **WHEN** the owner runs `cy approvals off --remove-devices` and the hub does not answer
- **THEN** the roster lists no device any more, approvals stay on, and the error names the other box

### Requirement: Approvals can be turned on again
The first roster after `cy approvals off` SHALL have a higher version than any this box held, so that a hub, device or box that saw an older one takes it.

#### Scenario: On again with the same hub
- **WHEN** the owner runs `cy approvals init` after `cy approvals off`, with a hub that kept its folder
- **THEN** the hub takes the new roster, and devices can be paired again

### Requirement: Status says what is set up
`cy approvals status` SHALL show the roster version, its devices and boxes, the hub address and whether the hub answers at that address from this machine (if not, it SHALL say that devices and remote boxes cannot reach the hub), and on a box without separation SHALL say that approvals there are advisory.

#### Scenario: Status on a Mac
- **WHEN** the owner runs `cy approvals status` on a Mac with a roster
- **THEN** it lists the roster version, devices, boxes and hub, and says approvals on this box are advisory

### Requirement: Pairing starts with a one-time offer
`cy device pair [--name <name>]` SHALL create an offer with a random id and a 32-byte secret that lives ten minutes and can be claimed once, and print it as a `cylinder-approver://pair` link and a QR code carrying the protocol version, the id, the secret, the owner key fingerprint, the expiry and the hub URL.

#### Scenario: An offer is printed
- **WHEN** the owner runs `cy device pair --name phone`
- **THEN** a link and a QR code are shown and the command waits for a claim

#### Scenario: Nobody claims it
- **WHEN** ten minutes pass without a claim
- **THEN** the command ends with `pairing.expired` and the roster is unchanged

### Requirement: An app can drive pairing
With `--json`, `cy device pair` SHALL print one JSON object per line for each step (offer, claimed without the words, then confirmed, rejected or expired) and SHALL end, cancelling an open offer, when its standard input closes. `cy device remove --json` SHALL print its result as one JSON line.

#### Scenario: The app closes its end
- **WHEN** `cy device pair --json` has printed an offer and its standard input closes
- **THEN** the command ends, the offer can no longer be claimed, and the roster is unchanged

### Requirement: A claim is checked against the offer
When a device claims an offer, `cy` SHALL check the claim's MAC under the offer's secret and both proof-of-possession signatures. A claim that fails either check SHALL reject the pairing and leave the roster unchanged.

#### Scenario: A claim that did not come from the scanned offer
- **WHEN** a claim arrives whose MAC does not verify under the offer's secret
- **THEN** the pairing is rejected and the roster is unchanged

### Requirement: The owner confirms a device's keys in person
For a valid claim `cy` SHALL show the device's name and platform and ask the owner for the six key-check words derived from its keys, together with the owner factor, naming that an approver device is being added and its name. Only after the owner confirmed the device's words SHALL it write the next roster version with the device and publish it. Every other answer SHALL reject the pairing and leave the roster unchanged.

#### Scenario: A device is paired
- **WHEN** a device claims the offer with valid keys and the owner confirms the prompt with its words
- **THEN** the roster version rises by one, lists the device with its keys, presence and tiers, and the device's wait call returns `confirmed` with the roster

#### Scenario: The owner says no
- **WHEN** the owner declines every prompt
- **THEN** the device's wait call returns `rejected` and the roster is unchanged

### Requirement: The prompt can only be answered by looking at the device
With the owner key behind the macOS prompt, `cy` SHALL ask up to three times, each time with other words. The first set SHALL be wrong and the device's SHALL come second or third, at random. Wrong sets SHALL share no word with the device's. Each prompt SHALL wait three minutes, but not longer than the offer, and SHALL say that some words are wrong on purpose. Confirming a wrong set SHALL end the pairing.

#### Scenario: Confirming at once
- **WHEN** the owner confirms the first prompt
- **THEN** the pairing is rejected and the roster is unchanged

#### Scenario: Looking at the device
- **WHEN** the owner cancels the prompts whose words the device does not show and confirms the one it does
- **THEN** the device is paired

### Requirement: A passphrase owner picks the words from a list
With the owner key behind a passphrase and a terminal, `cy` SHALL offer four sets of words, one of them the device's, and SHALL ask for the passphrase only after the right one was chosen.

#### Scenario: Another line is chosen
- **WHEN** the owner chooses a line that the device does not show
- **THEN** the pairing is rejected without asking for the passphrase

### Requirement: Nothing else shows the device's words
Until the pairing has ended, `cy` SHALL NOT say which words are the device's, in the terminal, with `--json`, in the audit log or in an error. The `claimed` line of `--json` SHALL have an empty `words` list.

#### Scenario: An app or agent drives pairing
- **WHEN** a device claims an offer of `cy device pair --json`
- **THEN** the `claimed` line names the device and its `words` are empty

### Requirement: What a device may decide
A device SHALL be recorded with `tiers` `word` and `strong` when it declared `presence` `biometry` or `passcode`, and `word` only when it declared `none`. `cy device pair --tiers word` SHALL restrict a device to `word`. A device with platform `macos` that declared `none` SHALL be rejected at pairing unless the owner passed `--allow-no-presence`, which the confirmation prompt SHALL name.

#### Scenario: A Mac device without a presence check
- **WHEN** a device with platform `macos` claims an offer with `presence: "none"`
- **THEN** the pairing is rejected

#### Scenario: A device without a presence check
- **WHEN** a device that declared `presence: "none"` is paired
- **THEN** its roster entry has `tiers: ["word"]`

### Requirement: Devices can be replaced, removed and listed
Pairing a device whose name equals an existing device's name SHALL say so in the confirmation prompt and SHALL drop the old device in the same roster version. `cy device remove <name-or-id>` SHALL write the next roster version without the device, after the owner factor. `cy device list` SHALL show each device's name, platform, id, presence, tiers and when it was added. A box that holds a roster without a device SHALL refuse that device's decisions and commands.

#### Scenario: Pairing again after a reinstall
- **WHEN** a new device named `phone` is paired while a device named `phone` is on the roster
- **THEN** the new roster lists only the new device under that name

#### Scenario: A removed device
- **WHEN** the owner runs `cy device remove phone` and a box has received the new roster
- **THEN** that box refuses a decision signed by the removed device with reason `device`

### Requirement: A remote box joins through an owner-signed request
`cy approvals enable-box <box>` SHALL send the box an owner-signed request that carries the current roster; the box SHALL create its approval key if needed, store the roster, and answer with its public key and whether it separates agents from cylinder. The owner's machine SHALL then write the next roster version that lists the box with that key, `kind` and `enforced`, and publish it. On a `cy-priv` box the approval key and the roster SHALL be readable only by the cylinder user.

#### Scenario: A NixOS box is enabled
- **WHEN** the owner runs `cy approvals enable-box devbox`
- **THEN** the roster lists `devbox` with its key and `enforced: true`, and the box holds a roster that verifies under its configured owner key

#### Scenario: A request not signed by the owner
- **WHEN** a box receives a roster in a request that its configured owner key did not sign
- **THEN** it refuses the request and stores nothing

### Requirement: Boxes pick up a newer roster by themselves
Whenever a box talks to the hub it SHALL take a roster the hub offers if it is acceptable (owner signature, higher version) before it looks at any decision or command from the same answer.

#### Scenario: A device paired after the box was enabled
- **WHEN** a device is paired, and a remote box then syncs and receives the new roster together with that device's decision
- **THEN** the box stores the roster first and accepts the decision
