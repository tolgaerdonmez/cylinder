# Checks by hand

What no test can say. Do them on the iPhone and on the Mac before a release, with the scenes `two-pending` and `hostile` of the fake hub.
`DeckRenderTests` (iPhone) and `PanelRenderTests` (Mac) already draw every state and read the request as VoiceOver gets it, and `PanelTests` clicks through the Mac's panel; here a person looks, listens and clicks.

## Accessibility (`approver-appearance`)

| Scenario | How | Expected |
|---|---|---|
| Largest text size | iPhone: Settings, Accessibility, Larger Text to the end. Mac: "Largest" in the app's settings. Read a strong request | No capability or risk text is cut. iPhone: the card scrolls to its last line, and the yes has a line of its own above deny and later. Mac: the panel is wider and higher, and the two buttons still stand side by side |
| VoiceOver order, iPhone | VoiceOver on; swipe through a strong card | "Strong request" with the time left and what is at stake, the explanation as the agent's words, each capability as one element with "ticked" or "not ticked", what else cylinder says, how long, where, the answers. The cards behind are not read |
| VoiceOver order, Mac | VoiceOver on; go through the list and a strong request | In the list "Look closely" before a strong one, who asks and the time left after it. Open: "Strong request", each capability as one element with "ticked" or "not ticked", how long and where, the explanation as the agent's words, the two answers. The undo of a no stays for 30 seconds, that of a yes for six |
| VoiceOver, no swiping | iPhone; approve, deny and "Later" from the buttons and from the actions of the card; again while a Face ID is remembered | Each works. While it is remembered the button asks "Once more to approve" |
| Voice Control and Switch Control | iPhone; the same with each | The same |
| VoiceOver, a decision | Tick, approve, deny | The new state is spoken without touching the screen |
| Reduce Motion | Switch it on; approve, and let a request arrive | Nothing slides or grows: the state changes at once. A card still follows the finger, without leaning, and fades when it goes |
| Reduce Transparency | Switch it on; scroll a request under the bars | Bars and buttons are opaque and readable |
| Increase Contrast | Switch it on, light and dark | Orange, green and grey text are stronger; everything can be read |
| Differentiate Without Colour | Colour filter greyscale | A strong request still has its symbol, the word "Strong" and its ticks |

## Look

| Check | Expected |
|---|---|
| Open a request in the Mac's panel, go back, open another. Then "Earlier", "Everything that happened", "Machines", and back | Only the lower edge of the panel moves, in one movement. Its top and its arrow stand still, nothing flickers at the edges, and it is never empty. The two answers are always in the same place |
| The same with Reduce Motion | Page and height change in one step |
| Click just below the open panel, on something of another app | That app gets the click, and the panel closes |
| "Show what arrived" on a request that cannot be checked, and "Forget the pairing" without a connection | The sheet is in the middle of the panel. Only the panel gets darker, not a strip below it. A click outside does not close anything |
| Open the panel on the second screen, and at the right end of the menu bar | It hangs under the item, its arrow points to it, and it does not leave the screen |
| Touch ID over the open panel | The panel stays, and approve goes through |

## Mac app

The key checks are in [signing.md](signing.md), "Checks by hand". With a release build, installed by `apps/scripts/mac-install.sh`:

- [ ] After pairing, macOS asks once whether the app may send notifications. A new request then posts one, also while another app is in front. Note whether this works in an `adhoc` build.
- [ ] A click on that notification opens the request in the panel, also when it starts the app. Approve needs a second on screen and a finger.
- [ ] **The panel stays open under the Touch ID prompt**, also after a click on the prompt or a wrong finger. After Cancel the request is still open.
- [ ] A click on the menu bar item while the prompt is up closes the panel and the prompt. The hub got no decision.
- [ ] Locking the screen with the panel open closes it.
- [ ] **Answer five requests without moving the pointer**, one of them strong. Nothing jumps, and a double click never answers two.
- [ ] Move the pointer over the lines: "Deny" appears in place of the time, always at the same distance from the edge. Deny two lines from there: they stay as "Denied" until the pointer leaves the list.
- [ ] Rest the pointer on a line while a new request arrives: no line moves until the pointer leaves the list.
- [ ] A finger that is not known, three times, then Cancel: the panel says in one sentence that nothing was approved.
- [ ] "Shorten" and the "…" menu open inside or beside the panel and do not close it.
- [ ] Deny, and close the panel at once: the agent hears no.
- [ ] A click on another app closes the panel. Closed with the item or Esc, the app that was in front has the keyboard again.
- [ ] Settings, "Start at login" is off. Turned on, the app is in System Settings > General > Login Items and starts after a login. Turned off, it is gone from there.
- [ ] Notifications turned off in System Settings: the app's settings say so and lead back there.
- [ ] "Machines", "Add a phone" finds the installed `cy`, and an iPhone reads the QR code. The Mac app shows no words. `cy` asks up to three times: one set is the iPhone's, cancelling the others and confirming that one adds it. Confirming a wrong set adds nothing.
- [ ] With Tailscale off on the Mac, the panel says within about five minutes that phones cannot reach it.
- [ ] In a full screen app, a request's notification opens the panel or the small window with that request.
- [ ] VoiceOver reads the menu bar item with its count, and the panel from top to bottom.

