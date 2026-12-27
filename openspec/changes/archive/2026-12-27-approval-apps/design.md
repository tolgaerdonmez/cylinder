# Design

## Context

See proposal.md - Why.
The protocol is not designed here. The `remote-approval` change owns it, and its contract (version 1.9) is what the apps build against:

- **`cylinder-approval/1`**: signed objects. A box signs a request (ed25519). A device signs a decision or a command (P-256). The owner key signs the roster: who may approve, which boxes exist, where the hub is.
- **`cylinder-hub/1`**: the HTTP API of `cy-hub`, a separate program on the owner's Mac that listens on loopback (or a Unix socket) and is published to the tailnet by Tailscale Serve. The hub carries and lists; only a box decides whether a decision counts.
- A device has three keys in the Secure Enclave: an auth key (no prompt; API calls, deny, commands), a decide key (Face ID or Touch ID; approve) and a kem key (unused in milestone 1).
- Milestone 1 has no push, no end-to-end envelope and only `kind: grant`.

Facts checked on 2026-12-22 that shape the design:

- Xcode 27.3 with the iOS 27.3 SDK is installed; no simulator runtime is. A SwiftUI package that uses the glass APIs compiles for macOS and for an iOS device target without a simulator and without signing.
- Every glass API this plan names (`glassEffect`, `GlassEffectContainer`, the `.glass` and `.glassProminent` button styles, `safeAreaBar`, `scrollEdgeEffectStyle`, `tabBarMinimizeBehavior`, `tabViewBottomAccessory`, `ToolbarSpacer`) is marked iOS 26.0 and macOS 26.0 in the installed SDK (`tabViewBottomAccessory` is iOS only).
- Apple's capability table: a free personal team has App Groups, Keychain Sharing, Background Modes and Data Protection, and has no Push Notifications, Time Sensitive Notifications or Associated Domains. Its app IDs, devices and profiles expire after 7 days.
- Apple's technote on local network privacy: a VPN interface is not a local network, so tailnet traffic needs no local network permission.
- WidgetKit gives a frequently viewed widget about 40 to 70 reloads a day. A Live Activity must be started in the foreground and lasts 8 hours at most.
- A Secure Enclave key blob made by one program can be used by any other program of the same user (measured by the Mac separation design). So a blob is never put in a file.

## Goals / Non-Goals

**Goals:**

- One client, two apps: the Mac app and the iPhone app are the same kind of device to the hub and share all protocol, state and most view code.
- The owner cannot approve by habit: a dangerous request has a different place, look, default action and one extra step.
- An app that is nearly always empty of requests is still worth opening: it shows what agents hold right now and what they were given, without a line per automatic grant.
- Every state the owner can meet has a screen that says what happened and what to do.
- The apps are buildable and testable before `cy-hub` exists, and without the owner's phone for everything except the device checks.
- Moving to another Apple team costs a rebuild and a new pairing, never a code change.
- Nothing an agent running as the same user can write changes what a decision screen shows or which keys are pinned.

**Non-Goals:**

- Protecting a Mac whose agents run as the owner's user. The apps label such boxes "advisory"; the fix is the Mac separation work.
- Push delivery, Live Activities, an Apple Watch app, App Store distribution.
- Deciding anything from a notification, a widget or the lock screen.
- Holding the owner key. Room is kept for it (see Design Decisions), nothing is built.

## Approach

```text
            apps/CylinderApproverKit (one Swift package)
 ┌───────────────────────────────────────────────────────────────────────┐
 │ ApprovalProtocol   signed objects, encodings, digest, verification,   │  Foundation + CryptoKit
 │                    six words, auth header bytes                       │
 │ ApprovalKeys       key roles; Secure Enclave, Keychain backends,      │  + Security, LocalAuthentication
 │                    software keys                                      │
 │ HubClient          calls, errors, event stream, URL and socket        │  + URLSession, Network
 │                    transports, reachability diagnosis                 │
 │ ApproverCore       pairing, session, pending, decision flow, grants,  │  observable state, no UI
 │                    activity, roster, cache, notification policy       │
 │ ApproverUI         the deck (iPhone), the panel (Mac), words         │  SwiftUI
 │ FakeHub            the hub in process and as a loopback server        │  tests, previews, development
 └───────────────────────────────────────────────────────────────────────┘
        ▲                         ▲                          ▲
 apps/ApproverMac          apps/ApproverIOS           apps/ApproverWidget
 menu bar panel,           the deck, QR scanner,      count + age,
 settings, runs            background refresh,        opens the app
 `cy device pair`          badge, links
```

