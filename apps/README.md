# Approver apps

A Mac menu bar app and an iPhone app that show cylinder's pending requests and let the owner approve or deny them.
Both are clients of the hub (`cy-hub`); neither is needed to use cylinder.
The plan is the OpenSpec change `approval-apps`, the protocol is the contract of the change `remote-approval`.

**Status:** the package works against the hub and has every screen, and both apps are built around it. The iPhone app is a deck of cards, the Mac app a quiet list that opens one request at a time.

## Test

Use a Mac with Xcode 26 or newer and the iOS SDK. Put XcodeGen and SwiftLint on `PATH` to run the scripts without Nix. If either tool is missing, its script can get it from the pinned flake via Nix.

```sh
apps/scripts/test.sh            # check scripts, package tests, unsigned compile for macOS and iOS
apps/scripts/test.sh package    # only the package tests
apps/scripts/test.sh apps       # only the app targets
apps/scripts/test.sh checks     # only the check scripts
```

It needs no Apple account, no device, no simulator and no signing file, and shows no prompt.
With an iOS simulator runtime installed it also compiles the iPhone app for the simulator.
The apps job in `.github/workflows/ci.yml` runs the same script with pinned prebuilt tools when app files or CI routing change, and on manual runs.

To work in Xcode, generate the project first. It is ignored by git; run this again after adding or removing a file in an app target:

```sh
apps/scripts/gen.sh
```

## Build and install

```sh
apps/scripts/mac-build.sh adhoc    # the Mac app without an Apple account, at apps/build/ApproverMac.app
apps/scripts/mac-install.sh        # install it to /Applications and start it
apps/scripts/ios-install.sh        # the iPhone app; needs a team and the local signing file
apps/scripts/ios-simulator.sh      # the iPhone app in a simulator, without an Apple account
```

The first three take `--dry-run`. [docs/signing.md](docs/signing.md) has the modes, what needs you, where the keys are, and the checks by hand.

## Layout

| Path | What |
|---|---|
| `CylinderApproverKit/` | The Swift package. Nearly all code is here. |
| `ApproverMac/`, `ApproverIOS/`, `ApproverWidget/` | The app targets: entry point, platform glue, `Info.plist`, entitlements. |
| `ApproverNotificationService/` | Built only with `APPROVER_PUSH = YES` (`project.push.yml`). |
| `project.yml`, `Config/` | The Xcode project (XcodeGen) and every build setting. |
| `Gallery/` | The screens with made-up content, to look at. A package of its own; no app or test uses it. |
| `scripts/` | `test.sh`, `gen.sh`, the build and install scripts, the checks, and what they share. |
| `docs/signing.md` | Signing modes, installing, the device's keys. |

Package modules, each using only those above it:

| Module | What |
|---|---|
| `ApprovalProtocol` | Signed objects, encodings, digest, verification, six words, signed API calls |
| `ApprovalKeys` | The device's three keys and the one Keychain item |
| `HubClient` | The calls of `cylinder-hub/1`, errors, the event stream, why the hub cannot be reached |
| `ApproverCore` | Pairing, deciding, lists, cache: facts and actions, no layout |
| `ApproverUI` | Views: `Phone/`, `Mac/`, and what both use |
| `FakeHub`, `fake-hub` | The hub for tests and development. Uses the first three modules, linked by no app |

## Working on a module

- **`API.swift` is the interface others compile against.** Its functions call `…Implementation` types that sit in `Stubs.swift`. Write the real ones in your own files, then delete `Stubs.swift`; `API.swift` stays as it is.
- A stub fails safe: nothing verifies, nothing pairs, nothing can be approved.
- **Decode and encode contract types with `ContractJSON`.** It maps `maxTtlMs` to `max_ttl_ms`; a plain `JSONDecoder` fails.
- Codes such as `Tier` are open: a value from a newer hub decodes. A `switch` needs a `default` that is the safe branch.
- **Text of type `AgentText` was written by an agent.** Show it with `AgentTextView`, marked as the agent's words.
- Screens read the `…Providing` protocols of `ApproverCore`. `Fixtures` and `FixtureSession` give every request, phase and offline case without a hub, in debug builds only.
- No third-party package: this code signs approvals.

