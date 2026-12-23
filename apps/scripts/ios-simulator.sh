#!/usr/bin/env bash
# Builds the iPhone app for a simulator, installs it and starts it: no Apple account, no iPhone.
#
#   apps/scripts/ios-simulator.sh                the app; pair it with the link of `hub`
#   apps/scripts/ios-simulator.sh -faceid YES    the same with a pretended Face ID, to approve strong
#   apps/scripts/ios-simulator.sh hub [option]…  the fake hub under an address the app accepts
#   apps/scripts/ios-simulator.sh push <request id>
#                                                the hub's push about a request, without Apple. A
#                                                simulator does not take the silent one that it is over
#
# With APPROVER_PUSH=YES in the environment the app is built with its notification extension. That one
# has no keys in a simulator, so the generic text of a push stays.
#
# The app takes `https` addresses only, so `hub` puts a small TLS proxy before the fake hub, with a
# certificate made for this run. Only the simulator trusts it, nothing on this Mac does. The options
# are those of fake-hub.sh.
#
# The simulator is the booted one, or the one named in APPROVER_SIMULATOR; it has to be booted.
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

SIMULATOR=${APPROVER_SIMULATOR:-booted}
PORT=7728
APP=$BUILD/DerivedData-simulator/Build/Products/Debug-iphonesimulator/ApproverIOS.app

# app [argument of the app]…
app() {
  local log=$BUILD/logs/ios-simulator.log id
  mkdir -p "$BUILD/logs"
  APPROVER_PUSH=${APPROVER_PUSH:-NO} "$APPS/scripts/gen.sh"
  say "build the iPhone app for the simulator"
  # Signed ad hoc: without a signature the app and its widget would share no folder.
  xcodebuild build -quiet -jobs 4 -project "$PROJECT" -scheme ApproverIOS -configuration Debug \
    -destination 'generic/platform=iOS Simulator' -derivedDataPath "$BUILD/DerivedData-simulator" \
    ARCHS="$(uname -m)" APPROVER_SIGN_MODE=adhoc CODE_SIGN_IDENTITY=- \
    APPROVER_PUSH="${APPROVER_PUSH:-NO}" >"$log" 2>&1 || {
    grep -E 'error:' "$log" >&2 || tail -40 "$log" >&2
    die "it does not compile; full log: $log"
  }
  "$APPS/scripts/check-bundle.sh" --plist-only "$APP"
  id=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$APP/Info.plist")
  xcrun simctl install "$SIMULATOR" "$APP"
  xcrun simctl launch --terminate-running-process "$SIMULATOR" "$id" "$@"
}

hub() {
  tmp=$(mktemp -d)
  trap 'kill "${proxy:-}" 2>/dev/null || true; rm -rf "${tmp:?}"' EXIT
  /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj '/CN=fake hub' \
    -keyout "$tmp/key.pem" -out "$tmp/cert.pem" -config <(
      printf '%s\n' '[req]' 'distinguished_name=dn' 'x509_extensions=v3' '[dn]' '[v3]' \
        'basicConstraints=critical,CA:TRUE' 'subjectAltName=DNS:localhost' 'extendedKeyUsage=serverAuth'
    ) 2>/dev/null
  xcrun simctl keychain "$SIMULATOR" add-root-cert "$tmp/cert.pem"
  /usr/bin/python3 -I "$APPS/scripts/tls-proxy.py" "$tmp/cert.pem" "$tmp/key.pem" "$PORT" 7727 &
  proxy=$!
  "$APPS/scripts/fake-hub.sh" --hub "https://localhost:$PORT" "$@"
}

# As in contract 5.3, "Push target".
push() {
  printf '{"aps": {"alert": {"title": "cylinder", "body": "A request is waiting"}, "mutable-content": 1,
    "sound": "default", "thread-id": "cylinder-requests", "category": "cylinder.request"},
    "cy": {"v": 1, "topic": "request", "id": "%s", "seq": 1}}' "${1:?the id of a request}" |
    xcrun simctl push "$SIMULATOR" "$(config APPROVER_BUNDLE_PREFIX dev.cylinder.local).approver" -
}

case ${1:-} in
  '' | -*) app "$@" ;;
  push)
    shift
    push "$@"
    ;;
  hub)
    shift
    hub "$@"
    ;;
  *) die "unknown part '$1': hub, push, or nothing" ;;
esac