## iPhone app

What the simulator cannot do. With a build of `ios-install.sh`, paired with the fake hub through Tailscale Serve.

| Check | Expected |
|---|---|
| Pairing by QR code: first another QR code, then the one of the Mac | The camera is asked for once. "That is not a pairing code" for the first; the second leads to "Pair with this hub?" |
| The camera refused | The scanner says so and offers Settings; pasting a link works |
| A new request while the phone is locked for an hour or more | One notification, without what is asked for. The badge fits. The next refresh posts no second one |
| Tap it, and swipe it to "Open", also from another page of the app | Both bring its card to the top; nothing is approved. For a request that is over, the card says how it ended |
| Decide it on the Mac, then wait for the next refresh | The notification and the badge are gone |
| Swipe right with Face ID | The card waits at the side while Face ID looks, then goes. The app stays connected |
| Use the deck for a day: scroll long cards, carry the phone unlocked in a hand and in a pocket | No card is answered without wanting it. If one is, note whether to the left or the right |
| The taps in the hand: pull past the point and back, pull a card that is not ticked, approve | One at the point, one on the way back, a dull one for "not possible", one when it is done |
| Deny, and lock the phone or leave the app within six seconds | The agent hears no at once |
| Deny, and end the app in the app switcher within six seconds | Either the no arrived, or the request still waits. Never a yes |
| **Face ID for five minutes**. Approve one request with Face ID, then another | The second shows no Face ID. A tap and a quick swipe do nothing; the button has to be held, the card held at the far end. The app says for how long |
| Approve again just before and just after five minutes, counted from the Face ID | Before: no Face ID. After: Face ID, also when approvals came in between |
| Approve, lock the phone at once with the side button, wait 15 seconds, unlock, approve | Face ID is asked for |
| The same, but unlock within a few seconds | It may still be remembered: iOS reports the lock about ten seconds late. Unlocking needed a face or the passcode |
| Approve, go to another app for 10 seconds, come back; the same with a minute | After 10 seconds no Face ID; after a minute Face ID |
| End it in the app ("No Face ID", "Ask for Face ID again"); end the app in the app switcher; pair again | The next approval asks each time |
| With a remembered Face ID, turn on airplane mode and approve; then off again, "Send again" | The same signature is sent, without Face ID |
| Cover the camera so that Face ID fails, then cancel | Nothing is approved and nothing is remembered |
| The same app on a Mac ("iPhone apps on Mac"), if it installs there | Every approval asks |
| Widget on the Home Screen and the Lock Screen | Count, nearest end and "as of" are right after leaving the app, and it asks the hub itself about every 30 minutes |

## Push

Only a real iPhone, Apple and the owner's hub show these. Set push up first: [signing.md](signing.md#push). `cy approvals status` has to say `push is on`.

To make a request on the Mac, use the throwaway profile of the guide, "Try it":

```sh
cy grant push-1 --profile try-strong --what "Try push" --why "First run"
```

| Check | Expected |
|---|---|
| Open the app, then its settings | "A new request reaches this iPhone within seconds". If it says "late", the sentence names what is missing |
| Lock the phone, wait a minute, make a request. Note the seconds | One notification with a sound: "A strong request is waiting", "On <box>". No title, no agent's words. The badge counts it |
| The same after ending the app in the app switcher, and after a night | The same. This is what push is for |
| The same with a `word` request | "A request is waiting", "On <box>" |
| Set a Focus that silences Cylinder but allows Time Sensitive notifications, then send a new strong request and a word request | Only the verified strong alert can interrupt. Turn off Time Sensitive notifications and repeat: neither interrupts. With the phone off the tailnet, the unverified generic alert is not elevated |
| "Show details" on in the app's settings, then another request | Also cylinder's title. Never the agent's words |
| Tap it on the lock screen, with the app closed and with it open on another page | The card of that request is on top. Nothing is approved |
| Tailscale off on the phone, then a request | "cylinder", "A request is waiting": the text of the push itself. A tap opens the app, which says that Tailscale is off |
| Restart the phone and do not unlock it; make a request | The same generic text, because the keys are locked |
| With the app in the background, not ended: make a request, then `cy grant end <grant>` on the Mac | The notification and the badge go within seconds. iOS may hold this back when it happened often in the last hour; they are then gone after opening the app |
| The same with the app ended in the app switcher | The notification stays. A tap says how the request ended |
| Airplane mode on, make a request, end it on the Mac, airplane mode off | Nothing, or "A request is over" without a sound |
| Make a request while the deck is on screen, and while another page of the app is | On the deck no banner, only the card. Elsewhere one banner, not two |
| Turn notifications off for the app in the iPhone's settings, go back to the app's settings | It says that they are off, and "Turn them on…" leads there |
| Three requests in a row | Three notifications, grouped |
| The Mac's network off for a minute, a request, network on again | The notification comes when the Mac is back, within about half a minute |
| The hub's log after all of this | No device token, no request id, no title |
| Remove the phone on the Mac (`cy device remove`), make a request | No notification |