## ApprovalProtocol

Everything an app believes about a request goes through this module. It reads as strictly as the box's code, `crates/cylinder-approval`: **what a box refuses, the apps refuse too.**

| Checked | By |
|---|---|
| Roster: signed by the pinned owner key, newer than the held one, no key or name twice | `Verifier.roster`, which makes a `VerifiedRoster` or throws a `RosterRefusal` |
| Request: signed by the key the roster lists for its box, the one that was asked for | `Verifier.request`, which makes a `CheckedRequest`; `RequestTrust` and `VerificationFailure` say what failed |
| Approve: only a verified `ApprovalRequest` of a known kind, only a shorter lifetime, a one-line note | `Decision.approve` and `Decision.deny`, or a `DecisionRefusal` |
| Pairing link, claim, six words | `PairingOffer.parse`, `PairingClaim.make`, `KeyCheckWords` |
| Decision, command and claim as the box and the hub check them | `Verifier.decision`, `.command`, `.claim`, which throw a `Refusal`. For the fake hub, and to verify a stored `resolution.signed` |

- **Never read a signed body with a `JSONDecoder`.** Foundation takes `1.0` for an integer, picks one of two fields with the same name, and reads `createdAt` as `created_at`. Use the results above. `ContractJSON` is for unsigned answers and for encoding.
- Everything signed is a `SignedObject`: the exact bytes, signed by a `MessageSigner` in a `SigningDomain`. `RequestDigest`, `PublicKey`, `Base64URL` and `AuthHeaders` are the other wire pieces; `Command` ends a grant (`GrantRef`), `Roster` lists each `RosterBox` and `RosterDevice`.
- `Decision.approve` does not look at the clock or at this device's tiers (`RosterDevice.mayDecide`). The caller does.
- `AgentText` is always one line without control or direction characters. A signed body with such a character in any text or field name is unreadable, so labels, risk lines and capability strings of a verified request have none; those of the hub's unsigned lists may.

**Test vectors.** `VectorTests` runs every file in `crates/cylinder-approval/vectors/v1/`. Not run: the reasons for refusing a box's pairing call and a hub's clock rules, which no app applies.

## ApproverCore

The state and the actions of both apps, without layout. An app makes one `Sessions.live(SessionConfiguration(…))`, calls `start()` and `setForeground`, and gives it to the views.

**What was shown is what is signed.** `DecisionFlow` keeps the signed bytes with the result of the checks; the model on screen and the decision are both made from them. Every action takes the `RequestModel` on screen and does nothing when that is no longer the one held.

| Rule | Where |
|---|---|
| Approve needs: verified, a known kind, a tier this device may decide by the owner's roster, a live hub, every tick, one second on screen, the app in front | `DecisionProviding.readiness` |
| A dangerous request: tick every capability that is not automatic. The core keeps the ticks and clears them when the bytes change | `capabilitiesToConfirm`, `confirm` |
| One signature per approval, and one prompt unless an iPhone still remembers a Face ID. No prompt for deny. A retry sends the same signature | `approve`, `deny`, `sendAgain` |
| "Decided here" only when the hub's answer holds this device's own signature | `DecisionPhase` |
| Boxes, devices, tiers and hub addresses come from the owner's roster; the hub adds counts and times | `RosterProviding` |
| Keys go when the owner says so or signed a roster without this device. A hub's `device_revoked` only stops the app and asks: `Connection.saysDeviceWasRemoved`, `forgetPairing` | `SessionProviding` |