Data flow for one approval: the event stream says a request changed → `ApproverCore` fetches it with its signed bytes → `ApprovalProtocol` verifies the roster under the pinned owner key and the request under the box key from the roster → `ApproverUI` renders the parsed signed body → the owner acts → `ApprovalKeys` signs the decision whose digest `ApprovalProtocol` computed from those same bytes → `HubClient` posts it and maps the answer to a state.

### What is shown first, and the structure

**iPhone: a deck of cards.** The owner chose it on 2026-12-23, after he had used it on his phone; he had turned down the tabs with rows he had before. What waits is the first page, the whole request on one card, and nothing has to be opened. Left denies, right approves, "Later" puts a card at the end, and the same three are buttons below, always in the same places.

| Place | Content |
|---|---|
| **The deck** | The waiting requests, those only the owner decides first, then the dangerous ones, then the others; last what only another device may decide. A new one never takes the place of the top one. Above it how many wait, and while one Face ID counts, that it does and for how long. With none: "Nothing is waiting", how many have access, and when the owner was last asked. |
| **Behind the key** (its number: what people and orchestrators approved) | "Access now": a card per grant with what it may do, what was refused, who approved it, how long it lasts, and End. Below it as rows: Automatic, Earlier, Activity, Machines, Settings. |
| **Automatic** | What the owner's rules gave, by profile. |
| **Earlier** | The last requests with the agent's sentence, the result and the note. |
| **Activity** | Notable events, routine ones as the hub's hourly rollups, the filters, a box filter. A row of its own, one tap less than inside "Earlier": the owner's choice of 2026-12-23. |
| **Machines** | Boxes and approver devices; a tap opens the facts in place. |
| **Settings** | Notifications and their detail level, this device and unpairing it, the hub address and owner key fingerprint (read only), the late-notification notice. |

A `cylinder-approver://request/<id>` link brings that card to the top; one that is over says how it ended.

**Mac: one request at a time, in one panel.** The owner chose it on 2026-12-23 and turned down three denser lists, because everything spoke at once. One menu bar item opens one panel, 440 points wide, and every page has the whole of it.

| Place | Content |
|---|---|
| **The list** | "8 waiting", and one line for each: what a yes would give, in cylinder's words, "and 2 more". How long it waits in small grey, and a small warning symbol where he should look closely. No colour otherwise, no text of an agent. Under the pointer the time makes room for "Deny". |
| **An open request** | The whole panel, always 600 points high, so that the two answers are always in the same place. After an answer the next one is there. What can still be done about the last answer (Undo, Say why, End it) stands in the top corner. |
| **Below the list** | "3 with access", "Earlier", "Machines" and a menu with the settings. Each opens in the panel, with one way back. "Machines" adds a phone and removes devices by running `cy device pair --json` and `cy device remove`. |
| **Settings** | A window of its own. |

Where the menu bar hides the item, a link opens the same panel in a small window. What the closed line leaves out (who asks, the machine, the risk lines) is on the open request before a yes is possible. That is safe because a line can only be denied, and a denial can be taken back.

### Two voices

A reader can tell who speaks without reading a label.

- **What an agent wrote** stands in a speech bubble, and nothing else ever does; under its tail stands who says it, and "Not checked." The names it gives itself are in quotation marks and never stand unquoted inside a sentence of cylinder or of the app.
- **What cylinder or the app says** stands outside every bubble.
- **Agent text on a request, in its row and in the earlier requests comes only from signed bytes that verify.** A request that does not verify shows the check that failed, and none of its content. Grants and activity have no signature. The page of a grant still shows why the access exists: from the signed request when that is among the earlier ones and verifies, otherwise from the hub's list with "Nobody has checked it."

### A card

Built only from the verified signed body. What stays in view while the rest scrolls: "Request", "Strong request" or "High-risk request", the time left, and what is at stake ("Full control, up to 8 hours"). No text of an agent can push that off. Then:

