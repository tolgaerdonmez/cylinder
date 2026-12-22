# Checks by hand

What no test can say. Do them on the iPhone and on the Mac before a release, with the scenes `two-pending` and `hostile` of the fake hub.
`RenderSmokeTests` already draws every state and reads the request page and the rows as VoiceOver gets them; here a person looks and listens.

## Accessibility (`approver-appearance`)

| Scenario | How | Expected |
|---|---|---|
| Largest text size | Settings, Accessibility, Larger Text to the end; open a strong request | Rows, the band and the two buttons stand below each other. No capability or risk text is cut. Deny and approve can be reached |
| VoiceOver order | VoiceOver on; swipe through a strong request | Danger band, who asks, what the box saw, the explanation as the agent's words, risk lines, each capability as one element with "ticked" or "not ticked", time, actions |
| VoiceOver, a decision | Tick, approve, deny | The new state is spoken without touching the screen |
| Reduce Motion | Switch it on; approve, and let a request arrive | Nothing slides or grows: the state changes at once |
| Reduce Transparency | Switch it on; scroll a request under the bars | Bars and buttons are opaque and readable |
| Increase Contrast | Switch it on, light and dark | Band, chips and red text are stronger; every chip can be read |
| Differentiate Without Colour | Colour filter greyscale | A strong request still has its symbol, the word "Strong", its place on top, its ticks, and deny on the right |
| Danger header | Dark mode, a strong request | White on an opaque red, the same in every place it is scrolled to |

## Look

| Check | Expected |
|---|---|
| The panel of the Mac app with an opened request | It grows to two columns and stays under its menu bar item |
| Touch ID over the open panel | The panel stays, and approve goes through |

## Mac app

The key checks are in [signing.md](signing.md), "Checks by hand". With a release build, installed by `apps/scripts/mac-install.sh`:

- [ ] After pairing, macOS asks once whether the app may send notifications. A new request then posts one, also while another app is in front. Note whether this works in an `adhoc` build.
- [ ] A click on that notification opens the request in the panel, also when it starts the app. Approve needs a second on screen and a finger.
- [ ] **The panel stays open under the Touch ID prompt**, also after a click on the prompt or a wrong finger. After Cancel the request is still open.
- [ ] A click on the menu bar item while the prompt is up closes the panel and the prompt. The hub got no decision.
- [ ] Locking the screen with the panel open closes it.
- [ ] A click on another app closes the panel. Closed with the item or Esc, the app that was in front has the keyboard again.
- [ ] Settings, "Start at login" is off. Turned on, the app is in System Settings > General > Login Items and starts after a login. Turned off, it is gone from there.
- [ ] Notifications turned off in System Settings: the app's settings say so and lead back there.
- [ ] Boxes and devices, "Add an approver device" finds the installed `cy`, and an iPhone reads the QR code. The Mac app shows no words. `cy` asks up to three times: one set is the iPhone's, cancelling the others and confirming that one adds it. Confirming a wrong set adds nothing.
- [ ] With Tailscale off on the Mac, the panel says within about five minutes that phones cannot reach it.
- [ ] In a full screen app, a request's notification opens the panel or the window with that request.
- [ ] VoiceOver reads the menu bar item with its count, and the panel from top to bottom.

## iPhone app

What the simulator cannot do. With a build of `ios-install.sh`, paired with the fake hub through Tailscale Serve.

| Check | Expected |
|---|---|
| Pairing by QR code: first another QR code, then the one of the Mac | The camera is asked for once. "That is not a pairing code" for the first; the second leads to "Pair with this hub?" |
| The camera refused | The scanner says so and offers Settings; pasting a link works |
| A new request while the phone is locked for an hour or more | One notification, without what is asked for. The badge fits. The next refresh posts no second one |
| Tap it, and swipe it to "Open" | Both open the request; nothing is approved |
| Decide it on the Mac, then wait for the next refresh | The notification and the badge are gone |
| The Face ID prompt over an opened request | The app stays connected, and approve goes through |
| **Face ID for five minutes**, in a build that passes `PhoneLock`. Approve one request with Face ID, then another | The second shows no Face ID and goes through. The app says until when |
| Approve again just before and just after five minutes, counted from the Face ID | Before: no Face ID. After: Face ID, also when approvals came in between |
| Approve, lock the phone at once with the side button, wait 15 seconds, unlock, approve | Face ID is asked for |
| The same, but unlock within a few seconds | It may still be remembered: iOS reports the lock about ten seconds late. Unlocking needed a face or the passcode |
| Approve, go to another app for 10 seconds, come back; the same with a minute | After 10 seconds no Face ID; after a minute Face ID |
| End it in the app; end the app in the app switcher; pair again | The next approval asks each time |
| With a remembered Face ID, turn on airplane mode and approve; then off again, "Send again" | The same signature is sent, without Face ID |
| Cover the camera so that Face ID fails, then cancel | Nothing is approved and nothing is remembered |
| The same app on a Mac ("iPhone apps on Mac"), if it installs there | Every approval asks |
| Widget on the Home Screen and the Lock Screen | Count, nearest end and "as of" are right after leaving the app, and it asks the hub itself about every 30 minutes |