- **Allowing a part** (contract 1.11): with `RequestModel.partial` each position of `tickable` has a tick, and one without it is refused; without `partial` every tick is needed. `DecisionProviding.answer` says what is allowed, refused and counted ("Allow 1 of 2"), and with `worksAsApp` that the work will appear under the App's name. **Show `answer.refused` and hand the same back** in `ApprovalOptions(refused:)`; a difference approves nothing. `partial.included` come along and have no tick. `DecisionReceipt.allowed` and `.refused` are read from what was signed.
- **Face ID for five minutes** (iPhone): `SessionProviding.presence` says whether the next yes asks (`willAsk`), until when it does not (`rememberedUntil`), and ends it (`forget`). `PresenceMemory` keeps the evaluated `LAContext`, so the key stops signing when it goes. It is on only when the app passes a `lockWatch` (`PhoneLock` in `ApproverIOS`), and then the screens have to ask for more than a tap while `willAsk` is false. A Mac never remembers.
- **When a grant was approved**: `GrantModel.decidedAt`, `nil` from an older box; `refused` is what was left out.
- **A running job asks for more** (contract 1.9): `RequestModel.scopes` says what the owner may pick, `nil` when there is nothing to pick. Show `DecisionProviding.scope` as picked, change it with `pick`, offer the lifetimes of `lifetimes(for:)`, and approve with `ApprovalOptions(scope: decision.scope)`; "Only this run" is picked at first, and when a request offers only "Until the job ends" nothing is (`readiness` is `noScopePicked`); options that differ from the pick approve nothing. A hub without `features.scope` would refuse a scope, so the offer is then "Only this run" alone (`isSent` false) and the decision names none, which a box takes as one run.
- **An orchestrator decided** (`decidedBy` `orchestrator`, only for `word`, at any moment): say "Your orchestrator approved this", never that the owner did. Its reason is `orchestratorReason`, an agent's words; `note` and `detail` are then `nil`.
- **The command** (`RequestContent.command`, `GrantModel.command`) is the agent's text, and nobody checks what runs. `AgentCommand.arguments` has one text for each argument, quoted so that `rm "a b"` never looks like `rm a b`; `text` joins them. Show it whole, never cut.
- **On screen**: call `setOnScreen(true)` when a request appears and `false` when it goes. Without it approve stays off.
- **Foreground**: on iPhone, `setForeground(false)` only for the scene phase `background`; Face ID makes a scene `inactive`. On the Mac, `true` once at launch.
- **One by one**: `PendingProviding.queue`, `postpone`, `bringBack`. **What agents hold**: `GrantsProviding.counts`, `automaticByProfile`, `endingWith`.
- **Earlier requests**: `PendingProviding.earlier`, for reading only. It is loaded after the waiting ones and never holds them up. An entry whose bytes do not verify has no `content`, so no agent text.
- **Badge and menu bar** come from the hub's counts (`badge`, `menuBar`), never from counting rows.
- **Notifications**: the app implements `NotificationDelivery`; the core decides what is posted and removed, each once. Requests that fail a check share one notification.
- **Background refresh**: in the `BGAppRefreshTask`, ask for the next one after `BackgroundRefresh.earliest` and call `refreshInBackground()`. `backgroundWait()` is the call for the long-poll experiment.
- **Push**: pass the `PushConfiguration` that `init(info:profile:)` makes; it is `nil` in a build without push. When `push.needsToken` turns true, ask the system for a token and call `setToken` or `tokenFailed`. The token goes to the hub at every connection. `push.reach` says whether a request arrives at once, and what is missing when not: say it in the settings, and never "within seconds" for anything but `.on`.
- **The extension** gives its push to a `PushAnswer`, which fetches and checks the request and keeps the generic text when anything fails. It also sets the badge, and takes the sound away from what the owner knows already or what is over.
- **Set up** from the Info.plist with `AppIdentity(info: Bundle.main.infoDictionary)`: the key store's names and `cacheDirectory()`, the same for the iPhone app, its widget and its extension.
- **Widget**: it reads what the app writes. Reload its timelines (kind `pending`) when `badge` or `pending.state` changes.
- **Mac only**: `DeviceAdmins.live()` runs `cy device pair` and `cy device remove`. `phoneAccess` says when phones cannot reach this Mac. The Mac keeps the address it paired with first and tries the roster's after it.
- **On disk** are three files for display: the last lists, the widget's counts, which notifications were posted. A request read from there is checked like any other.

## ApproverUI

Every screen of both apps. An app makes the session, and the Mac app one `Inbox(session:admin:)`, the iPhone app one `Deck(session:)` and one `PhoneNavigation`, and shows:

