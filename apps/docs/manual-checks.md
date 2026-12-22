# Checks by hand

What no test can do: it needs a finger, a permission or a login. The key checks are in [signing.md](signing.md), "Checks by hand".

## Mac app

With a release build, installed by `apps/scripts/mac-install.sh`:

- [ ] After pairing, macOS asks once whether the app may send notifications. A new request then posts one, also while another app is in front. Note whether this works in an `adhoc` build.
- [ ] A click on that notification opens the request in the panel, also when it starts the app. Approve needs a second on screen and a finger.
- [ ] **The panel stays open under the Touch ID prompt**, also after a click on the prompt or a wrong finger. After Cancel the request is still open.
- [ ] A click on the menu bar item while the prompt is up closes the panel and the prompt. The hub got no decision.
- [ ] Locking the screen with the panel open closes it.
- [ ] A click on another app closes the panel. Closed with the item or Esc, the app that was in front has the keyboard again.
- [ ] Settings, "Start at login" is off. Turned on, the app is in System Settings > General > Login Items and starts after a login. Turned off, it is gone from there.
- [ ] Notifications turned off in System Settings: the app's settings say so and lead back there.
- [ ] Boxes and devices, "Add an approver device" finds the installed `cy`, and an iPhone reads the QR code. The six words are the same on both, and `cy` asks for the owner key.
- [ ] With Tailscale off on the Mac, the panel says within about five minutes that phones cannot reach it.
- [ ] In a full screen app, a request's notification opens the panel or the window with that request.
- [ ] VoiceOver reads the menu bar item with its count, and the panel from top to bottom.