1. The agent's explanation and the command it names, in its bubble.
2. What a yes gives, one line per capability in cylinder's plain words, with what it can do and the owner's labels, orange where it needs a look; with a tick where the owner may choose.
3. Of cylinder's risk lines those that say more than the capabilities do, such as a project's policy that waits to be accepted. "admin access: …", "write access: …" and "labelled …" repeat what stands with each capability already.
4. For a job's request: only this run, or until the job ends. How long it lasts, with "Shorten". Where it runs and whom the box saw; "Agents there could do this without asking" for an advisory box. That the orchestrator may answer too. A note for the agent.
5. "Exact permissions", closed at first: the exact strings with their verdicts, all risk lines, the mode, and the signed bytes.

What happened to it before stands above all of this: it changed, a box did not take the last answer, another device decides it. A request that does not verify shows which check failed and nothing of its content.

### Swiping

A swipe to the right approves without a look at the button, so it is made hard to do by accident:

- The first points of a touch decide between scrolling and swiping. To the right it has to be twice as far to the side as up or down.
- A yes needs a longer way than a no (156 points to 120). From there on the whole card is the answer, with what is allowed and what is refused, and letting go gives it. Before that it comes back.
- Speed never approves. A quick flick to the left denies, because a denial can be undone.
- Face ID follows. While one Face ID still counts, nothing would follow, so the card has to be held at the far end for 0.4 seconds, and the button for 0.6.
- While a tick or a pick is missing, the card gives a little like something held by a bolt, and names what is missing.
- Each card starts with the core's first second, in which nothing is approved: a swipe that comes too soon after the last one hits nothing.
- What the finger took hold of is what it answers. When that request changes or ends under it, the card goes back and the finger does nothing until it is lifted.

**A denial can be undone for six seconds**, and in that time nothing is signed or sent. When the app is left, it goes out at once: nothing waits for him to come back. When it cannot go out, or when the request changed, its card comes back and says so. A crash in these seconds sends nothing, and the request still waits. An approval has no undo; the same bar offers to end the access.

### An open request on the Mac

The same content as a card in the same order, from the same verified signed body and mostly the same views.

1. One line of cylinder's: "Strong request" or "High-risk request" with the symbol, the widest access, the time left.
2. The agent's explanation in its bubble, its first sentence the largest text of the page.
3. What a yes gives, one line per capability, with a tick where the owner may choose. The whole line is the target.
4. One paragraph: how long, where it runs and as whom, and in orange what speaks against it (an advisory box, nobody seen by the box). "Shorten", "Exact permissions" and "Add a note" below it.

**Reading comes before the yes.** When all of this does not fit, the place of the yes says "Read on" and leads to the end. The view reports what was in view together with which request, which bytes and which visit it showed, so an old report never counts for a new request.

**The pointer never has to move, and never hits the wrong thing.** Deny left, yes right, 44 points high, at least 24 apart, in the same place for every request. Touch ID stands where the yes was and is no button, "Cancel" where the no was. A place that has changed takes no click for longer than a double click lasts. In the list nothing moves while the pointer is on it, and a line that was denied there stays until the pointer has left.

When a running job asks for more (contract 1.9, `subject.scopes`), the owner picks "Only this run", picked at first, or "Until the job ends". The pick is signed as `constraints.scope`; changing it restarts the first second. If "Until the job ends" is the only offer, nothing is picked: the wide choice is never the default. The command the job names stands with it as the agent's words, whole, each argument with visible borders; nobody checks what runs. A hub without `features.scope` gets no scope, and only one run is offered. The picker stands above the lifetime. A request somebody else decided names no pick, because nobody here knows it.

### Allowing a part

When the box offers it (contract 1.11, `subject.partial`), each capability has a tick and a missing one means refused. A few come along with others of their resource; they are read from the signed list, never guessed, and have no tick. The core makes the signed list from the same verified bytes and the same ticks as the screen, and the screen hands back what it shows as refused: when the two differ, nothing is signed. GitHub cannot narrow the owner's own token, so refusing some of the GitHub access moves the work under the App's name, and the screen says so first. A yes to only what the rules allow anyway is no yes.

### Harmless and dangerous

Danger is read from the signed request only: `tier` is `strong`, or `prompt.severity` is `high`.