| App | View |
|---|---|
| iPhone | `PhoneView(deck:navigation:deviceName:scanner:)`, the whole app. `scanner` gets a `found` closure and returns a view with the camera; leave it out for pasting only |
| Mac, menu bar | `MenuBarLabel(session.menuBar)` as the label (`MenuBarLabel.spoken(_:)` is its text for VoiceOver, for the button of a status item), `PanelView(inbox:openSettings:quit:close:)` as the content. It sets its own size; tell `inbox.room` how high it may get |
| Mac, Settings scene | `SettingsView(session:) { … }`, with the app's own rows inside |

- **Links and notifications**: pass what `session.open(url)` returns to `navigation.follow` with the deck on the iPhone, which brings the card to the top, and to `inbox.open` on the Mac.
- **The Mac's panel**: call `inbox.willOpen()` before it is seen, `inbox.opens()` when it is on screen and `inbox.closes()` when it is gone. Under the Touch ID prompt it is on screen. A closed panel must not count as such, and closing takes the prompt down.
- **What an agent wrote** comes only from bytes that verify. It stands in a speech bubble, `Speech`, and nothing else does. Its names are in quotation marks.
- **The app's own words** are in `Wording` and `Words`, plain values with tests.
- **Colours with a meaning** are in `Ink`, with values for light, dark and more contrast; a test measures them. Type, spacing and shapes of both apps are in `Look.swift`, what only a Mac has (sizes of targets, buttons under the pointer) in `Mac/MacLook.swift`.
- **To look at it**: `apps/scripts/gallery.sh`, which also saves pictures from the simulator and of the Mac panel.

### What both apps share

`Answering` holds what becomes of an answer: the waiting requests, taking an answer back, an answer that comes back, what the box says later. `Deck` adds the order of cards and swiping, `Inbox` the list, the pages and the pointer. `Card` and most of its parts are the same views on both.

- **An answer goes out when it is given.** Its box holds it for the request's `hold_ms` before it counts, so the time to take it back runs there and not in the app. Leaving or quitting the app sends nothing: `appLeaves()` only gives the task that ends when what is on its way has arrived.
- **"Taken back" is what the box says**, never a guess: after "Undo" the bar says "Taking back…", and the request comes back when it is `open` again. The core sends one thing about an answer after the other, so an undo never overtakes its answer.
- **`undoTime` is `nil`** for a box that does not hold answers and behind a hub without `features.undo`: then there is no Undo and no "Say why". `undoEnds` is when the answer counts, and the ring is never longer.
- **Nothing pressed hits something else** (`Outcome.isQuiet`, `Pace.quiet`, `Pace.rest`): where another button stood a moment ago nothing can be pressed at first, and the bar stays for a moment after its ring. A request comes back to where he is only right after "Undo"; later it is behind the one he reads, or in the Mac's list.

### The deck

`Deck` decides what happens to the cards, `DeckView` only draws it, and the core decides what may be signed.

- **A card draws a snapshot, `Card.drawn`, and an answer names exactly that**: the request, and what it shows as refused. The core signs nothing when it holds something else.
- **The top card stays** until it is answered, put off or put away. New requests go behind it. Only one that somebody else answered, or that ended, goes by itself after `Pace.over`; it stays when he touches it (`reads`), with VoiceOver, and when a link opened it. For `Pace.safe` after that no touch counts, because it was meant for the card that went. When its request ends or changes under the thumb, the card goes back and the finger does nothing until it is lifted.
- **`approve(isHeld:)`**: while a Face ID is remembered (`willAsk` is `false`) nothing is approved without `isHeld: true`, whatever button was on screen. Only the button that has to be held, a card held at the far end, and an action picked with VoiceOver pass it.
- **When the app goes to the background** it calls `deck.appLeaves()` before `session.setForeground(false)` and stays awake until the task it returns has ended.
- **An answer that came to nothing** brings its card back, behind the top one, and the bar says so.
- **SwiftUI**: what belongs together changes in one `withAnimation`. A change without animation right before an animated one can keep that one from ever starting.

### The Mac's panel

