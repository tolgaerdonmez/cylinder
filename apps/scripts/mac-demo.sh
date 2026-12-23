#!/usr/bin/env bash
# The Mac app to click through, with made-up requests: a debug build against the fake hub, already
# paired. Nothing in it is real. Its keys are software in memory, Touch ID is a dialog that says
# "Pretend", its `cy` is a stub, and it asks for no permission. It has bundle names of its own, so it
# never meets an installed app.
#
#   apps/scripts/mac-demo.sh start [--background] [--unpaired] [--scene <name>] [app options]
#   apps/scripts/mac-demo.sh tell <line>     a line for the fake hub: the name of a scene, or
#                                            "request parser-fix", yes, no (apps/README.md, "Fake hub")
#   apps/scripts/mac-demo.sh hub-off         the hub ends, as when it does not run
#   apps/scripts/mac-demo.sh stop            ends the app and the hub and deletes what they left
#
# --unpaired: starts before the pairing. The script prints the link; after "Pair" in the app, say
# "tell yes" for the owner's agreement. --background: for tests on a Mac somebody works at. Nothing comes to the front (`-background YES`).
# The app options are in ApproverMac/DebugOptions.swift, for example -dark YES.
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

PREFIX=dev.cylinder.demo
DEMO=$BUILD/demo
APP=$BUILD/DerivedData-demo/Build/Products/Debug/ApproverMac.app
PROGRAM=$APP/Contents/MacOS/ApproverMac
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister

stop() {
  local pid
  pkill -f "^$PROGRAM" 2>/dev/null || true
  for pid in "$DEMO"/*.pid; do
    [ -f "$pid" ] || continue
    kill "$(cat "$pid")" 2>/dev/null || true
  done
  for _ in $(seq 30); do
    pgrep -f "^$PROGRAM" >/dev/null || break
    sleep 0.1
  done
  defaults delete "$PREFIX.approver.mac" >/dev/null 2>&1 || true
  rm -rf "${HOME:?}/Library/Application Support/$PREFIX.approver" "${DEMO:?}"
  # Else its links could open this build later.
  [ ! -d "$APP" ] || "$LSREGISTER" -u "$APP" >/dev/null 2>&1 || true
}

start() {
  local scene=two-pending background='' unpaired='' hub=(--yes) options=() open=(open) link
  while [ $# -gt 0 ]; do
    case $1 in
      --background) background=1 ;;
      --unpaired) unpaired=1 hub=() ;;
      --scene)
        scene=${2:?--scene needs a name}
        shift
        ;;
      *) options+=("$1") ;;
    esac
    shift
  done
  if [ -n "$background" ]; then
    open=(open -g)
    options=(-background YES -touchid approve ${options[@]+"${options[@]}"})
  else
    options=(-touchid dialog ${options[@]+"${options[@]}"})
  fi

  stop
  "$APPS/scripts/gen.sh"
  say "build the demo"
  mkdir -p "$BUILD/logs"
  xcodebuild build -quiet -jobs 4 -project "$PROJECT" -scheme ApproverMac -configuration Debug \
    -destination "platform=macOS,arch=$(uname -m)" -derivedDataPath "$BUILD/DerivedData-demo" \
    APPROVER_SIGN_MODE=adhoc APPROVER_BUNDLE_PREFIX="$PREFIX" >"$BUILD/logs/mac-demo.log" 2>&1 ||
    { grep 'error:' "$BUILD/logs/mac-demo.log" >&2; die "it does not compile; full log: $BUILD/logs/mac-demo.log"; }
  swift build --package-path "$PACKAGE" --product fake-hub --quiet

  mkdir -p "$DEMO"
  stub >"$DEMO/cy"
  chmod 755 "$DEMO/cy"
  mkfifo "$DEMO/hub.in"
  # Holds the pipe open, so that the hub does not see its end after the first line.
  tail -f /dev/null </dev/null >"$DEMO/hub.in" 2>/dev/null &
  echo $! >"$DEMO/pipe.pid"
  "$(swift build --package-path "$PACKAGE" --product fake-hub --show-bin-path)/fake-hub" \
    --scene "$scene" --port 0 ${hub[@]+"${hub[@]}"} <"$DEMO/hub.in" >"$DEMO/hub.log" 2>&1 &
  echo $! >"$DEMO/hub.pid"
  disown -a
  for _ in $(seq 50); do
    link=$(grep -m1 '^cylinder-approver://' "$DEMO/hub.log" 2>/dev/null || true)
    [ -z "$link" ] || break
    sleep 0.1
  done
  [ -n "$link" ] || { cat "$DEMO/hub.log" >&2; stop; die "the fake hub did not start"; }
  [ -n "$unpaired" ] || options=(-pair "$link" "${options[@]}")
  "$LSREGISTER" -f "$APP"
  "${open[@]}" --stderr "$DEMO/app.log" "$APP" --args -cy "$DEMO/cy" "${options[@]}"
  [ -z "$unpaired" ] || printf '%s\n' "$link"
  say "the demo runs; end it with: apps/scripts/mac-demo.sh stop"
}

# A `cy` that plays a phone: it takes the offer after some seconds, then the owner agrees.
stub() {
  cat <<'SH'
#!/bin/sh
# Ends when its input closes, as the real one does.
exec 3<&0
(cat <&3 >/dev/null; kill $$) 2>/dev/null &
case "$*" in
  "device pair --json")
    end=$(($(date +%s) + 600))000
    link="cylinder-approver://pair?v=1&id=pr_4b6n5h2k9q0v&secret=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&owner=9b1d44c07a2e51f3&exp=$end&hub=https%3A%2F%2Fmac.example-tailnet.ts.net"
    echo "{\"step\":\"offer\",\"id\":\"pr_4b6n5h2k9q0v\",\"link\":\"$link\",\"expires_at\":$end}"
    sleep 12
    echo '{"step":"claimed","device_id":"dv_1","name":"phone","platform":"ios","presence":"biometry","words":[],"replaces":null}'
    sleep 12
    echo '{"step":"confirmed","device_id":"dv_1","roster_version":8}'
    ;;
  "device remove --json -- "*)
    sleep 2
    echo '{"step":"removed","device_id":"dv_1","roster_version":9}'
    ;;
  *) echo "the demo has no: cy $*" >&2; exit 9 ;;
esac
exit 0
SH
}

case ${1:-} in
  start)
    shift
    start "$@"
    ;;
  tell)
    [ -p "$DEMO/hub.in" ] || die "the demo does not run"
    shift
    echo "${*:?a line for the fake hub}" >"$DEMO/hub.in"
    ;;
  hub-off)
    [ -f "$DEMO/hub.pid" ] || die "the demo does not run"
    kill "$(cat "$DEMO/hub.pid")"
    ;;
  stop)
    stop
    say "ended"
    ;;
  *) die "start, tell, hub-off or stop" ;;
esac
