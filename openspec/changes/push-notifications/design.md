# Design

## Context

See proposal.md - Why. What was fixed before this change:

- The contract (5.3, "Push target") names the registration, both payloads and their headers. A push never carries request content.
- The hub runs as a login service on the owner's Mac, as his user, from a package that changes with every update. It holds no key that can approve anything.
- `ApproverCore` could register a token and rewrite a push; no app used it.

Checked in Apple's documentation on 2026-12-23:

- A push needs a provider token signed with ES256, made anew every 20 to 60 minutes.
- **Keys:** team-scoped ones work for every app of the team, at most two for each environment. Topic-specific ones work for the apps they name, **in one environment only**. A key can be downloaded once.
- For a device that is away Apple keeps one push per app, usually the last one.
- Two or three silent pushes an hour are fine; more may be held back. None reaches an app that was force-quit.
- After an error on its side (5xx) Apple wants a pause of 15 minutes.

## Goals / Non-Goals

**Goals:**

- A request is on the lock screen within seconds, also with the app closed or force-quit.
- Push can fail in every way without a request or a decision noticing.
- Apple learns that a request waits, and nothing about it.
- The app never claims push that does not work.

**Non-Goals:**

- Protecting the key from programs that run as the owner's user on his Mac.
- Reaching the phone while the Mac sleeps: the hub has to run.

## Approach

```text
box --sync--> hub: requests                      push_targets (device, token, topic, environment)
                     \                          /
                      pushes (request, device, state)  <- derived, never written by the sync
                                |
                          sender task --HTTP/2--> Apple --> iPhone
                                                              | extension: GET /v1/requests/{id} over the tailnet,
                                                              | checks roster and box signature, then the text
                                                              v
                                                         lock screen
```

| When | The device gets |
|---|---|
| A request begins to wait, and the roster lets the device decide its tier | One alert, "A request is waiting" |
| It is over (decided elsewhere, expired, withdrawn) and the alert went out | One silent push; not when this device decided it |
| It is over before the alert went out | Nothing |
| A device registers while requests wait | Nothing about those: its app is open and shows them |

### What a push shows

| The extension | Text |
|---|---|
| Fetched and verified the request | "A strong request is waiting", "On devbox". With "Show details" on also cylinder's title. Never the agent's words |
| Finds that it is over | "A request is over", without a sound |
| Was told of it before | The same text, without a sound |
| Cannot reach the hub, or a check fails | The generic text stays |

## Design Decisions

### D1: The hub derives what to send; the sync knows nothing of push

Alternative: the sync puts a push into a queue. Then a mistake there costs a request, and a crash between the two loses the push. Chosen: a task of its own compares requests, targets and roster with the table `pushes` after every change and at the start. Whatever is missing is due. A restart, a silent Apple or a broken key never touches the sync.

### D2: Retries end

No answer: after 2 s, 10 s, 30 s, 2 min, 10 min and 30 min. An error on Apple's side: 15 min at least. After the seventh try the push is given up; the request waits in the app as ever, and the background refresh still finds it.

### D3: What Apple's answers do

| Answer | Effect |
|---|---|
| 410 | The target is dropped, unless the app registered after the time Apple names |
| 400 for the token or the app | The registration counts as refused. The same one gets `501 push_unavailable` for a day or until the hub restarts, so the app learns it at its next connection |
| 403 | The key does not work. `features.push` turns `false`, and the app says so. The next request tries again, and a success turns it back |
| 429, 5xx, none | Another try (D2) |

### D4: The silent push is not kept by Apple

Its `apns-expiration` is 0. Apple keeps one push per app for a phone that is away, so the word "A is over" would otherwise push out the alert "B is waiting". The price: a phone that was away may still show an alert for a request that is over. The extension finds out and says so quietly.

### D5: The key is a file only its owner can read, not a Keychain item

| | File, mode 0600 | Keychain item |
|---|---|---|
| Who can read it | Every program of the owner's user | Only the program the item trusts |
| The hub as a login service | Reads it without a question | The item trusts one build. `cy-hub` changes with every update, so macOS would ask for the password at login, and push would wait for the answer |
| The hub under a user of its own, or on Linux | Works | Does not |
| Handing it over | `mv`, `chmod 600` | A program that stores it, or `security` with the key on its command line |

What decides is what the key can do. **A topic-specific key can only push to this one app**, and only to devices whose tokens one has. A program of the owner's user that could steal it can also read the hub's folder and stop the hub. The worst it gains is a false "a request is waiting" with any text, on a phone where nothing can be approved without reading the signed request. That does not justify a prompt at every update.

A team-scoped key is another matter: it can push to every app of the team. The guide says to use a topic-specific one.

The hub refuses a key file that anybody else can read or that belongs to another user, so a file in the Nix store cannot be used by accident. The key id is read from the name Apple gave the file. Team id, key id and path are no secrets and may stand on a command line.

Alternative: `cy` keeps the key in its own Keychain item and signs the provider token. Rejected: every program of the user can start `cy`, so it guards the file and not the use, and the hub would need `cy` for something that is not a box's business.

### D6: One key per environment, and a missing one is said at registration

Apple's topic-specific keys work in one environment. An app with development signing belongs to `sandbox`, every other to `production`. The hub takes one file for each and picks by the target's `environment`; one file may serve both. Registering for an environment without a key gets `501 push_unavailable` with that reason.

### D7: The app reads its environment from its profile

A build for distribution is signed with development signing first and again for distribution, so no build setting is right in both. The profile inside the app is what iOS itself goes by.

### D8: The app registers at every connection

One small call. It repairs a hub whose folder was deleted, and it is how the app learns that Apple refused its registration. "Push is on" in the settings means that the hub took it at the last connection.

### D9: A key that cannot be used does not stop the hub

It logs the reason and runs without push. The opposite, a refusal to start, would take the approvals away because of a wrong file mode.

### D10: What the log says

What went wrong and with which environment, once until something changes. Never a device token, a request id, a title or a payload. The HTTP client's own errors name the address with the token in it, so they are never printed; Apple's reasons only when they are on Apple's list.

## Risks / Trade-offs

- [Apple sees when requests arrive, a request id that means nothing to it, and the device token] → inherent to push; no content (contract 5.3), stated in `SECURITY.md`.
- [A program of the owner's user can take the key] → D5; revoke it in the Apple account, make another.
- [An answer from Apple is lost and the alert goes out twice] → same collapse id, so it replaces the first, and the extension makes it quiet.
- [The silent push does not come: iOS holds it back, or the app was force-quit] → the notification stays until the app is opened; a tap says how the request ended.
- [The phone is off the tailnet] → the generic text stays, and the app says why it cannot show the request.
- [Focus holds back ordinary alerts] → on iPhone, the service extension marks only new, verified, pending strong requests Time Sensitive. The APNs payload stays generic. If the check fails, the notification stays ordinary; if the request is already known or over, it stays quiet. iOS and the owner's Focus settings can still suppress the alert; verify both settings on a signed physical device.
- [What only a real phone shows] → `apps/docs/manual-checks.md`.