- **The two answers never move.** Every request has the same height, `Size.request(in:)`, and `AnswerBar` the same two places. Whatever replaces an answer has the same size.
- **`settles`**: a place that has just changed takes no click for longer than a double click lasts. New actions check `isTooSoon`.
- **Read before the yes**: the view tells `reached(end:of:)` with the `Sight` it shows, that is the visit, the request and its bytes. A report about another one counts for nothing.
- **While the pointer is on the list** nothing in it moves: `PointerProbe` marks the parts, and `arrange` puts new lines at the end.
- **Choices that may still change** are in `Mac/Choices.swift`, one value each.
- **Tests click it**: `PanelStage` shows the real view in a window off every screen and sends it events. Nothing takes the keyboard or the pointer of who works at the Mac.

## Mac app

`ApproverMac/` is the menu bar app around `ApproverUI`. It has no sandbox, because it runs `cy device pair` and `cy device remove`.

| File | What |
|---|---|
| `ApproverMacApp.swift` | The settings, the small window in place of the panel, links, what a click on a notification opens |
| `MacApp.swift` | The session, the `Inbox`, the text size, and `isAnswering`: a prompt is up or the six words are being compared |
| `MenuBarItem.swift` | The menu bar item and its panel, when it closes, and `isPanelOpen` |
| `MacNotifications.swift`, `LoginItem.swift`, `MacSettings.swift` | Notifications, "Start at login", their rows in the settings |
| `DebugOptions.swift`, `BackgroundMode.swift` | What a debug build does instead of touching the Mac it runs on |

- **The panel is a window of our own, not a `MenuBarExtra` and not an `NSPopover`**, so that the app decides when it closes: with a click outside, on the item, or when the screen sleeps or locks. While `isAnswering`, a click outside does not close it and a link does not change it.
- **Its window stands still, and only the card in it grows** (`HangingPanel` in `ApproverUI`; why: `design.md`, "The Mac app"). The empty part lets clicks through. Sheets hang on a second window over the card. To see the movement picture by picture: `apps/scripts/gallery.sh film <folder>`, which shows nothing on a screen.
- **Closing the panel takes a Touch ID prompt down**, and nothing is sent.
- A link or notification opens the panel. When the menu bar is hidden, it opens a small window with the same content.
- Start at login is off until you turn it on. The app asks for notifications once, right after it was paired.
- "Your phone cannot reach this Mac" shows up in the panel, not on the menu bar item, which only counts what waits.

**Click through it with made-up requests.** The script builds a debug app, starts the fake hub and pairs them:

```sh
apps/scripts/mac-demo.sh start            # --scene <name>, --unpaired, and the app options below
apps/scripts/mac-demo.sh tell hostile     # another scene while it runs, or another line for the fake hub
apps/scripts/mac-demo.sh hub-off          # the hub ends
apps/scripts/mac-demo.sh stop             # ends everything and deletes what it left
```

Nothing in it is real: software keys in memory, a dialog that plays Touch ID, a stub `cy` that plays a phone, notifications only in `apps/build/demo/app.log`, no login item. Its bundle names are its own, so an installed app is never touched.

**On a Mac somebody works at**, add `--background`: no menu bar item, and the panel, the window and the settings are windows behind all others that never take the keyboard. Drive it with a tool that works in the background. What only the real panel does, such as closing with a click outside, needs the normal mode.

| App option (`DebugOptions.swift`) | What |
|---|---|
| `-touchid dialog`, `approve`, `cancel`, `wait` | How Touch ID is played, so that strong requests can be approved. For the fake hub only: the keys say `biometry` |
| `-cy <path>` | The `cy` for "Add a phone". Without it `cy` counts as missing; a debug build never uses the installed one |
| `-pair <link>` | Pairs at once, as "demo Mac" |
| `-dark YES` or `NO` | The look, whatever the system has |
| `-background YES` | What `--background` does |
| `-offscreen YES` | With it: the windows are outside of every screen |

**The icon and the menu bar symbols** are in `ApproverMac/Assets.xcassets`. `MenuBarSymbol` and `MenuBarSymbolStrong` are template images of 18 by 18 points: the system colours them, and they are not scaled. Keep the icon's outline and margins, because macOS 27 puts any other shape into a frame of its own.

