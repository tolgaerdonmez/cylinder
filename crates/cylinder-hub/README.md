# cylinder-hub

`cy-hub` carries approval requests and decisions between cylinder's boxes and the approver apps, and keeps a view of what the boxes reported.
It decides nothing: it holds no key that can approve, it never reads cylinder's state, and a box checks every decision, command and roster it gets from here.

The API is `cylinder-hub/1` in `openspec/changes/remote-approval/contract.md`; the calls of the boxes are in `design.md` next to it ("The box sync").

## Run it

```sh
cy-hub serve                                   # http://127.0.0.1:7717, its own folder in ~/.local/state/cylinder-hub
cy-hub serve --socket ~/hub/hub.sock           # also on a socket only you can open
cy-hub serve --local-box mac                   # run `cy approvals sync` when something waits for the box `mac`
cy-hub serve --on-pending 'my-nudge'           # run a command for each new request; it reads one JSON object
```

It listens on loopback only. Other machines reach it through Tailscale Serve.
The first roster it gets pins the owner key; `--owner-key ed25519:…` pins it beforehand.
Its folder holds copies of what boxes and devices handed in and is safe to delete, except that it then has to be given the roster again.

## Try it without cylinder

`cy-hub dev box` plays the owner's Mac with its boxes and `cy-hub dev device` plays a phone, both with software keys.
Their folders hold private keys in clear, so use a throwaway folder.
Build with `cargo build -p cylinder-hub`; the program is `target/debug/cy-hub`.

Terminal 1, the hub and the boxes:

```sh
export T=$(mktemp -d)
echo "T is $T"
cy-hub serve --dev --dir $T/hub --listen 127.0.0.1:7718 &
cy-hub dev box --dir $T/box init --hub http://127.0.0.1:7718   # boxes `mac` (advisory) and `devbox` (enforced)
cy-hub dev box --dir $T/box seed                               # some days of history, live grants, two pending requests
cy-hub dev box --dir $T/box pair                               # prints a link, then six words to compare
cy-hub dev box --dir $T/box run                                # syncs every second and applies what devices decide
```

Terminal 2, the device, with `T` set to the same folder and the link that `pair` printed:

```sh
cy-hub dev device --dir $T/device pair 'cylinder-approver://pair?…'
cy-hub dev device --dir $T/device requests
cy-hub dev device --dir $T/device approve --note "ok for today" --minutes 60
cy-hub dev device --dir $T/device approve --scope job            # what a job asked for: `once` or `job`; `once` without it
cy-hub dev device --dir $T/device deny --note "use the reader profile"
cy-hub dev device --dir $T/device undo                           # takes the last answer back, while its box holds it
cy-hub dev device --dir $T/device hold --ms 120000               # keeps a denial from counting while a note is written
cy-hub dev device --dir $T/device grants
cy-hub dev device --dir $T/device end devbox g_…
cy-hub dev device --dir $T/device activity
cy-hub dev device --dir $T/device events
```

Terminal 1 prints each decision as its box checks, holds and applies it.
The boxes hold a device's answer for six seconds before it counts, like real ones; `init --hold-ms 20000` gives you more time to type `undo`, and `init --hold-ms 0` makes boxes that apply an answer at once, as before contract 1.14.
Stop the hub with `kill %1` and remove the folder.

### For an app under development

Give the app the link that `pair` prints. `--yes` confirms without asking, and `--json` prints the lines of `cy device pair --json`.
For a phone or a simulator that reaches the hub under another address, start with `init --hub http://127.0.0.1:7718 --public-hub https://…`: the link and the roster then name that address.

| To see | Run in `dev box` |
|---|---|
| a request; `scenarios` lists the made-up ones | `request --scenario cluster-admin` |
| a request with your own words, or a short deadline | `request --what "…" --why "…" --seconds 60` |
| a job asks for more and names a command | `request --parent g_… -- git push origin fix`, with an active grant from `status` |
| someone was faster (`already_decided`) | `decide approved --by orchestrator`, `decide denied --by owner-key`, `decide withdrawn` |
| `submitted` with `resolution.held`, then `approved` | `run`, and approve on the device |
| an answer taken back, `approval.undone` in the activity | `run`, and `dev device undo` within the hold |
| `submitted`, and a command that stays `queued` | stop `run`, decide on the device, start `run` again |
| boxes from before 1.14, where Undo must not appear | `init --hold-ms 0` |
| the box refuses a decision (`last_refusal`) | `run --refuse` |
| many automatic grants in one rollup | `grant --count 200` |
| `device_revoked` | `remove-device "dev phone"` |

`dev device call GET '/v1/summary?since=0'` sends any signed call and prints the raw answer.
