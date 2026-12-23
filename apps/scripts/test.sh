#!/usr/bin/env bash
# Everything that can be checked without an Apple account, a device or a prompt: the package tests,
# an unsigned compile of every app target, and the check scripts. CI runs exactly this.
#
#   apps/scripts/test.sh            all of it
#   apps/scripts/test.sh package    only the package tests
#   apps/scripts/test.sh apps       only the app targets
#   apps/scripts/test.sh checks     only the check scripts
#
# With an iOS simulator runtime installed, the iPhone app is also compiled for the simulator.
# APPROVER_SKIP_SIMULATOR=1 leaves that out.
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

package() {
  say "package tests"
  swift test --package-path "$PACKAGE" --quiet
}

apps() {
  # With push, which only adds a target: whatever compiles with it compiles without.
  APPROVER_PUSH=YES "$APPS/scripts/gen.sh"
  # Release, because the tests above build Debug: code behind #if DEBUG must not be needed.
  build_unsigned ApproverMac 'generic/platform=macOS' Release
  build_unsigned ApproverIOS 'generic/platform=iOS' Release APPROVER_PUSH=YES
  "$APPS/scripts/check-bundle.sh" --plist-only \
    "$BUILD/DerivedData/Build/Products/Release-iphoneos/ApproverIOS.app"
  # As the local file says, for the simulator and for whoever opens the project next.
  "$APPS/scripts/gen.sh"
  if [ -n "${APPROVER_SKIP_SIMULATOR:-}" ]; then
    say "simulator: left out (APPROVER_SKIP_SIMULATOR)"
  elif has_ios_simulator; then
    build_unsigned ApproverIOS 'generic/platform=iOS Simulator' Debug
  else
    say "simulator: no iOS runtime installed, left out"
  fi
}

# Each check first proves that it can fail. Later steps add theirs to this folder: a script named
# check-*.sh that knows --self-test is run here. check-bundle.sh needs a built app as argument, so
# without one it gets only its self-test.
checks() {
  local check
  for check in "$APPS"/scripts/check-*.sh; do
    say "$(basename "$check")"
    "$check" --self-test
    [ "$(basename "$check")" = check-bundle.sh ] || "$check"
  done
}

case ${1:-all} in
  package | apps | checks) "$1" ;;
  all)
    checks
    package
    apps
    ;;
  *) die "unknown part '$1': package, apps or checks" ;;
esac
say "ok"