**Release build without an Apple account:** `apps/scripts/mac-build.sh adhoc`, then `apps/scripts/mac-install.sh`. It uses the Secure Enclave and one item in your login keychain. What only you can check is in [docs/manual-checks.md](docs/manual-checks.md).

## iPhone app

`ApproverIOS/` puts the deck around a live session: `AppModel` holds both and tells them when the app is in front, `AppDelegate` hears about push, `PhoneLock` ends a remembered Face ID with the lock, `Notifications` posts what the core decides, `BackgroundTasks` asks for the next refresh, `QRScanner` reads the pairing code.

**In the simulator**, against the fake hub. The app takes only `https` addresses, so the script puts a TLS proxy before the hub; its certificate is made for the run and only the simulator trusts it.

```sh
xcrun simctl boot "iPhone 17"                                 # any iPhone; or name one in APPROVER_SIMULATOR
apps/scripts/ios-simulator.sh hub --scene two-pending         # leave it running; it prints a pairing link
apps/scripts/ios-simulator.sh                                 # in a second terminal: builds, installs, starts
```

Choose "Paste a link" in the app, compare the six words, type `yes` in the hub's terminal.

`-pair <link>` as an option of the app pairs at once, when the hub runs with `--yes`.

**Real touches**: `apps/scripts/ios-touch.sh` starts the fake hub and swipes, ticks and holds in the app, with a dialog that plays Face ID. It needs a booted simulator but no window, and is not part of `test.sh`. `APPROVER_PICTURES=<folder>` saves what the tests see.

- A debug build has its keys in memory: pair again after each start. It can approve `word` requests and never `strong` ones, unless started with `-faceid YES`: then a dialog plays Face ID, for the fake hub only. `-camera YES` offers the scanner, whose camera then does not start (`DebugOptions`).
- The simulator has no camera for the scanner and no background refresh. Links work: `xcrun simctl openurl booted cylinder-approver://pending`.
- **Notifications**: the permission is asked for after pairing. The text names the box and whether the request is strong, more only with "Show details" on. The one action is "Open", the same as a tap. No banner while the deck is on screen.
- **Background refresh** is `<bundle id>.refresh`, asked for when the app leaves the screen and again in each refresh. On an iPhone, a debugger can start it: `_simulateLaunchForTaskWithIdentifier:`.
- **Widget**: reloaded when a count, the nearest end or the pairing changes, and when the app leaves the screen.
- **App icon**. Both app targets use `Brand/AppIcon.icon`. Open the package with Xcode’s Icon Composer to edit the hex frame, C and core as separate layers. Preview Default, Dark, Clear and Tinted on iOS and macOS. Xcode compiles the package and generates the platform icon resources.
- **Push**: `AppDelegate` gets the token and the silent push that a request is over; a tap on a push opens its card. To see what a push does, without Apple and without a hub that pushes: `apps/scripts/ios-simulator.sh push <request id>`. The extension has no keys in a simulator, so there the generic text stays.

## Fake hub

A hub that pretends: for tests in process, and for scenes the real hub cannot produce on demand. For everything else use the real one, `cy-hub serve --dev`.

```sh
apps/scripts/fake-hub.sh --scene two-pending   # prints a pairing link; --help lists the options
```

Open the link in a debug build of the app, then type `yes`. While it runs, type the name of a scene to change to it, `request parser-fix` to let a request arrive, or `help`.
It listens on 127.0.0.1 only. For an app that reaches it under another address, give that with `--hub`.

