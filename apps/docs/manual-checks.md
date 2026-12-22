# Checks by hand

What no test can say. Do them on the iPhone and on the Mac before a release, with the scenes `two-pending` and `hostile` of the fake hub.
`RenderSmokeTests` already draws every state and reads the request page and the rows as VoiceOver gets them; here a person looks and listens.

## Accessibility (`approver-appearance`)

| Scenario | How | Expected |
|---|---|---|
| Largest text size | Settings, Accessibility, Larger Text to the end; open a strong request | Rows, the band and the two buttons stand below each other. No capability or risk text is cut. Deny and approve can be reached |
| VoiceOver order | VoiceOver on; swipe through a strong request | Danger band, who asks, what the box saw, the explanation as the agent's words, each capability as one element with "ticked" or "not ticked", risk lines, time, actions |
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
| Widget on the Home Screen and the Lock Screen | Count, nearest end and "as of" are right after leaving the app, and it asks the hub itself about every 30 minutes |