| | Harmless | Dangerous |
|---|---|---|
| Card | "Request" | "Strong request" or "High-risk request" with a warning symbol, orange |
| In the Mac app's list | a line without colour | first, with a small orange warning symbol |
| An open request on the Mac | begins with the widest access, grey | begins with "Strong request" or "High-risk request" and the symbol, orange |
| Capabilities | plain | those that need a look marked |
| The place of approve | Approve | says what is missing ("Tick first", "One more tick") and approves nothing |
| Before approve | nothing; in parts every tick is set | tick each capability that is not automatic; in parts only the automatic ones are ticked, and one more is enough |
| Presence prompt | names title and box | the same |
| Both | approve only on the opened request or the top card, inactive for the first second, one request at a time. A Mac asks for Touch ID every time; on an iPhone one Face ID can count for five minutes | |

### States

| State | What the owner sees |
|---|---|
| Not paired | Pairing start: scan or paste a link |
| Pairing: key check | The device's six words, large, the owner key fingerprint, "confirm on your Mac only when they are exactly these"; countdown of the offer |
| Pairing rejected, expired, fingerprint mismatch | What happened; keys deleted; start again |
| Approved or denied here | The request goes and the next one is there. For some seconds a bar on the iPhone and the top corner on the Mac say it, with "End it" or "Undo" |
| Sent, waiting for a remote box | "Sent, waiting for <box>" and when it last checked in; as an entry among the access until the box answers |
| Signed and not delivered | "Send again" sends the same signature |
| Already decided | Who, which way, when; "your answer was not sent". On the iPhone the top card says it for six seconds and goes by itself (the owner's choice of 2026-12-23), or stays once he touches it; for 0.7 seconds after that nothing he touches counts. On the Mac the open request says it and stays until he goes on. Behind it a request goes silently |
| Decided by an orchestrator (`word` only) | "Your orchestrator approved this" and its reason as an agent's words |
| Expired; withdrawn | Nothing was granted; the agent has to ask again |
| Box refused the decision | The box's reason; whether it can be decided again |
| Request changed (`digest_mismatch`) | Reloaded from the start; ticks, note and shorter lifetime cleared |
| Not verified | Which check failed, nothing of its content; the raw bytes one action away; deny only |
| Not decidable on this device | Read only; which devices can decide it |
| Unknown kind or version | "Update the app to decide this"; deny only |
| Tailnet off on this device | "Tailscale is off"; Try again |
| Hub machine does not answer | "Your Mac does not answer: asleep, offline, or off the tailnet"; the last content with its age; actions off |
| Hub not running | The command that starts it |
| Clock wrong | Device time next to hub time |
| App too old | Update needed |
| The hub says the device was removed | "Your hub says this device was removed." Forget the pairing, or look again; nothing is deleted before that |
| Device removed, agreed by the owner or stated by an owner-signed roster | Keys deleted; pairing start with the reason |
| Keychain locked | "Unlock this device"; no pairing offered |
| Biometry changed | Reading still works; pair again to approve |
| New approver device | A notice on the first page, and one notification |
| Touch ID failed or was cancelled | A plain sentence over the answers; nothing was approved |

`apps/scripts/gallery.sh` shows each of them with made-up content.

### Liquid Glass

Apple's guidance ("Adopting Liquid Glass", the Human Interface Guidelines page on materials, "Applying Liquid Glass to custom views") says: glass is the layer of controls and navigation that floats above content; standard components adopt it by themselves; do not use it in the content layer; use custom effects sparingly; do not stack glass on glass; the clear variant is for media backgrounds only.

| Free from system components (use these) | Never glass (content layer) |
|---|---|
| The segmented pickers | Capabilities, risk lines, the agent's explanation |
| Navigation bars and toolbar items, with `ToolbarSpacer` to group them | What marks a dangerous request: on an opaque ground, so its contrast never depends on what is behind |
| Sheets, menus, alerts, confirmation dialogs, popovers | List rows and cards, the offline banner |
| `Button` with `.glass` and `.glassProminent`: the iPhone's answers | The six key-check words |
| `safeAreaBar` for the actions of the pairing, with the scroll edge effect | Anything inside a sheet or the Mac panel that is content |
| The Settings scene | The Mac panel: opaque, see below |

- **Custom `glassEffect`: one place.** The bar that floats on the deck for some seconds after an answer is a control over content, and the system has no component for it. An allowlist file names it, and a check script enforces that there is no other. The answers are the system's glass buttons. The button that has to be held is a plain opaque shape, because it draws its own progress.
- **The Mac panel is opaque.** On the system's popover material the window behind it decides whether a request can be read. Measured in the dark look over a white window: main text 2.9:1, secondary text and exact strings 2.1:1, links 1.1:1. In the light look over a black window section heads have 2.6:1. The opaque panel has 11.8:1 and 6.5:1 over the same white window. Reduce Transparency and Increase Contrast were not switched, because the material already fails without them.
- **Tint** only on the prominent action. Three colours carry a meaning and nothing else is coloured: green is yes, red is no, orange is "look closely".
- **No custom backgrounds** on bars or sheets; no clear variant.
- **Widget**: `containerBackground(for: .widget)`, `widgetAccentable` for the count, a layout for the accented rendering mode.
- **Minimum OS: iOS 26.0 and macOS 26.0.** These are the first versions with the glass components, so the code needs no second, older design. The owner's devices run 27.x; nothing was tested on 26.

Accessibility: semantic text styles on the iPhone, and on the Mac, which has no text size for all apps, three sizes in the app's settings; the iPhone's rows and action bar stack vertically at accessibility sizes; capability and risk text wraps and is never truncated; colours with a meaning have light, dark and high-contrast values in code, so that a test measures their contrast; Reduce Transparency and Increase Contrast are handled by the system components (and checked for the widget); with Reduce Motion states change at once and a card neither leans nor flies; every swipe is also a button and an action of the card; VoiceOver reads the fixed order with one element per capability; danger is also a symbol and a word.

### Without push, and with it

| Situation | What happens | How fast |
|---|---|---|
| App open | Event stream | At once |
| App in the background or closed, without push | Background app refresh fetches the summary; a local notification and the badge for a new request | When iOS chooses: often 15 minutes to hours, never if the app was force-quit |
| Home or Lock Screen widget | Count, nearest expiry, "as of" time | About every 15 to 60 minutes |
| Owner at the Mac | The Mac app is live while it runs, with a notification | At once |
| Optional | The hub's `on_pending` hook sends a content-free nudge through an app the owner already has, with the link `cylinder-approver://pending` | As that app delivers |

One thing to try, not to rely on: a background `URLSession` task that holds `GET /v1/summary?since=&wait=` open with `Cy-Valid-Until`, so iOS wakes the app when a request arrives. iOS delays such tasks when they are started from the background, so at best this gives one prompt wake-up after the app is left. It is a spike with a pass mark; if it fails it is removed.

Live Activities are left out: one must be started in the foreground, lives 8 hours, and without push it is updated only when iOS runs the app.

With push (change `push-notifications`): when `GET /v1/info` reports `features.push` and the build has the push entitlement, the app registers its token with `PUT /v1/devices/self/push`. A notification service extension fetches and verifies the request and only then replaces the generic text. The hub sends to APNs with the owner's key. The settings say which of the two applies.

### Reaching the Mac over Tailscale

- **Address**: one `https://<machine>.<tailnet>.ts.net:<port>` URL from the pairing link, later from the owner-signed roster. Tailscale Serve terminates TLS with a publicly trusted certificate and forwards to the hub on loopback, so the hub never listens on a network interface.
- **App Transport Security**: satisfied with no exception. The iOS app refuses `http://`. The Mac app talks to `unix:<path>` or loopback.
- **Local network permission**: not needed and not declared; the app does not discover anything.
- **TLS is not the trust**: the certificate proves a name. What the owner decides on is box-signed, and who may approve is owner-signed.
- **Tailscale off on the phone**: the name does not resolve and the device has no tailnet address → "Tailscale is off".
- **Mac asleep, offline or off the tailnet**: the name resolves and the connection times out. The phone cannot tell these apart and says so. A Mac that is awake but off the tailnet is a real case (another VPN app running next to Tailscale). The Mac app therefore asks its own hub through the tailnet URL every few minutes; when loopback answers and the tailnet URL does not, it warns "your phone cannot reach this Mac" in the panel and on the menu bar item.
- **Running another VPN next to Tailscale** is the owner's setup, not the apps'. The supported way to combine the two that both vendors document is to use the other provider's exit nodes inside Tailscale instead of its own app; the apps only report the state.
- **A hosted relay later** removes the need for the Mac to be reachable: the kem key is registered at pairing for that, and `roster.hub.urls` moves the apps without pairing again.

### The Mac app and the owner's other menu bar app

The approver is a separate app. Reasons: it holds approval keys, so it must be a small, hardened, separately signed program with its own keychain group; the other app runs shell commands and many unrelated modules and is signed ad hoc; and this app belongs in a public repository for other cylinder users. No code is shared. What is taken over as a pattern: a tab-less single panel under a menu bar item, notifying once per item, and a script that builds the bundle.

The panel is a window of our own under an `NSStatusItem` (`HangingPanel`), not a `MenuBarExtra` with the window style and not an `NSPopover`. A `MenuBarExtra` closes its window when another one takes the keyboard, as the Touch ID prompt may, and does not tell whether it is open; approve must work under the prompt and must be off while the panel is closed. The app closes the panel itself: with a click outside or on the item, with Esc, and when the screen sleeps or locks.

A popover has to change the size of its window when another page comes. A window's size and what is drawn in it do not reach the screen together: photographed about every 4 ms while it moved, the panel was up to 18 points too high or too low in a third of the pictures, for up to 27 ms, which is three frames of a display with 120 Hz. AppKit's own size animation of a popover does the same. So the window has room for the tallest page from the start and never moves; the card in it grows. With that the upper edge is in the same place in every picture. The card has the outline of a popover, arrow included, and the shadow is the system's. Around the card the window is fully transparent, so the window server gives a click there to what is behind it.

What follows from the taller window: AppKit puts an alert in the middle of its window and darkens all of it. So sheets belong to a second, empty window over the card, with its size and outline, which is there only as long as a sheet is. Alternative: one height for all pages. It needs no movement, but a list of two lines would stand in a panel for a whole request.

## Design Decisions

- **One package, thin apps.** Alternative: two apps with copied protocol code, or the Mac app first and a later extraction. A shared package is the only way the vectors gate both apps, and it lets six agents work in separate directories. The apps hold only entry points, platform glue and plists.
- **The Mac app is a device with its own keys.** Alternative: ask `cy` to run its presence prompt. That path writes cylinder's state as the owner's user and stops working when the Mac becomes a separated box; the contract and the Mac separation design both choose device keys. Approve needs Touch ID for `word` as well.
- **Key storage behind one interface with three backends, never a file.** Data protection keychain when the build has a keychain access group (a signed team build); a Keychain item that trusts only this build otherwise (ad hoc); software keys for tests and debug builds (a debug Mac build declares presence `none`, which the real `cy device pair` accepts only with `--allow-no-presence`). The backend is chosen at run time from the signature, so the same source serves all signing modes. The pinned owner key, the highest roster version and the hub address are stored in the same item as the key blobs.
- **Presence: `biometryCurrentSet` by default.** Alternative: also allow the passcode or password. Biometry-only means a Mac with the lid closed cannot approve (the phone can), and a changed fingerprint means pairing again; in return the factor cannot be typed by a program. The passcode variant exists for a device with no biometry and is declared as such in the roster.
- **One Face ID can count for five minutes, on an iPhone only.** The owner's wish: several requests often come together. Alternative: a key whose access control allows reuse, or a timer in the app next to a key that still signs. Neither can be ended when the phone locks. So the app keeps the one `LAContext` the Secure Enclave accepted, uses it for the next signatures, and invalidates it; after that the key itself refuses. The time runs on a clock nobody can set, and does not move with later approvals. On a Mac it is left out when compiling, and an iPhone app on a Mac is asked at run time.
- **Danger comes only from signed fields.** Alternative: the app classifies capability strings. The owner's policy already says what is `strong`, and cylinder computes severity; an app heuristic would drift and could be gamed by a capability name.
- **An extra step for a dangerous request by ticking each capability that is not automatic, not by holding a button.** Holding is a motor habit; ticking puts the eyes on the text that matters and works with VoiceOver and Switch Control unchanged. Holding has another job: it stands in for Face ID while one still counts, for harmless and dangerous requests alike, and assistive input confirms twice instead. The tick sits on the capability and not on the risk line, because cylinder's sentence about the capability is what the owner agrees to, and the risk lines mostly repeat it.
- **The core holds the ticks and binds every action to the request on screen.** Alternative: the views keep them. The core knows first when the bytes change, so it clears the ticks and refuses a tap that was meant for the old request.
- **`device_revoked` asks before it wipes.** The contract says to wipe. The answer is unsigned, so any program on the hub's address could make the owner pair again. A newer roster signed by the owner needs no question.
- **No approval outside the opened request.** A notification action or a swipe on a list row would be faster and is exactly the reflex to prevent: neither shows the whole request. The deck's swipe is another thing: it is done to the whole request, one at a time, with the ticks, the first second and Face ID or a hold before anything is signed.
- **Nothing is sent while a denial can be undone.** Alternative: send at once and send an approval as the undo. The contract knows no way back from a denial, and an agent acts on it at once. The price is that an orchestrator may answer in these seconds; the app then says so.
- **Lists are reports.** Activity and grants are labelled as reported by the hub. The model reserves the box-signed summary the contract reserves, unused.
- **A pairing link is only a proposal.** Any program can open `cylinder-approver://pair`. A paired app ignores it until the owner unpairs; an unpaired app asks first. The Mac app starts "add an approver device" only from a click, and every app announces a new approver device.
- **Not sandboxed on the Mac in this milestone.** The Mac app runs `cy device pair` and `cy device remove`, which a sandboxed app cannot do. In exchange nothing trust-relevant is read from files or preferences: cache files and settings are display-only input. When the owner key moves into the app, sandboxing is decided again.
- **Room for the owner key.** `ApprovalKeys` has key roles, not key names, so an owner role can be added; the Mac app is already hardened and uses the data protection keychain in team mode; signing for `cy` would be a small local service of the app. None of it is built.
- **XcodeGen, not a committed Xcode project.** A project file is hard for agents to edit and merge. `project.yml` is small, the generated project is ignored, and almost all code is in the package where the project is not involved.
- **A Swift fake hub now, the real dev hub later.** The apps must not wait for `cy-hub`. The in-process fake stays for unit tests; the end-to-end task swaps the loopback fake for `cy-hub serve --dev`.

## Risks / Trade-offs

- [The phone hears about a request late, or not at all after a force-quit] → stated in the app; the Mac app is the live notifier; the nudge hook exists; with a paid team and a key on the hub, push.
- [The Mac is asleep or off the tailnet, so the phone sees nothing] → distinct screens; the Mac app's own tailnet check; requests stay pending on the box and can still be approved there.
- [An unlocked iPhone in someone else's hand can approve for up to five minutes after a Face ID] → accepted by the owner for his iPhone. It ends with the lock, with leaving the app for about half a minute, and with one tap; the screen says that it runs, and a yes takes a held touch.
- [The owner ticks the lines without reading] → cannot be excluded. The step is short, different from the harmless path, and happens at most a few times a week.
- [On an advisory box an approval is a convenience, not a guard] → labelled on the box and on each of its requests.
- [Ad hoc Mac build: one Keychain prompt per update, and a same-user program can delete the key item] → nothing can be forged; the owner pairs again. Team mode removes both, with development signing alone.
- [A development-signed iPhone build can be debugged from the paired Mac, where agents run] → fine for the first builds; the install script says so; the build to rely on is signed for Ad Hoc distribution in `release` mode, which needs no Developer ID certificate.
- [Free personal team on iOS: the app stops after 7 days] → a reinstall keeps the keys; no push; stated in the install script's output.
- [A team-signed binary carries the team's name] → builds are local; publishing binaries is a separate decision.
- [The Developer ID certificate depends on another person in the team] → it is needed only for `release` mode on the Mac; a locally built, development-signed Mac app starts without Gatekeeper and already uses the data protection keychain.
- [The simulator runtime is not installed] → compile-only checks and package tests run without it; screenshot and UI tests need either the download or the phone.
- [Server-sent events or long waits through Tailscale Serve may be buffered or cut] → first check of the end-to-end task; the summary long-poll is the fallback transport for live updates.
- [XcodeGen may lag behind a new Xcode project format] → the scaffold task proves it first; the fallback is a minimal committed project with folder references.
- [The contract changes] → it is frozen (now 1.11) and only grows; models ignore unknown fields; the vectors gate the package.

## Open Questions

- Does the Tailscale iOS app offer a link the approver can open to switch the tailnet on? If not, the "Tailscale is off" screen keeps its text instruction.
- Do notifications work from an ad hoc signed Mac app? Checked in the device task; the panel and the menu bar count do not depend on it.
- Should the Mac app later offer a global shortcut to open the panel? Not needed for milestone 1.