| Scene | What happens |
|---|---|
| `quiet` | Nothing is pending; some grants run |
| `two-pending` | A strong and a word request |
| `strong-only` | One strong request with long texts |
| `decided-elsewhere` | Every decision comes too late: the device `studio` was first |
| `orchestrator-first` | An orchestrator decides the `word` requests: one by itself after ten seconds, the other just before any answer to it |
| `expired` | A request with half a minute left; every decision on it comes too late |
| `submitted-then-refused` | A decision or command waits two seconds, then the box refuses it |
| `revoked` | Every call answers `device_revoked` |
| `clock-skew` | The hub's clock is 47 minutes ahead |
| `too-old` | The hub speaks only `cylinder-hub/2` |
| `forged-request` | Five requests that no box signed as they are listed; each fails another check |
| `hostile` | Signed by a box, and misleading: friendly words for an admin permission, false claims, a list row that lies, an unknown kind, and two with direction characters, which are unreadable |
| `job-asks` | A running job asks for more: with a command, without one, and with a command written to mislead. The owner picks the scope |
| `job-asks-old-hub` | The same on a hub that refuses a decision with a scope |
| `in-part` | Requests that can be allowed in part, a strong and a harmless one, and one that takes only everything |
| `new-device` | A device `kitchen tablet` joins: one second after the scene starts, or ten after the first pairing |
| `busy-day` | 8000 activity rows in the last ten hours, 35 grants, four requests |

- In a test: `FakeHubs.make(scene:)` and its `transport`. `advance(by:)` moves the hub's clock and ends waits; `failNextCalls` loses answers; a second fake hub plays another program on the port.
- `SampleRequest` has the requests to hand to `addRequest`. The box `harbor` answers 20 seconds late, so decisions stay `submitted` and commands `queued`; `devbox` and `mac` answer at once.
- **Software keys with presence `none` never decide `strong`**, here as on a real box. Declare `biometry` in a test that approves one.
- Its keys are new on every start: pair again after a restart.

## Against the real cy and cy-hub

```sh
apps/scripts/real-hub.sh                 # builds both from this checkout
apps/scripts/real-hub.sh --bin <folder>  # uses the ones in a folder
```

`ApproverCore` pairs through `cy device pair --json`, approves, denies, ends a grant and is removed again. With a `cy` that knows scopes, a running job also asks for more: for one run, until it ends, and behind a hub without scopes. A hub that can push sends to a stand-in for Apple, from the request to the text on the lock screen. Everything is in a temporary folder with a made-up owner passphrase and software keys: no Touch ID, no Keychain, nothing of your own cylinder. Not part of `test.sh` or CI.

## Without push, and with it

| | Without push | With push |
|---|---|---|
| App open | At once, by the event stream | The same |
| App in the background or closed | Background refresh: one notification per new request, when iOS allows it, often after 15 minutes to hours. Never after a force-quit | Within seconds, also after a force-quit. The text names the box and whether the request is strong; "A request is waiting" when the hub cannot be reached |
| A request is over | Its notification goes at the next refresh | Within seconds, when iOS lets the app do it; not after a force-quit |
| Widget | Count, nearest end and "as of" time; it asks the hub itself about every 30 minutes | The same |
| Mac app | At once while it runs | The same |

To switch it on: [docs/signing.md](docs/signing.md#push). The build then contains `ApproverNotificationService`, which fetches and checks a request before it changes the push's text. Until the hub offers push, the app makes no push call and asks for no token. The app's settings say which of the two applies.

The widget and the extension read their keys through the shared keychain group. A debug or unsigned build has none, so there the widget only shows the app's last file, or "Not paired".

## Shared files

`CylinderApproverKit/Package.swift`, every `API.swift`, `project.yml`, `project.push.yml`, `Config/` and `scripts/lib.sh` have one owner, the scaffold step of the plan.
Ask for a change instead of editing them: other work compiles against them at the same time.
`scripts/check-appearance.sh` keeps custom glass, bar backgrounds, a hidden tab bar and code for older systems out of the sources; `Config/glass-allowlist.txt` names the one exception.
A new check is a new `scripts/check-<name>.sh` with a `--self-test` that proves it can fail; `test.sh` picks it up.

## Signing

Who signs is written in `apps/Signing.local.xcconfig`, which git ignores. `apps/Config/Signing.example.xcconfig` is the file to copy, and explains the four modes.
No team, profile, certificate or device belongs in a committed file; `scripts/check-identity.sh` fails when one is there.
Without the local file everything above still works.

The apps read these from their Info.plist:

| Key | Value |
|---|---|
| `ApproverKeychainService` | Service of the Keychain item |
| `ApproverKeychainGroup` | Keychain access group, usable only when the signature carries it |
| `ApproverAppGroup` | App group of the iPhone app and its widget (display data only) |
