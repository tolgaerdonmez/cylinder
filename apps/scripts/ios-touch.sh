#!/usr/bin/env bash
# Real touches on the iPhone app in a simulator, against the fake hub: swipes, ticks, a pretended Face ID.
# Not part of test.sh: it needs a booted simulator and takes some minutes.
#
#   apps/scripts/ios-touch.sh                     every test
#   apps/scripts/ios-touch.sh <test>…             only these, such as testAllowingAPart
#   APPROVER_PICTURES=<folder> …                  also saves pictures of what the tests see
#   APPROVER_TOUCH_BUILT=1 …                      runs what the last call built
#
# The simulator is the one named in APPROVER_SIMULATOR (its id), else the booted one. It needs no window.
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

SIMULATOR=${APPROVER_SIMULATOR:-$(xcrun simctl list devices booted | sed -n -E 's/.*\(([0-9A-F-]{36})\) \(Booted\).*/\1/p' | head -1)}
[ -n "$SIMULATOR" ] || die "boot a simulator first: xcrun simctl boot \"iPhone 17\""
PICTURES=${APPROVER_PICTURES:-}
[ -z "$PICTURES" ] || PICTURES=$(mkdir -p "$PICTURES" && cd "$PICTURES" && pwd)
DATA=$BUILD/DerivedData-touch
LOG=$BUILD/logs/ios-touch.log
mkdir -p "$BUILD/logs"

# The tests touch places on the screen, which the text size moves.
TEXT=$(xcrun simctl ui "$SIMULATOR" content_size)
xcrun simctl ui "$SIMULATOR" content_size large

T=$(mktemp -d)
HUB=
PUSHER=
cleanup() {
  xcrun simctl ui "$SIMULATOR" content_size "$TEXT" || true
  exec 8>&- 9>&- || true
  [ -z "$PUSHER" ] || kill "$PUSHER" 2>/dev/null || true
  [ -z "$HUB" ] || { pkill -P "$HUB" 2>/dev/null || true; kill "$HUB" 2>/dev/null || true; }
  rm -rf "${T:?}"
}
trap cleanup EXIT

run() {
  xcodebuild "$1" -quiet -jobs 4 -project "$PROJECT" -scheme ApproverIOS -configuration Debug \
    -destination "platform=iOS Simulator,id=$SIMULATOR" -derivedDataPath "$DATA" \
    ARCHS="$(uname -m)" APPROVER_SIGN_MODE=adhoc CODE_SIGN_IDENTITY=- APPROVER_PUSH=YES "${@:2}" >"$LOG" 2>&1
}

if [ -z "${APPROVER_TOUCH_BUILT:-}" ]; then
  # With the notification extension. The fake hub offers no push, so the app asks Apple for nothing.
  APPROVER_PUSH=YES "$APPS/scripts/gen.sh"
  say "build the app and its touch tests"
  run build-for-testing || {
    grep -E 'error:' "$LOG" >&2 || tail -40 "$LOG" >&2
    die "it does not compile; full log: $LOG"
  }
fi

say "start the fake hub"
mkfifo "$T/in"
"$APPS/scripts/ios-simulator.sh" hub --scene quiet --yes <"$T/in" >"$T/out" 2>"$T/err" &
HUB=$!
# Open as long as this runs, so that the hub does not see the end of its input after each command.
exec 9>"$T/in"
for _ in $(seq 600); do
  grep -q '^cylinder-approver://' "$T/out" 2>/dev/null && break
  kill -0 "$HUB" 2>/dev/null || { cat "$T/err" >&2; die "the fake hub ended"; }
  sleep 0.1
done

# A test cannot push by itself: each line here is the id of a request to push about.
mkfifo "$T/push"
while read -r id; do
  APPROVER_SIMULATOR=$SIMULATOR "$APPS/scripts/ios-simulator.sh" push "$id" >/dev/null || true
done <"$T/push" &
PUSHER=$!
exec 8>"$T/push"

only=()
for test in "$@"; do only+=("-only-testing:ApproverIOSTouch/TouchTests/$test"); done
say "touch"
# TEST_RUNNER_ is how xcodebuild hands a variable to the tests.
TEST_RUNNER_HUB_IN=$T/in TEST_RUNNER_HUB_OUT=$T/out TEST_RUNNER_PUSH_IN=$T/push TEST_RUNNER_PICTURES=$PICTURES \
  run test-without-building ${only[@]+"${only[@]}"} || {
  grep -E "error:|failed" "$LOG" | sort -u | head -40 >&2
  die "touch tests failed; full log: $LOG"
}
say "ok"
