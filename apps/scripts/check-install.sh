#!/usr/bin/env bash
# Checks what mac-build.sh, mac-install.sh and ios-install.sh say and where they stop, with a
# made-up signing file and dry runs. Nothing is built, signed or installed.
#
#   apps/scripts/check-install.sh [--self-test]
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
# shellcheck source=signing.sh
. "$(dirname "${BASH_SOURCE[0]}")/signing.sh"

tmp=$(mktemp -d)
trap 'rm -rf "${tmp:?}"' EXIT

# expect <exit code> <text> <command…>: the command ends that way and says that.
expect() {
  local code=$1 text=$2 got=0
  shift 2
  "$@" >"$tmp/output" 2>&1 || got=$?
  if [ "$got" != "$code" ] || ! grep -qF -- "$text" "$tmp/output"; then
    echo "exit $got instead of $code, or not said: $text" >&2
    cat "$tmp/output" >&2
    return 1
  fi
}

# expect_step <words of the step> <what a tool says>
expect_step() {
  printf '%s\n' "$2" >"$tmp/log"
  case $(owner_step_in "$tmp/log") in
    *"$1"*) [ -n "$1" ] || [ -z "$(owner_step_in "$tmp/log")" ] ;;
    *) return 1 ;;
  esac || {
    echo "no step '$1' for: $2" >&2
    return 1
  }
}

if [ "${1:-}" = --self-test ]; then
  ! expect 0 anything false 2>/dev/null || die "self-test: a wrong exit code was accepted"
  ! expect 0 missing echo other 2>/dev/null || die "self-test: a missing text was accepted"
  ! expect_step unlock "all is well" 2>/dev/null || die "self-test: a missing step was accepted"
  ! expect_step "" "Developer Mode is disabled" 2>/dev/null || die "self-test: a wrong step was accepted"
  exit 0
fi

build=$APPS/scripts/mac-build.sh
install=$APPS/scripts/ios-install.sh
export APPROVER_LOCAL_CONFIG=$tmp/missing
for mode in personal team release; do
  expect 3 "Signing.example.xcconfig" "$build" "$mode"
  expect 3 "Signing.example.xcconfig" "$install" "$mode"
done
expect 0 "APPROVER_SIGN_MODE=adhoc" "$build" --dry-run

# local_config <mode> <team> <prefix> <device>
local_config() {
  printf '%s = %s\n' APPROVER_SIGN_MODE "$1" APPROVER_TEAM_ID "$2" APPROVER_BUNDLE_PREFIX "$3" \
    APPROVER_DEVICE_ID "$4" >"$tmp/config"
}
export APPROVER_LOCAL_CONFIG=$tmp/config
team=TESTTEAM00
local_config team '' org.example.test phone
expect 3 "APPROVER_TEAM_ID" "$build"
local_config team "$team" com.example phone
expect 3 "APPROVER_BUNDLE_PREFIX" "$build"
local_config team "$team" org.example.test ''
expect 3 "APPROVER_DEVICE_ID" "$install"
local_config adhoc "$team" org.example.test phone
expect 1 "no ad hoc app" "$install"

local_config team "$team" org.example.test phone
expect 3 "Developer ID Application" "$build" release
expect 0 "APPROVER_SIGN_MODE=team" "$build" --dry-run
for text in "can be debugged from the paired Mac" "made in \`release\` mode" "may need you: sign in to Xcode" \
  "may need you: register the iPhone" "unlock it, tap Trust" "check-bundle.sh --allow-debugging" \
  "device install app --device phone" "device process launch --device phone org.example.test.approver"; do
  expect 0 "$text" "$install" --dry-run
done
expect 0 "stops after 7 days" "$install" --dry-run personal
expect 0 "release-testing" "$install" --dry-run release
if grep -qE "allow-debugging|can be debugged" "$tmp/output"; then
  die "release mode speaks of a build that can be debugged"
fi
expect 0 "would run: ditto" "$APPS/scripts/mac-install.sh" --dry-run --to "$tmp"

expect_step "unlock the iPhone" "Unable to launch app because the device was not, or could not be, unlocked."
expect_step "trust the developer" "its profile has not been explicitly trusted by the user"
expect_step "Developer Mode" "Developer Mode is disabled on this device"
expect_step "connect the iPhone" "ERROR: The specified device was not found: Unable to locate a device matching phone"
expect_step "sign in to Xcode" "error: No Accounts: Add a new account in Accounts settings."
expect_step "register the device" "A valid provisioning profile for this executable was not found."
expect_step "create the certificate" 'error: No signing certificate "iOS Development" found'
expect_step "allow the profile" "error: No profiles for 'org.example.test.approver' were found"
expect_step "" "error: cannot find 'x' in scope"
say "install scripts ok"
